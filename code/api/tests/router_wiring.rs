//! Wiring tests for `router::build` (F3-06): the real router, not a subrouter.
//!
//! The aggregate suites mount `companies_routes()` / `contacts_routes()` by
//! hand, so they prove the handlers work *when mounted*. This suite proves the
//! thing those tests cannot: that `router::build` actually mounts both prefixes
//! on `/api`, behind the same middleware stack the server runs (CSRF origin
//! guard, API-key extension, rate limits, `/api` JSON fallback).
//!
//! What is asserted, and why each one matters:
//!
//! 1. `GET /api/companies` and `GET /api/contacts` **without** credentials are
//!    `401` with the uniform `{"code":"unauthenticated"}` envelope — a mounted
//!    route that forgot `AuthUser` would answer `200` here.
//! 2. The same requests **with** a real session cookie (minted with the
//!    production issuer, over a real `users` document) answer `200` with the
//!    list envelope, not the SPA's `index.html` and not a JSON `404` from the
//!    `/api` fallback.
//! 3. `POST /api/companies` then `GET /api/companies?q=…` round-trips through
//!    the mounted prefix: that is the exact request the global search issues.
//!
//! No mocks: a real `mongo:7` container per test (removed on `Drop`), real
//! indexes, real JWT.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::MongoContainer;
use mongodb::bson::{DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::router;
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "router-wiring-test-secret-0123456789abcd";
const DATABASE: &str = "crm_router_wiring_test";

struct Harness {
    _container: MongoContainer,
    /// The router `main` builds, ready to be driven with `oneshot`.
    app: Router,
    /// Bearer/cookie of a live `member` user.
    token: String,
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

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            // The API must boot without a built SPA; the fallback warning is
            // the same one production logs before `npm run build`.
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        let user_id = Uuid::now_v7().to_string();
        connection
            .db
            .collection::<Document>("users")
            .insert_one(doc! {
                "_id": &user_id,
                "email": format!("{user_id}@example.com"),
                "name": "Member",
                "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
                "role": "member",
                "locale": "es",
                "active": true,
                "must_change_password": false,
                "token_version": 0,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            })
            .await
            .expect("insertar el usuario de test");

        let token = TokenIssuer::with_secret(SECRET)
            .expect("issuer de test")
            .issue(&user_id, "member", 0)
            .expect("firmar el token de test");

        let state = AppState::new(config, connection.db.clone());

        Self {
            _container: container,
            app: router::build(state),
            token,
        }
    }

    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> Reply {
        self.send(request(method, uri, Some(&self.token), body))
            .await
    }

    async fn call_anonymous(&self, method: Method, uri: &str) -> Reply {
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
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1_048_576)
            .await
            .expect("el cuerpo debe leerse");

        Reply {
            status,
            content_type,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        // A browser sends `Host` and, on mutating requests, a same-origin
        // `Origin`: the CSRF guard rejects a cookie without it (middleware.rs
        // §origin_guard). Reproducing both headers is what makes this the real
        // middleware stack and not a bypass of it.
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

#[derive(Debug)]
struct Reply {
    status: StatusCode,
    content_type: String,
    body: Value,
}

impl Reply {
    fn code(&self) -> &str {
        self.body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn is_json(&self) -> bool {
        self.content_type.starts_with("application/json")
    }

    fn items(&self) -> &[Value] {
        self.body["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

#[tokio::test]
async fn companies_and_contacts_are_mounted_under_api_behind_auth() {
    let harness = Harness::start().await;

    // ── 1. Anonymous: every mounted collection route is 401, and JSON ────────
    for uri in ["/api/companies", "/api/contacts"] {
        let reply = harness.call_anonymous(Method::GET, uri).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri} sin sesión");
        assert!(reply.is_json(), "{uri} debe responder JSON, no HTML");
        assert_eq!(
            reply.code(),
            "unauthenticated",
            "{uri} debe usar el sobre uniforme: {:?}",
            reply.body
        );
    }

    // A path under `/api` that does not exist is still a JSON 404: the mount
    // must not leak into the SPA fallback.
    let missing = harness.call_anonymous(Method::GET, "/api/nope").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.is_json(), "404 de /api debe ser JSON");

    // ── 2. With a session: both lists answer 200 and the list envelope ───────
    let companies = harness.call(Method::GET, "/api/companies", None).await;
    assert_eq!(
        companies.status,
        StatusCode::OK,
        "GET /api/companies con sesión: {:?}",
        companies.body
    );
    assert!(companies.is_json());
    assert_eq!(companies.items().len(), 0, "la base arranca vacía");

    let contacts = harness.call(Method::GET, "/api/contacts", None).await;
    assert_eq!(
        contacts.status,
        StatusCode::OK,
        "GET /api/contacts con sesión: {:?}",
        contacts.body
    );
    assert!(contacts.is_json());
    assert_eq!(contacts.items().len(), 0, "la base arranca vacía");

    // The detail route exists too (a 404 for an unknown id, not a 405/404 from
    // the `/api` fallback, which is the same code but a different path shape:
    // what matters is that it is handled by the aggregate).
    let detail = harness
        .call(
            Method::GET,
            &format!("/api/companies/{}", Uuid::now_v7()),
            None,
        )
        .await;
    assert_eq!(detail.status, StatusCode::NOT_FOUND);
    assert_eq!(detail.code(), "not_found");

    // ── 3. Create + search round trip (the request the palette issues) ───────
    let created = harness
        .call(
            Method::POST,
            "/api/companies",
            Some(json!({
                "name": "Acme Iberia",
                "domain": "Acme.example",
                "relationship": "prospect",
            })),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "POST /api/companies: {:?}",
        created.body
    );
    let id = created
        .body
        .get("id")
        .and_then(Value::as_str)
        .expect("la respuesta debe traer id")
        .to_owned();

    let searched = harness
        .call(Method::GET, "/api/companies?q=acme&limit=8", None)
        .await;
    assert_eq!(searched.status, StatusCode::OK);
    assert_eq!(searched.items().len(), 1, "q= debe filtrar en el servidor");
    assert_eq!(searched.items()[0]["id"], id.as_str());

    let opened = harness
        .call(Method::GET, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(opened.status, StatusCode::OK);
    assert_eq!(opened.body["name"], "Acme Iberia");

    // Contacts stay isolated from the companies mount: a company id is not a
    // contact id, so this must be `not_found`, never the company.
    let wrong = harness
        .call(Method::GET, &format!("/api/contacts/{id}"), None)
        .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    assert_eq!(wrong.code(), "not_found");
}

/// F4: las tres superficies de la agenda (acciones, calendario y próximas
/// acciones) están montadas bajo `/api` con la misma pila de middleware.
///
/// Importa porque el calendario es la pantalla principal del CRM: si el
/// `merge` del subrouter se pierde en un refactor, la UI se queda en blanco sin
/// que ninguna suite de agregado lo note (esas suites montan su propio router).
#[tokio::test]
async fn activities_calendar_and_next_actions_are_mounted_under_api() {
    let harness = Harness::start().await;

    // ── 1. Sin sesión: 401 uniforme en las tres ─────────────────────────────
    for uri in ["/api/activities", "/api/calendar", "/api/next-actions"] {
        let reply = harness.call_anonymous(Method::GET, uri).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri} sin sesión");
        assert!(reply.is_json(), "{uri} debe responder JSON, no HTML");
        assert_eq!(reply.code(), "unauthenticated", "{uri}: {:?}", reply.body);
    }

    // ── 2. Con sesión: cada una responde su forma ───────────────────────────
    let activities = harness.call(Method::GET, "/api/activities", None).await;
    assert_eq!(
        activities.status,
        StatusCode::OK,
        "GET /api/activities con sesión: {:?}",
        activities.body
    );
    assert_eq!(activities.items().len(), 0, "la base arranca vacía");

    let calendar = harness.call(Method::GET, "/api/calendar", None).await;
    assert_eq!(
        calendar.status,
        StatusCode::OK,
        "GET /api/calendar con sesión: {:?}",
        calendar.body
    );
    assert!(
        calendar.body["days"].is_object(),
        "el calendario devuelve `days` como objeto: {:?}",
        calendar.body
    );
    assert!(
        calendar.body["counters"]["open"].is_number(),
        "y contadores numéricos: {:?}",
        calendar.body
    );

    let next = harness.call(Method::GET, "/api/next-actions", None).await;
    assert_eq!(
        next.status,
        StatusCode::OK,
        "GET /api/next-actions con sesión: {:?}",
        next.body
    );

    // ── 3. Validación de parámetros en la ruta montada ──────────────────────
    let bad_month = harness
        .call(Method::GET, "/api/calendar?month=2026-13", None)
        .await;
    assert_eq!(bad_month.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_month.code(), "validation_failed");

    let bad_limit = harness
        .call(Method::GET, "/api/next-actions?limit=0", None)
        .await;
    assert_eq!(bad_limit.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_limit.code(), "validation_failed");
}
