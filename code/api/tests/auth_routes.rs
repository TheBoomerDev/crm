//! Integration tests for `/api/auth/*` against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (ephemeral port,
//! removed on `Drop`), applies the production indexes and mounts the real
//! router ([`crm::router::build`]) — so the login rate limit, the CSRF origin
//! guard and the cookie helpers are the ones the server runs.
//!
//! Requests carry `Origin` whenever they carry a session cookie: the CSRF guard
//! rejects a cookie-bearing `POST`/`PATCH` without it, and a test that forgot
//! the header would fail for a reason unrelated to what it asserts.
//!
//! Covered:
//!
//! 1. login → me → refresh → logout, with the documented cookie attributes.
//! 2. A refresh token that is presented twice is `401` and kills its family.
//! 3. Wrong password, unknown email and a deactivated user return byte-identical
//!    bodies.
//! 4. Six failed logins → `429` with `Retry-After`.
//! 5. `change-password` invalidates the previous access token and refresh token.
//! 6. `PATCH /me` edits name/locale/theme; unknown fields and empty bodies are
//!    `400`; logout without a session still clears the cookies.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::MongoContainer;
use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};
use serde_json::{Value, json};
use tower::ServiceExt;

use crm::auth::password::verify_password;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::users::{CreateUser, Role, UpdateUser, User, UserService};
use crm::router;
use crm::state::AppState;

