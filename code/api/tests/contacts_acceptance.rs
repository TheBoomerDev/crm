//! Aceptación de `contacts` (F3B-03): los criterios P1–P6 de `docs/PRD.md §4.2`
//! con datos sucios, más el gate de volumen del PRD §6 (10 000 contactos).
//!
//! Distinto de `contacts_domain.rs` y `contacts_routes.rs`: aquí no se repiten
//! las reglas de normalización ni los contratos de error sueltos, se comprueba
//! que el sistema **hace lo que el PRD promete** de punta a punta:
//!
//! 1. cada test arranca su propio `mongo:7` efímero (`tests/common`),
//! 2. monta el mismo subrouter que monta el router real
//!    (`nest("/api/contacts", contacts_routes())`),
//! 3. lo sirve en un puerto TCP real y lo consulta con HTTP/1.1 real,
//! 4. firma tokens con el issuer de producción e inserta usuarios vivos para que
//!    el extractor `AuthUser` consulte Mongo como en producción.
//!
//! Nada está mockeado. Los tiempos del test de volumen se miden con [`Instant`]
//! alrededor de la petición completa (conexión + consulta + respuesta) y se
//! imprimen; el umbral del PRD (<200 ms) se assertea **sin tocarlo**: si no se
//! cumple, el número real medido viaja en el mensaje del fallo.
//!
//! P6 es informativo por diseño (PRD §4.2: «a nivel informativo, no exclusivo»):
//! el test documenta si el servicio impone o no un único principal por empresa
//! en vez de forzarlo.

mod common;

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
use crm::domain::contacts::routes::ensure_contactable;
use crm::domain::contacts::{ContactRepo, ContactStatus, contacts_routes};
use crm::state::AppState;

/// Secreto de firma de test: HS256 y muy por encima del mínimo de 32 bytes.
const SECRET: &str = "contacts-acceptance-secret-0123456789abcdef";

/// Base de datos propia de esta suite.
const DATABASE: &str = "crm_contacts_acceptance";

/// Umbral del PRD §6 para listados.
const LIST_BUDGET: Duration = Duration::from_millis(200);

/// Filas del gate de volumen.
const VOLUME_ROWS: usize = 10_000;

/// Filas por `insert_many`.
const VOLUME_BATCH: usize = 1_000;

