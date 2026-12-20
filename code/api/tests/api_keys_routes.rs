//! Integration tests for `GET/POST /api/api-keys` and
//! `DELETE /api/api-keys/:id`, against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (ephemeral port,
//! removed on `Drop`), applies the production indexes and mounts the *real*
//! router ([`crm::router::build`]) with the production extractors, CSRF guard
//! and rate limits. Two probe routes are merged in so the extractor
//! [`crm::auth::ApiKeyAuth`] can be exercised end to end — the REST surface of
//! the CRM still has no agent route of its own (MCP lands in F4), and a scope
//! rule is only real if something asks for the scope.
//!
//! Covered:
//!
//! 1. The full key is returned **once**, the listing never repeats it and no
//!    response exposes `key_hash`; Mongo stores only `prefix` + SHA-256.
//! 2. The key created by the API authenticates on a route with `ApiKeyAuth`.
//! 3. A `read` key gets `403 insufficient_scope` on a write route, and a
//!    `write` key gets the same on a read route (`write` does not imply `read`).
//! 4. Revoking makes the next call `401`, twice is idempotent, and the row is
//!    kept with `revoked_at`.
//! 5. `last_used_at` is stamped after a use but **not** again within the same
//!    minute — neither through the extractor nor through the repository guard.
//! 6. Members see and revoke only their own keys; an admin sees and revokes all.
//! 7. Unknown fields, bad scopes and an empty scope list are `400`; `admin`
//!    scope requires an admin; an API key cannot manage API keys.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use common::MongoContainer;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use mongodb::{Client, Database};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::extractors::{
    API_KEY_LAST_USED_INTERVAL_MS, ApiKeyAuth, ApiKeys, Scope, hash_api_key,
};
use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::api_keys::ApiKeyRepo;
use crm::domain::users::{CreateUser, Role, User, UserKind, UserService};
use crm::error::AppError;
use crm::router;
use crm::state::AppState;

const SECRET: &str = "api-keys-routes-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_api_keys_routes_test";
const ALLOWED_ORIGIN: &str = "http://localhost:5173";
const INITIAL_PASSWORD: &str = "inicial-2026-larga";

// ---------------------------------------------------------------------------
// Probe routes: the smallest surface that can require an API-key scope
// ---------------------------------------------------------------------------

/// Requires `read` explicitly: the point is that a `write` key cannot read.
async fn probe_read(auth: ApiKeyAuth) -> Result<Json<Value>, AppError> {
    auth.require(Scope::Read)?;
    Ok(Json(
        json!({ "key_id": auth.key_id, "user_id": auth.user_id }),
    ))
}

