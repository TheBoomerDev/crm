//! Aceptación de `companies` (F3-03): los criterios C1–C8 de
//! `docs/PRD.md §4.1` con datos realistas, más el gate de volumen del PRD §6.
//!
//! Distinto de `companies_domain.rs` y `companies_routes.rs`: aquí no se repiten
//! las reglas de normalización ni los contratos de error, se comprueba que el
//! sistema **hace lo que el PRD promete** con datos sucios, con relaciones N:M
//! reales y con 10 000 filas.
//!
//! Nada está mockeado:
//!
//! 1. cada test arranca su propio `mongo:7` efímero (`tests/common`),
//! 2. monta el mismo subrouter que montará F3-06 (`nest("/api/companies", …)`),
//! 3. lo sirve en un puerto TCP real y lo consulta con HTTP/1.1 real,
//! 4. firma tokens con el issuer de producción e inserta usuarios vivos para que
//!    el extractor `AuthUser` haga su consulta a Mongo como en producción.
//!
//! Los tiempos del test de volumen se miden con [`Instant`] alrededor de la
//! petición completa (conexión + escritura + lectura) y se imprimen; el umbral
//! del PRD (<200 ms) se assertea sin tocarlo. Si no se cumple, el número real
//! sale en el mensaje del fallo.

mod common;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::Router;
use axum::http::StatusCode;
use common::MongoContainer;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::companies::companies_routes;
use crm::state::AppState;

/// Secreto de firma de test: HS256 y muy por encima del mínimo de 32 bytes.
const SECRET: &str = "companies-acceptance-secret-0123456789abcdef";

/// Base de datos propia de esta suite.
const DATABASE: &str = "crm_companies_acceptance";

/// Umbral del PRD §6 para listados.
const LIST_BUDGET: Duration = Duration::from_millis(200);

/// Filas del gate de volumen.
const VOLUME_ROWS: usize = 10_000;

/// Filas por `insert_many`.
const VOLUME_BATCH: usize = 1_000;

// ---------------------------------------------------------------------------
// Arnés: Mongo real + servidor HTTP real
// ---------------------------------------------------------------------------

/// Una sesión de usuario viva: `_id` en `users` y token firmado con el issuer
/// de producción. `AuthUser` valida la firma **y** el documento de Mongo.
struct Session {
    id: String,
    token: String,
}

impl Session {
    async fn new(db: &Database) -> Self {
        let id = Uuid::now_v7().to_string();
        insert_user(db, &id).await;

        let token = TokenIssuer::with_secret(SECRET)
            .expect("el issuer de test debe construirse")
            .issue(&id, "member", 0)
            .expect("el token de test debe firmarse");

        Self { id, token }
    }
}

