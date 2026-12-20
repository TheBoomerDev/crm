//! Integration tests for the `deals` HTTP routes, against a **real** MongoDB 7
//! and the **production** router (`crm::router::build`), not a subrouter mounted
//! by hand.
//!
//! Each test starts its own `mongo:7` container through [`common::MongoContainer`]
//! (ephemeral port, removed on `Drop`), applies the production indexes, creates a
//! real `users` document and signs a real access token, so `AuthUser` runs its
//! production code path. Requests carry the same `Host`, `Origin` and
//! `crm_access` cookie a browser sends, so the CSRF guard and the `/api`
//! middleware stack are part of the test.
//!
//! Covered here (API.md §Oportunidades y pipeline, PLAN_FASES F5):
//!
//! 1. `401` without a session on every verb, including `/api/pipeline`;
//! 2. `POST /api/deals` defaults (`new`, 20 %, `EUR`), `Location` and
//!    `Decimal128` storage verified in the raw BSON;
//! 3. `400` for a missing/unknown field and `422` for an unknown company, a
//!    `lost` without reason or a malformed value;
//! 4. `PATCH` moving the stage writes `stage_changed` with `from`/`to`;
//! 5. `close won` sets `closed_at` and a second close is `422`; reopening via
//!    `PATCH` clears it and the `lost_reason`;
//! 6. `close lost` without reason is `422`; with reason it stores it;
//! 7. list filters, keyset pagination and `invalid_sort`/`invalid_cursor`;
//! 8. `GET /:id` returns `{deal, activities, stage_history}`;
//! 9. `/api/pipeline` returns six columns, totals per currency that match a
//!    scripted sum, `company`/`business_line`/`next_action` and filters.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::MongoContainer;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::business_lines::{BusinessLineService, CreateBusinessLine};
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::{ContactService, CreateContact};
use crm::domain::deals::{DealService, EventRepo};
use crm::router;
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "deals-routes-test-secret-0123456789abcd";
const DATABASE: &str = "crm_deals_routes_test";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Container, database, authenticated user, token and the real router.
struct Harness {
    _container: MongoContainer,
    db: Database,
    user_id: String,
    token: String,
    app: Router,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let connection = crm::db::mongo::connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        let user_id = Uuid::now_v7().to_string();
        connection
            .db
            .collection::<Document>("users")
            .insert_one(doc! {
                "_id": &user_id,
                "email": format!("{user_id}@example.com"),
                "name": "Deals Test",
                "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
                "role": "admin",
                "locale": "es",
                "active": true,
                "must_change_password": false,
                "token_version": 1,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            })
            .await
            .expect("insertar el usuario de test");

        let token = TokenIssuer::with_secret(SECRET)
            .expect("issuer de test")
            .issue(&user_id, "admin", 1)
            .expect("firmar el token de test");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        let app = router::build(AppState::new(config, connection.db.clone()));

