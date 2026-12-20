//! Integration tests for the authentication extractors, the CSRF guard and the
//! login rate limit, against a **real** MongoDB 7 (no mocks).
//!
//! Each test starts its own `mongo:7` container through [`common::MongoContainer`]
//! (ephemeral port, removed on `Drop`) and mounts a router with the *production*
//! extractors and middleware, wired the same way `router::build` wires them:
//!
//! 1. `AuthUser` gives 200 with a cookie or a bearer, and the same 401 body for
//!    no credentials, an expired token, a forged token, a stale `token_version`
//!    and a deactivated user.
//! 2. `RequireAdmin` gives 403 for a member and 200 for an admin.
//! 3. The CSRF guard gives 403 on a mutating request with a session cookie and a
//!    missing or foreign `Origin`, and lets through the allowed origin and the
//!    same-origin case.
//! 4. `ApiKeyAuth` reads the prefix, compares the hash, refuses revoked keys and
//!    enforces scopes.
//! 5. The login limiter answers 429 with `Retry-After` on the sixth attempt and
//!    leaves the body of the allowed attempts intact (the middleware rebuilds
//!    it, so a login handler still parses its JSON).

mod common;

use std::sync::{Mutex, OnceLock};
use std::time::Duration as StdDuration;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router, middleware};
use chrono::Utc;
use common::MongoContainer;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use mongodb::{Client, Database};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::extractors::{ApiKeyAuth, ApiKeys, AuthUser, RequireAdmin, Scope, hash_api_key};
use crm::auth::jwt::{DEFAULT_ACCESS_TTL, TokenIssuer};
use crm::auth::rate_limit::{LOGIN_MAX_ATTEMPTS, REGISTER_MAX_ATTEMPTS, reset_all_limiters};
use crm::config::{Config, ConfigInput};
use crm::error::AppError;
use crm::http::middleware as mw;
use crm::state::AppState;

/// Long enough for HS256 and distinct from any other test secret.
const SECRET: &str = "auth-middleware-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_auth_middleware_test";
const ALLOWED_ORIGIN: &str = "http://localhost:5173";

fn rate_limit_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .expect("rate-limit test lock")
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Container plus database handle. The container removes itself on `Drop`.
struct Harness {
    container: MongoContainer,
    db: Database,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let client = Client::with_uri_str(container.uri())
            .await
            .expect("el cliente debe conectar al contenedor de test");

        Self {
            container,
            db: client.database(DATABASE),
        }
    }

    /// `AppState` with the same validation `main` uses.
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

    async fn insert_user(&self, id: &str, role: &str, token_version: u32, active: bool) {
        self.db
            .collection::<Document>("users")
            .insert_one(doc! {
                "_id": id,
                "email": format!("{id}@example.com"),
                "name": "Test",
                "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
                "role": role,
                "locale": "es",
                "active": active,
                "must_change_password": false,
                "token_version": token_version,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            })
            .await
            .expect("insertar el usuario de test");
    }
}

/// Router with the production extractors and the CSRF guard, no SPA.
fn test_router(state: AppState) -> Router {
    let allowed = mw::AllowedOrigins::new(&state.config.cors_origins);
    let api_keys = ApiKeys::mongo(state.db.clone());

    Router::new()
        .route("/me", get(me))
        .route("/admin", get(admin_only))
        .route("/write", post(write_ok))
        .route("/key", get(key_echo))
        .route("/key/write", post(key_write))
        .with_state(state)
        .layer(middleware::from_fn_with_state(allowed, mw::origin_guard))
        .layer(Extension(api_keys))
}

async fn me(user: AuthUser) -> Json<Value> {
    Json(json!({ "id": user.id, "role": user.role.as_str() }))
}

async fn admin_only(RequireAdmin(user): RequireAdmin) -> Json<Value> {
    Json(json!({ "id": user.id, "role": user.role.as_str() }))
}

async fn write_ok() -> Json<Value> {
    Json(json!({ "ok": true }))
}

async fn key_echo(auth: ApiKeyAuth) -> Json<Value> {
    Json(json!({ "key_id": auth.key_id, "user_id": auth.user_id }))
}

