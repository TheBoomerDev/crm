//! Integration tests of `/api/imports/twenty/*` and `/api/imports/jobs/{id}`.
//!
//! Same rules as the rest of the suite: a real `mongo:7` container per test,
//! production indexes, real JWT issuer and the real `RequireAdmin` extractor.
//! Twenty is replaced by a local HTTP server that returns the **exact REST
//! envelope** (`{"data":{"companies":[…]}}`, cursor pageInfo) documented in
//! docs/IMPORTACION.md §4; no network leaves the machine.
//!
//! What is asserted:
//!
//! 1. every route is admin-only: anonymous → `401`, `member` → `403`,
//! 2. `status` reports configuration, reachability and the blocked `deals`
//!    entity with its reason,
//! 3. `preview` writes neither records nor jobs,
//! 4. `run` creates companies/contacts, links contacts to the imported company,
//!    leaves a `completed` job that `GET /jobs/{id}` returns,
//! 5. a second `run` is idempotent (`created=0`, `skipped=N`) and does not
//!    duplicate documents,
//! 6. `update_empty` fills only empty fields and preserves local notes/name.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router as AxumRouter};
use common::MongoContainer;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::business_lines::dto::CreateBusinessLine;
use crm::domain::business_lines::service::BusinessLineService;
use crm::domain::companies::CompanyService;
use crm::domain::companies::dto::CreateCompany;
use crm::domain::imports::imports_routes;
use crm::state::AppState;

const SECRET: &str = "imports-routes-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_imports_routes_test";
const TWENTY_TOKEN: &str = "twenty-test-token";

// ---------------------------------------------------------------------------
// Fake Twenty
// ---------------------------------------------------------------------------

async fn start_fake_twenty() -> String {
    let app: AxumRouter = Router::new()
        .route("/rest/companies", get(fake_companies))
        .route("/rest/people", get(fake_people))
        .route("/rest/opportunities", get(fake_opportunities))
        .route("/rest/tasks", get(fake_tasks))
        .route("/rest/notes", get(fake_notes))
        .route("/rest/timelineActivities", get(fake_timeline))
        .route("/rest/taskTargets", get(fake_task_targets))
        .route("/rest/noteTargets", get(fake_note_targets));

    serve(app).await
}

/// Variante que declara `totalCount: 3` pero devuelve 1 fila: el importador
/// debe abortar en vez de importar un subconjunto silencioso.
async fn start_fake_twenty_incomplete() -> String {
    let app: AxumRouter = Router::new()
        .route("/rest/companies", get(fake_companies_incomplete))
        .route("/rest/people", get(fake_people));

    serve(app).await
}

async fn serve(app: AxumRouter) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("puerto efímero para el Twenty falso");
    let addr = listener.local_addr().expect("dirección local");

    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("servir el Twenty falso");
    });

    format!("http://{addr}")
}