/// Write route used to prove the `403 insufficient_scope` of a `read` key.
async fn probe_write(auth: ApiKeyAuth) -> Result<Json<Value>, AppError> {
    auth.require(Scope::Write)?;
    Ok(Json(
        json!({ "key_id": auth.key_id, "user_id": auth.user_id }),
    ))
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    container: MongoContainer,
    db: Database,
    users: UserService,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let client = Client::with_uri_str(container.uri())
            .await
            .expect("el cliente debe conectar al contenedor de test");
        let db = client.database(DATABASE);

        ensure_indexes(&db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        let users = UserService::from_db(&db);

        Self {
            container,
            db,
            users,
        }
    }

    fn state(&self) -> AppState {
        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(self.container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_cors_origins: Some(ALLOWED_ORIGIN.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        AppState::new(config, self.db.clone())
    }

    /// Router de producción completo (`/api/api-keys` incluido).
    fn app(&self) -> Router {
        router::build(self.state())
    }

    /// Router de producción + las rutas de prueba con `ApiKeyAuth`.
    ///
    /// Las rutas se añaden *después* de `router::build`, así que llevan su
    /// propia extensión `ApiKeys`, igual que hace `tests/contacts_routes.rs`.
    fn app_with_probes(&self) -> Router {
        let state = self.state();

        let probes = Router::new()
            .route("/probe/read", get(probe_read))
            .route("/probe/write", post(probe_write))
            .with_state(state.clone())
            .layer(Extension(ApiKeys::mongo(state.db.clone())));

        router::build(state).merge(probes)
    }

    /// Crea un usuario por el camino real y lo devuelve.
    async fn user(&self, email: &str, role: Role) -> User {
        self.users
            .create(
                CreateUser {
                    email: email.to_owned(),
                    name: "Usuario de test".to_owned(),
                    role: Some(role),
                    kind: None,
                    locale: None,
                    password: Some(INITIAL_PASSWORD.to_owned()),
                },
                "seed",
            )
            .await
            .expect("crear usuario de test")
            .0
    }

    async fn admin(&self, email: &str) -> User {
        self.user(email, Role::Admin).await
    }

    fn keys(&self) -> ApiKeyRepo {
        ApiKeyRepo::new(&self.db)
    }

    /// Documento crudo de la key, para comprobar lo que se guardó de verdad.
    async fn raw_key(&self, id: &str) -> Document {
        self.db
            .collection::<Document>("api_keys")
            .find_one(doc! { "_id": id })
            .await
            .expect("leer la key")
            .expect("la key existe en Mongo")
    }

    /// `api_keys.last_used_at` tal y como está en Mongo.
    async fn last_used(&self, id: &str) -> Option<BsonDateTime> {
        self.raw_key(id)
            .await
            .get("last_used_at")
            .and_then(Bson::as_datetime)
            .copied()
    }
}

fn issuer() -> TokenIssuer {
    TokenIssuer::with_secret(SECRET).expect("el secreto de test mide más de 32 bytes")
}

/// Access token válido para `user` con su `token_version` actual.
fn token_for(user: &User) -> String {
    issuer()
        .issue(&user.id, user.role.as_str(), user.token_version)
        .expect("firmar el token de test")
}

fn bearer(token: &str) -> (String, String) {
    ("authorization".to_owned(), format!("Bearer {token}"))
}

fn json_headers() -> (String, String) {
    ("content-type".to_owned(), "application/json".to_owned())
}

/// Respuesta de una petición: estado, cuerpo JSON (si lo hay) y texto crudo.
struct Reply {
    status: StatusCode,
    body: Option<Value>,
    raw: String,
}

impl Reply {
    fn code(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn json(&self) -> &Value {
        self.body.as_ref().expect("cuerpo JSON")
    }
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Reply {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }

    let request = builder
        .body(body.map_or_else(Body::empty, |text| Body::from(text.to_owned())))
        .expect("la petición de test debe construirse");

    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router de test debe responder");

    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1_048_576)
        .await
        .expect("el cuerpo debe leerse");
    let raw = String::from_utf8_lossy(&bytes).into_owned();

    Reply {
        status,
        body: serde_json::from_str(&raw).ok(),
        raw,
    }
}

/// Petición autenticada con bearer JWT y, si hay cuerpo, JSON.
async fn api(app: &Router, method: Method, uri: &str, token: &str, body: Option<&str>) -> Reply {
    let mut headers = vec![bearer(token)];
    if body.is_some() {
        headers.push(json_headers());
    }

    call(app, method, uri, &headers, body).await
}

/// Petición autenticada con una API key (para las rutas de prueba).
async fn with_key(app: &Router, method: Method, uri: &str, key: &str) -> Reply {
    call(app, method, uri, &[bearer(key)], None).await
}

/// Crea una key por HTTP y devuelve `(ficha, token completo)`.
async fn create_key(app: &Router, token: &str, name: &str, scopes: &[&str]) -> (Value, String) {
    let payload = json!({ "name": name, "scopes": scopes }).to_string();
    let reply = api(app, Method::POST, "/api/api-keys", token, Some(&payload)).await;

    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.raw);
    let body = reply.json();
    let api_key = body["api_key"].clone();
    let key = body["key"]
        .as_str()
        .expect("la respuesta trae la key completa")
        .to_owned();

    (api_key, key)
}

// ---------------------------------------------------------------------------
// Alta y listado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_admin_mints_a_key_owned_by_the_agent_identity() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let agent = harness
        .users
        .create(
            CreateUser {
                email: "agent@example.com".to_owned(),
                name: "MCP Agent".to_owned(),
                role: Some(Role::Member),
                kind: Some(UserKind::Agent),
                locale: None,
                password: None,
            },
            "seed",
        )
        .await
        .expect("crear agente")
        .0;
    let app = harness.app_with_probes();
    let body = json!({"name":"Agent MCP","scopes":["read","write"]}).to_string();
    let created = api(
        &app,
        Method::POST,
        &format!("/api/users/{}/api-keys", agent.id),
        &token_for(&admin),
        Some(&body),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.raw);
    let data = created.json();
    assert_eq!(data["api_key"]["user_id"], agent.id);
    assert!(
        data["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("crm_"))
    );
    assert!(!created.raw.contains("key_hash"));

    let auth = with_key(
        &app,
        Method::GET,
        "/probe/read",
        data["key"].as_str().unwrap(),
    )
    .await;
    assert_eq!(auth.status, StatusCode::OK, "{}", auth.raw);
    assert_eq!(auth.json()["user_id"], agent.id);

    let disabled = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{}", agent.id),
        &token_for(&admin),
        Some(r#"{"active":false}"#),
    )
    .await;
    assert_eq!(disabled.status, StatusCode::OK, "{}", disabled.raw);
    let blocked = with_key(
        &app,
        Method::GET,
        "/probe/read",
        data["key"].as_str().unwrap(),
    )
    .await;
    assert_eq!(
        blocked.status,
        StatusCode::UNAUTHORIZED,
        "la key del agente desactivado debe revocarse: {}",
        blocked.raw
    );
}

#[tokio::test]
async fn the_key_is_returned_once_and_the_listing_never_repeats_it() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let token = token_for(&admin);

    let (api_key, key) = create_key(&app, &token, "  Hermes   agent ", &["read", "write"]).await;

    // La key completa cumple el formato `crm_<env>_<prefix>_<secreto>`.
    let prefix = api_key["prefix"].as_str().expect("prefix").to_owned();
    assert_eq!(api_key["name"], "Hermes agent", "el nombre se normaliza");
    assert_eq!(api_key["scopes"], json!(["read", "write"]));
    assert_eq!(api_key["user_id"], admin.id);
    assert_eq!(api_key["last_used_at"], Value::Null);
    assert_eq!(api_key["revoked_at"], Value::Null);
    assert!(key.starts_with("crm_"), "{key}");
    assert!(
        key.starts_with(&format!("{prefix}_")),
        "el prefijo es la parte buscable de la key: {key}"
    );
    assert_eq!(
        Uuid::parse_str(api_key["id"].as_str().expect("id"))
            .expect("uuid")
            .get_version_num(),
        7,
        "los ids son UUIDv7"
    );

    // La respuesta no filtra el hash y no guarda la key en claro.
    assert!(
        api_key.get("key_hash").is_none(),
        "la ficha pública no lleva hash"
    );

    // En Mongo solo `prefix` y `key_hash`, nunca el secreto.
    let raw = harness.raw_key(api_key["id"].as_str().expect("id")).await;
    assert_eq!(raw.get_str("prefix").expect("prefix"), prefix);
    assert_eq!(
        raw.get_str("key_hash").expect("key_hash"),
        hash_api_key(&key),
        "el hash cubre la key completa"
    );
    assert!(raw.get("key").is_none(), "la key en claro no se guarda");
    let scopes = raw.get_array("scopes").expect("scopes");
    assert_eq!(scopes.len(), 2);
    assert_eq!(raw.get_str("user_id").expect("user_id"), admin.id);
    assert_eq!(raw.get_str("created_by").expect("created_by"), admin.id);
    assert_eq!(raw.get("revoked_at"), Some(&Bson::Null));

    // El listado devuelve la ficha, que NO repite el secreto ni el hash.
    let listing = api(&app, Method::GET, "/api/api-keys", &token, None).await;
    assert_eq!(listing.status, StatusCode::OK, "{}", listing.raw);
    assert_eq!(listing.json()["total"], 1);
    assert_eq!(listing.json()["items"][0]["prefix"], prefix.as_str());

    let secret = key
        .strip_prefix(&format!("{prefix}_"))
        .expect("la key empieza por su prefijo");
    assert!(!secret.is_empty(), "hay secreto detrás del prefijo");
    assert!(
        !listing.raw.contains(secret),
        "el listado no repite el secreto: {}",
        listing.raw
    );
    assert!(
        !listing.raw.contains("key_hash"),
        "el listado no expone el hash: {}",
        listing.raw
    );
    assert!(
        !listing.raw.contains(&hash_api_key(&key)),
        "ni el valor del hash"
    );
}