        Self {
            _container: container,
            db: connection.db,
            user_id,
            token,
            app,
        }
    }

    /// Request con sesión, como la manda el navegador.
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> Reply {
        self.send(request(method, uri, Some(&self.token), body))
            .await
    }

    /// Request sin credenciales.
    #[allow(dead_code)]
    async fn anonymous(&self, method: Method, uri: &str) -> Reply {
        self.send(request(method, uri, None, None)).await
    }

    async fn send(&self, request: Request<Body>) -> Reply {
        let response = self
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("el router debe responder");

        let status = response.status();
        let header_of = |name: header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header_of(header::CONTENT_TYPE).unwrap_or_default();
        let location = header_of(header::LOCATION);
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1_048_576)
            .await
            .expect("el cuerpo debe leerse");

        Reply {
            status,
            content_type,
            location,
            body: serde_json::from_slice(&bytes).ok(),
        }
    }

    fn deals(&self) -> DealService {
        DealService::from_db(&self.db)
    }

    /// Documento crudo de un deal, para comprobar tipos BSON.
    async fn raw_deal(&self, id: &str) -> Document {
        self.db
            .collection::<Document>("deals")
            .find_one(doc! { "_id": id })
            .await
            .expect("leer el deal")
            .expect("el deal debe existir en Mongo")
    }

    async fn events(&self, id: &str) -> Vec<crm::domain::activities::Event> {
        EventRepo::new(&self.db)
            .list_for("deal", id)
            .await
            .expect("leer los eventos")
    }

    async fn line(&self, name: &str) -> String {
        BusinessLineService::from_db(&self.db)
            .create(
                CreateBusinessLine {
                    name: name.to_owned(),
                    ..Default::default()
                },
                &self.user_id,
            )
            .await
            .expect("crear línea de negocio")
            .id
    }

    async fn company(&self, name: &str) -> String {
        CompanyService::from_db(&self.db)
            .create(
                CreateCompany {
                    name: name.to_owned(),
                    ..Default::default()
                },
                &self.user_id,
            )
            .await
            .expect("crear empresa")
            .id
    }

    async fn contact(&self, first_name: &str, company_id: &str) -> String {
        ContactService::from_db(&self.db)
            .create(
                CreateContact {
                    first_name: first_name.to_owned(),
                    last_name: "Ruiz".to_owned(),
                    email: Some(format!("{first_name}-{}@acme.es", Uuid::now_v7())),
                    company_id: Some(company_id.to_owned()),
                    ..Default::default()
                },
                &self.user_id,
            )
            .await
            .expect("crear contacto")
            .id
    }

    /// Alta mínima de un deal por la API; devuelve la respuesta completa.
    async fn post_deal(&self, title: &str, company_id: &str, line_id: &str) -> Reply {
        self.call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": title,
                "company_id": company_id,
                "business_line_id": line_id,
            })),
        )
        .await
    }

    /// Alta de un deal y su id, exigiendo `201`.
    async fn create_deal(&self, title: &str, company_id: &str, line_id: &str) -> String {
        let created = self.post_deal(title, company_id, line_id).await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "POST de deal: {:?}",
            created.body
        );
        created.id()
    }
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        builder = builder
            .header(header::HOST, "127.0.0.1:8090")
            .header(header::ORIGIN, "http://127.0.0.1:8090")
            .header("cookie", format!("crm_access={token}"));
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

/// Reply of one request: status, headers we assert and the JSON body (if any).
#[derive(Debug)]
struct Reply {
    status: StatusCode,
    content_type: String,
    location: Option<String>,
    body: Option<Value>,
}

impl Reply {
    fn code(&self) -> &str {
        self.json()
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn json(&self) -> &Value {
        self.body.as_ref().expect("la respuesta debe ser JSON")
    }

    fn id(&self) -> String {
        self.json()
            .get("id")
            .and_then(Value::as_str)
            .expect("la respuesta debe traer id")
            .to_owned()
    }

    fn is_json(&self) -> bool {
        self.content_type.starts_with("application/json")
    }

    fn contains_extended_json(&self) -> bool {
        self.body
            .as_ref()
            .map(|body| {
                serde_json::to_string(body)
                    .unwrap_or_default()
                    .contains("$date")
            })
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// 1. Sin sesión
// ---------------------------------------------------------------------------

#[tokio::test]
async fn anonymous_requests_are_401_json_on_every_verb() {
    let harness = Harness::start().await;
    let id = Uuid::now_v7().to_string();

    for (method, uri, body) in [
        (Method::GET, "/api/deals".to_owned(), None),
        (
            Method::POST,
            "/api/deals".to_owned(),
            Some(json!({"title": "x", "company_id": "c", "business_line_id": "l"})),
        ),
        (Method::GET, format!("/api/deals/{id}"), None),
        (
            Method::PATCH,
            format!("/api/deals/{id}"),
            Some(json!({"title": "x"})),
        ),
        (
            Method::POST,
            format!("/api/deals/{id}/close"),
            Some(json!({"result": "won"})),
        ),
        (Method::GET, "/api/pipeline".to_owned(), None),
    ] {
        let reply = harness.send(request(method, &uri, None, body)).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "uri={uri}");
        assert!(reply.is_json(), "uri={uri} debe ser JSON");
        assert_eq!(reply.code(), "unauthenticated", "uri={uri}");
    }
}

// ---------------------------------------------------------------------------
// 2. Alta y persistencia
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_applies_defaults_and_stores_decimal128() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;

    let created = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "  Implantación   rutas Valencia ",
                "company_id": company,
                "business_line_id": line,
                "value": "14500.00",
                "expected_close_date": "2026-12-20",
                "source": "referral",
            })),
        )
        .await;

    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/deals/{}", created.id()).as_str())
    );
    assert!(!created.contains_extended_json(), "sin Extended JSON");

    let json = created.json();
    assert_eq!(json["title"], "Implantación rutas Valencia");
    assert_eq!(json["stage"], "new");
    assert_eq!(json["probability"], 20, "probabilidad sugerida por etapa");
    assert_eq!(json["currency"], "EUR");
    assert_eq!(json["value"], "14500.00");
    assert_eq!(json["expected_close_date"], "2026-12-20");
    assert_eq!(json["company"]["name"], "Acme", "la fila trae la empresa");
    assert_eq!(json["business_line"]["name"], "Rutas");
    assert!(json["closed_at"].is_null());
    assert!(json["lost_reason"].is_null());

    let raw = harness.raw_deal(json["id"].as_str().expect("id")).await;
    assert!(
        matches!(raw.get("value"), Some(Bson::Decimal128(_))),
        "value debe guardarse como Decimal128, no como double: {:?}",
        raw.get("value")
    );
    let raw_value = match raw.get("value") {
        Some(Bson::Decimal128(value)) => value.to_string(),
        other => panic!("value debe ser Decimal128 en BSON: {other:?}"),
    };
    assert_eq!(raw_value, "14500.00");
    assert_eq!(raw.get_str("currency"), Ok("EUR"));
    assert_eq!(raw.get_str("stage"), Ok("new"));
}