async fn key_write(auth: ApiKeyAuth) -> Result<Json<Value>, AppError> {
    auth.require(Scope::Write)?;
    Ok(Json(json!({ "ok": true })))
}

/// Reply of one request: status, headers and the JSON body (if any).
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Option<Value>,
}

impl Reply {
    /// `code` of the error body, when there is one.
    fn code(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Reply {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }

    let request = builder
        .body(body.map_or_else(Body::empty, |bytes| Body::from(bytes.to_vec())))
        .expect("la petición de test debe construirse");

    // `oneshot` consumes the service; `Router` is cheap to clone.
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router de test debe responder");

    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1_048_576)
        .await
        .expect("el cuerpo debe leerse");

    Reply {
        status,
        headers,
        body: serde_json::from_slice(&bytes).ok(),
    }
}

fn access_cookie(token: &str) -> (String, String) {
    ("cookie".to_owned(), format!("crm_access={token}"))
}

fn bearer(token: &str) -> (String, String) {
    ("authorization".to_owned(), format!("Bearer {token}"))
}

fn origin(value: &str) -> (String, String) {
    ("origin".to_owned(), value.to_owned())
}

fn host(value: &str) -> (String, String) {
    ("host".to_owned(), value.to_owned())
}

fn issuer() -> TokenIssuer {
    TokenIssuer::with_secret(SECRET).expect("el secreto de test mide más de 32 bytes")
}

// ---------------------------------------------------------------------------
// AuthUser
// ---------------------------------------------------------------------------