/// Los seis papeles de MODELO_DATOS §2 / PRD §4.2 P4.
const ROLES: [&str; 6] = [
    "decision_maker",
    "champion",
    "influencer",
    "gatekeeper",
    "user",
    "other",
];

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
    /// quién creó el contacto.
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
            .nest("/api/contacts", contacts_routes())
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
            session.map(|session| session.token.as_str()),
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

    /// Contacto leído de Mongo por el repositorio de producción, no por HTTP.
    async fn stored_contact(&self, id: &str) -> crm::domain::contacts::Contact {
        ContactRepo::new(&self.db)
            .get(id)
            .await
            .expect("leer el contacto de Mongo")
            .unwrap_or_else(|| panic!("el contacto `{id}` debe existir en Mongo"))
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

    fn ids(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|item| item["id"].as_str().unwrap_or_default().to_owned())
            .collect()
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
// Semillas y lecturas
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

/// Empresa viva insertada como documento: el test es de contactos, así que la
/// empresa entra por Mongo y el servicio la valida con su repositorio real.
async fn seed_company(db: &Database, name: &str, domain: Option<&str>) -> String {
    let id = Uuid::now_v7().to_string();
    let now = BsonDateTime::now();

    db.collection::<Document>("companies")
        .insert_one(doc! {
            "_id": &id,
            "name": name,
            "domain": match domain {
                Some(domain) => Bson::String(domain.to_owned()),
                None => Bson::Null,
            },
            "relationship": "prospect",
            "business_line_ids": [],
            "primary_business_line_id": Bson::Null,
            "tags": [],
            "country": "ES",
            "city": "Valencia",
            "created_at": now,
            "updated_at": now,
            "deleted_at": Bson::Null,
        })
        .await
        .expect("sembrar la empresa");

    id
}

async fn count_documents(db: &Database, collection: &str, filter: Document) -> u64 {
    db.collection::<Document>(collection)
        .count_documents(filter)
        .await
        .unwrap_or_else(|err| panic!("contar en `{collection}`: {err}"))
}

async fn read_contact(db: &Database, id: &str) -> Document {
    db.collection::<Document>("contacts")
        .find_one(doc! { "_id": id })
        .await
        .expect("leer el contacto de Mongo")
        .unwrap_or_else(|| panic!("el contacto `{id}` debe existir en Mongo"))
}

fn assert_iso8601(what: &str, value: &str) {
    assert!(
        value.contains('T') && value.ends_with('Z'),
        "{what} debe ser ISO-8601 UTC: {value}"
    );
}

// ---------------------------------------------------------------------------
// P1 — Crear contacto: email normalizado y único, huérfano permitido
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_email_is_normalized_and_unique_and_an_orphan_gets_a_company() {
    let harness = Harness::start().await;

    // El caso sucio de la importación: espacios, mayúsculas, guiones de más.
    let created = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "  Marta ",
                "last_name": "de la  Ruiz",
                "email": "  Marta.Ruiz@ACME.es ",
                "phone": "+34 600 123 222",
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
        created.body["email"], "marta.ruiz@acme.es",
        "email normalizado"
    );
    assert_eq!(
        created.body["email_raw"], "Marta.Ruiz@ACME.es",
        "el original solo se guarda cuando difiere"
    );
    assert_eq!(created.body["full_name"], "Marta de la Ruiz");
    assert_eq!(created.body["phone"], "+34600123222");
    assert_eq!(created.body["status"], "active", "estado por defecto");
    assert_eq!(created.body["source"], "manual", "origen por defecto");
    assert_eq!(
        created.body["is_primary"], false,
        "nadie es principal por accidente"
    );
    assert_iso8601(
        "created_at",
        created.body["created_at"].as_str().expect("created_at"),
    );
    assert_iso8601(
        "updated_at",
        created.body["updated_at"].as_str().expect("updated_at"),
    );
    // Huérfano: sin empresa, y la ficha no inventa una.
    assert!(created.body["company"].is_null(), "cuerpo: {}", created.raw);
    assert!(
        created.body.get("company_id").is_none(),
        "un huérfano no lleva company_id: {}",
        created.raw
    );
    assert_eq!(
        created.body["created_by"].as_str(),
        Some(harness.member.id.as_str())
    );

    let id = created.id().to_owned();

    // Duplicado con otra capitalización: 409 con el id que ya lo tiene.
    let duplicate = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "email": "MARTA.RUIZ@acme.ES",
            }),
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
        "el 409 debe nombrar el contacto que ya tiene el email: {}",
        duplicate.raw
    );
    // El `details` es lo que la UI usa para enlazar al duplicado sin otra
    // consulta: id y empresa del que ya tiene el email.
    assert_eq!(
        duplicate.body["details"]["duplicate"]["id"], id,
        "details.duplicate.id debe ser el contacto existente: {}",
        duplicate.raw
    );
    assert_eq!(
        duplicate.body["details"]["duplicate"]["kind"], "contact",
        "details.duplicate.kind distingue la entidad: {}",
        duplicate.raw
    );
    assert_eq!(
        duplicate.body["details"]["duplicate"]["email"], created.body["email"],
        "details.duplicate.email va normalizado: {}",
        duplicate.raw
    );
    assert_eq!(
        count_documents(
            &harness.db,
            "contacts",
            doc! { "email": "marta.ruiz@acme.es" }
        )
        .await,
        1,
        "el índice único parcial impide la segunda fila"
    );

    // El huérfano se asigna después a una empresa viva.
    let company_id = seed_company(&harness.db, "Acme Iberia SL", Some("acme.es")).await;
    let assigned = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "company_id": company_id }),
        )
        .await;
    assert_eq!(assigned.status, StatusCode::OK, "cuerpo: {}", assigned.raw);
    assert_eq!(assigned.body["company_id"], company_id.as_str());
    assert_eq!(assigned.body["company"]["id"], company_id.as_str());
    assert_eq!(assigned.body["company"]["name"], "Acme Iberia SL");
    assert_eq!(
        assigned.body["email"], "marta.ruiz@acme.es",
        "asignar empresa no toca la identidad"
    );
    assert_eq!(
        read_contact(&harness.db, &id)
            .await
            .get_str("company_id")
            .ok(),
        Some(company_id.as_str()),
        "Mongo guarda la asignación"
    );

    // Con empresa ya asignada, el 409 trae también la empresa y su nombre: la UI
    // enlaza a la ficha sin pedir nada más.
    let duplicate_with_company = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "email": "marta.ruiz@acme.es",
            }),
        )
        .await;
    assert_eq!(
        duplicate_with_company.status,
        StatusCode::CONFLICT,
        "cuerpo: {}",
        duplicate_with_company.raw
    );
    assert_eq!(
        duplicate_with_company.body["details"]["duplicate"]["company_id"],
        company_id.as_str(),
        "el duplicado lleva la empresa del contacto existente: {}",
        duplicate_with_company.raw
    );
    assert_eq!(
        duplicate_with_company.body["details"]["duplicate"]["company_name"], "Acme Iberia SL",
        "y su nombre, no solo el id: {}",
        duplicate_with_company.raw
    );

    // Una empresa inexistente es 404, no un `company_id` colgando.
    let ghost = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "company_id": "019a0000-0000-7000-8000-00000000beef" }),
        )
        .await;
    assert_eq!(ghost.status, StatusCode::NOT_FOUND, "cuerpo: {}", ghost.raw);
    assert_eq!(ghost.code(), "not_found");
    assert_eq!(
        read_contact(&harness.db, &id)
            .await
            .get_str("company_id")
            .ok(),
        Some(company_id.as_str()),
        "el rechazo no escribe la referencia rota"
    );

    // Sin email también es un contacto válido (feria, tarjeta de visita).
    let without_email = harness
        .post(
            "/api/contacts",
            &json!({ "first_name": "Ana", "last_name": "Soto" }),
        )
        .await;
    assert_eq!(
        without_email.status,
        StatusCode::CREATED,
        "cuerpo: {}",
        without_email.raw
    );
    assert!(
        without_email.body.get("email").is_none(),
        "sin email no viaja el campo: {}",
        without_email.raw
    );

    // Unicidad «entre no borrados»: archivar libera el email; restaurar choca.
    let archived = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Luis",
                "last_name": "Peña",
                "email": "luis.pena@acme.es",
            }),
        )
        .await;
    assert_eq!(archived.status, StatusCode::CREATED, "{}", archived.raw);
    let archived_id = archived.id().to_owned();
    let deleted = harness
        .delete(&format!("/api/contacts/{archived_id}"))
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "cuerpo: {}", deleted.raw);

    let reused = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Luis",
                "last_name": "Peña",
                "email": "LUIS.PENA@Acme.es",
            }),
        )
        .await;
    assert_eq!(
        reused.status,
        StatusCode::CREATED,
        "un email de un contacto archivado queda libre: {}",
        reused.raw
    );
    let reused_id = reused.id().to_owned();

    let restore = harness
        .post(&format!("/api/contacts/{archived_id}/restore"), &json!({}))
        .await;
    assert_eq!(
        restore.status,
        StatusCode::CONFLICT,
        "restaurar no puede robar el email del nuevo dueño: {}",
        restore.raw
    );
    assert_eq!(restore.code(), "conflict");
    assert!(
        restore.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&reused_id),
        "el 409 de restore nombra al que tiene el email: {}",
        restore.raw
    );
}