// ---------------------------------------------------------------------------
// 3. Validación de entrada y referencias
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_rejects_bad_shapes_unknown_references_and_lost_without_reason() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;

    // Falta `title`: error de forma.
    let missing = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({"company_id": company, "business_line_id": line})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.code(), "validation_failed");

    // Campo desconocido: no se ignora.
    let unknown = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "x",
                "company_id": company,
                "business_line_id": line,
                "amount": "10",
            })),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");

    // Valor no decimal.
    let bad_value = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "x",
                "company_id": company,
                "business_line_id": line,
                "value": "14,50",
            })),
        )
        .await;
    assert_eq!(bad_value.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_value.code(), "validation_failed");

    // Empresa inexistente: invariante de referencia.
    let ghost_company = harness
        .post_deal("x", &Uuid::now_v7().to_string(), &line)
        .await;
    assert_eq!(ghost_company.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(ghost_company.code(), "rule_violation");

    // Línea inexistente.
    let ghost_line = harness
        .post_deal("x", &company, &Uuid::now_v7().to_string())
        .await;
    assert_eq!(ghost_line.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(ghost_line.code(), "rule_violation");

    // Nace perdida sin motivo.
    let lost = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "x",
                "company_id": company,
                "business_line_id": line,
                "stage": "lost",
            })),
        )
        .await;
    assert_eq!(lost.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(lost.code(), "rule_violation");
    assert!(
        lost.json()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("lost_reason")
    );

    // Fecha imposible.
    let bad_date = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "x",
                "company_id": company,
                "business_line_id": line,
                "expected_close_date": "2026-02-30",
            })),
        )
        .await;
    assert_eq!(bad_date.status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// 4. PATCH de etapa
// ---------------------------------------------------------------------------

#[tokio::test]
async fn patching_the_stage_writes_a_stage_changed_event() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;

    let created = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Implantación rutas",
                "company_id": company,
                "business_line_id": line,
                "stage": "qualified",
                "value": "14500.00",
            })),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(created.json()["probability"], 60, "sugerida para qualified");
    let id = created.id();

    let patched = harness
        .call(
            Method::PATCH,
            &format!("/api/deals/{id}"),
            Some(json!({"stage": "proposal", "note": "Enviada por email"})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    assert_eq!(patched.json()["stage"], "proposal");
    assert_eq!(
        patched.json()["probability"],
        80,
        "adopta la de la etapa nueva"
    );

    let events = harness.events(&id).await;
    assert_eq!(events.len(), 2, "created + stage_changed");
    let changed = &events[1];
    assert_eq!(changed.action, "stage_changed");
    assert_eq!(changed.from.as_deref(), Some("qualified"));
    assert_eq!(changed.to.as_deref(), Some("proposal"));
    assert_eq!(
        changed
            .meta
            .as_ref()
            .and_then(|meta| meta.get_str("note").ok()),
        Some("Enviada por email")
    );

    // Un PATCH vacío y un campo desconocido son 400.
    for body in [
        json!({}),
        json!({"deleted_at": "2026-01-01"}),
        json!({"note": "solo"}),
    ] {
        let reply = harness
            .call(Method::PATCH, &format!("/api/deals/{id}"), Some(body))
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{:?}", reply.body);
        assert_eq!(reply.code(), "validation_failed");
    }

    // Una probabilidad explícita no se pisa.
    let explicit = harness
        .call(
            Method::PATCH,
            &format!("/api/deals/{id}"),
            Some(json!({"stage": "won", "probability": 90})),
        )
        .await;
    assert_eq!(explicit.status, StatusCode::OK, "{:?}", explicit.body);
    assert_eq!(explicit.json()["probability"], 90);
    assert!(explicit.json()["closed_at"].is_string(), "won cierra");
}

// ---------------------------------------------------------------------------
// 5. Cierre ganado y reapertura
// ---------------------------------------------------------------------------

#[tokio::test]
async fn closing_won_sets_closed_at_and_reopening_clears_it() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;
    let id = harness
        .create_deal("Implantación rutas", &company, &line)
        .await;

    let won = harness
        .call(
            Method::POST,
            &format!("/api/deals/{id}/close"),
            Some(json!({"result": "won"})),
        )
        .await;
    assert_eq!(won.status, StatusCode::OK, "{:?}", won.body);
    assert_eq!(won.json()["stage"], "won");
    assert_eq!(won.json()["probability"], 100);
    let closed_at = won.json()["closed_at"]
        .as_str()
        .expect("won fija closed_at")
        .to_owned();

    // Cerrar dos veces no es un cierre: es un error.
    let again = harness
        .call(
            Method::POST,
            &format!("/api/deals/{id}/close"),
            Some(json!({"result": "won"})),
        )
        .await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(again.code(), "rule_violation");

    // Reabrir limpia closed_at y deja la probabilidad de la etapa nueva.
    let reopened = harness
        .call(
            Method::PATCH,
            &format!("/api/deals/{id}"),
            Some(json!({"stage": "contacted"})),
        )
        .await;
    assert_eq!(reopened.status, StatusCode::OK, "{:?}", reopened.body);
    assert!(reopened.json()["closed_at"].is_null());
    assert_eq!(reopened.json()["probability"], 40);
    assert_ne!(reopened.json()["updated_at"], json!(closed_at));

    let detail = harness
        .call(Method::GET, &format!("/api/deals/{id}"), None)
        .await;
    assert_eq!(detail.status, StatusCode::OK);
    let history = detail.json()["stage_history"]
        .as_array()
        .expect("stage_history es un array");
    assert_eq!(history.len(), 2, "won y reapertura");
    assert_eq!(history[0]["to"], "won");
    assert_eq!(history[1]["from"], "won");
    assert_eq!(history[1]["to"], "contacted");
}

