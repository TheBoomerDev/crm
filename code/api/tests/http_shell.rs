//! Integration tests for the HTTP shell (F1-03) against a **real** MongoDB 7.
//!
//! No mocks anywhere: each test starts a `mongo:7` container named
//! `crm-f103-<random>` on a free port from `27300..27400` (the persistence
//! suite uses `27100..27200` and development uses `27027`, so they can run at
//! the same time), and removes it explicitly before asserting it is gone.
//! `Drop` removes it again if an assertion panics halfway.
//!
//! What is covered here:
//!
//! 1. `/health` answers `200 ok` with Mongo up and `503 degraded` when the
//!    server disappears mid-flight, without holding the request open.
//! 2. Security headers, the `x-request-id` round trip and the request id in
//!    every log line.
//! 3. `/api/meta` payload and JSON (never HTML) 404s under `/api`.
//! 4. SPA delivery: `/` and client routes serve `index.html`, missing assets
//!    and `/api/*` do not.
//! 5. CORS present only when `CRM_CORS_ORIGINS` is set (development).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, Method, Request, StatusCode, header};
use mongodb::bson::doc;
use mongodb::options::ClientOptions;
use mongodb::{Client, Database};
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

use crm::config::{Config, ConfigInput, MIN_JWT_SECRET_BYTES};
use crm::db::mongo::connect_with_timeout;
use crm::router;
use crm::state::AppState;

const MONGO_IMAGE: &str = "mongo:7";
const MONGO_INNER_PORT: u16 = 27017;
const PORT_RANGE: std::ops::Range<u16> = 27300..27400;
const DATABASE: &str = "crm_http_test";
const CONTAINER_PREFIX: &str = "crm-f103";

// ---------------------------------------------------------------------------
// Ephemeral MongoDB
// ---------------------------------------------------------------------------

/// A `mongo:7` container that lives exactly as long as the test that owns it.
struct Mongo {
    name: String,
    port: u16,
}

impl Mongo {
    fn start() -> Self {
        let port = free_port();
        // UUIDv7's *tail* is random; its head is the millisecond timestamp, so
        // parallel tests would collide if we kept that prefix.
        let id = Uuid::now_v7().simple().to_string();
        let name = format!("{CONTAINER_PREFIX}-{}", id.get(20..).unwrap_or(&id));

        let output = Command::new("docker")
            .args([
                "run",
                "-d",
                "--rm",
                "-p",
                &format!("{port}:{MONGO_INNER_PORT}"),
                "--name",
                &name,
                MONGO_IMAGE,
            ])
            .output()
            .expect("docker debe estar disponible: estos tests corren contra MongoDB real");

        assert!(
            output.status.success(),
            "`docker run {MONGO_IMAGE}` falló:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        Self { name, port }
    }

    fn uri(&self) -> String {
        format!("mongodb://127.0.0.1:{}/?directConnection=true", self.port)
    }

    async fn wait_until_ready(&self) {
        let mut options = ClientOptions::parse(self.uri())
            .await
            .expect("la URI del contenedor debe ser válida");
        options.server_selection_timeout = Some(Duration::from_millis(1_000));
        options.connect_timeout = Some(Duration::from_millis(1_000));

        let client = Client::with_options(options).expect("cliente de espera");
        let admin = client.database("admin");

        for _ in 0..120 {
            if admin.run_command(doc! { "ping": 1 }).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        panic!(
            "MongoDB no respondió en 60 s; últimos logs del contenedor:\n{}",
            self.logs()
        );
    }

    fn logs(&self) -> String {
        Command::new("docker")
            .args(["logs", "--tail", "20", &self.name])
            .output()
            .map(|output| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            })
            .unwrap_or_else(|err| format!("no se pudieron leer los logs: {err}"))
    }

    fn exists(&self) -> bool {
        let output = Command::new("docker")
            .args(["ps", "-a", "--format", "{{.Names}}"])
            .output()
            .expect("`docker ps -a` debe funcionar");

        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim() == self.name)
    }

    fn remove(&self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", "--volumes", &self.name])
            .output();
    }
}

impl Drop for Mongo {
    fn drop(&mut self) {
        self.remove();
    }
}

// ---------------------------------------------------------------------------
// Harness: router built exactly like `main` does, over a real connection
// ---------------------------------------------------------------------------