// ---------------------------------------------------------------------------
// P2 — Editar contacto: PATCH parcial de todos los campos + updated_at
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p2_partial_edit_covers_every_field_and_moves_updated_at() {
    let harness = Harness::start().await;

    let created = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "email": "marta.ruiz@acme.es",
                "job_title": "Jefa de compras",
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
    let created_at = created.body["created_at"]
        .as_str()
        .expect("created_at de creación")
        .to_owned();
    let updated_before = created.body["updated_at"]
        .as_str()
        .expect("updated_at de creación")
        .to_owned();

    // `updated_at` tiene resolución de milisegundos: 25 ms garantizan el salto.
    tokio::time::sleep(Duration::from_millis(25)).await;

    // Lo edita OTRO usuario: `created_by` se conserva y `updated_by` cambia.
    let patched = harness
        .patch_as(
            &format!("/api/contacts/{id}"),
            &harness.other,
            &json!({
                "first_name": "  Marta ",
                "last_name": "Ruiz  Peña",
                "job_title": " Directora   de Operaciones ",
                "email": " M.Ruiz@ACME.es ",
                "emails_secondary": ["m.ruiz@acme.es", " M.RUIZ@acme.es ", "", "compras@acme.es"],
                "phone": "+34 (600) 123-222",
                "mobile": "600 987 654",
                "linkedin": " https://www.linkedin.com/in/marta-ruiz ",
                "locale": " ES ",
                "notes": "Prefiere llamadas\r\npor la mañana.",
                "tags": [" Operaciones ", "operaciones", "Inbound"],
            }),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "cuerpo: {}", patched.raw);

    // Nombre y apellidos: espacios colapsados y `full_name` recalculado.
    assert_eq!(patched.body["first_name"], "Marta");
    assert_eq!(patched.body["last_name"], "Ruiz Peña");
    assert_eq!(patched.body["full_name"], "Marta Ruiz Peña");
    // Cargo, emails y teléfonos.
    assert_eq!(patched.body["job_title"], "Directora de Operaciones");
    assert_eq!(patched.body["email"], "m.ruiz@acme.es");
    assert_eq!(patched.body["email_raw"], "M.Ruiz@ACME.es");
    assert_eq!(
        patched.body["emails_secondary"],
        json!(["compras@acme.es"]),
        "secundarios normalizados, sin duplicados y sin el principal (que ya viaja en `email`)"
    );
    assert_eq!(patched.body["phone"], "+34600123222");
    assert_eq!(patched.body["mobile"], "600987654");
    // LinkedIn, idioma y notas.
    assert_eq!(
        patched.body["linkedin"],
        "https://www.linkedin.com/in/marta-ruiz"
    );
    assert_eq!(patched.body["locale"], "es");
    assert_eq!(
        patched.body["notes"], "Prefiere llamadas\npor la mañana.",
        "las notas conservan el salto de línea y normalizan CRLF"
    );
    assert_eq!(patched.body["tags"], json!(["operaciones", "inbound"]));

    // `updated_at` cambia; `created_at` y la autoría de creación no.
    let updated_after = patched.body["updated_at"]
        .as_str()
        .expect("updated_at tras el PATCH")
        .to_owned();
    assert_ne!(
        updated_after, updated_before,
        "editar debe mover updated_at"
    );
    assert_iso8601("updated_at", &updated_after);
    assert_eq!(
        patched.body["created_at"].as_str(),
        Some(created_at.as_str()),
        "created_at es inmutable"
    );
    assert_eq!(
        patched.body["created_by"].as_str(),
        Some(harness.member.id.as_str())
    );
    assert_eq!(
        patched.body["updated_by"].as_str(),
        Some(harness.other.id.as_str()),
        "updated_by es quien edita, no quien creó"
    );

    // Verdad en Mongo: lo normalizado es lo que se guardó, y las fechas son
    // `date`, no cadenas.
    let stored = read_contact(&harness.db, &id).await;
    assert_eq!(stored.get_str("email").ok(), Some("m.ruiz@acme.es"));
    assert_eq!(stored.get_str("full_name").ok(), Some("Marta Ruiz Peña"));
    assert_eq!(stored.get_str("phone").ok(), Some("+34600123222"));
    assert_eq!(
        stored.get_str("updated_by").ok(),
        Some(harness.other.id.as_str())
    );
    let stored_created = stored
        .get_datetime("created_at")
        .expect("created_at es una fecha BSON");
    let stored_updated = stored
        .get_datetime("updated_at")
        .expect("updated_at es una fecha BSON");
    assert!(
        stored_updated > stored_created,
        "Mongo debe ver el salto: created={stored_created:?} updated={stored_updated:?}"
    );

    // PATCH realmente parcial: tocar solo las notas no arrastra el resto.
    tokio::time::sleep(Duration::from_millis(25)).await;
    let only_notes = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "notes": "  llamar después de las 10 " }),
        )
        .await;
    assert_eq!(
        only_notes.status,
        StatusCode::OK,
        "cuerpo: {}",
        only_notes.raw
    );
    assert_eq!(only_notes.body["notes"], "llamar después de las 10");
    assert_eq!(only_notes.body["full_name"], "Marta Ruiz Peña");
    assert_eq!(only_notes.body["job_title"], "Directora de Operaciones");
    assert_eq!(only_notes.body["email"], "m.ruiz@acme.es");
    assert_eq!(only_notes.body["tags"], json!(["operaciones", "inbound"]));
    assert_ne!(
        only_notes.body["updated_at"].as_str(),
        Some(updated_after.as_str()),
        "cada edición mueve updated_at"
    );
    assert_eq!(
        only_notes.body["updated_by"].as_str(),
        Some(harness.member.id.as_str()),
        "vuelve a editar el primer usuario"
    );

    // Un campo desconocido no se ignora en silencio (los typos pierden datos).
    let unknown = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "frist_name": "Marta" }),
        )
        .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        unknown.raw
    );
    assert_eq!(unknown.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// P3 — Estado: do_not_contact se persiste y la puerta contesta 403
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p3_do_not_contact_is_persisted_and_the_gate_answers_403() {
    let harness = Harness::start().await;

    let created = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Dani",
                "last_name": "Prats",
                "email": "dani@gamma.es",
            }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.raw);
    let id = created.id().to_owned();

    // Un contacto activo pasa la puerta que F4 llamará desde las actividades.
    let active = harness.stored_contact(&id).await;
    assert_eq!(active.status, ContactStatus::Active);
    assert!(
        ensure_contactable(&active).is_ok(),
        "active no bloquea acciones nuevas"
    );

    // Marcar la baja por teléfono es trabajo diario: PATCH, no un flujo aparte.
    let marked = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "status": "do_not_contact" }),
        )
        .await;
    assert_eq!(marked.status, StatusCode::OK, "cuerpo: {}", marked.raw);
    assert_eq!(marked.body["status"], "do_not_contact");

    // El estado sobrevive al viaje por Mongo y por el repositorio real.
    let stored = read_contact(&harness.db, &id).await;
    assert_eq!(
        stored.get_str("status").ok(),
        Some("do_not_contact"),
        "Mongo guarda el valor canónico"
    );
    let reloaded = harness.stored_contact(&id).await;
    assert_eq!(reloaded.status, ContactStatus::DoNotContact);

    // `ensure_contactable` es la puerta dura: 403 con el código documentado.
    let blocked = ensure_contactable(&reloaded).expect_err("do_not_contact debe bloquear");
    assert_eq!(blocked.status, 403);
    assert_eq!(blocked.code, "do_not_contact");
    assert!(
        blocked.message.contains(&id),
        "el 403 debe nombrar el contacto: {}",
        blocked.message
    );
    assert!(
        blocked.message.contains("Dani Prats"),
        "el 403 debe nombrar a la persona: {}",
        blocked.message
    );

    // `left` no es `do_not_contact`: se puede volver a contactar.
    let left = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Nuria",
                "last_name": "Gil",
                "email": "nuria@gamma.es",
                "status": "left",
            }),
        )
        .await;
    assert_eq!(left.status, StatusCode::CREATED, "{}", left.raw);
    let left_stored = harness.stored_contact(left.id()).await;
    assert_eq!(left_stored.status, ContactStatus::Left);
    assert!(
        ensure_contactable(&left_stored).is_ok(),
        "left no impide iniciar una conversación nueva"
    );

    // El filtro `status` devuelve exactamente las bajas.
    let filtered = harness.get("/api/contacts?status=do_not_contact").await;
    assert_eq!(filtered.status, StatusCode::OK, "cuerpo: {}", filtered.raw);
    assert_eq!(filtered.total(), 1, "cuerpo: {}", filtered.raw);
    assert_eq!(filtered.ids(), vec![id.clone()]);

    // Y el estado se puede revertir: no es una losa.
    let reactivated = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "status": "active" }),
        )
        .await;
    assert_eq!(
        reactivated.status,
        StatusCode::OK,
        "cuerpo: {}",
        reactivated.raw
    );
    assert_eq!(reactivated.body["status"], "active");
    assert!(
        ensure_contactable(&harness.stored_contact(&id).await).is_ok(),
        "volver a active reabre la puerta"
    );

    // Un valor fuera del enum es 400 con la lista válida, no basura guardada.
    let invalid = harness
        .patch(
            &format!("/api/contacts/{id}"),
            &json!({ "status": "bounced" }),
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
        message.contains("unknown variant") || message.contains("invalid"),
        "el 400 debe explicar que el valor no existe: {message}"
    );
    assert!(
        message.contains("do_not_contact"),
        "el 400 debe listar los estados admitidos: {message}"
    );
}