const SECRET: &str = "auth-routes-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_auth_routes_test";
const ORIGIN: &str = "http://localhost:5173";
const INITIAL_PASSWORD: &str = "inicial-2026-larga";
const NEW_PASSWORD: &str = "nueva-2026-mas-larga";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    container: MongoContainer,
    db: Database,
    service: UserService,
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

        Self {
            container,
            service: UserService::from_db(&db),
            db,
        }
    }

    fn state(&self) -> AppState {
        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(self.container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_cors_origins: Some(ORIGIN.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        AppState::new(config, self.db.clone())
    }

    /// Production router, `/api/auth` included.
    fn app(&self) -> Router {
        router::build(self.state())
    }

    async fn create_user(&self, email: &str, role: Role) -> User {
        self.service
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

    async fn deactivate(&self, id: &str) {
        self.service
            .update(
                id,
                UpdateUser {
                    active: Some(false),
                    ..UpdateUser::default()
                },
                "seed",
            )
            .await
            .expect("desactivar usuario de test");
    }

    /// Raw document, to assert what was really written.
    async fn raw_user(&self, id: &str) -> Document {
        self.db
            .collection::<Document>("users")
            .find_one(doc! { "_id": id })
            .await
            .expect("leer usuario")
            .expect("el usuario existe en Mongo")
    }
}

// ---------------------------------------------------------------------------
// HTTP helpers (no new dependencies)
// ---------------------------------------------------------------------------

/// One response, with what the assertions need: status, JSON body, raw text and
/// headers (two `Set-Cookie` headers cannot be flattened into a map).
struct Reply {
    status: StatusCode,
    body: Option<Value>,
    raw: String,
    headers: Vec<(String, String)>,
}

impl Reply {
    fn code(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every `Set-Cookie` header, verbatim.
    fn set_cookies(&self) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(header, _)| header == "set-cookie")
            .map(|(_, value)| value.as_str())
            .collect()
    }

    /// Value of the cookie `name` in `Set-Cookie`, empty string included (that
    /// is how a cookie is deleted).
    fn cookie(&self, name: &str) -> Option<String> {
        self.set_cookies().iter().find_map(|raw| {
            let (pair, _) = raw.split_once(';')?;
            let (cookie_name, value) = pair.split_once('=')?;
            (cookie_name.trim() == name).then(|| value.trim().to_owned())
        })
    }

    /// The two cookies of a successful login/refresh/change-password.
    fn session_cookies(&self) -> (String, String) {
        let access = self
            .cookie("crm_access")
            .filter(|value| !value.is_empty())
            .expect("la respuesta debe traer crm_access");
        let refresh = self
            .cookie("crm_refresh")
            .filter(|value| !value.is_empty())
            .expect("la respuesta debe traer crm_refresh");

        (access, refresh)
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
    let headers_out: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                value.to_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();

    let bytes = axum::body::to_bytes(response.into_body(), 1_048_576)
        .await
        .expect("el cuerpo debe leerse");
    let raw = String::from_utf8_lossy(&bytes).into_owned();

    Reply {
        status,
        body: serde_json::from_str(&raw).ok(),
        raw,
        headers: headers_out,
    }
}

/// Cookie header for a browser-like request plus the CSRF `Origin`.
fn cookie_headers(access: &str, refresh: &str) -> Vec<(String, String)> {
    vec![
        (
            "cookie".to_owned(),
            format!("crm_access={access}; crm_refresh={refresh}"),
        ),
        ("origin".to_owned(), ORIGIN.to_owned()),
    ]
}

/// Same, but without the refresh cookie (access-only requests).
fn access_headers(access: &str) -> Vec<(String, String)> {
    vec![("cookie".to_owned(), format!("crm_access={access}"))]
}

fn json_headers() -> (String, String) {
    ("content-type".to_owned(), "application/json".to_owned())
}

fn login_headers(ip: &str) -> Vec<(String, String)> {
    vec![
        json_headers(),
        ("x-forwarded-for".to_owned(), ip.to_owned()),
    ]
}

async fn login(app: &Router, email: &str, password: &str, ip: &str) -> Reply {
    let payload = json!({ "email": email, "password": password }).to_string();

    call(
        app,
        Method::POST,
        "/api/auth/login",
        &login_headers(ip),
        Some(&payload),
    )
    .await
}

/// Login that must succeed, returning its cookies.
async fn logged_in(app: &Router, email: &str, ip: &str) -> (String, String) {
    let reply = login(app, email, INITIAL_PASSWORD, ip).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);

    reply.session_cookies()
}

fn retry_after(reply: &Reply) -> u64 {
    reply
        .header("retry-after")
        .expect("429 debe traer Retry-After")
        .parse()
        .expect("Retry-After son segundos enteros")
}

// ---------------------------------------------------------------------------
// 1. Flujo completo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn login_me_refresh_logout_round_trip() {
    let harness = Harness::start().await;
    let admin = harness.create_user("flow@example.com", Role::Admin).await;
    let app = harness.app();

    let anonymous = call(&app, Method::GET, "/api/auth/me", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    // Login: email con mayúsculas y espacios, contraseña correcta.
    let login = login(
        &app,
        "  Flow@Example.COM ",
        INITIAL_PASSWORD,
        "203.0.113.10",
    )
    .await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.raw);
    assert!(
        !login.raw.contains("password_hash") && !login.raw.contains("token_version"),
        "la respuesta no filtra secretos: {}",
        login.raw
    );

    let body = login.body.as_ref().expect("cuerpo JSON");
    let user = &body["user"];
    assert_eq!(user["id"], admin.id);
    assert_eq!(user["email"], "flow@example.com");
    assert_eq!(user["role"], "admin");
    assert!(
        user["last_login_at"].is_string(),
        "el login actualiza last_login_at: {user}"
    );

    // Dos cookies, con los atributos de ARQUITECTURA §6 y sin `Secure` en dev.
    let set_cookies = login.set_cookies();
    assert_eq!(set_cookies.len(), 2, "login emite exactamente dos cookies");
    for raw in &set_cookies {
        assert!(raw.contains("HttpOnly"), "{raw}");
        assert!(raw.contains("SameSite=Lax"), "{raw}");
        assert!(raw.contains("Path=/"), "{raw}");
        assert!(!raw.contains("Secure"), "en dev no hay TLS: {raw}");
    }
    let (access, refresh) = login.session_cookies();

    // `last_login_at` quedó escrito en la base, no solo en la respuesta.
    assert!(
        harness
            .raw_user(&admin.id)
            .await
            .get("last_login_at")
            .is_some()
    );

    let me = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &access_headers(&access),
        None,
    )
    .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.raw);
    assert_eq!(me.body.as_ref().expect("cuerpo")["user"]["id"], admin.id);

    // El bearer también autentica (agentes), sin tocar las cookies.
    let bearer = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &[("authorization".to_owned(), format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(bearer.status, StatusCode::OK, "{}", bearer.raw);

    // Refresh: rota el refresh y emite access nuevo.
    let refreshed = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&access, &refresh),
        None,
    )
    .await;
    assert_eq!(refreshed.status, StatusCode::OK, "{}", refreshed.raw);
    let (new_access, new_refresh) = refreshed.session_cookies();
    assert_ne!(new_refresh, refresh, "el refresh gira en cada uso");

    let me_again = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &access_headers(&new_access),
        None,
    )
    .await;
    assert_eq!(me_again.status, StatusCode::OK, "{}", me_again.raw);

    // Logout: 204 y las dos cookies borradas (`Max-Age=0`).
    let logout = call(
        &app,
        Method::POST,
        "/api/auth/logout",
        &cookie_headers(&new_access, &new_refresh),
        None,
    )
    .await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT, "{}", logout.raw);
    assert_eq!(logout.cookie("crm_access").as_deref(), Some(""));
    assert_eq!(logout.cookie("crm_refresh").as_deref(), Some(""));
    for raw in logout.set_cookies() {
        assert!(raw.contains("Max-Age=0"), "borrado inmediato: {raw}");
    }

    // El refresh revocado ya no vale.
    let after_logout = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&new_access, &new_refresh),
        None,
    )
    .await;
    assert_eq!(after_logout.status, StatusCode::UNAUTHORIZED);
    assert_eq!(after_logout.code(), "unauthenticated");
}