// ---------------------------------------------------------------------------
// 6. Cierre perdido
// ---------------------------------------------------------------------------

#[tokio::test]
async fn closing_lost_requires_and_stores_the_reason() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;
    let id = harness
        .create_deal("Implantación rutas", &company, &line)
        .await;

    let no_reason = harness
        .call(
            Method::POST,
            &format!("/api/deals/{id}/close"),
            Some(json!({"result": "lost"})),
        )
        .await;
    assert_eq!(no_reason.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(no_reason.code(), "rule_violation");
    assert!(
        no_reason.json()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("lost_reason")
    );

    let lost = harness
        .call(
            Method::POST,
            &format!("/api/deals/{id}/close"),
            Some(json!({"result": "lost", "lost_reason": "Sin presupuesto"})),
        )
        .await;
    assert_eq!(lost.status, StatusCode::OK, "{:?}", lost.body);
    assert_eq!(lost.json()["stage"], "lost");
    assert_eq!(lost.json()["lost_reason"], "Sin presupuesto");
    assert_eq!(lost.json()["probability"], 0);
    assert!(lost.json()["closed_at"].is_string());

    // Reabrir desde `lost` también limpia el motivo.
    let reopened = harness
        .call(
            Method::PATCH,
            &format!("/api/deals/{id}"),
            Some(json!({"stage": "qualified"})),
        )
        .await;
    assert_eq!(reopened.status, StatusCode::OK, "{:?}", reopened.body);
    assert!(reopened.json()["lost_reason"].is_null());
    assert!(reopened.json()["closed_at"].is_null());
}