// ---------------------------------------------------------------------------
// P4 — Rol en la empresa: los seis válidos, uno inválido es 400
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p4_every_role_is_accepted_and_an_unknown_role_is_400() {
    let harness = Harness::start().await;

    for (index, role) in ROLES.iter().enumerate() {
        let created = harness
            .post(
                "/api/contacts",
                &json!({
                    "first_name": format!("Persona {index}"),
                    "last_name": "del Rol",
                    "email": format!("rol-{index}@acme.es"),
                    "role_in_company": role,
                }),
            )
            .await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "rol `{role}`: {}",
            created.raw
        );
        assert_eq!(created.body["role_in_company"], *role);

        // El valor se puede filtrar tal cual: es el mismo enum en la query.
        let filtered = harness
            .get(&format!("/api/contacts?role_in_company={role}"))
            .await;
        assert_eq!(filtered.status, StatusCode::OK, "cuerpo: {}", filtered.raw);
        assert!(
            filtered.ids().contains(&created.id().to_owned()),
            "el filtro `role_in_company={role}` debe devolver su contacto: {}",
            filtered.raw
        );
    }

    // Un papel inventado se rechaza en el alta…
    let invalid = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Malo",
                "last_name": "Rol",
                "email": "malo@acme.es",
                "role_in_company": "boss",
            }),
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
    for role in ROLES {
        assert!(
            message.contains(role),
            "el 400 debe listar `{role}`: {message}"
        );
    }
    assert_eq!(
        count_documents(&harness.db, "contacts", doc! { "email": "malo@acme.es" }).await,
        0,
        "el rechazo no deja fila escrita"
    );

    // …y en la edición, sin tocar el papel que ya tenía.
    let existing = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Clara",
                "last_name": "Vidal",
                "email": "clara@acme.es",
                "role_in_company": "champion",
            }),
        )
        .await;
    assert_eq!(existing.status, StatusCode::CREATED, "{}", existing.raw);
    let contact_id = existing.id().to_owned();
    assert!(!contact_id.is_empty(), "el id lo genera el servidor");
    assert_eq!(existing.body["role_in_company"], "champion");

    let invalid_patch = harness
        .patch(
            &format!("/api/contacts/{contact_id}"),
            &json!({ "role_in_company": "boss" }),
        )
        .await;
    assert_eq!(
        invalid_patch.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        invalid_patch.raw
    );
    assert_eq!(invalid_patch.code(), "validation_failed");
    assert_eq!(
        read_contact(&harness.db, &contact_id)
            .await
            .get_str("role_in_company")
            .ok(),
        Some("champion"),
        "el rechazo no degrada el rol guardado"
    );

    // Y limpiar el rol es legítimo (volver a `null`).
    let cleared = harness
        .patch(
            &format!("/api/contacts/{contact_id}"),
            &json!({ "role_in_company": null }),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "cuerpo: {}", cleared.raw);
    assert!(
        cleared.body.get("role_in_company").is_none(),
        "sin rol el campo no viaja: {}",
        cleared.raw
    );
}