// ---------------------------------------------------------------------------
// 2. Reutilización de refresh
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_reused_refresh_token_is_rejected_and_revokes_the_family() {
    let harness = Harness::start().await;
    harness.create_user("reuse@example.com", Role::Member).await;
    let app = harness.app();

    let (access, refresh) = logged_in(&app, "reuse@example.com", "203.0.113.11").await;

    let rotated = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&access, &refresh),
        None,
    )
    .await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.raw);
    let (second_access, second_refresh) = rotated.session_cookies();

    // El token viejo, presentado otra vez, es reutilización.
    let replay = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&access, &refresh),
        None,
    )
    .await;
    assert_eq!(replay.status, StatusCode::UNAUTHORIZED, "{}", replay.raw);
    assert_eq!(replay.code(), "unauthenticated");

    // La reutilización revoca toda la familia: el token vigente tampoco sirve.
    let family = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&second_access, &second_refresh),
        None,
    )
    .await;
    assert_eq!(family.status, StatusCode::UNAUTHORIZED, "{}", family.raw);
}

// ---------------------------------------------------------------------------
// 3. Login: un único 401
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_login_failure_returns_the_same_body() {
    let harness = Harness::start().await;
    harness
        .create_user("ident-admin@example.com", Role::Admin)
        .await;
    let member = harness
        .create_user("ident-member@example.com", Role::Member)
        .await;
    harness.deactivate(&member.id).await;

    let app = harness.app();

    let wrong_password = login(
        &app,
        "ident-admin@example.com",
        "otra-contraseña-larga",
        "203.0.113.21",
    )
    .await;
    let unknown_email = login(&app, "nadie@example.com", INITIAL_PASSWORD, "203.0.113.22").await;
    let deactivated = login(
        &app,
        "ident-member@example.com",
        INITIAL_PASSWORD,
        "203.0.113.23",
    )
    .await;

    for reply in [&wrong_password, &unknown_email, &deactivated] {
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.raw);
        assert_eq!(reply.code(), "unauthenticated");
        assert_eq!(reply.message(), "Credenciales incorrectas");
    }

    // Byte a byte: el cuerpo no delata cuál de las tres causas fue.
    assert_eq!(wrong_password.raw, unknown_email.raw);
    assert_eq!(unknown_email.raw, deactivated.raw);
}

// ---------------------------------------------------------------------------
// 4. Rate limit de login
// ---------------------------------------------------------------------------

#[tokio::test]
async fn six_failed_logins_are_rate_limited_with_retry_after() {
    let harness = Harness::start().await;
    harness
        .create_user("limite@example.com", Role::Member)
        .await;
    let app = harness.app();

    for attempt in 0..5 {
        let reply = login(
            &app,
            "limite@example.com",
            "contraseña-incorrecta",
            "198.51.100.87",
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "intento {attempt}: {}",
            reply.raw
        );
    }

    let limited = login(
        &app,
        "limite@example.com",
        "contraseña-incorrecta",
        "198.51.100.87",
    )
    .await;

    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.raw
    );
    assert_eq!(limited.code(), "rate_limited");
    assert!(retry_after(&limited) >= 1, "Retry-After nunca es 0");

    // La contraseña correcta tampoco pasa: el presupuesto ya está gastado.
    let correct = login(
        &app,
        "limite@example.com",
        INITIAL_PASSWORD,
        "198.51.100.87",
    )
    .await;
    assert_eq!(
        correct.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        correct.raw
    );
}