/// Connects to `mongo`, then builds the router with the production wiring.
async fn app_over(mongo: &Mongo, dist: &Path, cors_origins: &[&str]) -> (Router, Database) {
    mongo.wait_until_ready().await;

    let connection = connect_with_timeout(&mongo.uri(), DATABASE, Duration::from_millis(500))
        .await
        .expect("connect_with_timeout debe conectar al contenedor efímero");

    (
        build_app(&connection.db, dist, cors_origins),
        connection.db.clone(),
    )
}

/// `router::build` over an existing database handle.
fn build_app(db: &Database, dist: &Path, cors_origins: &[&str]) -> Router {
    let config = Config::from_input(ConfigInput {
        mongodb_uri: Some("mongodb://127.0.0.1:1/?directConnection=true".to_owned()),
        mongodb_db: Some(DATABASE.to_owned()),
        crm_jwt_secret: Some("t".repeat(MIN_JWT_SECRET_BYTES)),
        crm_static_dir: Some(dist.display().to_string()),
        crm_cors_origins: Some(cors_origins.join(",")),
        ..ConfigInput::default()
    })
    .expect("la configuración de test debe ser válida");

    router::build(AppState::new(config, db.clone()))
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|err| {
            panic!(
                "se esperaba JSON ({err}); cuerpo: {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    fn content_type(&self) -> String {
        self.header(header::CONTENT_TYPE)
            .unwrap_or_else(|| panic!("la respuesta no trae Content-Type"))
            .to_owned()
    }
}

async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router no debe fallar a nivel de servicio");

    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("leer el cuerpo de la respuesta")
        .to_vec();

    Reply {
        status,
        headers,
        body,
    }
}

async fn get(app: &Router, uri: &str) -> Reply {
    send(
        app,
        Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Body::empty())
            .expect("petición GET válida"),
    )
    .await
}

async fn preflight(app: &Router, uri: &str, origin: &str) -> Reply {
    send(
        app,
        Request::builder()
            .method(Method::OPTIONS)
            .uri(uri)
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(Body::empty())
            .expect("preflight válido"),
    )
    .await
}

// ---------------------------------------------------------------------------
// 1. /health
// ---------------------------------------------------------------------------

/// Los tests de este fichero comparten proceso y el de logs depende de un
/// subscriber *thread-local* (`set_default`), así que en paralelo se pisaban:
/// una pasada de cada tres fallaba con el buffer vacío. Se serializa el
/// fichero (8 s en vez de 3 s) en vez de debilitar el aserto: lo que se
/// comprueba es que **toda** línea del servidor lleva su request_id.
static FIXTURE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn health_reports_the_real_mongo_state() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, dist.path(), &[]).await;

    let reply = get(&app, "/health").await;

    assert_eq!(reply.status, StatusCode::OK, "cuerpo: {}", reply.text());
    assert_eq!(reply.content_type(), "application/json");

    let body = reply.json();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["mongo"], "up");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        body["uptime_s"].as_u64().is_some(),
        "uptime_s debe ser un entero: {body}"
    );
    assert_eq!(
        body.as_object().map(serde_json::Map::len),
        Some(4),
        "el contrato son exactamente cuatro campos: {body}"
    );
    assert!(
        reply.header(request_id_header()).is_some(),
        "toda respuesta lleva x-request-id"
    );

    mongo.remove();
    assert!(
        !mongo.exists(),
        "el contenedor `{}` no se eliminó al acabar el test",
        mongo.name
    );
}

#[tokio::test]
async fn health_degrades_without_hanging_when_mongo_dies() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, dist.path(), &[]).await;

    assert_eq!(get(&app, "/health").await.status, StatusCode::OK);

    // Kill the server under the API's feet: the driver still holds the socket.
    mongo.remove();

    let started = Instant::now();
    let reply = get(&app, "/health").await;
    let elapsed = started.elapsed();

    assert_eq!(
        reply.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "sin Mongo /health debe ser 503; cuerpo: {}",
        reply.text()
    );

    let body = reply.json();
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["mongo"], "down");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert!(body["uptime_s"].as_u64().is_some());

    assert!(
        elapsed < Duration::from_secs(4),
        "el ping debe rendirse en 2 s (más margen), tardó {elapsed:?}"
    );
    assert!(
        !mongo.exists(),
        "el contenedor `{}` no se eliminó al acabar el test",
        mongo.name
    );
}