// ---------------------------------------------------------------------------
// P5 — Historial: la timeline del contacto proyecta sus actividades
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p5_timeline_projects_the_contact_activities_in_descending_order() {
    let harness = Harness::start().await;

    let created = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Pau",
                "last_name": "Ferrer",
                "email": "pau@acme.es",
            }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.raw);
    let id = created.id().to_owned();
    let company_id = seed_company(&harness.db, "Acme Iberia", Some("acme.es")).await;

    // Contacto sin una sola actividad: el timeline responde, no rompe.
    let timeline = harness.get(&format!("/api/contacts/{id}/timeline")).await;
    assert_eq!(timeline.status, StatusCode::OK, "cuerpo: {}", timeline.raw);
    assert_eq!(timeline.body["items"], json!([]));
    assert_eq!(timeline.body["total"], 0);
    assert!(
        timeline.body["next_cursor"].is_null(),
        "sin filas no hay cursor"
    );
    assert!(
        timeline.body.get("pending").is_none(),
        "el timeline ya no declara huecos: {}",
        timeline.raw
    );

    // Dos actividades del contacto: la interacción ocurrió antes de lo que
    // vence la tarea, así que la tarea va primero.
    let interaction_id = Uuid::now_v7().to_string();
    let task_id = Uuid::now_v7().to_string();
    let older = BsonDateTime::from_millis(1_795_000_000_000);
    let newer = BsonDateTime::from_millis(1_795_500_000_000);
    harness
        .db
        .collection::<Document>("activities")
        .insert_many(vec![
            doc! {
                "_id": &interaction_id,
                "kind": "interaction",
                "type": "call",
                "title": "Llamada con Pau",
                "summary": "Pide el catálogo nuevo",
                "status": "done",
                "priority": "normal",
                "company_id": &company_id,
                "contact_ids": [&id],
                "occurred_at": older,
                "created_at": older,
                "updated_at": older,
                "deleted_at": Bson::Null,
            },
            doc! {
                "_id": &task_id,
                "kind": "task",
                "type": "email",
                "title": "Enviar propuesta",
                "status": "open",
                "priority": "high",
                "company_id": &company_id,
                "contact_ids": [&id],
                "due_at": newer,
                "created_at": newer,
                "updated_at": newer,
                "deleted_at": Bson::Null,
            },
        ])
        .await
        .expect("sembrar actividades del contacto");

    let with_activity = harness.get(&format!("/api/contacts/{id}/timeline")).await;
    assert_eq!(
        with_activity.status,
        StatusCode::OK,
        "cuerpo: {}",
        with_activity.raw
    );
    assert_eq!(with_activity.body["total"], 2, "{}", with_activity.raw);
    let items = with_activity.body["items"]
        .as_array()
        .expect("items de la timeline");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], task_id, "lo más reciente primero");
    assert_eq!(items[1]["id"], interaction_id);
    assert_eq!(items[0]["kind"], "task");
    assert_eq!(items[0]["status"], "open");
    assert_eq!(items[1]["kind"], "interaction");
    assert_eq!(items[1]["status"], "done");
    assert_eq!(items[1]["company"]["name"], "Acme Iberia");
    assert_eq!(items[1]["contacts"][0]["full_name"], "Pau Ferrer");
    assert!(
        items
            .iter()
            .all(|item| item["at"].as_str().is_some_and(|at| at.ends_with('Z'))),
        "las fechas viajan en ISO-8601: {}",
        with_activity.raw
    );
    assert!(!with_activity.raw.contains("$date"));

    // La timeline de un id que no existe es 404, no una lista vacía mentirosa.
    let ghost = harness
        .get("/api/contacts/019a0000-0000-7000-8000-00000000dead/timeline")
        .await;
    assert_eq!(ghost.status, StatusCode::NOT_FOUND, "cuerpo: {}", ghost.raw);
    assert_eq!(ghost.code(), "not_found");

    // La query se valida siempre, con o sin filas.
    let bad_limit = harness
        .get(&format!("/api/contacts/{id}/timeline?limit=0"))
        .await;
    assert_eq!(
        bad_limit.status,
        StatusCode::BAD_REQUEST,
        "cuerpo: {}",
        bad_limit.raw
    );
    assert_eq!(bad_limit.code(), "validation_failed");

    // Un contacto archivado no expone historial.
    let archived = harness.delete(&format!("/api/contacts/{id}")).await;
    assert_eq!(archived.status, StatusCode::OK, "cuerpo: {}", archived.raw);
    let gone = harness.get(&format!("/api/contacts/{id}/timeline")).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "cuerpo: {}", gone.raw);
    assert_eq!(gone.code(), "not_found");
}