// ---------------------------------------------------------------------------
// 7. Listado, filtros y paginación keyset
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_filters_and_paginates_with_a_keyset_cursor() {
    let harness = Harness::start().await;
    let rutas = harness.line("Rutas").await;
    let software = harness.line("Software").await;
    let acme = harness.company("Acme").await;
    let beta = harness.company("Beta").await;

    let first = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Rutas Valencia",
                "company_id": acme,
                "business_line_id": rutas,
                "stage": "qualified",
                "value": "1000.00",
            })),
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    let second = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Software Madrid",
                "company_id": beta,
                "business_line_id": software,
                "value": "2000.00",
            })),
        )
        .await;
    assert_eq!(second.status, StatusCode::CREATED, "{:?}", second.body);
    let third = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Rutas Galicia",
                "company_id": acme,
                "business_line_id": rutas,
                "stage": "proposal",
            })),
        )
        .await;
    assert_eq!(third.status, StatusCode::CREATED, "{:?}", third.body);

    let qualified = harness
        .call(Method::GET, "/api/deals?stage=qualified", None)
        .await;
    assert_eq!(qualified.status, StatusCode::OK);
    assert_eq!(qualified.json()["total"], 1);
    assert_eq!(qualified.json()["items"][0]["title"], "Rutas Valencia");

    let by_line = harness
        .call(
            Method::GET,
            &format!("/api/deals?business_line_id={rutas}"),
            None,
        )
        .await;
    assert_eq!(by_line.json()["total"], 2);

    let search = harness
        .call(Method::GET, "/api/deals?q=galicia", None)
        .await;
    assert_eq!(search.json()["total"], 1);
    assert_eq!(search.json()["items"][0]["title"], "Rutas Galicia");

    // Keyset: página de uno, luego el siguiente sin repetir el primero.
    let page = harness.call(Method::GET, "/api/deals?limit=1", None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.json()["total"], 3);
    assert_eq!(page.json()["items"].as_array().map(Vec::len), Some(1));
    let cursor = page.json()["next_cursor"]
        .as_str()
        .expect("hay página siguiente")
        .to_owned();

    let next = harness
        .call(
            Method::GET,
            &format!("/api/deals?limit=1&cursor={cursor}"),
            None,
        )
        .await;
    assert_eq!(next.status, StatusCode::OK, "{:?}", next.body);
    assert_eq!(next.json()["items"].as_array().map(Vec::len), Some(1));
    assert_ne!(
        next.json()["items"][0]["id"],
        page.json()["items"][0]["id"],
        "el cursor no repite la fila anterior"
    );

    // Errores de paginación/orden.
    let bad_sort = harness
        .call(Method::GET, "/api/deals?sort=value", None)
        .await;
    assert_eq!(bad_sort.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_sort.code(), "invalid_sort");

    let bad_cursor = harness
        .call(Method::GET, "/api/deals?cursor=no-es-un-cursor", None)
        .await;
    assert_eq!(bad_cursor.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_cursor.code(), "invalid_cursor");

    let zero = harness.call(Method::GET, "/api/deals?limit=0", None).await;
    assert_eq!(zero.status, StatusCode::BAD_REQUEST);
    assert_eq!(zero.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// 8. Ficha
// ---------------------------------------------------------------------------

#[tokio::test]
async fn detail_returns_the_deal_its_activities_and_the_stage_history() {
    let harness = Harness::start().await;
    let line = harness.line("Rutas").await;
    let company = harness.company("Acme").await;
    let contact = harness.contact("Marta", &company).await;

    let created = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Implantación rutas",
                "company_id": company,
                "business_line_id": line,
                "primary_contact_id": contact,
                "stage": "qualified",
            })),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let id = created.id();

    let task = harness
        .call(
            Method::POST,
            "/api/activities",
            Some(json!({
                "kind": "task",
                "type": "call",
                "title": "Llamar a Marta",
                "due_at": "2026-11-30T09:00:00Z",
                "deal_id": id,
                "company_id": company,
            })),
        )
        .await;
    assert_eq!(task.status, StatusCode::CREATED, "{:?}", task.body);

    let moved = harness
        .call(
            Method::PATCH,
            &format!("/api/deals/{id}"),
            Some(json!({"stage": "proposal"})),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK);

    let detail = harness
        .call(Method::GET, &format!("/api/deals/{id}"), None)
        .await;
    assert_eq!(detail.status, StatusCode::OK, "{:?}", detail.body);
    assert!(!detail.contains_extended_json());

    let json = detail.json();
    assert_eq!(json["deal"]["id"], id);
    assert_eq!(json["deal"]["stage"], "proposal");
    assert_eq!(json["deal"]["primary_contact_id"], contact);
    // La ficha trae la misma fila enriquecida que el tablero: la UI pinta
    // empresa, línea y próxima acción sin un segundo request.
    assert_eq!(json["deal"]["company"]["id"], json["deal"]["company_id"]);
    assert_eq!(json["deal"]["company"]["name"], "Acme");
    assert_eq!(
        json["deal"]["business_line"]["id"],
        json["deal"]["business_line_id"]
    );
    assert_eq!(json["deal"]["business_line"]["name"], "Rutas");
    assert!(
        json["deal"]["business_line"]["color"]
            .as_str()
            .unwrap_or_default()
            .starts_with('#')
    );
    assert_eq!(json["deal"]["next_action"]["title"], "Llamar a Marta");

    let activities = json["activities"].as_array().expect("activities");
    assert_eq!(activities.len(), 1);
    assert_eq!(activities[0]["deal_id"], id);
    assert_eq!(activities[0]["title"], "Llamar a Marta");

    let history = json["stage_history"].as_array().expect("stage_history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["from"], "qualified");
    assert_eq!(history[0]["to"], "proposal");

    let missing = harness
        .call(Method::GET, &format!("/api/deals/{}", Uuid::now_v7()), None)
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.code(), "not_found");
}