// ---------------------------------------------------------------------------
// 5. Cambio de contraseña
// ---------------------------------------------------------------------------

#[tokio::test]
async fn change_password_invalidates_the_previous_access_and_refresh() {
    let harness = Harness::start().await;
    let admin = harness
        .create_user("cp-admin@example.com", Role::Admin)
        .await;
    let app = harness.app();

    let (access, refresh) = logged_in(&app, "cp-admin@example.com", "203.0.113.31").await;

    let payload = json!({
        "current_password": INITIAL_PASSWORD,
        "new_password": NEW_PASSWORD,
    })
    .to_string();
    let mut headers = cookie_headers(&access, &refresh);
    headers.push(json_headers());

    let changed = call(
        &app,
        Method::POST,
        "/api/auth/change-password",
        &headers,
        Some(&payload),
    )
    .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.raw);
    assert!(
        !changed.raw.contains("password_hash") && !changed.raw.contains("argon2"),
        "{}",
        changed.raw
    );

    let (new_access, new_refresh) = changed.session_cookies();
    assert_ne!(new_refresh, refresh, "sesión nueva tras el cambio");

    // El access anterior ya no vale: `token_version` subió.
    let old_access = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &access_headers(&access),
        None,
    )
    .await;
    assert_eq!(
        old_access.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        old_access.raw
    );

    // El nuevo sí.
    let new_access_me = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &access_headers(&new_access),
        None,
    )
    .await;
    assert_eq!(
        new_access_me.status,
        StatusCode::OK,
        "{}",
        new_access_me.raw
    );

    // El refresh anterior quedó revocado.
    let old_refresh = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&access, &refresh),
        None,
    )
    .await;
    assert_eq!(
        old_refresh.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        old_refresh.raw
    );

    // La contraseña anterior ya no entra; la nueva sí.
    let old_password = login(
        &app,
        "cp-admin@example.com",
        INITIAL_PASSWORD,
        "203.0.113.32",
    )
    .await;
    assert_eq!(old_password.status, StatusCode::UNAUTHORIZED);
    let new_password = login(&app, "cp-admin@example.com", NEW_PASSWORD, "203.0.113.33").await;
    assert_eq!(new_password.status, StatusCode::OK, "{}", new_password.raw);

    // Estado del documento: versión incrementada y hash del nuevo secreto.
    let raw = harness.raw_user(&admin.id).await;
    assert_eq!(
        raw.get("token_version").and_then(Bson::as_i64),
        Some(1),
        "un cambio de contraseña sube la versión exactamente una vez"
    );
    assert!(
        verify_password(
            NEW_PASSWORD,
            raw.get_str("password_hash").expect("hash guardado")
        )
        .expect("hash válido")
    );
    assert!(!raw.get_bool("must_change_password").expect("flag"));
}

#[tokio::test]
async fn change_password_requires_the_current_one() {
    let harness = Harness::start().await;
    harness
        .create_user("cp-guard@example.com", Role::Member)
        .await;
    let app = harness.app();

    let (access, refresh) = logged_in(&app, "cp-guard@example.com", "203.0.113.41").await;

    let payload = json!({
        "current_password": "no-es-la-actual-2026",
        "new_password": NEW_PASSWORD,
    })
    .to_string();
    let mut headers = cookie_headers(&access, &refresh);
    headers.push(json_headers());

    let rejected = call(
        &app,
        Method::POST,
        "/api/auth/change-password",
        &headers,
        Some(&payload),
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST, "{}", rejected.raw);
    assert_eq!(rejected.code(), "validation_failed");

    // Nada cambió: el access sigue valiendo y la contraseña antigua entra.
    let still_valid = call(
        &app,
        Method::GET,
        "/api/auth/me",
        &access_headers(&access),
        None,
    )
    .await;
    assert_eq!(still_valid.status, StatusCode::OK, "{}", still_valid.raw);

    let old_password = login(
        &app,
        "cp-guard@example.com",
        INITIAL_PASSWORD,
        "203.0.113.42",
    )
    .await;
    assert_eq!(old_password.status, StatusCode::OK, "{}", old_password.raw);
}