// ---------------------------------------------------------------------------
// 2. Seguridad, request id y logs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn meta_payload_and_security_headers() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, dist.path(), &[]).await;

    let first = get(&app, "/api/meta").await;
    assert_eq!(first.status, StatusCode::OK, "cuerpo: {}", first.text());
    assert_eq!(first.content_type(), "application/json");

    let body = first.json();
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["locale"], "es", "CRM_DEFAULT_LOCALE por defecto");
    for counter in ["companies", "contacts", "deals", "open_actions"] {
        assert_eq!(
            body["counters"][counter], 0,
            "el contador `{counter}` arranca a cero"
        );
    }

    // Security headers on an API response...
    assert_eq!(
        first.header(header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert_eq!(first.header(header::X_FRAME_OPTIONS), Some("DENY"));
    assert_eq!(first.header(header::REFERRER_POLICY), Some("no-referrer"));

    // ...and on a static/SPA response (the layers wrap the fallback too).
    let spa = get(&app, "/").await;
    assert_eq!(spa.status, StatusCode::OK);
    assert_eq!(spa.header(header::X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
    assert_eq!(spa.header(header::X_FRAME_OPTIONS), Some("DENY"));
    assert_eq!(spa.header(header::REFERRER_POLICY), Some("no-referrer"));

    // A fresh, well-formed id per request.
    let second = get(&app, "/api/meta").await;
    let first_id = first
        .header(request_id_header())
        .expect("x-request-id en la respuesta")
        .to_owned();
    let second_id = second
        .header(request_id_header())
        .expect("x-request-id en la respuesta")
        .to_owned();

    assert_eq!(
        first_id.len(),
        36,
        "uuid v7 en formato canónico: {first_id}"
    );
    assert!(Uuid::parse_str(&first_id).is_ok());
    assert_ne!(first_id, second_id, "cada petición lleva su propio id");

    // Compression is negotiated when the client asks for it.
    let compressed = send(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/meta")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::empty())
            .expect("petición con Accept-Encoding"),
    )
    .await;
    assert_eq!(
        compressed.header(header::CONTENT_ENCODING),
        Some("gzip"),
        "CompressionLayer debe comprimir /api/meta cuando el cliente lo pide"
    );

    mongo.remove();
    assert!(!mongo.exists());
}

/// The id in the header is the id of the span, so it prefixes every log line
/// emitted while the request is handled.
#[tokio::test]
async fn request_id_appears_in_every_log_line() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, dist.path(), &[]).await;

    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "crm=info,tower_http=info",
        ))
        .finish();

    let reply = {
        let _guard = tracing::subscriber::set_default(subscriber);
        get(&app, "/api/meta").await
    };

    let request_id = reply
        .header(request_id_header())
        .expect("x-request-id en la respuesta")
        .to_owned();

    let logs = buffer.text();
    let field = format!("request_id={request_id}");
    let lines = logs
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();

    assert!(
        !lines.is_empty(),
        "el trace no emitió ninguna línea; log:\n{logs}"
    );
    for line in &lines {
        assert!(
            line.contains(&field),
            "línea de log sin el request_id {request_id}: {line}"
        );
    }

    mongo.remove();
    assert!(!mongo.exists());
}

// ---------------------------------------------------------------------------
// 3. SPA
// ---------------------------------------------------------------------------