#[tokio::test]
async fn auth_user_accepts_cookie_and_bearer_and_rejects_everything_else_uniformly() {
    let harness = Harness::start().await;
    let admin_id = Uuid::now_v7().to_string();
    let stale_id = Uuid::now_v7().to_string();
    let inactive_id = Uuid::now_v7().to_string();

    harness.insert_user(&admin_id, "admin", 3, true).await;
    // Emitido con tv=1 pero la base ya va por 4: la contraseña cambió.
    harness.insert_user(&stale_id, "member", 4, true).await;
    harness.insert_user(&inactive_id, "member", 1, false).await;

    let app = test_router(harness.state());

    // 1. Sin credenciales.
    let anonymous = call(&app, Method::GET, "/me", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    // 2. Token válido, por cookie y por bearer.
    let token = issuer()
        .issue(&admin_id, "admin", 3)
        .expect("firmar el token de test");

    let by_cookie = call(&app, Method::GET, "/me", &[access_cookie(&token)], None).await;
    assert_eq!(by_cookie.status, StatusCode::OK, "{:?}", by_cookie.body);
    assert_eq!(by_cookie.body.as_ref().unwrap()["id"], admin_id.as_str());
    assert_eq!(by_cookie.body.as_ref().unwrap()["role"], "admin");

    let by_bearer = call(&app, Method::GET, "/me", &[bearer(&token)], None).await;
    assert_eq!(by_bearer.status, StatusCode::OK);
    assert_eq!(by_bearer.body.as_ref().unwrap()["id"], admin_id.as_str());

    // 3. Token caducado.
    let expired = issuer()
        .issue_at(
            &admin_id,
            "admin",
            3,
            Utc::now() - chrono::Duration::minutes(30),
            DEFAULT_ACCESS_TTL,
        )
        .expect("firmar el token caducado");
    let expired_reply = call(&app, Method::GET, "/me", &[access_cookie(&expired)], None).await;
    assert_eq!(expired_reply.status, StatusCode::UNAUTHORIZED);

    // 4. Token firmado con otro secreto (falsificado).
    let forged = TokenIssuer::with_secret("otro-secreto-de-test-0123456789abcdef")
        .expect("issuer ajeno")
        .issue(&admin_id, "admin", 3)
        .expect("firmar con otro secreto");
    let forged_reply = call(&app, Method::GET, "/me", &[access_cookie(&forged)], None).await;
    assert_eq!(forged_reply.status, StatusCode::UNAUTHORIZED);

    // 5. Token con `tv` anterior al de la base.
    let stale = issuer()
        .issue(&stale_id, "member", 1)
        .expect("firmar el token obsoleto");
    let stale_reply = call(&app, Method::GET, "/me", &[access_cookie(&stale)], None).await;
    assert_eq!(stale_reply.status, StatusCode::UNAUTHORIZED);

    // 6. Usuario desactivado, con token en teoría válido.
    let deactivated = issuer()
        .issue(&inactive_id, "member", 1)
        .expect("firmar el token del usuario inactivo");
    let inactive_reply = call(
        &app,
        Method::GET,
        "/me",
        &[access_cookie(&deactivated)],
        None,
    )
    .await;
    assert_eq!(inactive_reply.status, StatusCode::UNAUTHORIZED);

    // 7. Usuario inexistente.
    let ghost = issuer()
        .issue(&Uuid::now_v7().to_string(), "admin", 0)
        .expect("firmar el token del fantasma");
    let ghost_reply = call(&app, Method::GET, "/me", &[access_cookie(&ghost)], None).await;
    assert_eq!(ghost_reply.status, StatusCode::UNAUTHORIZED);

    // Todos los 401 son el mismo cuerpo: ninguna pista sobre *por qué* falló.
    for reply in [
        &anonymous,
        &expired_reply,
        &forged_reply,
        &stale_reply,
        &inactive_reply,
        &ghost_reply,
    ] {
        assert_eq!(
            reply.body, anonymous.body,
            "el cuerpo del 401 debe ser idéntico en todos los casos"
        );
    }

    harness.container.remove();
}

// ---------------------------------------------------------------------------
// RequireAdmin
// ---------------------------------------------------------------------------

#[tokio::test]
async fn require_admin_forbids_members_and_allows_admins() {
    let harness = Harness::start().await;
    let admin_id = Uuid::now_v7().to_string();
    let member_id = Uuid::now_v7().to_string();

    harness.insert_user(&admin_id, "admin", 0, true).await;
    harness.insert_user(&member_id, "member", 0, true).await;

    let app = test_router(harness.state());

    let member = issuer()
        .issue(&member_id, "member", 0)
        .expect("firmar el token de member");
    let forbidden = call(&app, Method::GET, "/admin", &[access_cookie(&member)], None).await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert_eq!(forbidden.code(), "forbidden");

    // El mismo member entra en una ruta que solo pide AuthUser.
    let allowed = call(&app, Method::GET, "/me", &[access_cookie(&member)], None).await;
    assert_eq!(allowed.status, StatusCode::OK);

    let admin = issuer()
        .issue(&admin_id, "admin", 0)
        .expect("firmar el token de admin");
    let ok = call(&app, Method::GET, "/admin", &[access_cookie(&admin)], None).await;
    assert_eq!(ok.status, StatusCode::OK, "{:?}", ok.body);

    // Sin credenciales, una ruta de admin es 401 y no 403: no se filtra la
    // existencia de la ruta a quien no está autenticado.
    let anonymous = call(&app, Method::GET, "/admin", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    harness.container.remove();
}

// ---------------------------------------------------------------------------
// CSRF: Origin guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_csrf_guard_rejects_mutating_requests_with_a_cookie_and_a_bad_origin() {
    let harness = Harness::start().await;
    let user_id = Uuid::now_v7().to_string();
    harness.insert_user(&user_id, "admin", 0, true).await;

    let app = test_router(harness.state());
    let token = issuer()
        .issue(&user_id, "admin", 0)
        .expect("firmar el token de test");

    // Origin ajeno con cookie: 403.
    let foreign = call(
        &app,
        Method::POST,
        "/write",
        &[access_cookie(&token), origin("https://evil.example")],
        None,
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(foreign.code(), "forbidden");

    // Sin Origin y con cookie: 403 (el navegador siempre lo manda).
    let missing = call(&app, Method::POST, "/write", &[access_cookie(&token)], None).await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);

    // Origin `null` (iframe sandbox) y cookie: 403.
    let opaque = call(
        &app,
        Method::POST,
        "/write",
        &[access_cookie(&token), origin("null")],
        None,
    )
    .await;
    assert_eq!(opaque.status, StatusCode::FORBIDDEN);

    // Origin de la allowlist (SPA de desarrollo en otro puerto): 200.
    let allowed = call(
        &app,
        Method::POST,
        "/write",
        &[access_cookie(&token), origin(ALLOWED_ORIGIN)],
        None,
    )
    .await;
    assert_eq!(allowed.status, StatusCode::OK, "{:?}", allowed.body);

    // Mismo origen (producción): el Host de la petición autoriza sin allowlist.
    let same_origin = call(
        &app,
        Method::POST,
        "/write",
        &[
            access_cookie(&token),
            origin("https://crm.example.com"),
            host("crm.example.com"),
        ],
        None,
    )
    .await;
    assert_eq!(same_origin.status, StatusCode::OK);

    // Mismo host pero otro puerto: no es el mismo origen.
    let other_port = call(
        &app,
        Method::POST,
        "/write",
        &[
            access_cookie(&token),
            origin("http://127.0.0.1:5174"),
            host("127.0.0.1:8090"),
        ],
        None,
    )
    .await;
    assert_eq!(other_port.status, StatusCode::FORBIDDEN);

    // Sin cookie (bearer) el guard no aplica: no hay credencial ambiente.
    let bearer_without_origin = call(&app, Method::POST, "/write", &[bearer(&token)], None).await;
    assert_eq!(bearer_without_origin.status, StatusCode::OK);

    // GET con cookie y Origin ajeno: exento (no cambia estado).
    let read = call(
        &app,
        Method::GET,
        "/me",
        &[access_cookie(&token), origin("https://evil.example")],
        None,
    )
    .await;
    assert_eq!(read.status, StatusCode::OK);

    harness.container.remove();
}

#[tokio::test]
async fn the_auth_surface_answers_json_instead_of_html() {
    let harness = Harness::start().await;
    harness.insert_user("u-reserved", "admin", 0, true).await;

    // Router completo (`router::build`), no el de test: lo que se comprueba es
    // que `/api/auth/*` está montado y que el fallback de `/api` no sirve HTML.
    let app = crm::router::build(harness.state());

    // Una ruta inexistente bajo `/api/auth` cae en el 404 JSON de `/api`.
    let missing = call(&app, Method::GET, "/api/auth/no-existe", &[], None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.code(), "not_found");

    // Las rutas existen y contestan JSON: un login con credenciales que no son
    // de nadie es el 401 uniforme, nunca el HTML de la SPA.
    let post_reply = call(
        &app,
        Method::POST,
        "/api/auth/login",
        &[("content-type".to_owned(), "application/json".to_owned())],
        Some(br#"{"email":"a@example.com","password":"x"}"#),
    )
    .await;
    assert_eq!(post_reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(post_reply.code(), "unauthenticated");

    harness.container.remove();
}

// ---------------------------------------------------------------------------
// ApiKeyAuth
// ---------------------------------------------------------------------------

#[tokio::test]
async fn api_keys_are_matched_by_prefix_hash_and_scopes() {
    let harness = Harness::start().await;

    let secret = "s".repeat(40);
    let read_token = format!("crm_live_a1b2c3d4_{secret}");
    let prefix = "crm_live_a1b2c3d4";

    let revoked_token = format!("crm_live_deadbeef_{secret}");
    let write_token = format!("crm_live_00112233_{secret}");

    let keys = harness.db.collection::<Document>("api_keys");
    keys.insert_one(doc! {
        "_id": "key-read",
        "name": "Hermes read",
        "prefix": prefix,
        "key_hash": hash_api_key(&read_token),
        "scopes": ["read"],
        "user_id": "user-1",
        "created_by": "user-1",
        "last_used_at": Bson::Null,
        "revoked_at": Bson::Null,
        "created_at": BsonDateTime::now(),
    })
    .await
    .expect("insertar la key de lectura");

    keys.insert_one(doc! {
        "_id": "key-revoked",
        "name": "Hermes revocada",
        "prefix": "crm_live_deadbeef",
        "key_hash": hash_api_key(&revoked_token),
        "scopes": ["read", "write"],
        "user_id": "user-1",
        "created_by": "user-1",
        "last_used_at": Bson::Null,
        "revoked_at": BsonDateTime::now(),
        "created_at": BsonDateTime::now(),
    })
    .await
    .expect("insertar la key revocada");

    keys.insert_one(doc! {
        "_id": "key-write",
        "name": "Hermes write",
        "prefix": "crm_live_00112233",
        "key_hash": hash_api_key(&write_token),
        "scopes": ["write"],
        "user_id": "user-2",
        "created_by": "user-2",
        "last_used_at": Bson::Null,
        "revoked_at": Bson::Null,
        "created_at": BsonDateTime::now(),
    })
    .await
    .expect("insertar la key de escritura");

    let app = test_router(harness.state());

    // Key válida de lectura.
    let ok = call(&app, Method::GET, "/key", &[bearer(&read_token)], None).await;
    assert_eq!(ok.status, StatusCode::OK, "{:?}", ok.body);
    assert_eq!(ok.body.as_ref().unwrap()["key_id"], "key-read");
    assert_eq!(ok.body.as_ref().unwrap()["user_id"], "user-1");

    // Mismo prefijo, secreto equivocado: el hash no coincide.
    let forged = format!("crm_live_a1b2c3d4_{}", "x".repeat(40));
    let wrong_secret = call(&app, Method::GET, "/key", &[bearer(&forged)], None).await;
    assert_eq!(wrong_secret.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_secret.code(), "invalid_api_key");

    // Prefijo inexistente.
    let unknown = call(
        &app,
        Method::GET,
        "/key",
        &[bearer(&format!("crm_live_ffffffff_{secret}"))],
        None,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);

    // Key revocada: 401, no 403 (no es una key con menos permisos, no es key).
    let revoked = call(&app, Method::GET, "/key", &[bearer(&revoked_token)], None).await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED);

    // Sin bearer.
    let anonymous = call(&app, Method::GET, "/key", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    // Malformada: se rechaza sin consultar Mongo.
    for malformed in [
        "crm_live_a1b2c3d4",
        "crm_live_a1b2c3d4_corto",
        "sk_live_x_0123456789abcdef",
    ] {
        let reply = call(&app, Method::GET, "/key", &[bearer(malformed)], None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{malformed}");
        assert_eq!(reply.code(), "invalid_api_key", "{malformed}");
    }

    // Write con una key de solo lectura: 403 insufficient_scope.
    let insufficient = call(
        &app,
        Method::POST,
        "/key/write",
        &[bearer(&read_token)],
        None,
    )
    .await;
    assert_eq!(insufficient.status, StatusCode::FORBIDDEN);
    assert_eq!(insufficient.code(), "insufficient_scope");

    // Write con una key de escritura: 200.
    let written = call(
        &app,
        Method::POST,
        "/key/write",
        &[bearer(&write_token)],
        None,
    )
    .await;
    assert_eq!(written.status, StatusCode::OK, "{:?}", written.body);

    harness.container.remove();
}

// ---------------------------------------------------------------------------
// Login rate limit
// ---------------------------------------------------------------------------

/// Handler that echoes the email: proves the limiter rebuilt the body.
async fn login_stub(Json(payload): Json<Value>) -> Json<Value> {
    Json(json!({ "email": payload.get("email").cloned().unwrap_or(Value::Null) }))
}

#[tokio::test]
async fn the_login_limiter_answers_429_with_retry_after_and_keeps_the_body() {
    let _rate_limit_lock = rate_limit_test_lock();
    reset_all_limiters();

    let app = Router::new()
        .route("/api/auth/login", post(login_stub))
        .layer(middleware::from_fn(mw::login_rate_limit));

    let body = br#"{"email":"ana@example.com","password":"secreto-de-test"}"#;
    let ip = ("x-forwarded-for".to_owned(), "203.0.113.9".to_owned());
    let content_type = ("content-type".to_owned(), "application/json".to_owned());

    for attempt in 1..=LOGIN_MAX_ATTEMPTS {
        let reply = call(
            &app,
            Method::POST,
            "/api/auth/login",
            &[ip.clone(), content_type.clone()],
            Some(body),
        )
        .await;

        assert_eq!(
            reply.status,
            StatusCode::OK,
            "intento {attempt}: {:?}",
            reply.body
        );
        assert_eq!(
            reply.body.as_ref().unwrap()["email"],
            "ana@example.com",
            "el middleware debe devolver el cuerpo intacto al handler"
        );
    }

    let rejected = call(
        &app,
        Method::POST,
        "/api/auth/login",
        &[ip.clone(), content_type.clone()],
        Some(body),
    )
    .await;

    assert_eq!(rejected.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(rejected.code(), "rate_limited");

    let retry_after = rejected
        .headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .expect("429 sin Retry-After");
    let seconds: u64 = retry_after.parse().expect("Retry-After en segundos");
    assert!(
        (1..=900).contains(&seconds),
        "Retry-After fuera de la ventana: {seconds}"
    );

    // Otro email desde la misma IP tiene su propio presupuesto.
    let other_email = br#"{"email":"luis@example.com","password":"secreto-de-test"}"#;
    let other = call(
        &app,
        Method::POST,
        "/api/auth/login",
        &[ip, content_type],
        Some(other_email),
    )
    .await;
    assert_eq!(
        other.status,
        StatusCode::OK,
        "el límite es por IP+email, no por IP"
    );

    // Un GET a la misma ruta no consume presupuesto (y no existe: 405).
    let get_reply = call(&app, Method::GET, "/api/auth/login", &[], None).await;
    assert_ne!(get_reply.status, StatusCode::TOO_MANY_REQUESTS);

    reset_all_limiters();
}

#[tokio::test]
async fn the_registration_limiter_answers_429_and_does_not_change_login_budget() {
    let _rate_limit_lock = rate_limit_test_lock();
    reset_all_limiters();

    let app = Router::new()
        .route("/api/auth/register", post(login_stub))
        .route("/api/auth/login", post(login_stub))
        .layer(middleware::from_fn(mw::login_rate_limit))
        .layer(middleware::from_fn(mw::register_rate_limit));

    let content_type = ("content-type".to_owned(), "application/json".to_owned());
    let ip = ("x-forwarded-for".to_owned(), "198.51.100.10".to_owned());
    let body = br#"{"email":"new@example.com","name":"New","password":"secreto-de-test"}"#;

    for attempt in 1..=REGISTER_MAX_ATTEMPTS {
        let reply = call(
            &app,
            Method::POST,
            "/api/auth/register",
            &[ip.clone(), content_type.clone()],
            Some(body),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "intento {attempt}");
    }

    let limited = call(
        &app,
        Method::POST,
        "/api/auth/register",
        &[ip.clone(), content_type.clone()],
        Some(body),
    )
    .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.code(), "rate_limited");
    assert!(limited.headers.contains_key("retry-after"));

    // The registration bucket is separate: login still receives all five tries.
    let login_body = br#"{"email":"new@example.com","password":"secreto-de-test"}"#;
    for attempt in 1..=LOGIN_MAX_ATTEMPTS {
        let reply = call(
            &app,
            Method::POST,
            "/api/auth/login",
            &[ip.clone(), content_type.clone()],
            Some(login_body),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "login intento {attempt}");
    }

    reset_all_limiters();
}

#[tokio::test]
async fn the_rate_limit_window_is_the_documented_one() {
    // El comportamiento fino de la ventana deslizante está en los tests
    // unitarios de `auth::rate_limit` (con reloj inyectado); aquí solo se fija
    // que el middleware usa el presupuesto documentado, no otro.
    let limiter = crm::auth::rate_limit::login_limiter();
    assert_eq!(limiter.limit(), LOGIN_MAX_ATTEMPTS);
    assert_eq!(limiter.window(), StdDuration::from_secs(15 * 60));
}