// ---------------------------------------------------------------------------
// P6 — Contacto principal: informativo, no exclusivo
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p6_is_primary_is_informative_and_the_service_does_not_make_it_exclusive() {
    let harness = Harness::start().await;
    let company_id = seed_company(&harness.db, "Beta Logistics", Some("beta.es")).await;

    // Dos personas de la misma empresa marcadas como principales.
    let first = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Elena",
                "last_name": "Mora",
                "email": "elena@beta.es",
                "company_id": company_id,
                "is_primary": true,
            }),
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED, "cuerpo: {}", first.raw);
    assert_eq!(first.body["is_primary"], true);

    let second = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Jorge",
                "last_name": "Sanchís",
                "email": "jorge@beta.es",
                "company_id": company_id,
                "is_primary": true,
            }),
        )
        .await;
    assert_eq!(second.status, StatusCode::CREATED, "cuerpo: {}", second.raw);
    assert_eq!(second.body["is_primary"], true);

    let third = harness
        .post(
            "/api/contacts",
            &json!({
                "first_name": "Rita",
                "last_name": "Ortiz",
                "email": "rita@beta.es",
                "company_id": company_id,
            }),
        )
        .await;
    assert_eq!(third.status, StatusCode::CREATED, "cuerpo: {}", third.raw);
    assert_eq!(
        third.body["is_primary"], false,
        "por defecto no es principal"
    );

    // Medición del comportamiento real: el servicio no degrada al anterior.
    let primaries = count_documents(
        &harness.db,
        "contacts",
        doc! { "company_id": &company_id, "is_primary": true, "deleted_at": Bson::Null },
    )
    .await;
    println!(
        "P6: la empresa {company_id} queda con {primaries} contactos is_primary=true; el servicio \
         no impone exclusividad (PRD §4.2 P6 lo describe como informativo, no exclusivo)"
    );
    assert_eq!(
        primaries, 2,
        "comportamiento medido: el servicio permite varios principales por empresa"
    );

    // `is_primary` es un campo por contacto y se puede cambiar por PATCH.
    let demoted = harness
        .patch(
            &format!("/api/contacts/{}", second.id()),
            &json!({ "is_primary": false }),
        )
        .await;
    assert_eq!(demoted.status, StatusCode::OK, "cuerpo: {}", demoted.raw);
    assert_eq!(demoted.body["is_primary"], false);
    assert_eq!(
        read_contact(&harness.db, second.id())
            .await
            .get_bool("is_primary")
            .ok(),
        Some(false),
        "Mongo guarda el cambio"
    );

    // El listado por empresa refleja la marca tal cual, sin deducirla.
    let listed = harness
        .get(&format!("/api/contacts?company_id={company_id}&sort=name"))
        .await;
    assert_eq!(listed.status, StatusCode::OK, "cuerpo: {}", listed.raw);
    assert_eq!(listed.total(), 3);
    let flags: Vec<(String, bool)> = listed
        .items()
        .iter()
        .map(|item| {
            (
                item["full_name"].as_str().unwrap_or_default().to_owned(),
                item["is_primary"].as_bool().unwrap_or(false),
            )
        })
        .collect();
    assert_eq!(
        flags,
        vec![
            ("Elena Mora".to_owned(), true),
            ("Jorge Sanchís".to_owned(), false),
            ("Rita Ortiz".to_owned(), false),
        ],
        "el listado devuelve el principal marcado y los demás como no principales"
    );
}