// ---------------------------------------------------------------------------
// Autenticación con la key creada
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_created_key_authenticates_on_a_route_with_api_key_auth() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app_with_probes();
    let token = token_for(&admin);

    let (api_key, key) = create_key(&app, &token, "Hermes agent", &["read", "write"]).await;

    let reply = with_key(&app, Method::GET, "/probe/read", &key).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.json()["key_id"], api_key["id"]);
    assert_eq!(
        reply.json()["user_id"],
        admin.id,
        "toda escritura de un agente se atribuye al dueño de la key"
    );

    // Una key inventada con el mismo prefijo no pasa la comparación en tiempo
    // constante.
    let forged = format!(
        "{prefix}_{secret}",
        prefix = api_key["prefix"].as_str().unwrap(),
        secret = "0".repeat(43)
    );
    let rejected = with_key(&app, Method::GET, "/probe/read", &forged).await;
    assert_eq!(
        rejected.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        rejected.raw
    );
    assert_eq!(rejected.code(), "invalid_api_key");
}

// ---------------------------------------------------------------------------
// Scopes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_read_key_cannot_write_and_a_write_key_cannot_read() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app_with_probes();
    let token = token_for(&admin);

    let (_, reader) = create_key(&app, &token, "solo lectura", &["read"]).await;
    let (_, writer) = create_key(&app, &token, "solo escritura", &["write"]).await;

    let read_ok = with_key(&app, Method::GET, "/probe/read", &reader).await;
    assert_eq!(read_ok.status, StatusCode::OK, "{}", read_ok.raw);

    let write_denied = with_key(&app, Method::POST, "/probe/write", &reader).await;
    assert_eq!(
        write_denied.status,
        StatusCode::FORBIDDEN,
        "un scope read no escribe: {}",
        write_denied.raw
    );
    assert_eq!(write_denied.code(), "insufficient_scope");

    let write_ok = with_key(&app, Method::POST, "/probe/write", &writer).await;
    assert_eq!(write_ok.status, StatusCode::OK, "{}", write_ok.raw);

    let read_denied = with_key(&app, Method::GET, "/probe/read", &writer).await;
    assert_eq!(
        read_denied.status,
        StatusCode::FORBIDDEN,
        "write no implica read: {}",
        read_denied.raw
    );
    assert_eq!(read_denied.code(), "insufficient_scope");
}