async fn fake_companies_incomplete() -> Json<Value> {
    Json(json!({
        "data": {"companies": [{"id": "t-co-1", "name": "Acme Iberia SL"}]},
        "totalCount": 3,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_companies() -> Json<Value> {
    Json(json!({
        "data": {
            "companies": [
                {
                    "id": "t-co-1",
                    "name": "Acme Iberia SL",
                    "domainName": {"primaryLinkUrl": "https://www.acme.es/contacto"},
                    "address": {
                        "addressStreet1": "Calle Mayor 1",
                        "addressCity": "Valencia",
                        "addressPostcode": "46001",
                        "addressCountry": "ES"
                    }
                },
                {
                    "id": "t-co-2",
                    "name": "Beta Norte",
                    "domainName": {"primaryLinkUrl": "beta.es"},
                    "address": {"addressCountry": "PT"}
                }
            ]
        },
        "totalCount": 2,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_opportunities() -> Json<Value> {
    Json(json!({
        "data": {
            "opportunities": [
                {
                    "id": "t-o-1",
                    "name": "Implantación de rutas",
                    "stage": "PROPOSAL",
                    "amount": {"amountMicros": 14500000000_i64, "currencyCode": "EUR"},
                    "closeDate": "2026-12-20T00:00:00.000Z",
                    "companyId": "t-co-1"
                },
                {
                    "id": "t-o-2",
                    "name": "Renovación de software",
                    "stage": "CUSTOMER",
                    "amount": {"amountMicros": 3200000000_i64, "currencyCode": "EUR"},
                    "closeDate": "2026-11-30",
                    "companyId": "t-co-2"
                },
                {
                    "id": "t-o-3",
                    "name": "Piloto en negociación",
                    "stage": "NEGOTIATION",
                    "companyId": "t-co-1"
                }
            ]
        },
        "totalCount": 3,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_people() -> Json<Value> {
    Json(json!({
        "data": {
            "people": [
                {
                    "id": "t-p-1",
                    "name": {"firstName": "Marta", "lastName": "Ruiz"},
                    "emails": {"primaryEmail": "Marta.Ruiz@Acme.ES"},
                    "phones": {
                        "primaryPhoneNumber": "600111222",
                        "primaryPhoneCallingCode": "+34"
                    },
                    "jobTitle": "COO",
                    "companyId": "t-co-1"
                },
                {
                    "id": "t-p-2",
                    "name": {"firstName": "Luis", "lastName": "Perez"},
                    "emails": {"primaryEmail": "luis@beta.es"},
                    "companyId": "t-co-2"
                }
            ]
        },
        "totalCount": 2,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

// ---------------------------------------------------------------------------
// Twenty: tareas, notas y timeline (actividades)
// ---------------------------------------------------------------------------

async fn fake_tasks() -> Json<Value> {
    Json(json!({
        "data": {
            "tasks": [
                {
                    "id": "t-t-1",
                    "title": "  Llamar a Marta ",
                    "bodyV2": {"markdown": "Pedir el certificado de empresa"},
                    "status": "TODO",
                    "dueAt": "2026-12-01T09:00:00.000Z"
                },
                {
                    "id": "t-t-2",
                    "title": "Sesión THOMIL",
                    "status": "DONE",
                    "dueAt": "2026-09-16T06:00:00.000Z"
                },
                {
                    "id": "t-t-3",
                    "title": "Tarea sin fecha",
                    "status": "TODO"
                },
                {
                    "id": "t-t-4",
                    "title": "Tarea de empresa ausente",
                    "status": "TODO",
                    "dueAt": "2026-12-02T09:00:00.000Z"
                },
                {
                    "id": "t-t-5",
                    "title": "Llamar a Luis",
                    "status": "TODO",
                    "dueAt": "2026-12-03T09:00:00.000Z"
                }
            ]
        },
        "totalCount": 5,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_task_targets() -> Json<Value> {
    Json(json!({
        "data": {
            "taskTargets": [
                {"id": "tt-1", "taskId": "t-t-1", "targetCompanyId": "t-co-1"},
                {"id": "tt-2", "taskId": "t-t-2", "targetCompanyId": "t-co-2"},
                {"id": "tt-3", "taskId": "t-t-3", "targetCompanyId": "t-co-1"},
                {"id": "tt-4", "taskId": "t-t-4", "targetCompanyId": "t-co-404"},
                {"id": "tt-5", "taskId": "t-t-5", "targetPersonId": "t-p-2"}
            ]
        },
        "totalCount": 5,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_notes() -> Json<Value> {
    Json(json!({
        "data": {
            "notes": [
                {
                    "id": "t-n-1",
                    "title": "Inbound DeCA digital",
                    "bodyV2": {"markdown": "Fernando pide cifra llave en mano"},
                    "createdAt": "2026-09-08T13:50:45.750Z"
                },
                {
                    "id": "t-n-2",
                    "title": "Llamada previa con Marta",
                    "bodyV2": {"markdown": "Prefiere mañanas"},
                    "createdAt": "2026-09-09T08:00:00.000Z"
                },
                {
                    "id": "t-n-3",
                    "title": "Nota suelta",
                    "bodyV2": {"markdown": "Sin destino en Twenty"},
                    "createdAt": "2026-09-10T08:00:00.000Z"
                },
                {
                    "id": "t-n-4",
                    "title": "Nota de empresa ausente",
                    "bodyV2": {"markdown": "Contexto huérfano"},
                    "createdAt": "2026-09-11T08:00:00.000Z"
                },
                {
                    "id": "t-n-5",
                    "title": "Nota sobre Luis",
                    "bodyV2": {"markdown": "Pidió no ser contactado, pero la nota es contexto"},
                    "createdAt": "2026-09-12T08:00:00.000Z"
                }
            ]
        },
        "totalCount": 5,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_note_targets() -> Json<Value> {
    Json(json!({
        "data": {
            "noteTargets": [
                {"id": "nt-1", "noteId": "t-n-1", "targetCompanyId": "t-co-1"},
                {"id": "nt-2", "noteId": "t-n-2", "targetPersonId": "t-p-1"},
                {"id": "nt-3", "noteId": "t-n-4", "targetCompanyId": "t-co-404"},
                {"id": "nt-4", "noteId": "t-n-5", "targetPersonId": "t-p-2"}
            ]
        },
        "totalCount": 4,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

async fn fake_timeline() -> Json<Value> {
    Json(json!({
        "data": {
            "timelineActivities": [
                {
                    "id": "t-tl-1",
                    "happensAt": "2024-03-01T10:00:00.000Z",
                    "timelineActivityTypeSnapshot": {
                        "name": "recordCreated",
                        "label": "was created by"
                    },
                    "linkedRecordCachedName": "Acme Iberia SL",
                    "targetCompanyId": "t-co-1"
                },
                {
                    "id": "t-tl-2",
                    "happensAt": "2024-04-02T11:00:00.000Z",
                    "timelineActivityTypeSnapshot": {
                        "name": "noteLinked",
                        "label": "note added"
                    },
                    "targetPersonId": "t-p-1"
                },
                {
                    "id": "t-tl-3",
                    "happensAt": "2024-05-03T12:00:00.000Z",
                    "timelineActivityTypeSnapshot": {
                        "name": "recordUpdated",
                        "label": "was updated by"
                    }
                },
                {
                    "id": "t-tl-4",
                    "happensAt": "2024-06-04T13:00:00.000Z",
                    "timelineActivityTypeSnapshot": {
                        "name": "noteLinked",
                        "label": "note added"
                    },
                    "targetNoteId": "t-n-1"
                }
            ]
        },
        "totalCount": 4,
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }))
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    _container: MongoContainer,
    db: Database,
    app: Router,
    admin: String,
    member: String,
}

impl Harness {
    async fn start() -> Self {
        Self::start_with(start_fake_twenty().await).await
    }

    async fn start_with(base_url: String) -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let connection = crm::db::mongo::connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            crm_twenty_base_url: Some(base_url),
            crm_twenty_api_key: Some(TWENTY_TOKEN.to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        let issuer = TokenIssuer::with_secret(SECRET).expect("issuer de test");
        let admin = seed_user(&connection.db, "admin", &issuer).await;
        let member = seed_user(&connection.db, "member", &issuer).await;

        let state = AppState::new(config, connection.db.clone());
        let app = Router::new()
            .nest("/api/imports", imports_routes())
            .with_state(state);

        Self {
            _container: container,
            db: connection.db,
            app,
            admin,
            member,
        }
    }

    async fn call(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Reply {
        send(&self.app, request(method, uri, token, body)).await
    }

    async fn count(&self, collection: &str) -> u64 {
        self.db
            .collection::<Document>(collection)
            .count_documents(doc! {})
            .await
            .expect("count_documents")
    }

    async fn company_by_domain(&self, domain: &str) -> Document {
        self.db
            .collection::<Document>("companies")
            .find_one(doc! { "domain": domain })
            .await
            .expect("find_one")
            .expect("la empresa importada debe existir")
    }

    /// Siembra una línea de negocio y devuelve su `_id`.
    async fn seed_line(&self, slug: &str, name: &str, active: bool) -> String {
        BusinessLineService::from_db(&self.db)
            .create(
                CreateBusinessLine {
                    name: name.to_owned(),
                    slug: Some(slug.to_owned()),
                    active: Some(active),
                    ..CreateBusinessLine::default()
                },
                "test-admin",
            )
            .await
            .expect("línea de negocio de test")
            .id
    }

    /// Oportunidad importada por su `external_ids.twenty`.
    async fn deal_by_external(&self, external: &str) -> Option<Document> {
        self.db
            .collection::<Document>("deals")
            .find_one(doc! { "external_ids.twenty": external })
            .await
            .expect("find_one de deals")
    }

    /// Actividad importada por su `external_ids.twenty`.
    async fn activity_by_external(&self, external: &str) -> Option<Document> {
        self.db
            .collection::<Document>("activities")
            .find_one(doc! { "external_ids.twenty": external })
            .await
            .expect("find_one de activities")
    }

    /// Cuántas actividades vivas hay de una naturaleza (`task`/`interaction`).
    async fn count_activities(&self, kind: &str) -> u64 {
        self.db
            .collection::<Document>("activities")
            .count_documents(doc! { "kind": kind, "deleted_at": Bson::Null })
            .await
            .expect("count_documents de activities")
    }

    /// Marca el contacto importado de un email como `do_not_contact`.
    async fn set_do_not_contact(&self, email: &str) {
        self.db
            .collection::<Document>("contacts")
            .update_one(
                doc! { "email": email },
                doc! { "$set": { "status": "do_not_contact" } },
            )
            .await
            .expect("update_one de contacts");
    }
}

async fn seed_user(db: &Database, role: &str, issuer: &TokenIssuer) -> String {
    let id = Uuid::now_v7().to_string();
    db.collection::<Document>("users")
        .insert_one(doc! {
            "_id": &id,
            "email": format!("{id}@example.com"),
            "name": role,
            "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
            "role": role,
            "locale": "es",
            "active": true,
            "must_change_password": false,
            "token_version": 0,
            "created_at": BsonDateTime::now(),
            "updated_at": BsonDateTime::now(),
        })
        .await
        .expect("insertar usuario de test");

    issuer.issue(&id, role, 0).expect("firmar el token de test")
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        builder = builder.header("cookie", format!("crm_access={token}"));
    }

    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };

    builder
        .body(body)
        .expect("la petición de test debe construirse")
}

async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router de test debe responder");

    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1_048_576)
        .await
        .expect("el cuerpo debe leerse");
    let raw = String::from_utf8_lossy(&bytes).into_owned();

    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        raw,
    }
}

#[derive(Debug)]
struct Reply {
    status: StatusCode,
    body: Value,
    raw: String,
}

impl Reply {
    fn code(&self) -> &str {
        self.body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn stats(&self, key: &str) -> u64 {
        self.body["stats"][key].as_u64().unwrap_or(u64::MAX)
    }

    fn entity(&self, name: &str) -> Option<&Value> {
        self.body["entities"]
            .as_array()?
            .iter()
            .find(|entity| entity["entity"] == name)
    }

    /// Códigos de incidencia, en el orden en que viajan en `issues`.
    fn issue_codes(&self) -> Vec<String> {
        self.body["issues"]
            .as_array()
            .map(|issues| {
                issues
                    .iter()
                    .filter_map(|issue| issue["code"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Incidencias de una fila concreta (`external_id`).
    fn issues_for(&self, external_id: &str) -> Vec<&Value> {
        self.body["issues"]
            .as_array()
            .map(|issues| {
                issues
                    .iter()
                    .filter(|issue| issue["external_id"] == external_id)
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn import_body(entities: &[&str], policy: &str) -> Value {
    json!({
        "entities": entities,
        "policy": policy,
        "limit_per_entity": 10
    })
}

/// Cuerpo con mapeo explícito de línea de negocio para `deals`.
fn deal_body(entities: &[&str], lines: Value, default: Option<&str>) -> Value {
    let mut body = import_body(entities, "skip");
    body["deal_business_lines"] = lines;
    if let Some(default) = default {
        body["deal_business_line_default"] = json!(default);
    }
    body
}

// ---------------------------------------------------------------------------
// Autorización
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_import_route_is_admin_only() {
    let harness = Harness::start().await;

    let anonymous = harness
        .call(Method::GET, "/api/imports/twenty/status", None, None)
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let member_status = harness
        .call(
            Method::GET,
            "/api/imports/twenty/status",
            Some(&harness.member),
            None,
        )
        .await;
    assert_eq!(member_status.status, StatusCode::FORBIDDEN);
    assert_eq!(member_status.code(), "forbidden");

    let member_preview = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.member),
            Some(import_body(&["companies"], "skip")),
        )
        .await;
    assert_eq!(member_preview.status, StatusCode::FORBIDDEN);

    let member_run = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.member),
            Some(import_body(&["companies"], "skip")),
        )
        .await;
    assert_eq!(member_run.status, StatusCode::FORBIDDEN);

    // La credencial de member no ha escrito nada.
    assert_eq!(harness.count("companies").await, 0);
    assert_eq!(harness.count("import_jobs").await, 0);
}

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn status_reports_reachability_and_blocks_deals() {
    let harness = Harness::start().await;

    let reply = harness
        .call(
            Method::GET,
            "/api/imports/twenty/status",
            Some(&harness.admin),
            None,
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body["source"], "twenty");
    assert_eq!(reply.body["configured"], true);
    assert_eq!(reply.body["connected"], true);
    assert_eq!(reply.body["entities"][0]["supported"], true);
    assert_eq!(reply.body["entities"][1]["supported"], true);

    let deals = reply
        .entity("deals")
        .expect("deals debe aparecer en el estado");
    assert_eq!(deals["supported"], false);
    assert_eq!(deals["code"], "deal_business_line_unmapped");
    assert!(
        deals["message"]
            .as_str()
            .unwrap_or_default()
            .contains("business_line_id")
    );

    // El host se publica; el token no aparece en ninguna parte del cuerpo.
    assert!(
        reply.body["base_url"]
            .as_str()
            .unwrap_or_default()
            .contains("127.0.0.1")
    );
    assert!(!reply.raw.contains(TWENTY_TOKEN));
}

// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

#[tokio::test]
async fn preview_matches_but_does_not_write() {
    let harness = Harness::start().await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(import_body(&["companies", "contacts", "deals"], "skip")),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body["dry_run"], true);
    assert_eq!(reply.body["id"], "preview", "preview no crea job");
    assert!(
        reply.body["created_by"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "el informe identifica a quién lo lanzó"
    );
    assert_eq!(reply.stats("created"), 4, "2 empresas + 2 contactos");
    assert_eq!(reply.stats("updated"), 0);
    assert_eq!(reply.stats("skipped"), 0);
    assert_eq!(reply.body["created_ids"].as_array().unwrap().len(), 0);

    let blocked = reply.body["blocked"].as_array().expect("blocked");
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0]["entity"], "deals");

    assert_eq!(harness.count("companies").await, 0);
    assert_eq!(harness.count("contacts").await, 0);
    assert_eq!(harness.count("import_jobs").await, 0);
}

#[tokio::test]
async fn a_run_with_only_deals_writes_nothing_and_reports_the_block() {
    let harness = Harness::start().await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["deals"], "skip")),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body["dry_run"], false);
    assert_eq!(reply.stats("created"), 0);
    assert_eq!(reply.body["blocked"][0]["entity"], "deals");
    assert_eq!(
        reply.body["issues"][0]["code"], "deal_business_line_unmapped",
        "el bloqueo también aparece como incidencia para la UI"
    );
    assert_eq!(harness.count("deals").await, 0);
    assert_eq!(
        harness.count("import_jobs").await,
        1,
        "el job sí queda registrado"
    );
}

// ---------------------------------------------------------------------------
// Run idempotente y job durable
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_imports_links_and_reimporting_is_idempotent() {
    let harness = Harness::start().await;

    let first = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies", "contacts"], "skip")),
        )
        .await;

    assert_eq!(first.status, StatusCode::OK, "{}", first.raw);
    assert_eq!(first.body["status"], "completed");
    assert_eq!(first.body["dry_run"], false);
    assert_eq!(first.stats("created"), 4);
    assert_eq!(first.stats("failed"), 0);
    let job_id = first.body["id"].as_str().expect("id del job").to_owned();
    assert_eq!(first.body["created_ids"].as_array().unwrap().len(), 4);

    // La empresa quedó normalizada (host, no URL) y con el id externo.
    let acme = harness.company_by_domain("acme.es").await;
    assert_eq!(acme.get_str("name").unwrap(), "Acme Iberia SL");
    assert!(
        acme.get_str("size").is_err(),
        "Twenty no tiene employees: no se inventa el tramo"
    );
    assert!(
        acme.get_str("industry").is_err(),
        "Twenty no tiene industry: no se inventa el sector"
    );
    let acme_id = acme.get_str("_id").unwrap().to_owned();
    assert_eq!(
        acme.get_document("external_ids")
            .unwrap()
            .get_str("twenty")
            .unwrap(),
        "t-co-1"
    );

    // El contacto se enlazó a la empresa creada en la misma ejecución.
    let contact = harness
        .db
        .collection::<Document>("contacts")
        .find_one(doc! { "email": "marta.ruiz@acme.es" })
        .await
        .expect("consulta")
        .expect("contacto importado");
    assert_eq!(contact.get_str("company_id").unwrap(), acme_id);
    assert_eq!(contact.get_str("phone").unwrap(), "+34600111222");
    assert_eq!(contact.get_str("source").unwrap(), "twenty");

    // El job es durable y se puede releer por id.
    let stored = harness
        .db
        .collection::<Document>("import_jobs")
        .find_one(doc! { "_id": &job_id })
        .await
        .expect("consulta")
        .expect("job persistido");
    assert_eq!(stored.get_str("status").unwrap(), "completed");
    assert!(stored.get_document("stats").is_ok());
    assert!(matches!(stored.get("finished_at"), Some(Bson::DateTime(_))));

    let fetched = harness
        .call(
            Method::GET,
            &format!("/api/imports/jobs/{job_id}"),
            Some(&harness.admin),
            None,
        )
        .await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.raw);
    assert_eq!(fetched.body["id"], job_id);
    assert_eq!(fetched.stats("created"), 4);
    assert!(
        !fetched.raw.contains("$date"),
        "la API no debe devolver Extended JSON"
    );

    // Segunda ejecución: todo se matchea y se salta; ni un documento nuevo.
    let second = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies", "contacts"], "skip")),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    assert_eq!(second.stats("created"), 0);
    assert_eq!(second.stats("updated"), 0);
    assert_eq!(second.stats("skipped"), 4);
    assert_eq!(second.body["created_ids"].as_array().unwrap().len(), 0);

    assert_eq!(harness.count("companies").await, 2);
    assert_eq!(harness.count("contacts").await, 2);
    assert_eq!(harness.count("import_jobs").await, 2);

    // El estado alimenta la tarjeta de la UI con el último job y sus contadores.
    let status = harness
        .call(
            Method::GET,
            "/api/imports/twenty/status",
            Some(&harness.admin),
            None,
        )
        .await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.raw);
    assert_eq!(status.body["connected"], true);
    assert_eq!(status.body["last_job"]["status"], "completed");
    assert_eq!(status.body["last_job"]["stats"]["skipped"], 4);
    assert!(status.body["last_job"]["id"].is_string());
}

// ---------------------------------------------------------------------------
// Política update_empty
// ---------------------------------------------------------------------------

#[tokio::test]
async fn update_empty_fills_gaps_and_preserves_local_data() {
    let harness = Harness::start().await;

    let local = CompanyService::from_db(&harness.db)
        .create(
            CreateCompany {
                name: "Acme (nombre local)".to_owned(),
                domain: Some("acme.es".to_owned()),
                notes: Some("nota local que no se toca".to_owned()),
                ..CreateCompany::default()
            },
            "local-user",
        )
        .await
        .expect("empresa local");

    let preview = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(import_body(&["companies"], "update_empty")),
        )
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.raw);
    assert_eq!(preview.stats("created"), 1, "Beta entra nueva");
    assert_eq!(preview.stats("updated"), 1, "Acme rellena huecos");
    assert_eq!(
        harness
            .company_by_domain("acme.es")
            .await
            .get_str("city")
            .ok(),
        None
    );

    let run = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies"], "update_empty")),
        )
        .await;
    assert_eq!(run.status, StatusCode::OK, "{}", run.raw);
    assert_eq!(run.stats("created"), 1);
    assert_eq!(run.stats("updated"), 1);

    let updated = harness
        .db
        .collection::<Document>("companies")
        .find_one(doc! { "_id": &local.id })
        .await
        .expect("consulta")
        .expect("la empresa local sigue existiendo");

    assert_eq!(updated.get_str("name").unwrap(), "Acme (nombre local)");
    assert_eq!(
        updated.get_str("notes").unwrap(),
        "nota local que no se toca"
    );
    assert_eq!(updated.get_str("city").unwrap(), "Valencia");
    assert!(updated.get_str("industry").is_err());
    assert_eq!(
        updated
            .get_document("external_ids")
            .unwrap()
            .get_str("twenty")
            .unwrap(),
        "t-co-1"
    );
    assert_eq!(harness.count("companies").await, 2);
}

// ---------------------------------------------------------------------------
// Validación del cuerpo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn invalid_requests_are_400_and_do_not_touch_the_source() {
    let harness = Harness::start().await;

    let unknown = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(import_body(&["invoices"], "skip")),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");

    let zero = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(json!({"entities": ["companies"], "policy": "skip", "limit_per_entity": 0})),
        )
        .await;
    assert_eq!(zero.status, StatusCode::BAD_REQUEST);

    let bad_policy = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(json!({"entities": ["companies"], "policy": "merge"})),
        )
        .await;
    assert_eq!(bad_policy.status, StatusCode::BAD_REQUEST);

    let unknown_job = harness
        .call(
            Method::GET,
            "/api/imports/jobs/does-not-exist",
            Some(&harness.admin),
            None,
        )
        .await;
    assert_eq!(unknown_job.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown_job.code(), "not_found");
}

// ---------------------------------------------------------------------------
// Completitud (totalCount)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_read_shorter_than_totalcount_aborts_and_writes_nothing() {
    let harness = Harness::start_with(start_fake_twenty_incomplete().await).await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(import_body(&["companies"], "skip")),
        )
        .await;

    assert_eq!(
        reply.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        reply.raw
    );
    assert_eq!(reply.code(), "service_unavailable");
    assert!(
        reply.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("incompleta"),
        "el error debe explicar la lectura incompleta: {}",
        reply.raw
    );
    assert_eq!(harness.count("companies").await, 0);
    assert_eq!(harness.count("import_jobs").await, 0);

    // `run` sí deja job, y debe quedar `failed` con el motivo (no `running`).
    let run = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies"], "skip")),
        )
        .await;
    assert_eq!(run.status, StatusCode::SERVICE_UNAVAILABLE, "{}", run.raw);
    assert_eq!(harness.count("companies").await, 0);

    let job = harness
        .db
        .collection::<Document>("import_jobs")
        .find_one(doc! {})
        .await
        .expect("consulta")
        .expect("job fallido persistido");
    assert_eq!(job.get_str("status").unwrap(), "failed");
    assert!(
        job.get_str("error")
            .unwrap_or_default()
            .contains("incompleta"),
        "el job debe guardar el motivo saneado"
    );
    assert!(matches!(job.get("finished_at"), Some(Bson::DateTime(_))));
}

// ---------------------------------------------------------------------------
// Deals con mapeo explícito de línea de negocio
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_deal_preview_counts_without_writing() {
    let harness = Harness::start().await;
    harness.seed_line("rutas", "Rutas", true).await;
    harness.seed_line("software", "Software", true).await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(deal_body(
                &["companies", "deals"],
                json!({"t-o-1": "rutas", "t-o-2": "software"}),
                None,
            )),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body["dry_run"], true);
    assert_eq!(reply.stats("created"), 4, "2 empresas + 2 oportunidades");
    assert_eq!(
        reply.stats("failed"),
        1,
        "t-o-3 no está en el mapa ni hay default: ninguna línea asignable"
    );
    assert_eq!(reply.stats("skipped"), 0);
    assert!(
        reply.body["blocked"].as_array().unwrap().is_empty(),
        "con mapeo, deals deja de estar bloqueada: {}",
        reply.raw
    );
    assert_eq!(
        reply.issue_codes(),
        vec!["deal_business_line_unmapped".to_owned()]
    );
    assert_eq!(reply.issues_for("t-o-3").len(), 1);
    assert_eq!(reply.body["created_ids"].as_array().unwrap().len(), 0);

    assert_eq!(harness.count("companies").await, 0);
    assert_eq!(harness.count("deals").await, 0);
    assert_eq!(harness.count("import_jobs").await, 0);
}

#[tokio::test]
async fn run_links_deals_to_the_imported_company_and_reimporting_skips() {
    let harness = Harness::start().await;
    let rutas = harness.seed_line("rutas", "Rutas", true).await;
    let software = harness.seed_line("software", "Software", true).await;

    let body = deal_body(
        &["companies", "deals"],
        json!({"t-o-1": "rutas", "t-o-2": "software", "t-o-3": "rutas"}),
        None,
    );

    let first = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(body.clone()),
        )
        .await;

    assert_eq!(first.status, StatusCode::OK, "{}", first.raw);
    assert_eq!(first.body["status"], "completed");
    assert_eq!(first.stats("created"), 4);
    assert_eq!(first.stats("failed"), 1, "t-o-3 tiene etapa desconocida");
    assert_eq!(
        first
            .issues_for("t-o-3")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("deal_stage_unmapped")),
        "una etapa sin equivalente es una incidencia de la fila, no un bloqueo"
    );
    assert_eq!(first.body["created_ids"].as_array().unwrap().len(), 4);
    assert!(first.body["blocked"].as_array().unwrap().is_empty());
    let job_id = first.body["id"].as_str().expect("id del job").to_owned();

    let acme = harness.company_by_domain("acme.es").await;
    let beta = harness.company_by_domain("beta.es").await;
    let acme_id = acme.get_str("_id").unwrap().to_owned();
    let beta_id = beta.get_str("_id").unwrap().to_owned();

    // PROPOSAL → proposal, enlazada a la empresa y línea correctas.
    let proposal = harness
        .deal_by_external("t-o-1")
        .await
        .expect("la oportunidad t-o-1 debe importarse");
    assert_eq!(proposal.get_str("title").unwrap(), "Implantación de rutas");
    assert_eq!(proposal.get_str("stage").unwrap(), "proposal");
    assert_eq!(proposal.get_str("company_id").unwrap(), acme_id);
    assert_eq!(proposal.get_str("business_line_id").unwrap(), rutas);
    assert_eq!(
        proposal.get_str("expected_close_date").unwrap(),
        "2026-12-20",
        "closeDate se reduce al día"
    );
    assert_eq!(proposal.get_str("currency").unwrap(), "EUR");
    assert_eq!(proposal.get_str("source").unwrap(), "twenty");
    match proposal.get("value") {
        Some(Bson::Decimal128(value)) => assert_eq!(value.to_string(), "14500.00"),
        other => panic!("value debe ser Decimal128, es {other:?}"),
    }

    // CUSTOMER → won: nace cerrada y con la otra línea.
    let won = harness
        .deal_by_external("t-o-2")
        .await
        .expect("la oportunidad t-o-2 debe importarse");
    assert_eq!(won.get_str("stage").unwrap(), "won");
    assert_eq!(won.get_str("company_id").unwrap(), beta_id);
    assert_eq!(won.get_str("business_line_id").unwrap(), software);
    assert!(
        matches!(won.get("closed_at"), Some(Bson::DateTime(_))),
        "won fija closed_at en el servicio"
    );

    assert!(
        harness.deal_by_external("t-o-3").await.is_none(),
        "una etapa desconocida no escribe nada"
    );

    // El job releído no reporta como bloqueada una entidad que sí se importó.
    let fetched = harness
        .call(
            Method::GET,
            &format!("/api/imports/jobs/{job_id}"),
            Some(&harness.admin),
            None,
        )
        .await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.raw);
    assert!(fetched.body["blocked"].as_array().unwrap().is_empty());

    // Segunda pasada: misma clave external_ids.twenty, ni un deal nuevo.
    let second = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(body),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    assert_eq!(second.stats("created"), 0);
    assert_eq!(second.stats("updated"), 0);
    assert_eq!(second.stats("skipped"), 4, "2 empresas + 2 oportunidades");
    assert_eq!(second.stats("failed"), 1);
    assert_eq!(second.body["created_ids"].as_array().unwrap().len(), 0);

    assert_eq!(harness.count("companies").await, 2);
    assert_eq!(harness.count("deals").await, 2);
    assert_eq!(harness.count("import_jobs").await, 2);
}

#[tokio::test]
async fn an_unknown_business_line_slug_is_a_row_issue_and_writes_no_deal() {
    let harness = Harness::start().await;
    harness.seed_line("rutas", "Rutas", true).await;
    harness.seed_line("software", "Software", true).await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(deal_body(
                &["companies", "deals"],
                json!({"t-o-1": "no-existe", "t-o-2": "software"}),
                None,
            )),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.stats("created"), 3, "2 empresas + t-o-2");
    assert_eq!(
        reply.stats("failed"),
        2,
        "slug inexistente + etapa sin mapa"
    );

    let issues = reply.issues_for("t-o-1");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["code"], "deal_business_line_unknown");
    assert!(
        issues[0]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("no-existe")
    );
    assert_eq!(
        reply
            .issues_for("t-o-3")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("deal_business_line_unmapped")),
        "sin entrada en el mapa y sin default no se inventa una línea"
    );

    assert!(harness.deal_by_external("t-o-1").await.is_none());
    assert_eq!(harness.count("deals").await, 1);
}

#[tokio::test]
async fn a_default_slug_covers_opportunities_missing_from_the_map() {
    let harness = Harness::start().await;
    let rutas = harness.seed_line("rutas", "Rutas", true).await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(deal_body(&["companies", "deals"], json!({}), Some("rutas"))),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.stats("created"), 4);
    assert_eq!(reply.stats("failed"), 1);

    for external in ["t-o-1", "t-o-2"] {
        let deal = harness
            .deal_by_external(external)
            .await
            .unwrap_or_else(|| panic!("{external} debe importarse con el slug por defecto"));
        assert_eq!(deal.get_str("business_line_id").unwrap(), rutas);
    }
    assert_eq!(harness.count("deals").await, 2);
}

#[tokio::test]
async fn deals_whose_company_is_not_imported_are_reported_not_written() {
    let harness = Harness::start().await;
    harness.seed_line("rutas", "Rutas", true).await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(deal_body(
                &["deals"],
                json!({"t-o-1": "rutas", "t-o-2": "rutas", "t-o-3": "rutas"}),
                None,
            )),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.stats("created"), 0);
    assert_eq!(reply.stats("failed"), 3, "ninguna empresa está importada");
    assert!(
        reply
            .issue_codes()
            .iter()
            .all(|code| code == "deal_company_unresolved"),
        "todas las filas fallan por empresa: {:?}",
        reply.issue_codes()
    );
    assert_eq!(harness.count("deals").await, 0);
    assert_eq!(harness.count("companies").await, 0);
}

// ---------------------------------------------------------------------------
// Tareas, notas y timeline como actividades
// ---------------------------------------------------------------------------

#[tokio::test]
async fn preview_of_activities_writes_nothing() {
    let harness = Harness::start().await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/preview",
            Some(&harness.admin),
            Some(import_body(
                &["companies", "contacts", "tasks", "notes", "timeline"],
                "skip",
            )),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body["dry_run"], true);
    assert_eq!(
        reply.stats("created"),
        16,
        "2 empresas + 2 contactos + 3 tareas + 5 notas + 4 eventos (el cuarto entra huérfano)"
    );
    assert_eq!(reply.stats("failed"), 2);
    assert_eq!(
        reply.issue_codes(),
        vec![
            "task_due_at_missing".to_owned(),
            "task_company_unresolved".to_owned(),
            "note_company_unresolved".to_owned(),
            "timeline_target_unresolved".to_owned()
        ]
    );

    assert_eq!(harness.count("activities").await, 0);
    assert_eq!(harness.count("companies").await, 0);
    assert_eq!(harness.count("contacts").await, 0);
    assert_eq!(harness.count("import_jobs").await, 0);
}

#[tokio::test]
async fn run_imports_tasks_notes_and_timeline_as_activities_idempotently() {
    let harness = Harness::start().await;

    let body = import_body(
        &["companies", "contacts", "tasks", "notes", "timeline"],
        "skip",
    );
    let first = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(body.clone()),
        )
        .await;

    assert_eq!(first.status, StatusCode::OK, "{}", first.raw);
    assert_eq!(first.body["status"], "completed");
    assert_eq!(first.stats("created"), 16);
    assert_eq!(first.stats("skipped"), 0);
    assert_eq!(
        first.stats("failed"),
        2,
        "t-t-3 sin fecha y t-t-4 sin empresa; t-tl-3 entra huérfano"
    );

    let acme = harness.company_by_domain("acme.es").await;
    let acme_id = acme.get_str("_id").unwrap().to_owned();
    let marta = harness
        .db
        .collection::<Document>("contacts")
        .find_one(doc! { "email": "marta.ruiz@acme.es" })
        .await
        .expect("consulta")
        .expect("contacto de Marta");
    let marta_id = marta.get_str("_id").unwrap().to_owned();

    // Tarea abierta: nace `open`, con due_at, sin occurred_at y con su empresa.
    let open = harness
        .activity_by_external("t-t-1")
        .await
        .expect("la tarea t-t-1 debe importarse");
    assert_eq!(open.get_str("kind").unwrap(), "task");
    assert_eq!(open.get_str("type").unwrap(), "other");
    assert_eq!(open.get_str("status").unwrap(), "open");
    assert_eq!(open.get_str("title").unwrap(), "Llamar a Marta");
    assert_eq!(open.get_str("company_id").unwrap(), acme_id);
    assert!(matches!(open.get("due_at"), Some(Bson::DateTime(_))));
    assert_eq!(
        open.get("occurred_at"),
        Some(&Bson::Null),
        "una tarea no ha ocurrido"
    );

    // Tarea completada en Twenty: llega `done`.
    let done = harness
        .activity_by_external("t-t-2")
        .await
        .expect("la tarea t-t-2 debe importarse");
    assert_eq!(done.get_str("status").unwrap(), "done");

    // Fila sin dueAt: incidencia y ni un documento.
    let missing_due = first
        .issues_for("t-t-3")
        .iter()
        .map(|issue| issue["code"].clone())
        .collect::<Vec<_>>();
    assert_eq!(missing_due, vec![json!("task_due_at_missing")]);
    assert!(harness.activity_by_external("t-t-3").await.is_none());

    // Fila con empresa no importada: incidencia y ni un documento.
    assert_eq!(
        first
            .issues_for("t-t-4")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("task_company_unresolved"))
    );
    assert!(harness.activity_by_external("t-t-4").await.is_none());

    // Nota: interacción `type=note`, fechada por su creación y ligada a empresa.
    let note = harness
        .activity_by_external("t-n-1")
        .await
        .expect("la nota t-n-1 debe importarse");
    assert_eq!(note.get_str("kind").unwrap(), "interaction");
    assert_eq!(
        note.get_str("type").unwrap(),
        "note",
        "ActivityType::Note ya existía: no se inventa un tipo"
    );
    assert_eq!(note.get_str("status").unwrap(), "done");
    assert_eq!(note.get_str("company_id").unwrap(), acme_id);
    assert!(matches!(note.get("occurred_at"), Some(Bson::DateTime(_))));
    assert_eq!(note.get("due_at"), Some(&Bson::Null));

    // Una nota de empresa ausente entra como contexto, con aviso (no se pierde).
    let orphan_note = harness
        .activity_by_external("t-n-4")
        .await
        .expect("la nota t-n-4 entra sin empresa");
    assert!(orphan_note.get_str("company_id").is_err());

    // Nota ligada a una persona: resuelve empresa y contacto del CRM.
    let person_note = harness
        .activity_by_external("t-n-2")
        .await
        .expect("la nota t-n-2 debe importarse");
    assert_eq!(person_note.get_str("company_id").unwrap(), acme_id);
    assert_eq!(
        person_note.get_array("contact_ids").unwrap()[0]
            .as_str()
            .unwrap(),
        marta_id
    );

    // Timeline: interacción histórica, con la fecha del evento, nunca hoy.
    let timeline = harness
        .activity_by_external("t-tl-1")
        .await
        .expect("el evento t-tl-1 debe importarse");
    assert_eq!(timeline.get_str("kind").unwrap(), "interaction");
    assert_eq!(timeline.get_str("type").unwrap(), "other");
    assert_eq!(timeline.get_str("title").unwrap(), "was created by");
    assert_eq!(timeline.get_str("company_id").unwrap(), acme_id);
    let occurred = timeline.get_datetime("occurred_at").unwrap();
    assert!(
        occurred.timestamp_millis() < BsonDateTime::now().timestamp_millis(),
        "el histórico no puede caer en la agenda de hoy"
    );
    let summary = timeline.get_str("summary").unwrap();
    assert!(summary.contains("recordCreated"));
    assert!(summary.contains("Acme Iberia SL"));
    assert_eq!(timeline.get("due_at"), Some(&Bson::Null));

    // Evento sin destino importable: entra huérfano, con aviso y sin empresa.
    assert_eq!(
        first
            .issues_for("t-tl-3")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("timeline_target_unresolved"))
    );
    let huerfano = harness
        .activity_by_external("t-tl-3")
        .await
        .expect("el histórico no se tira aunque no tenga destino");
    assert_eq!(huerfano.get("company_id"), Some(&Bson::Null));

    // Timeline no crea tareas: las únicas `kind=task` son las 3 tareas de Twenty.
    assert_eq!(harness.count_activities("task").await, 3);
    assert_eq!(harness.count_activities("interaction").await, 9);

    // Segunda pasada: todo se matchea por external_ids.twenty; ni un duplicado.
    let second = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(body),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    assert_eq!(second.stats("created"), 0);
    assert_eq!(second.stats("updated"), 0);
    assert_eq!(
        second.stats("skipped"),
        16,
        "4 empresas/contactos + 12 actividades ya importadas (incluida la huérfana)"
    );
    assert_eq!(second.stats("failed"), 2);

    assert_eq!(harness.count("activities").await, 12);
    assert_eq!(harness.count("import_jobs").await, 2);
}

#[tokio::test]
async fn do_not_contact_blocks_new_tasks_but_not_past_interactions() {
    let harness = Harness::start().await;

    let seed = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies", "contacts"], "skip")),
        )
        .await;
    assert_eq!(seed.status, StatusCode::OK, "{}", seed.raw);
    harness.set_do_not_contact("luis@beta.es").await;

    let reply = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["tasks", "notes"], "skip")),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.stats("created"), 7, "2 tareas + 5 notas");
    assert_eq!(reply.stats("failed"), 3);

    // La tarea nueva sobre Luis la frena la puerta existente del servicio.
    assert_eq!(
        reply
            .issues_for("t-t-5")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("do_not_contact"))
    );
    assert!(harness.activity_by_external("t-t-5").await.is_none());
    assert_eq!(harness.count_activities("task").await, 2);

    // La nota sobre Luis es contexto pasado: sí se registra.
    let note = harness
        .activity_by_external("t-n-5")
        .await
        .expect("la nota sobre un contacto bloqueado sigue siendo histórico");
    assert_eq!(note.get_str("kind").unwrap(), "interaction");
    assert_eq!(note.get_str("type").unwrap(), "note");
}