/// Contenedor + base de datos + servidor HTTP escuchando en un puerto efímero.
struct Harness {
    _container: MongoContainer,
    db: Database,
    addr: SocketAddr,
    server: JoinHandle<()>,
    member: Session,
    /// Segundo usuario: permite comprobar `updated_by` sin que coincida con
    /// quién creó el registro.
    other: Session,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let connection = crm::db::mongo::connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero de aceptación");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben existir");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe validar");

        let member = Session::new(&connection.db).await;
        let other = Session::new(&connection.db).await;

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("debe poder abrirse un puerto efímero");
        let addr = listener.local_addr().expect("dirección del listener");

        let state = AppState::new(config, connection.db.clone());
        let app = Router::new()
            .nest("/api/companies", companies_routes())
            .with_state(state);

        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("el servidor de aceptación no debe caer");
        });

        Self {
            _container: container,
            db: connection.db,
            addr,
            server,
            member,
            other,
        }
    }

    /// Petición HTTP real; mide el tiempo de ida y vuelta completo.
    async fn call(
        &self,
        method: &str,
        path: &str,
        session: Option<&Session>,
        body: Option<&Value>,
    ) -> Reply {
        let started = Instant::now();
        let (status, raw) = send_http(
            self.addr,
            method,
            path,
            session.map(|s| s.token.as_str()),
            body,
        )
        .await;
        let elapsed = started.elapsed();
        let parsed = serde_json::from_str(&raw).unwrap_or(Value::Null);

        Reply {
            status,
            body: parsed,
            raw,
            elapsed,
        }
    }

    async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, Some(&self.member), None).await
    }

    async fn post(&self, path: &str, body: &Value) -> Reply {
        self.call("POST", path, Some(&self.member), Some(body))
            .await
    }

    async fn patch(&self, path: &str, body: &Value) -> Reply {
        self.call("PATCH", path, Some(&self.member), Some(body))
            .await
    }

    async fn patch_as(&self, path: &str, session: &Session, body: &Value) -> Reply {
        self.call("PATCH", path, Some(session), Some(body)).await
    }

    async fn delete(&self, path: &str) -> Reply {
        self.call("DELETE", path, Some(&self.member), None).await
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // El servidor no debe sobrevivir al test.
        self.server.abort();

        // `docker rm -f` puede volver mientras el daemon aún está terminando de
        // borrar un contenedor que además nació con `--rm`; sin esta espera el
        // gate `docker ps -a | grep crm-` puede ver filas fantasma justo al
        // acabar los tests. Se comprueba contra docker, no contra el reloj.
        self._container.remove();
        for _ in 0..100 {
            if !self._container.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Respuesta HTTP ya parseada.
#[derive(Debug)]
struct Reply {
    status: StatusCode,
    body: Value,
    /// Cuerpo crudo: permite afirmar que no viaja Extended JSON.
    raw: String,
    elapsed: Duration,
}

impl Reply {
    /// Código `code` del sobre uniforme de error.
    fn code(&self) -> &str {
        self.body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn id(&self) -> &str {
        self.body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn total(&self) -> u64 {
        self.body
            .get("total")
            .and_then(Value::as_u64)
            .unwrap_or_default()
    }

    fn items(&self) -> &[Value] {
        self.body
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn names(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|item| item["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn ids(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|item| item["id"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn id_set(&self) -> HashSet<String> {
        self.ids().into_iter().collect()
    }

    fn next_cursor(&self) -> Option<&str> {
        self.body.get("next_cursor").and_then(Value::as_str)
    }
}

/// Cliente HTTP/1.1 mínimo sobre `TcpStream`, sin dependencias nuevas.
///
/// `Connection: close` + leer hasta EOF: una petición por conexión, que es lo
/// que mide el test de volumen (incluye el coste de conexión real).
async fn send_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, String) {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("el servidor de aceptación debe aceptar conexiones");

    let payload = body.map(Value::to_string);
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\n");

    if let Some(token) = token {
        request.push_str(&format!("Cookie: crm_access={token}\r\n"));
    }
    if let Some(payload) = &payload {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    request.push_str("Connection: close\r\n\r\n");
    if let Some(payload) = payload {
        request.push_str(&payload);
    }

    stream
        .write_all(request.as_bytes())
        .await
        .expect("escribir la petición HTTP");
    stream.flush().await.expect("vaciar el buffer");

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("leer la respuesta completa");
    let response = String::from_utf8_lossy(&raw).into_owned();

    let status = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or_else(|| panic!("respuesta HTTP ilegible:\n{response}"));

    (status, response_body(&response))
}

/// Separa cabeceras y cuerpo; entiende `Transfer-Encoding: chunked`.
fn response_body(response: &str) -> String {
    let (head, body) = match response.split_once("\r\n\r\n") {
        Some(parts) => parts,
        None => return String::new(),
    };

    if !head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        return body.to_owned();
    }

    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
            .unwrap_or(0);
        if size == 0 || after.len() < size {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].strip_prefix("\r\n").unwrap_or(&after[size..]);
    }
    out
}

// ---------------------------------------------------------------------------
// Semillas
// ---------------------------------------------------------------------------

async fn insert_user(db: &Database, id: &str) {
    db.collection::<Document>("users")
        .insert_one(doc! {
            "_id": id,
            "email": format!("{id}@example.com"),
            "name": "Usuario de aceptación",
            "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
            "role": "member",
            "locale": "es",
            "active": true,
            "must_change_password": false,
            "token_version": 0_i32,
            "created_at": BsonDateTime::now(),
            "updated_at": BsonDateTime::now(),
        })
        .await
        .expect("insertar el usuario de test");
}

/// Tres líneas de negocio reales; devuelve sus `_id` en orden.
async fn seed_business_lines(db: &Database) -> [String; 3] {
    let ids = [
        Uuid::now_v7().to_string(),
        Uuid::now_v7().to_string(),
        Uuid::now_v7().to_string(),
    ];
    let names = ["Logística", "Transporte", "Almacenaje"];

    let documents: Vec<Document> = ids
        .iter()
        .zip(names)
        .enumerate()
        .map(|(position, (id, name))| {
            doc! {
                "_id": id,
                "name": name,
                "color": "#2563eb",
                "description": format!("Línea {name}"),
                "position": i64::try_from(position).unwrap_or(0),
                "active": true,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            }
        })
        .collect();

    db.collection::<Document>("business_lines")
        .insert_many(documents)
        .await
        .expect("sembrar líneas de negocio");

    ids
}

async fn count_documents(db: &Database, collection: &str, filter: Document) -> u64 {
    db.collection::<Document>(collection)
        .count_documents(filter)
        .await
        .unwrap_or_else(|err| panic!("contar en `{collection}`: {err}"))
}

async fn read_company(db: &Database, id: &str) -> Document {
    db.collection::<Document>("companies")
        .find_one(doc! { "_id": id })
        .await
        .expect("leer la empresa de Mongo")
        .unwrap_or_else(|| panic!("la empresa `{id}` debe existir en Mongo"))
}

fn contact(company_id: &str, email: &str, deleted: bool) -> Document {
    let now = BsonDateTime::now();
    doc! {
        "_id": Uuid::now_v7().to_string(),
        "company_id": company_id,
        "first_name": "Marta",
        "last_name": email.split('@').next().unwrap_or("Ruiz"),
        "email": email,
        "status": "active",
        "created_at": now,
        "updated_at": now,
        "deleted_at": if deleted { Bson::DateTime(now) } else { Bson::Null },
    }
}

fn deal(company_id: &str, stage: &str, deleted: bool) -> Document {
    let now = BsonDateTime::now();
    doc! {
        "_id": Uuid::now_v7().to_string(),
        "company_id": company_id,
        "title": format!("Oportunidad {stage}"),
        "stage": stage,
        "value": "14500.00",
        "currency": "EUR",
        "created_at": now,
        "updated_at": now,
        "deleted_at": if deleted { Bson::DateTime(now) } else { Bson::Null },
    }
}

fn activity(company_id: &str, kind: &str, status: &str, deleted: bool) -> Document {
    let now = BsonDateTime::now();
    doc! {
        "_id": Uuid::now_v7().to_string(),
        "company_id": company_id,
        "kind": kind,
        "type": if kind == "task" { "call" } else { "meeting" },
        "title": "Seguimiento",
        "status": status,
        "priority": "normal",
        "due_at": now,
        "occurred_at": now,
        "created_at": now,
        "updated_at": now,
        "deleted_at": if deleted { Bson::DateTime(now) } else { Bson::Null },
    }
}

fn assert_iso8601(what: &str, value: &str) {
    assert!(
        value.contains('T') && value.ends_with('Z'),
        "{what} debe ser ISO-8601 UTC: {value}"
    );
}

// ---------------------------------------------------------------------------
// C1 — Crear empresa
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c1_create_requires_name_and_normalizes_a_dirty_domain() {
    let harness = Harness::start().await;

    // El caso exacto del PRD: URL con esquema, mayúsculas, `www.`, path y query.
    let created = harness
        .post(
            "/api/companies",
            &json!({
                "name": "  Acme   Iberia ",
                "domain": "HTTPS://WWW.Acme.ES/path?q=1",
                "city": "Valencia",
                "country": "es",
            }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        created.raw
    );
    assert_eq!(created.body["name"], "Acme Iberia", "nombre normalizado");
    assert_eq!(created.body["domain"], "acme.es", "host puro");
    assert_eq!(created.body["country"], "ES");
    assert_eq!(created.body["relationship"], "prospect", "por defecto (C3)");
    assert_eq!(created.body["source"], "manual");
    assert_eq!(
        created.body["created_by"].as_str(),
        Some(harness.member.id.as_str())
    );
    assert_eq!(
        created.body["updated_by"].as_str(),
        Some(harness.member.id.as_str())
    );
    assert_iso8601(
        "created_at",
        created.body["created_at"].as_str().expect("created_at"),
    );
    assert_iso8601(
        "updated_at",
        created.body["updated_at"].as_str().expect("updated_at"),
    );

    let id = created.id().to_owned();
    let stored = read_company(&harness.db, &id).await;
    assert_eq!(
        stored.get_str("domain").ok(),
        Some("acme.es"),
        "Mongo guarda el host, no la URL cruda"
    );

    // Nombre obligatorio: ausente y solo espacios son `400` del sobre uniforme.
    for body in [
        json!({ "domain": "sin-nombre.es" }),
        json!({ "name": "   " }),
    ] {
        let reply = harness.post("/api/companies", &body).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "cuerpo: {}",
            reply.raw
        );
        assert_eq!(reply.code(), "validation_failed");
    }

    // Todas las grafías del mismo host chocan: el dominio es único si existe.
    let duplicate = harness
        .post(
            "/api/companies",
            &json!({ "name": "Acme duplicada", "domain": "www.ACME.es/" }),
        )
        .await;
    assert_eq!(
        duplicate.status,
        StatusCode::CONFLICT,
        "cuerpo: {}",
        duplicate.raw
    );
    assert_eq!(duplicate.code(), "conflict");
    assert!(
        duplicate.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&id),
        "el 409 debe nombrar la empresa que ya tiene el dominio: {}",
        duplicate.raw
    );
    assert_eq!(
        count_documents(&harness.db, "companies", doc! { "domain": "acme.es" }).await,
        1,
        "el índice único parcial impide la segunda fila"
    );
}

// ---------------------------------------------------------------------------
// C2 — Editar empresa
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c2_edit_touches_updated_at_and_updated_by_only() {
    let harness = Harness::start().await;

    let created = harness
        .post(
            "/api/companies",
            &json!({
                "name": "Acme",
                "domain": "acme.es",
                "city": "Valencia",
                "tags": ["inbound"],
                "notes": "primera nota",
            }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        created.raw
    );
    let id = created.id().to_owned();
    let before = created.body["updated_at"]
        .as_str()
        .expect("updated_at de creación")
        .to_owned();
    assert_eq!(
        created.body["created_by"].as_str(),
        Some(harness.member.id.as_str())
    );

    // Dos milisegundos no bastan: `updated_at` tiene resolución de ms.
    tokio::time::sleep(Duration::from_millis(25)).await;

    // Lo edita OTRO usuario: `created_by` se conserva y `updated_by` cambia.
    let patched = harness
        .patch_as(
            &format!("/api/companies/{id}"),
            &harness.other,
            &json!({
                "name": "Acme Iberia SL",
                "city": "Madrid",
                "phone": "+34 960 000 000",
            }),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "cuerpo: {}", patched.raw);
    assert_eq!(patched.body["name"], "Acme Iberia SL");
    assert_eq!(patched.body["city"], "Madrid");
    assert_eq!(patched.body["phone"], "+34 960 000 000");
    assert_eq!(
        patched.body["domain"], "acme.es",
        "un PATCH parcial no toca lo no enviado"
    );
    assert_eq!(patched.body["tags"], json!(["inbound"]));
    assert_eq!(patched.body["notes"], "primera nota");
    assert_eq!(
        patched.body["created_by"].as_str(),
        Some(harness.member.id.as_str())
    );
    assert_eq!(
        patched.body["updated_by"].as_str(),
        Some(harness.other.id.as_str())
    );

    let after = patched.body["updated_at"]
        .as_str()
        .expect("updated_at de la edición");
    assert_iso8601("updated_at", after);
    // Comparar instantes, no cadenas: las fracciones de segundo tienen dígitos
    // variables (`…:58.9Z` vs `…:58.94Z`) y como texto «.9Z» ordena después de
    // «.94Z» aunque sea anterior.
    let before_at =
        BsonDateTime::parse_rfc3339_str(&before).expect("updated_at de creación es ISO-8601");
    let after_at =
        BsonDateTime::parse_rfc3339_str(after).expect("updated_at de la edición es ISO-8601");
    assert!(
        after_at.timestamp_millis() > before_at.timestamp_millis(),
        "updated_at debe avanzar: antes {before}, después {after}"
    );

    let stored = read_company(&harness.db, &id).await;
    assert_eq!(
        stored.get_str("updated_by").ok(),
        Some(harness.other.id.as_str())
    );
    assert_eq!(
        stored.get_str("created_by").ok(),
        Some(harness.member.id.as_str())
    );

    // Editar el dominio también lo renormaliza.
    let renormalized = harness
        .patch(
            &format!("/api/companies/{id}"),
            &json!({ "domain": "https://WWW.Acme.ES/otra?x=1" }),
        )
        .await;
    assert_eq!(
        renormalized.status,
        StatusCode::OK,
        "cuerpo: {}",
        renormalized.raw
    );
    assert_eq!(renormalized.body["domain"], "acme.es");
}

// ---------------------------------------------------------------------------
// C3 — Estado de relación
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_relationship_defaults_to_prospect_and_rejects_unknown_values() {
    let harness = Harness::start().await;

    let created = harness
        .post("/api/companies", &json!({ "name": "Relaciones SA" }))
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        created.raw
    );
    assert_eq!(
        created.body["relationship"], "prospect",
        "valor por defecto"
    );
    let id = created.id().to_owned();

    // Recorrido real de la relación: prospección → cliente → antiguo cliente,
    // y de vuelta al resto de estados admitidos.
    for value in ["client", "past", "partner", "other", "prospect"] {
        let reply = harness
            .patch(
                &format!("/api/companies/{id}"),
                &json!({ "relationship": value }),
            )
            .await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "transición a `{value}`: {}",
            reply.raw
        );
        assert_eq!(reply.body["relationship"], value);
    }

    // Un valor fuera de la lista es `400` y no se guarda.
    let invalid = harness
        .patch(
            &format!("/api/companies/{id}"),
            &json!({ "relationship": "customer" }),
        )
        .await;
    assert_eq!(
        invalid.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        invalid.raw
    );
    assert_eq!(invalid.code(), "validation_failed");
    let message = invalid.body["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("unknown variant")
            && message.contains("`prospect`")
            && message.contains("`other`"),
        "el error debe rechazar el valor y listar los válidos: {}",
        invalid.raw
    );

    let stored = read_company(&harness.db, &id).await;
    assert_eq!(
        stored.get_str("relationship").ok(),
        Some("prospect"),
        "el rechazo no debe escribir el valor inválido"
    );

    let invalid_create = harness
        .post(
            "/api/companies",
            &json!({ "name": "Mala relación", "relationship": "customer" }),
        )
        .await;
    assert_eq!(
        invalid_create.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        invalid_create.raw
    );
    assert_eq!(invalid_create.code(), "validation_failed");

    let filtered = harness.get("/api/companies?relationship=prospect").await;
    assert_eq!(filtered.status, StatusCode::OK);
    assert_eq!(filtered.total(), 1);
    assert_eq!(filtered.names(), vec!["Relaciones SA".to_owned()]);
}

// ---------------------------------------------------------------------------
// C4 — Líneas de negocio (N:M)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c4_business_lines_are_n_to_m_with_existing_ids() {
    let harness = Harness::start().await;
    let lines = seed_business_lines(&harness.db).await;

    let created = harness
        .post(
            "/api/companies",
            &json!({
                "name": "Acme Iberia",
                "business_line_ids": [&lines[0], &lines[2]],
                "primary_business_line_id": &lines[0],
            }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        created.raw
    );
    assert_eq!(
        created.body["business_line_ids"],
        json!([&lines[0], &lines[2]])
    );
    assert_eq!(created.body["primary_business_line_id"], lines[0].as_str());
    let id = created.id().to_owned();

    // Una segunda empresa comparte línea con la primera: N:M en ambos sentidos.
    let sibling = harness
        .post(
            "/api/companies",
            &json!({ "name": "Beta Logistics", "business_line_ids": [&lines[1]] }),
        )
        .await;
    assert_eq!(sibling.status, StatusCode::CREATED, "{}", sibling.raw);

    let by_first = harness
        .get(&format!("/api/companies?business_line_id={}", lines[0]))
        .await;
    assert_eq!(by_first.ids(), vec![id.clone()]);
    let by_shared = harness
        .get(&format!("/api/companies?business_line_id={}", lines[1]))
        .await;
    assert_eq!(by_shared.total(), 1);

    // Reapuntar la N:M y la principal en la misma petición.
    let repointed = harness
        .patch(
            &format!("/api/companies/{id}"),
            &json!({
                "business_line_ids": [&lines[1], &lines[2]],
                "primary_business_line_id": &lines[1],
            }),
        )
        .await;
    assert_eq!(
        repointed.status,
        StatusCode::OK,
        "cuerpo: {}",
        repointed.raw
    );
    assert_eq!(
        repointed.body["business_line_ids"],
        json!([&lines[1], &lines[2]])
    );
    assert_eq!(
        repointed.body["primary_business_line_id"],
        lines[1].as_str()
    );

    let shared_now = harness
        .get(&format!("/api/companies?business_line_id={}", lines[1]))
        .await;
    assert_eq!(shared_now.total(), 2, "ambas empresas comparten la línea");
    assert_eq!(
        count_documents(
            &harness.db,
            "business_lines",
            doc! { "_id": { "$in": [&lines[0], &lines[1], &lines[2]] } }
        )
        .await,
        3,
        "las líneas referenciadas existen de verdad"
    );

    // Una principal que no está en la lista es `400`, no una referencia colgando.
    let dangling = harness
        .post(
            "/api/companies",
            &json!({
                "name": "Referencia rota",
                "business_line_ids": [&lines[0]],
                "primary_business_line_id": &lines[2],
            }),
        )
        .await;
    assert_eq!(
        dangling.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        dangling.raw
    );
    assert_eq!(dangling.code(), "validation_failed");

    let dangling_patch = harness
        .patch(
            &format!("/api/companies/{id}"),
            &json!({ "primary_business_line_id": &lines[0] }),
        )
        .await;
    assert_eq!(
        dangling_patch.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        dangling_patch.raw
    );
    assert_eq!(dangling_patch.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// C5 — Ficha 360
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c5_company_360_counts_match_the_rows_inserted_in_mongo() {
    let harness = Harness::start().await;

    let created = harness
        .post("/api/companies", &json!({ "name": "Acme Iberia" }))
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        created.raw
    );
    let id = created.id().to_owned();
    let other_company = "019a0000-0000-7000-8000-000000000001";

    // Hijos del caso feliz: dos contactos vivos y uno archivado.
    harness
        .db
        .collection::<Document>("contacts")
        .insert_many(vec![
            contact(&id, "marta.ruiz@acme.es", false),
            contact(&id, "luis.pena@acme.es", false),
            contact(&id, "baja@acme.es", true),
            contact(other_company, "ajena@beta.es", false),
        ])
        .await
        .expect("sembrar contactos");

    // Cuatro oportunidades vivas (dos abiertas), una borrada y una ajena.
    harness
        .db
        .collection::<Document>("deals")
        .insert_many(vec![
            deal(&id, "qualified", false),
            deal(&id, "proposal", false),
            deal(&id, "won", false),
            deal(&id, "lost", false),
            deal(&id, "qualification", true),
            deal(other_company, "qualified", false),
        ])
        .await
        .expect("sembrar oportunidades");

    // Dos acciones abiertas; una cerrada, una interacción, una borrada y una ajena.
    harness
        .db
        .collection::<Document>("activities")
        .insert_many(vec![
            activity(&id, "task", "open", false),
            activity(&id, "task", "open", false),
            activity(&id, "task", "done", false),
            activity(&id, "interaction", "done", false),
            activity(&id, "task", "open", true),
            activity(other_company, "task", "open", false),
        ])
        .await
        .expect("sembrar actividades");

    let detail = harness.get(&format!("/api/companies/{id}")).await;
    assert_eq!(detail.status, StatusCode::OK, "cuerpo: {}", detail.raw);
    assert_eq!(detail.id(), id);
    assert_eq!(
        detail.body["counts"]["contacts"].as_u64(),
        Some(2),
        "solo contactos vivos: {}",
        detail.raw
    );
    assert_eq!(
        detail.body["counts"]["deals"].as_u64(),
        Some(4),
        "todas las oportunidades vivas, abiertas o cerradas"
    );
    assert_eq!(
        detail.body["counts"]["open_deals"].as_u64(),
        Some(2),
        "won/lost no cuentan como abiertas"
    );
    assert_eq!(
        detail.body["counts"]["open_tasks"].as_u64(),
        Some(2),
        "solo kind=task + status=open vivas"
    );
    assert!(
        detail.body["next_action"].is_null(),
        "F4 todavía no calcula la próxima acción: {}",
        detail.raw
    );
    assert!(
        !detail.raw.contains("$date"),
        "la ficha no puede llevar Extended JSON"
    );

    // Contraste independiente: los mismos filtros contados directamente en Mongo.
    let expected_contacts = count_documents(
        &harness.db,
        "contacts",
        doc! { "company_id": &id, "deleted_at": Bson::Null },
    )
    .await;
    let expected_deals = count_documents(
        &harness.db,
        "deals",
        doc! { "company_id": &id, "deleted_at": Bson::Null },
    )
    .await;
    let expected_open_deals = count_documents(
        &harness.db,
        "deals",
        doc! {
            "company_id": &id,
            "deleted_at": Bson::Null,
            "stage": { "$nin": ["won", "lost"] },
        },
    )
    .await;
    let expected_open_tasks = count_documents(
        &harness.db,
        "activities",
        doc! {
            "company_id": &id,
            "kind": "task",
            "status": "open",
            "deleted_at": Bson::Null,
        },
    )
    .await;

    assert_eq!(
        detail.body["counts"]["contacts"].as_u64(),
        Some(expected_contacts)
    );
    assert_eq!(
        detail.body["counts"]["deals"].as_u64(),
        Some(expected_deals)
    );
    assert_eq!(
        detail.body["counts"]["open_deals"].as_u64(),
        Some(expected_open_deals)
    );
    assert_eq!(
        detail.body["counts"]["open_tasks"].as_u64(),
        Some(expected_open_tasks)
    );
}

// ---------------------------------------------------------------------------
// C6 — Búsqueda y filtros combinados
// ---------------------------------------------------------------------------

/// Fila de la semilla de C6, nombrada: una tupla de seis campos se lee peor.
struct SeedCompany<'a> {
    name: &'a str,
    domain: &'a str,
    relationship: &'a str,
    tags: &'a [&'a str],
    line: &'a str,
    owner: &'a str,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c6_combined_filters_return_exactly_the_expected_rows() {
    let harness = Harness::start().await;
    let lines = seed_business_lines(&harness.db).await;

    // Datos sucios a propósito: mayúsculas en dominio, espacios en etiquetas y
    // nombres con espacios de más. La API los normaliza al guardar.
    let seed = [
        SeedCompany {
            name: "Acme Iberia",
            domain: "https://WWW.ACME.es/",
            relationship: "client",
            tags: &[" Inbound ", "Feria-2026"],
            line: &lines[0],
            owner: "user-1",
        },
        SeedCompany {
            name: "Acme Levante",
            domain: "acme-levante.es",
            relationship: "client",
            tags: &["inbound"],
            line: &lines[0],
            owner: "user-2",
        },
        SeedCompany {
            name: "Acme Norte",
            domain: "acme-norte.es",
            relationship: "prospect",
            tags: &["inbound"],
            line: &lines[0],
            owner: "user-1",
        },
        SeedCompany {
            name: "Beta Logistics",
            domain: "beta.es",
            relationship: "client",
            tags: &["inbound"],
            line: &lines[1],
            owner: "user-1",
        },
        SeedCompany {
            name: "Acme Sur",
            domain: "acme-sur.es",
            relationship: "client",
            tags: &["outbound"],
            line: &lines[0],
            owner: "user-1",
        },
        SeedCompany {
            name: "Gamma Retail",
            domain: "gamma.es",
            relationship: "partner",
            tags: &["inbound"],
            line: &lines[1],
            owner: "user-2",
        },
    ];

    let mut ids_by_name: HashMap<String, String> = HashMap::new();
    for SeedCompany {
        name,
        domain,
        relationship,
        tags,
        line,
        owner,
    } in seed
    {
        let reply = harness
            .post(
                "/api/companies",
                &json!({
                    "name": name,
                    "domain": domain,
                    "relationship": relationship,
                    "tags": tags,
                    "business_line_ids": [line],
                    "owner_id": owner,
                }),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}: {}", name, reply.raw);
        ids_by_name.insert(name.to_owned(), reply.id().to_owned());
    }

    let expected = |names: &[&str]| -> HashSet<String> {
        names
            .iter()
            .map(|name| {
                ids_by_name
                    .get(*name)
                    .unwrap_or_else(|| panic!("falta el id de {name}"))
                    .clone()
            })
            .collect()
    };

    // relación + etiqueta + texto, con otro orden y mayúsculas: exactamente los
    // dos clientes cuyo nombre empieza por Acme.
    let combined = harness
        .get("/api/companies?relationship=client&tag=INBOUND&q=ACME&sort=name")
        .await;
    assert_eq!(combined.status, StatusCode::OK, "cuerpo: {}", combined.raw);
    assert_eq!(combined.total(), 2, "cuerpo: {}", combined.raw);
    assert_eq!(
        combined.names(),
        vec!["Acme Iberia".to_owned(), "Acme Levante".to_owned()]
    );
    assert_eq!(
        combined.id_set(),
        expected(&["Acme Iberia", "Acme Levante"])
    );

    // Añadir responsable acota a una sola fila.
    let with_owner = harness
        .get("/api/companies?relationship=client&tag=inbound&q=acme&owner_id=user-1")
        .await;
    assert_eq!(with_owner.total(), 1, "cuerpo: {}", with_owner.raw);
    assert_eq!(with_owner.id_set(), expected(&["Acme Iberia"]));

    // La línea de negocio también combina.
    let with_line = harness
        .get(&format!(
            "/api/companies?relationship=client&tag=inbound&q=acme&business_line_id={}",
            lines[0]
        ))
        .await;
    assert_eq!(with_line.total(), 2, "cuerpo: {}", with_line.raw);
    assert_eq!(
        with_line.id_set(),
        expected(&["Acme Iberia", "Acme Levante"])
    );

    // Combinación que no debe devolver nada (Beta es client+inbound pero no Acme).
    let empty = harness
        .get(&format!(
            "/api/companies?relationship=client&tag=inbound&q=acme&business_line_id={}",
            lines[1]
        ))
        .await;
    assert_eq!(empty.total(), 0, "cuerpo: {}", empty.raw);
    assert!(empty.items().is_empty());

    // `q` también busca por prefijo de dominio, no solo por nombre.
    let by_domain = harness.get("/api/companies?q=acme-sur&sort=name").await;
    assert_eq!(by_domain.total(), 1);
    assert_eq!(by_domain.id_set(), expected(&["Acme Sur"]));

    // Un filtro suelto, para que el combinado no oculte un error de base.
    let clients = harness.get("/api/companies?relationship=client").await;
    assert_eq!(
        clients.id_set(),
        expected(&["Acme Iberia", "Acme Levante", "Beta Logistics", "Acme Sur"])
    );
    let inbound = harness.get("/api/companies?tag=inbound").await;
    assert_eq!(
        inbound.id_set(),
        expected(&[
            "Acme Iberia",
            "Acme Levante",
            "Acme Norte",
            "Beta Logistics",
            "Gamma Retail"
        ])
    );
}

// ---------------------------------------------------------------------------
// C7 — Archivar y restaurar
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c7_archived_company_leaves_lists_and_restore_brings_it_back() {
    let harness = Harness::start().await;

    let keep = harness
        .post(
            "/api/companies",
            &json!({ "name": "Acme Activa", "domain": "acme-activa.es" }),
        )
        .await;
    assert_eq!(keep.status, StatusCode::CREATED, "{}", keep.raw);

    let gone = harness
        .post(
            "/api/companies",
            &json!({ "name": "Acme Archivada", "domain": "acme-archivada.es", "tags": ["inbound"] }),
        )
        .await;
    assert_eq!(gone.status, StatusCode::CREATED, "{}", gone.raw);
    let gone_id = gone.id().to_owned();

    let archived = harness.delete(&format!("/api/companies/{gone_id}")).await;
    assert_eq!(archived.status, StatusCode::OK, "cuerpo: {}", archived.raw);
    let deleted_at = archived.body["deleted_at"]
        .as_str()
        .expect("deleted_at en ISO-8601");
    assert_iso8601("deleted_at", deleted_at);
    assert_eq!(
        archived.body["updated_by"].as_str(),
        Some(harness.member.id.as_str())
    );

    // Por defecto desaparece de las listas, también de las búsquedas.
    let active_list = harness.get("/api/companies").await;
    assert_eq!(active_list.total(), 1);
    assert_eq!(active_list.names(), vec!["Acme Activa".to_owned()]);
    let search = harness.get("/api/companies?q=acme-archivada").await;
    assert_eq!(search.total(), 0, "cuerpo: {}", search.raw);

    // Con `include_archived` vuelve, marcada.
    let all = harness.get("/api/companies?include_archived=true").await;
    assert_eq!(all.total(), 2, "cuerpo: {}", all.raw);
    let archived_row = all
        .items()
        .iter()
        .find(|item| item["id"] == gone_id.as_str())
        .unwrap_or_else(|| panic!("la archivada debe estar con include_archived: {}", all.raw));
    assert_eq!(archived_row["deleted_at"], deleted_at);

    // La ficha de una archivada es 404: no se edita a ciegas.
    let hidden = harness.get(&format!("/api/companies/{gone_id}")).await;
    assert_eq!(
        hidden.status,
        StatusCode::NOT_FOUND,
        "cuerpo: {}",
        hidden.raw
    );
    assert_eq!(hidden.code(), "not_found");

    // Restaurar la devuelve intacta.
    let restored = harness
        .post(&format!("/api/companies/{gone_id}/restore"), &json!({}))
        .await;
    assert_eq!(restored.status, StatusCode::OK, "cuerpo: {}", restored.raw);
    assert_eq!(restored.body["deleted_at"], Value::Null);
    assert_eq!(restored.body["name"], "Acme Archivada");
    assert_eq!(
        restored.body["tags"],
        json!(["inbound"]),
        "restaurar conserva los datos"
    );
    assert_eq!(
        restored.body["updated_by"].as_str(),
        Some(harness.member.id.as_str())
    );

    let back = harness.get("/api/companies?q=acme-archivada").await;
    assert_eq!(back.total(), 1, "cuerpo: {}", back.raw);
    assert_eq!(back.id_set(), HashSet::from([gone_id.clone()]));

    let stored = read_company(&harness.db, &gone_id).await;
    assert_eq!(stored.get("deleted_at"), Some(&Bson::Null));
    assert_eq!(
        stored.get_str("updated_by").ok(),
        Some(harness.member.id.as_str())
    );
}

// ---------------------------------------------------------------------------
// C8 — Fusionar duplicados
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c8_merge_moves_children_archives_loser_and_is_idempotent() {
    let harness = Harness::start().await;
    let lines = seed_business_lines(&harness.db).await;

    let winner = harness
        .post(
            "/api/companies",
            &json!({
                "name": "Acme Iberia",
                "business_line_ids": [&lines[0]],
                "tags": ["inbound"],
                "notes": "notas del ganador",
            }),
        )
        .await;
    assert_eq!(winner.status, StatusCode::CREATED, "{}", winner.raw);
    let winner_id = winner.id().to_owned();

    let loser = harness
        .post(
            "/api/companies",
            &json!({
                "name": "Acme Levante",
                "domain": "acme-levante.es",
                "business_line_ids": [&lines[1]],
                "tags": ["feria-2026"],
                "owner_id": "user-9",
                "notes": "notas del perdedor",
            }),
        )
        .await;
    assert_eq!(loser.status, StatusCode::CREATED, "{}", loser.raw);
    let loser_id = loser.id().to_owned();

    // Hijos del perdedor y uno del ganador que no debe moverse.
    harness
        .db
        .collection::<Document>("contacts")
        .insert_many(vec![
            contact(&loser_id, "marta@acme-levante.es", false),
            contact(&loser_id, "luis@acme-levante.es", false),
            contact(&winner_id, "ana@acme.es", false),
        ])
        .await
        .expect("sembrar contactos");
    harness
        .db
        .collection::<Document>("activities")
        .insert_many(vec![
            activity(&loser_id, "interaction", "done", false),
            activity(&loser_id, "interaction", "done", false),
            activity(&loser_id, "task", "open", false),
        ])
        .await
        .expect("sembrar actividades");
    harness
        .db
        .collection::<Document>("deals")
        .insert_many(vec![
            deal(&loser_id, "qualified", false),
            deal(&loser_id, "proposal", false),
        ])
        .await
        .expect("sembrar oportunidades");

    let merged = harness
        .post(
            "/api/companies/merge",
            &json!({ "winner_id": winner_id, "loser_id": loser_id }),
        )
        .await;
    assert_eq!(merged.status, StatusCode::OK, "cuerpo: {}", merged.raw);
    assert_eq!(merged.body["already_merged"], false);
    assert_eq!(merged.body["winner_id"], winner_id.as_str());
    assert_eq!(merged.body["loser_id"], loser_id.as_str());
    assert_eq!(
        merged.body["moved"]["contacts"].as_u64(),
        Some(2),
        "cuerpo: {}",
        merged.raw
    );
    assert_eq!(merged.body["moved"]["activities"].as_u64(), Some(3));
    assert_eq!(merged.body["moved"]["deals"].as_u64(), Some(2));

    // Verdad en Mongo: nada cuelga ya del perdedor.
    for collection in ["contacts", "activities", "deals"] {
        assert_eq!(
            count_documents(&harness.db, collection, doc! { "company_id": &loser_id }).await,
            0,
            "{collection} no puede seguir apuntando al perdedor"
        );
    }
    assert_eq!(
        count_documents(&harness.db, "contacts", doc! { "company_id": &winner_id }).await,
        3
    );
    assert_eq!(
        count_documents(&harness.db, "deals", doc! { "company_id": &winner_id }).await,
        2
    );
    assert_eq!(
        count_documents(&harness.db, "activities", doc! { "company_id": &winner_id }).await,
        3
    );

    // El perdedor queda archivado y apuntando al ganador.
    let loser_doc = read_company(&harness.db, &loser_id).await;
    assert!(
        matches!(loser_doc.get("deleted_at"), Some(Bson::DateTime(_))),
        "{loser_doc:?}"
    );
    assert_eq!(
        loser_doc.get_str("merged_into").ok(),
        Some(winner_id.as_str())
    );
    let gone = harness.get(&format!("/api/companies/{loser_id}")).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let all = harness
        .get("/api/companies?include_archived=true&q=acme")
        .await;
    assert!(
        all.ids().contains(&loser_id),
        "el perdedor sigue visible con include_archived: {}",
        all.raw
    );
    let default_list = harness.get("/api/companies?q=acme").await;
    assert!(!default_list.ids().contains(&loser_id));

    // La ficha del ganador cuenta ya lo movido.
    let detail = harness.get(&format!("/api/companies/{winner_id}")).await;
    assert_eq!(detail.body["counts"]["contacts"].as_u64(), Some(3));
    assert_eq!(detail.body["counts"]["deals"].as_u64(), Some(2));
    assert_eq!(detail.body["counts"]["open_deals"].as_u64(), Some(2));
    assert_eq!(
        detail.body["counts"]["open_tasks"].as_u64(),
        Some(1),
        "la acción abierta del perdedor también se movió"
    );

    // Segunda ejecución: mismo resultado, sin mover ni duplicar nada.
    let again = harness
        .post(
            "/api/companies/merge",
            &json!({ "winner_id": winner_id, "loser_id": loser_id }),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK, "cuerpo: {}", again.raw);
    assert_eq!(again.body["already_merged"], true);
    assert_eq!(again.body["moved"]["contacts"].as_u64(), Some(0));
    assert_eq!(again.body["moved"]["activities"].as_u64(), Some(0));
    assert_eq!(again.body["moved"]["deals"].as_u64(), Some(0));

    assert_eq!(
        count_documents(&harness.db, "contacts", doc! { "company_id": &winner_id }).await,
        3,
        "repetir el merge no duplica contactos"
    );
    assert_eq!(
        count_documents(&harness.db, "deals", doc! { "company_id": &winner_id }).await,
        2
    );
    assert_eq!(
        count_documents(
            &harness.db,
            "companies",
            doc! { "merged_into": winner_id.as_str() }
        )
        .await,
        1,
        "el perdedor se archiva una sola vez"
    );
    assert_eq!(
        count_documents(
            &harness.db,
            "events",
            doc! { "entity_type": "company", "entity_id": &winner_id, "action": "merged" }
        )
        .await,
        1,
        "la auditoría del merge tampoco se duplica"
    );

    let winner_doc = read_company(&harness.db, &winner_id).await;
    assert_eq!(
        winner_doc.get_array("tags").expect("tags").len(),
        2,
        "las etiquetas se unen sin repetirse"
    );
}

// ---------------------------------------------------------------------------
// Volumen — gate de rendimiento del PRD §6
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_ten_thousand_companies_list_under_the_prd_budget() {
    let harness = Harness::start().await;

    let insert_started = Instant::now();
    for batch_start in (0..VOLUME_ROWS).step_by(VOLUME_BATCH) {
        let documents: Vec<Document> = (batch_start..batch_start + VOLUME_BATCH)
            .map(volume_company)
            .collect();
        harness
            .db
            .collection::<Document>("companies")
            .insert_many(documents)
            .await
            .expect("insert_many por lotes");
    }
    let insert_elapsed = insert_started.elapsed();
    println!(
        "volumen: {VOLUME_ROWS} empresas insertadas en {:.1} ms ({:.0} docs/s)",
        insert_elapsed.as_secs_f64() * 1000.0,
        VOLUME_ROWS as f64 / insert_elapsed.as_secs_f64()
    );

    // Calentamiento: la primera petición paga la conexión del driver y el
    // plan de consulta. No se cuenta en la medida.
    let warmup = harness.get("/api/companies?limit=50").await;
    assert_eq!(warmup.status, StatusCode::OK, "cuerpo: {}", warmup.raw);

    let mut measured = Vec::new();
    for run in 1..=3 {
        let reply = harness.get("/api/companies?limit=50").await;
        println!(
            "GET /api/companies?limit=50 (medición {run}): {:.1} ms (status {})",
            reply.elapsed.as_secs_f64() * 1000.0,
            reply.status
        );
        measured.push(reply);
    }

    // Contrato de la respuesta del listado masivo.
    let first = measured.first().expect("hay tres mediciones");
    assert_eq!(first.status, StatusCode::OK, "cuerpo: {}", first.raw);
    assert_eq!(
        first.total(),
        u64::try_from(VOLUME_ROWS).expect("cabe en u64")
    );
    assert_eq!(first.items().len(), 50, "limit por defecto de la API");
    assert!(
        first.next_cursor().is_some(),
        "10 000 filas no caben en una página de 50"
    );
    assert!(!first.raw.contains("$date"));

    let best = measured
        .iter()
        .map(|reply| reply.elapsed)
        .min()
        .expect("hay tres mediciones");
    let all: Vec<String> = measured
        .iter()
        .map(|reply| format!("{:.1} ms", reply.elapsed.as_secs_f64() * 1000.0))
        .collect();

    // El umbral es el del PRD y no se toca: si falla, el número real viaja en
    // el mensaje.
    assert!(
        best < LIST_BUDGET,
        "listado de {VOLUME_ROWS} empresas fuera del PRD §6: mejor de 3 = {:.1} ms \
         (mediciones: {}), umbral < {} ms",
        best.as_secs_f64() * 1000.0,
        all.join(", "),
        LIST_BUDGET.as_millis()
    );
}

/// Documento realista para el volumen: los campos que la lista y los filtros
/// tocan, con valores variados y un `updated_at` distinto por fila.
fn volume_company(index: usize) -> Document {
    const RELATIONSHIPS: [&str; 5] = ["prospect", "client", "past", "partner", "other"];
    const TAGS: [&str; 4] = ["inbound", "outbound", "feria-2026", "b2b"];
    const CITIES: [&str; 4] = ["Valencia", "Madrid", "Barcelona", "Sevilla"];

    let timestamp = 1_700_000_000_000_i64 - i64::try_from(index).unwrap_or(i64::MAX);
    let line = format!("bl-{}", index % 3);

    doc! {
        "_id": Uuid::now_v7().to_string(),
        "name": format!("Empresa {index:05}"),
        "legal_name": format!("Empresa {index:05} SL"),
        "domain": format!("empresa-{index:05}.example.es"),
        "website": format!("https://www.empresa-{index:05}.example.es"),
        "industry": "logística",
        "size": "51-200",
        "country": "ES",
        "city": CITIES[index % CITIES.len()],
        "address": format!("Calle Mayor {}", index % 200),
        "postal_code": "46001",
        "phone": "+34 960 000 000",
        "relationship": RELATIONSHIPS[index % RELATIONSHIPS.len()],
        "business_line_ids": [&line],
        "primary_business_line_id": &line,
        "owner_id": format!("user-{}", index % 5),
        "source": "csv",
        "tags": [TAGS[index % TAGS.len()]],
        "notes": "importada por el test de volumen",
        "external_ids": { "volumen": format!("v-{index}") },
        "merged_into": Bson::Null,
        "created_at": BsonDateTime::from_millis(timestamp),
        "updated_at": BsonDateTime::from_millis(timestamp),
        "deleted_at": Bson::Null,
        "created_by": "seed-volumen",
        "updated_by": "seed-volumen",
    }
}