// ---------------------------------------------------------------------------
// Volumen — gate de rendimiento del PRD §6
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_ten_thousand_contacts_list_under_the_prd_budget() {
    let harness = Harness::start().await;

    let insert_started = Instant::now();
    for batch_start in (0..VOLUME_ROWS).step_by(VOLUME_BATCH) {
        let documents: Vec<Document> = (batch_start..batch_start + VOLUME_BATCH)
            .map(volume_contact)
            .collect();
        harness
            .db
            .collection::<Document>("contacts")
            .insert_many(documents)
            .await
            .expect("insert_many por lotes");
    }
    let insert_elapsed = insert_started.elapsed();
    println!(
        "volumen: {VOLUME_ROWS} contactos insertados en {:.1} ms ({:.0} docs/s)",
        insert_elapsed.as_secs_f64() * 1000.0,
        VOLUME_ROWS as f64 / insert_elapsed.as_secs_f64()
    );

    // Calentamiento: la primera petición paga la conexión del driver y el plan
    // de consulta. No se cuenta en la medida.
    let warmup = harness.get("/api/contacts?limit=50").await;
    assert_eq!(warmup.status, StatusCode::OK, "cuerpo: {}", warmup.raw);

    let mut measured = Vec::new();
    for run in 1..=3 {
        let reply = harness.get("/api/contacts?limit=50").await;
        println!(
            "GET /api/contacts?limit=50 (medición {run}): {:.1} ms (status {})",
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
    assert_eq!(first.items().len(), 50, "limit de la petición");
    assert!(
        first.next_cursor().is_some(),
        "10 000 filas no caben en una página de 50"
    );
    assert!(
        !first.raw.contains("$date"),
        "el listado no puede llevar Extended JSON"
    );

    let best = measured
        .iter()
        .map(|reply| reply.elapsed)
        .min()
        .expect("hay tres mediciones");
    let all: Vec<String> = measured
        .iter()
        .map(|reply| format!("{:.1} ms", reply.elapsed.as_secs_f64() * 1000.0))
        .collect();

    // El umbral es el del PRD §6 y no se toca: si falla, el número real viaja
    // en el mensaje del fallo.
    assert!(
        best < LIST_BUDGET,
        "listado de {VOLUME_ROWS} contactos fuera del PRD §6: mejor de 3 = {:.1} ms \
         (mediciones: {}), umbral < {} ms",
        best.as_secs_f64() * 1000.0,
        all.join(", "),
        LIST_BUDGET.as_millis()
    );

    // Coste de una búsqueda **sin ancla** sobre esas mismas 10 000 filas: el
    // índice de prefijo ya no puede usarse, así que la consulta recorre la
    // colección. No se le pone umbral (el gate del PRD §6 mide el listado sin
    // `q`, que es el que corre al abrir la pantalla), pero el número queda en
    // el log para poder compararlo con el volumen de producción.
    let search = harness
        .get("/api/contacts?q=pellido%2000042&limit=50")
        .await;
    println!(
        "GET /api/contacts?q=pellido 00042 sobre {VOLUME_ROWS} contactos: {:.1} ms (status {}, total {})",
        search.elapsed.as_secs_f64() * 1000.0,
        search.status,
        search.total()
    );
    assert_eq!(search.status, StatusCode::OK, "cuerpo: {}", search.raw);
    assert_eq!(search.total(), 1, "la coincidencia es a mitad de palabra");
}

/// Documento realista para el volumen: los campos que la lista y los filtros
/// tocan, con valores variados y un `updated_at` distinto por fila.
fn volume_contact(index: usize) -> Document {
    const STATUSES: [&str; 3] = ["active", "left", "do_not_contact"];
    const CITIES: [&str; 4] = ["Valencia", "Madrid", "Barcelona", "Sevilla"];
    const TAGS: [&str; 4] = ["operaciones", "compras", "inbound", "b2b"];

    let timestamp = 1_700_000_000_000_i64 - i64::try_from(index).unwrap_or(i64::MAX);
    let company = if index.is_multiple_of(5) {
        Bson::Null
    } else {
        Bson::String(format!("company-{}", index % 97))
    };

    doc! {
        "_id": Uuid::now_v7().to_string(),
        "first_name": format!("Nombre {index:05}"),
        "last_name": format!("Apellido {index:05}"),
        "full_name": format!("Nombre {index:05} Apellido {index:05}"),
        "email": format!("contacto-{index:05}@empresa-{:03}.example.es", index % 500),
        "email_raw": Bson::Null,
        "emails_secondary": [],
        "phone": format!("+34600{:06}", index % 1_000_000),
        "mobile": Bson::Null,
        "job_title": if index.is_multiple_of(2) { "Compras" } else { "Operaciones" },
        "company_id": company,
        "role_in_company": ROLES[index % ROLES.len()],
        "is_primary": index.is_multiple_of(11),
        "linkedin": Bson::Null,
        "locale": "es",
        "status": STATUSES[index % STATUSES.len()],
        "consent": Bson::Null,
        "tags": [TAGS[index % TAGS.len()]],
        "notes": format!("contacto de volumen en {}", CITIES[index % CITIES.len()]),
        "source": "csv",
        "external_ids": { "volumen": format!("v-{index}") },
        "owner_id": format!("user-{}", index % 7),
        "created_at": BsonDateTime::from_millis(timestamp),
        "updated_at": BsonDateTime::from_millis(timestamp),
        "deleted_at": Bson::Null,
        "created_by": "seed-volumen",
        "updated_by": "seed-volumen",
    }
}