#[tokio::test]
async fn an_admin_scope_implies_both_and_needs_an_admin_to_mint_it() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let member = harness.user("member@example.com", Role::Member).await;
    let app = harness.app_with_probes();

    // Un member no puede acuñar `admin`.
    let forbidden = api(
        &app,
        Method::POST,
        "/api/api-keys",
        &token_for(&member),
        Some(r#"{"name":"escalada","scopes":["admin"]}"#),
    )
    .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN, "{}", forbidden.raw);
    assert_eq!(forbidden.code(), "forbidden");

    // Un admin sí, y esa key lee y escribe.
    let (_, key) = create_key(&app, &token_for(&admin), "admin total", &["admin"]).await;
    assert_eq!(
        with_key(&app, Method::GET, "/probe/read", &key)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        with_key(&app, Method::POST, "/probe/write", &key)
            .await
            .status,
        StatusCode::OK
    );
}

// ---------------------------------------------------------------------------
// Revocación
// ---------------------------------------------------------------------------

#[tokio::test]
async fn revoking_a_key_makes_the_next_call_401_and_keeps_the_row() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app_with_probes();
    let token = token_for(&admin);

    let (api_key, key) = create_key(&app, &token, "Hermes agent", &["read"]).await;
    let id = api_key["id"].as_str().expect("id").to_owned();

    assert_eq!(
        with_key(&app, Method::GET, "/probe/read", &key)
            .await
            .status,
        StatusCode::OK
    );

    let revoked = api(
        &app,
        Method::DELETE,
        &format!("/api/api-keys/{id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.raw);
    let revoked_at = revoked.json()["revoked_at"]
        .as_str()
        .expect("revoked_at")
        .to_owned();
    assert_eq!(revoked.json()["id"], id);

    let after = with_key(&app, Method::GET, "/probe/read", &key).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED, "{}", after.raw);
    assert_eq!(after.code(), "invalid_api_key");

    // Revocar dos veces es idempotente: se conserva la primera fecha.
    let again = api(
        &app,
        Method::DELETE,
        &format!("/api/api-keys/{id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.raw);
    assert_eq!(again.json()["revoked_at"], revoked_at);

    // La fila sigue en Mongo (soft revoke) y aparece revocada en el listado.
    let raw = harness.raw_key(&id).await;
    assert!(
        raw.get("revoked_at")
            .is_some_and(|value| value != &Bson::Null)
    );
    let listing = api(&app, Method::GET, "/api/api-keys", &token, None).await;
    assert_eq!(listing.json()["items"][0]["revoked_at"], revoked_at);
}

// ---------------------------------------------------------------------------
// last_used_at
// ---------------------------------------------------------------------------

#[tokio::test]
async fn last_used_at_is_stamped_once_per_minute_not_on_every_request() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app_with_probes();
    let token = token_for(&admin);

    let (api_key, key) = create_key(&app, &token, "Hermes agent", &["read"]).await;
    let id = api_key["id"].as_str().expect("id").to_owned();

    assert!(
        harness.last_used(&id).await.is_none(),
        "una key recién creada no se ha usado"
    );

    // Primer uso: se sella.
    assert_eq!(
        with_key(&app, Method::GET, "/probe/read", &key)
            .await
            .status,
        StatusCode::OK
    );
    let first = harness
        .last_used(&id)
        .await
        .expect("last_used_at tras el uso");

    // Segundo uso seguido: la marca no se reescribe.
    assert_eq!(
        with_key(&app, Method::GET, "/probe/read", &key)
            .await
            .status,
        StatusCode::OK
    );
    let second = harness.last_used(&id).await.expect("sigue sellada");
    assert_eq!(
        second, first,
        "dos peticiones seguidas no pueden escribir dos veces last_used_at"
    );

    // Y la lista lo expone en ISO-8601.
    let listing = api(&app, Method::GET, "/api/api-keys", &token, None).await;
    let listed = listing.json()["items"][0]["last_used_at"]
        .as_str()
        .expect("last_used_at en el listado");
    assert!(listed.ends_with('Z'), "{listed}");
    assert!(listed.starts_with("20"), "{listed}");
}

#[tokio::test]
async fn the_repository_guard_refuses_a_second_write_inside_the_window() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();

    let (api_key, _) = create_key(&app, &token_for(&admin), "Hermes agent", &["read"]).await;
    let id = api_key["id"].as_str().expect("id").to_owned();
    let repo = harness.keys();

    let now = BsonDateTime::now();
    let cutoff = BsonDateTime::from_millis(now.timestamp_millis() - API_KEY_LAST_USED_INTERVAL_MS);

    assert!(
        repo.touch_last_used(&id, now, cutoff).await.expect("touch"),
        "la primera escritura entra"
    );
    assert!(
        !repo.touch_last_used(&id, now, cutoff).await.expect("touch"),
        "la segunda, dentro del minuto, no escribe"
    );
    assert_eq!(harness.last_used(&id).await, Some(now));

    // Pasado el minuto (la marca queda fuera del umbral) vuelve a entrar.
    let later =
        BsonDateTime::from_millis(now.timestamp_millis() + API_KEY_LAST_USED_INTERVAL_MS + 1);
    let later_cutoff =
        BsonDateTime::from_millis(later.timestamp_millis() - API_KEY_LAST_USED_INTERVAL_MS);
    assert!(
        repo.touch_last_used(&id, later, later_cutoff)
            .await
            .expect("touch"),
        "con más de un minuto de antigüedad sí se escribe"
    );
    assert_eq!(harness.last_used(&id).await, Some(later));
}