#[tokio::test]
async fn spa_serves_index_and_api_never_falls_back_to_html() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, dist.path(), &[]).await;

    // Root: index.html from the real ServeDir.
    let root = get(&app, "/").await;
    assert_eq!(root.status, StatusCode::OK);
    assert!(
        root.content_type().starts_with("text/html"),
        "Content-Type inesperado: {}",
        root.content_type()
    );
    assert!(root.text().contains(Dist::MARKER));

    // Client route (no extension): same shell, so React Router can resolve it.
    let client_route = get(&app, "/companies/abc").await;
    assert_eq!(client_route.status, StatusCode::OK);
    assert!(client_route.content_type().starts_with("text/html"));
    assert!(
        client_route.text().contains(Dist::MARKER),
        "/companies/abc debe recibir index.html"
    );

    // A real asset is served as a file, not as the shell.
    let asset = get(&app, "/assets/app.js").await;
    assert_eq!(asset.status, StatusCode::OK);
    assert!(asset.text().contains("crm-shell-asset"));

    // A missing asset is 404, not the shell.
    let missing_asset = get(&app, "/assets/missing.js").await;
    assert_eq!(missing_asset.status, StatusCode::NOT_FOUND);
    assert!(!missing_asset.text().contains(Dist::MARKER));

    // `/api/*` is JSON even when the route does not exist, and never the shell.
    // Desde F3-06, `/api/companies/*` y `/api/contacts/*` existen: sin sesión
    // responden su propio `401 unauthenticated` (route matched, `AuthUser`
    // rejects), no un 404 del fallback. El invariante del test sigue siendo el
    // mismo —nunca HTML— así que se afirma el código que cada ruta devuelve.
    for (uri, expected, code) in [
        ("/api/nope", StatusCode::NOT_FOUND, "not_found"),
        (
            "/api/companies/abc",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            "/api/contacts/abc",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        ("/api", StatusCode::NOT_FOUND, "not_found"),
    ] {
        let reply = get(&app, uri).await;
        assert_eq!(
            reply.status,
            expected,
            "`{uri}` debe ser {expected}, cuerpo: {}",
            reply.text()
        );
        assert_eq!(
            reply.content_type(),
            "application/json",
            "`{uri}` debe responder JSON, no HTML: {}",
            reply.text()
        );
        assert_eq!(reply.json()["code"], code);
    }

    // `/mcp` is mounted (F6): an unauthenticated client gets the same JSON
    // `401` as the REST API — never HTML from the SPA fallback.
    for uri in ["/mcp", "/mcp/tools"] {
        let reply = get(&app, uri).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "`{uri}`");
        assert_eq!(reply.content_type(), "application/json");
        assert_eq!(reply.json()["code"], "invalid_api_key");
    }

    mongo.remove();
    assert!(!mongo.exists());
}

#[tokio::test]
async fn api_starts_without_a_dist_directory() {
    let _serial = FIXTURE_LOCK.lock().await;
    let missing = std::env::temp_dir().join(format!("crm-http-shell-absent-{}", unique_suffix()));
    assert!(!missing.exists());

    let mongo = Mongo::start();
    let (app, _db) = app_over(&mongo, &missing, &[]).await;

    // The API still answers...
    assert_eq!(get(&app, "/health").await.status, StatusCode::OK);
    assert_eq!(get(&app, "/api/meta").await.status, StatusCode::OK);

    // ...and the SPA is simply not there.
    let root = get(&app, "/").await;
    assert_eq!(root.status, StatusCode::NOT_FOUND);
    assert_eq!(root.json()["code"], "not_found");

    mongo.remove();
    assert!(!mongo.exists());
}