// ---------------------------------------------------------------------------
// 6. Perfil propio y logout sin sesión
// ---------------------------------------------------------------------------

#[tokio::test]
async fn me_can_be_patched_by_its_owner_and_logout_always_clears_cookies() {
    let harness = Harness::start().await;
    let admin = harness.create_user("perfil@example.com", Role::Admin).await;
    let app = harness.app();

    let (access, refresh) = logged_in(&app, "perfil@example.com", "203.0.113.51").await;

    let payload = json!({
        "name": "  Nuevo   Nombre ",
        "locale": "en",
        "theme": "dark",
    })
    .to_string();
    let mut headers = cookie_headers(&access, &refresh);
    headers.push(json_headers());

    let patched = call(
        &app,
        Method::PATCH,
        "/api/auth/me",
        &headers,
        Some(&payload),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.raw);
    let user = &patched.body.as_ref().expect("cuerpo")["user"];
    assert_eq!(user["name"], "Nuevo Nombre");
    assert_eq!(user["locale"], "en");

    let raw = harness.raw_user(&admin.id).await;
    assert_eq!(raw.get_str("theme").expect("theme guardado"), "dark");

    // Campos que no son del propio usuario → 400, no se ignoran.
    for body in [
        r#"{"role":"admin"}"#,
        r#"{"active":false}"#,
        r#"{}"#,
        r#"{"theme":"solarized"}"#,
    ] {
        let mut headers = cookie_headers(&access, &refresh);
        headers.push(json_headers());
        let rejected = call(&app, Method::PATCH, "/api/auth/me", &headers, Some(body)).await;

        assert_eq!(
            rejected.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            rejected.raw
        );
        assert_eq!(rejected.code(), "validation_failed", "{body}");
    }

    // Logout sin sesión: 204 y cookies borradas igualmente.
    let anonymous = call(&app, Method::POST, "/api/auth/logout", &[], None).await;
    assert_eq!(
        anonymous.status,
        StatusCode::NO_CONTENT,
        "{}",
        anonymous.raw
    );
    assert_eq!(anonymous.cookie("crm_access").as_deref(), Some(""));
    assert_eq!(anonymous.cookie("crm_refresh").as_deref(), Some(""));

    // Y un refresh inventado es 401, no 500.
    let bogus = call(
        &app,
        Method::POST,
        "/api/auth/refresh",
        &cookie_headers(&access, "no-es-un-refresh-token"),
        None,
    )
    .await;
    assert_eq!(bogus.status, StatusCode::UNAUTHORIZED, "{}", bogus.raw);
}

// ---------------------------------------------------------------------------
// 7. Contrato de `/api/auth` sin credenciales
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unauthenticated_calls_are_uniform_json_401() {
    let harness = Harness::start().await;
    let app = harness.app();

    let cases = [
        (Method::GET, "/api/auth/me", None),
        (Method::POST, "/api/auth/refresh", Some(r#"{"x":1}"#)),
        (Method::PATCH, "/api/auth/me", Some(r#"{"name":"Nadie"}"#)),
        (
            Method::POST,
            "/api/auth/change-password",
            Some(r#"{"current_password":"x","new_password":"y"}"#),
        ),
    ];

    for (method, uri, body) in cases {
        let mut headers = Vec::new();
        if body.is_some() {
            headers.push(json_headers());
        }
        let reply = call(&app, method.clone(), uri, &headers, body).await;

        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri}: {}",
            reply.raw
        );
        assert_eq!(reply.code(), "unauthenticated", "{method} {uri}");
        assert!(
            reply
                .header("content-type")
                .is_some_and(|value| value.contains("application/json")),
            "{method} {uri} debe responder JSON"
        );
    }

    // Y una ruta inexistente bajo /api sigue siendo 404 JSON, no la SPA.
    let missing = call(&app, Method::GET, "/api/auth/no-existe", &[], None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.raw);
    assert_eq!(missing.code(), "not_found");
}