// ---------------------------------------------------------------------------
// Autorización de la gestión
// ---------------------------------------------------------------------------

#[tokio::test]
async fn members_see_and_revoke_only_their_own_keys_and_admins_see_all() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let member = harness.user("member@example.com", Role::Member).await;
    let app = harness.app();

    let (admin_key, _) = create_key(&app, &token_for(&admin), "key del admin", &["read"]).await;
    let (member_key, _) = create_key(&app, &token_for(&member), "key del member", &["read"]).await;

    let own = api(
        &app,
        Method::GET,
        "/api/api-keys",
        &token_for(&member),
        None,
    )
    .await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.raw);
    assert_eq!(own.json()["total"], 1);
    assert_eq!(own.json()["items"][0]["id"], member_key["id"]);

    let all = api(&app, Method::GET, "/api/api-keys", &token_for(&admin), None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.raw);
    assert_eq!(all.json()["total"], 2, "el admin ve todas");

    // Un member no revoca la key de otro.
    let denied = api(
        &app,
        Method::DELETE,
        &format!("/api/api-keys/{}", admin_key["id"].as_str().expect("id")),
        &token_for(&member),
        None,
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.raw);
    assert_eq!(denied.code(), "forbidden");
    assert!(
        harness
            .raw_key(admin_key["id"].as_str().expect("id"))
            .await
            .get("revoked_at")
            .is_some_and(|value| value == &Bson::Null),
        "la key ajena sigue viva"
    );

    // El admin sí puede revocar la de un member.
    let revoked = api(
        &app,
        Method::DELETE,
        &format!("/api/api-keys/{}", member_key["id"].as_str().expect("id")),
        &token_for(&admin),
        None,
    )
    .await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.raw);
    assert!(revoked.json()["revoked_at"].is_string());

    // Una key que no existe es 404.
    let missing = api(
        &app,
        Method::DELETE,
        "/api/api-keys/0193-no-existe",
        &token_for(&admin),
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.raw);
    assert_eq!(missing.code(), "not_found");
}