// ---------------------------------------------------------------------------
// 9. Pipeline
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pipeline_returns_six_columns_with_totals_and_enrichment() {
    let harness = Harness::start().await;
    let rutas = harness.line("Rutas").await;
    let software = harness.line("Software").await;
    let acme = harness.company("Acme").await;

    // Dos propuestas EUR en la misma columna: la suma debe ser exacta.
    for (title, value) in [("Propuesta A", "1000.50"), ("Propuesta B", "250.25")] {
        let created = harness
            .call(
                Method::POST,
                "/api/deals",
                Some(json!({
                    "title": title,
                    "company_id": acme,
                    "business_line_id": rutas,
                    "stage": "proposal",
                    "value": value,
                })),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    }

    // Una ganada en USD (otra moneda) y una nueva en otra línea.
    let won = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Ganada",
                "company_id": acme,
                "business_line_id": rutas,
                "stage": "won",
                "value": "500.00",
                "currency": "usd",
            })),
        )
        .await;
    assert_eq!(won.status, StatusCode::CREATED, "{:?}", won.body);
    assert_eq!(won.json()["currency"], "USD");
    let won_id = won.id();

    let other = harness
        .call(
            Method::POST,
            "/api/deals",
            Some(json!({
                "title": "Software Madrid",
                "company_id": acme,
                "business_line_id": software,
            })),
        )
        .await;
    assert_eq!(other.status, StatusCode::CREATED, "{:?}", other.body);
    let other_id = other.id();

    // Dos tareas abiertas para la ganada: manda la de vencimiento más próximo.
    for (title, due_at) in [
        ("Tarea lejana", "2026-12-20T09:00:00Z"),
        ("Tarea próxima", "2026-11-30T09:00:00Z"),
    ] {
        let task = harness
            .call(
                Method::POST,
                "/api/activities",
                Some(json!({
                    "kind": "task",
                    "type": "email",
                    "title": title,
                    "due_at": due_at,
                    "deal_id": won_id,
                    "company_id": acme,
                })),
            )
            .await;
        assert_eq!(task.status, StatusCode::CREATED, "{:?}", task.body);
    }

    let pipeline = harness.call(Method::GET, "/api/pipeline", None).await;
    assert_eq!(pipeline.status, StatusCode::OK, "{:?}", pipeline.body);
    assert!(!pipeline.contains_extended_json());

    let columns = pipeline.json()["columns"]
        .as_array()
        .expect("columns es un array");
    assert_eq!(columns.len(), 6, "siempre las seis etapas");
    let stages: Vec<&str> = columns
        .iter()
        .map(|column| column["stage"].as_str().expect("stage"))
        .collect();
    assert_eq!(
        stages,
        ["new", "contacted", "qualified", "proposal", "won", "lost"]
    );

    let by_stage = |stage: &str| {
        columns
            .iter()
            .find(|column| column["stage"] == stage)
            .expect("columna")
            .clone()
    };

    let proposal = by_stage("proposal");
    assert_eq!(proposal["count"], 2);
    assert_eq!(
        proposal["value_by_currency"]["EUR"], "1250.75",
        "1000.50 + 250.25 sin coma flotante"
    );
    assert_eq!(proposal["items"].as_array().map(Vec::len), Some(2));

    let item = &proposal["items"][0];
    assert_eq!(item["company"]["id"], acme);
    assert_eq!(item["company"]["name"], "Acme");
    assert_eq!(item["business_line"]["id"], rutas);
    assert_eq!(item["business_line"]["name"], "Rutas");
    assert!(
        item["business_line"]["color"]
            .as_str()
            .unwrap_or_default()
            .starts_with('#'),
        "la línea lleva color"
    );
    assert!(item["next_action"].is_null(), "sin tareas abiertas");

    let won_column = by_stage("won");
    assert_eq!(won_column["count"], 1);
    assert_eq!(won_column["value_by_currency"]["USD"], "500.00");
    assert!(won_column["value_by_currency"]["EUR"].is_null());
    let won_item = &won_column["items"][0];
    assert_eq!(won_item["id"], won_id);
    assert_eq!(won_item["next_action"]["title"], "Tarea próxima");
    assert_eq!(won_item["next_action"]["due_at"], "2026-11-30T09:00:00Z");

    let new = by_stage("new");
    assert_eq!(new["count"], 1);
    assert_eq!(new["items"][0]["id"], other_id);
    assert!(
        new["value_by_currency"]
            .as_object()
            .is_some_and(|map| map.is_empty())
    );

    // Filtros: por línea y por responsable.
    let filtered = harness
        .call(
            Method::GET,
            &format!("/api/pipeline?business_line_id={software}"),
            None,
        )
        .await;
    assert_eq!(filtered.status, StatusCode::OK, "{:?}", filtered.body);
    let filtered_columns = filtered.json()["columns"].as_array().expect("columns");
    let total: u64 = filtered_columns
        .iter()
        .map(|column| column["count"].as_u64().unwrap_or_default())
        .sum();
    assert_eq!(total, 1, "solo el deal de Software");

    let unknown = harness
        .call(
            Method::GET,
            "/api/pipeline?business_line_id=no-existe&owner_id=%20",
            None,
        )
        .await;
    assert_eq!(unknown.status, StatusCode::OK);
    let empty_total: u64 = unknown.json()["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| column["count"].as_u64().unwrap_or_default())
        .sum();
    assert_eq!(empty_total, 0);

    let bad = harness
        .call(Method::GET, "/api/pipeline?stage=won", None)
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.code(), "validation_failed");

    // El servicio y la API coinciden: los totales son los mismos documentos.
    let service = harness.deals().get(&won_id).await.expect("leer la ganada");
    assert!(service.is_closed());
}