#[tokio::test]
async fn activities_can_be_requested_one_entity_at_a_time() {
    let harness = Harness::start().await;

    let seed = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["companies", "contacts"], "skip")),
        )
        .await;
    assert_eq!(seed.status, StatusCode::OK, "{}", seed.raw);

    let tasks = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["tasks"], "skip")),
        )
        .await;
    assert_eq!(tasks.status, StatusCode::OK, "{}", tasks.raw);
    assert_eq!(tasks.stats("created"), 3);
    assert_eq!(tasks.stats("failed"), 2);

    let notes = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["notes"], "skip")),
        )
        .await;
    assert_eq!(notes.status, StatusCode::OK, "{}", notes.raw);
    assert_eq!(notes.stats("created"), 5);
    assert_eq!(notes.stats("failed"), 0);

    let timeline = harness
        .call(
            Method::POST,
            "/api/imports/twenty/run",
            Some(&harness.admin),
            Some(import_body(&["timeline"], "skip")),
        )
        .await;
    assert_eq!(timeline.status, StatusCode::OK, "{}", timeline.raw);
    assert_eq!(timeline.stats("created"), 4, "los 4 eventos, uno huérfano");
    assert_eq!(timeline.stats("failed"), 0);
    assert_eq!(
        timeline
            .issues_for("t-tl-3")
            .first()
            .map(|issue| issue["code"].clone()),
        Some(json!("timeline_target_unresolved"))
    );

    assert_eq!(harness.count_activities("task").await, 3);
    assert_eq!(harness.count_activities("interaction").await, 9);
    assert_eq!(harness.count("import_jobs").await, 4);
}