// ---------------------------------------------------------------------------
// 4. CORS: only in development
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cors_exists_only_when_origins_are_configured() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (_app, db) = app_over(&mongo, dist.path(), &[]).await;

    // Development: CRM_CORS_ORIGINS set.
    let dev = build_app(&db, dist.path(), &["http://localhost:5173"]);
    let reply = preflight(&dev, "/api/meta", "http://localhost:5173").await;

    assert!(
        reply.status.is_success(),
        "el preflight debe resolverse, fue {}: {}",
        reply.status,
        reply.text()
    );
    assert_eq!(
        reply.header(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        Some("http://localhost:5173")
    );
    assert_eq!(
        reply.header(header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
        Some("true")
    );
    assert!(
        reply
            .header(header::ACCESS_CONTROL_ALLOW_METHODS)
            .is_some_and(|methods| methods.contains("GET") && methods.contains("POST")),
        "métodos permitidos: {:?}",
        reply.header(header::ACCESS_CONTROL_ALLOW_METHODS)
    );

    // Production: no CRM_CORS_ORIGINS, no CORS layer at all.
    let prod = build_app(&db, dist.path(), &[]);
    let reply = preflight(&prod, "/api/meta", "http://localhost:5173").await;
    assert!(
        reply.header(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
        "sin CRM_CORS_ORIGINS no debe haber cabeceras CORS"
    );

    mongo.remove();
    assert!(!mongo.exists());
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A throwaway `dist/` with the minimum a built SPA has.
struct Dist {
    path: PathBuf,
}

impl Dist {
    const MARKER: &'static str = "crm-shell-marker";

    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("crm-http-shell-{}", unique_suffix()));
        std::fs::create_dir_all(path.join("assets")).expect("crear el dist de prueba");

        std::fs::write(
            path.join("index.html"),
            format!(
                "<!doctype html><html><head><title>crm</title></head>\
                 <body><div id=\"root\">{}</div>\
                 <script type=\"module\" src=\"/assets/app.js\"></script></body></html>",
                Self::MARKER
            ),
        )
        .expect("escribir index.html");

        std::fs::write(
            path.join("assets/app.js"),
            "console.log('crm-shell-asset');",
        )
        .expect("escribir assets/app.js");

        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Dist {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// `tracing` writer that keeps everything in memory so a test can assert on it.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Buffer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("buffer envenenado")).into_owned()
    }
}

impl std::io::Write for Buffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("buffer envenenado")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
    type Writer = Buffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Hands out ports from `27300..27400`, one per caller.
///
/// `find(|port| bind(...))` alone is a check-then-use race: the test harness
/// runs these in parallel, several threads see the same "free" port and all of
/// them try to publish it. The atomic cursor makes every caller start from a
/// different candidate; the bind check only skips ports held by something else.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(PORT_RANGE.start);

    for _ in 0..PORT_RANGE.end - PORT_RANGE.start {
        let candidate = NEXT.fetch_add(1, Ordering::Relaxed);
        if candidate >= PORT_RANGE.end {
            NEXT.store(PORT_RANGE.start, Ordering::Relaxed);
            continue;
        }
        if TcpListener::bind(("127.0.0.1", candidate)).is_ok()
            && TcpListener::bind(("0.0.0.0", candidate)).is_ok()
        {
            return candidate;
        }
    }

    panic!(
        "no quedan puertos libres entre {} y {}",
        PORT_RANGE.start, PORT_RANGE.end
    )
}

/// The response header the middleware owns.
fn request_id_header() -> HeaderName {
    HeaderName::from_static("x-request-id")
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default()
}

/// Los contadores del shell salen de la base, no de una constante: si no, el
/// panel dice «0 empresas» con miles de filas dentro (pasó en producción con
/// 7.528 empresas importadas de Twenty).
///
/// Se comprueba lo que importa para que el número sea honesto: lo archivado no
/// cuenta y «acciones abiertas» son tareas pendientes, no interacciones ya
/// ocurridas.
#[tokio::test]
async fn meta_counters_reflect_live_documents() {
    let _serial = FIXTURE_LOCK.lock().await;
    let dist = Dist::new();
    let mongo = Mongo::start();
    let (app, db) = app_over(&mongo, dist.path(), &[]).await;

    db.collection::<mongodb::bson::Document>("companies")
        .insert_many(vec![
            doc! { "_id": "crm-company-live", "name": "Viva" },
            doc! {
                "_id": "crm-company-archived",
                "name": "Archivada",
                "deleted_at": mongodb::bson::DateTime::now(),
            },
        ])
        .await
        .expect("insertar empresas de prueba");

    db.collection::<mongodb::bson::Document>("contacts")
        .insert_one(doc! { "_id": "crm-contact-live", "full_name": "Contacto Vivo" })
        .await
        .expect("insertar contacto de prueba");

    db.collection::<mongodb::bson::Document>("activities")
        .insert_many(vec![
            doc! { "_id": "crm-task-open", "kind": "task", "status": "open" },
            doc! { "_id": "crm-task-done", "kind": "task", "status": "done" },
            doc! { "_id": "crm-interaction", "kind": "interaction", "status": "done" },
        ])
        .await
        .expect("insertar actividades de prueba");

    let body = get(&app, "/api/meta").await.json();
    assert_eq!(body["counters"]["companies"], 1, "la archivada no cuenta");
    assert_eq!(body["counters"]["contacts"], 1);
    assert_eq!(body["counters"]["deals"], 0, "no hay deals insertados");
    assert_eq!(
        body["counters"]["open_actions"], 1,
        "solo la tarea pendiente, no la interacción ni la tarea hecha"
    );
}