#[tokio::test]
async fn managing_keys_requires_a_session_not_an_api_key() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();

    let anonymous = call(&app, Method::GET, "/api/api-keys", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    // Una key válida tampoco gestiona keys: `AuthUser` no acepta `crm_…`.
    let (_, key) = create_key(&app, &token_for(&admin), "Hermes agent", &["read"]).await;

    let as_key = call(&app, Method::GET, "/api/api-keys", &[bearer(&key)], None).await;
    assert_eq!(as_key.status, StatusCode::UNAUTHORIZED, "{}", as_key.raw);
    assert_eq!(as_key.code(), "unauthenticated");

    let create_with_key = call(
        &app,
        Method::POST,
        "/api/api-keys",
        &[bearer(&key), json_headers()],
        Some(r#"{"name":"otra","scopes":["read"]}"#),
    )
    .await;
    assert_eq!(
        create_with_key.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        create_with_key.raw
    );
}

#[tokio::test]
async fn invalid_bodies_are_400_and_never_create_anything() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let token = token_for(&admin);

    for body in [
        r#"{"scopes":["read"]}"#,
        r#"{"name":"sin scopes","scopes":[]}"#,
        r#"{"name":"scope raro","scopes":["root"]}"#,
        r#"{"name":"campo colado","scopes":["read"],"key_hash":"abc"}"#,
        r#"{"name":"dueño ajeno","scopes":["read"],"user_id":"otro"}"#,
        r#"{"name":"","scopes":["read"]}"#,
    ] {
        let reply = api(&app, Method::POST, "/api/api-keys", &token, Some(body)).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body} debe ser 400: {}",
            reply.raw
        );
        assert_eq!(reply.code(), "validation_failed", "{body}: {}", reply.raw);
    }

    let listing = api(&app, Method::GET, "/api/api-keys", &token, None).await;
    assert_eq!(
        listing.json()["total"],
        0,
        "ningún alta inválida creó filas"
    );
    assert_eq!(
        harness
            .db
            .collection::<Document>("api_keys")
            .count_documents(doc! {})
            .await
            .expect("contar keys"),
        0
    );
}
