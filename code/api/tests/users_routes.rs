//! Integration tests for `GET/POST /api/users`, `PATCH /api/users/:id` and
//! `POST /api/users/:id/reset-password`, against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (ephemeral port,
//! removed on `Drop`), applies the production indexes and mounts the *real*
//! router ([`crm::router::build`]) with the production extractors, CSRF guard
//! and rate limits. Requests authenticate with a bearer token (not a cookie) so
//! the CSRF guard — which only gates cookie-carrying mutations — does not turn
//! every PATCH into a 403 for an unrelated reason.
//!
//! Covered:
//!
//! 1. `member` gets `403` on every users route; anonymous gets `401`.
//! 2. An admin creates a user; the response has no secrets and the document
//!    has an Argon2id hash.
//! 3. An alta without password returns a temporary one and sets
//!    `must_change_password`, and that password authenticates (the steps the
//!    login handler performs: `find_by_email` + `verify_password`).
//! 4. A duplicate email —case/space-insensitive, also against a deactivated
//!    user— is `409 conflict`.
//! 5. `reset-password` returns the temporary once, bumps `token_version` and
//!    kills the previous access token.
//! 6. The last active admin can be neither demoted nor deactivated (`422`).
//! 7. `GET /api/users` never serializes `password_hash` or `token_version`, and
//!    its filters/cursor work.
//! 8. Deactivating bumps `token_version`, revokes sessions and blocks the token.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::MongoContainer;
use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::SessionRepo;
use crm::auth::jwt::TokenIssuer;
use crm::auth::password::verify_password;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::users::{CreateUser, Role, User, UserRepo, UserService};
use crm::router;
use crm::state::AppState;

const SECRET: &str = "users-routes-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_users_routes_test";
const ALLOWED_ORIGIN: &str = "http://localhost:5173";
const INITIAL_PASSWORD: &str = "inicial-2026-larga";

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

        let service = UserService::from_db(&db);

        Self {
            container,
            db,
            service,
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

    /// Router de producción completo (`/api/users` incluido).
    fn app(&self) -> Router {
        router::build(self.state())
    }

    fn repo(&self) -> UserRepo {
        UserRepo::new(&self.db)
    }

    /// Crea un usuario por el camino real y lo devuelve.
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

    async fn admin(&self, email: &str) -> User {
        self.create_user(email, Role::Admin).await
    }

    /// Documento crudo, para comprobar lo que de verdad se guardó.
    async fn raw_user(&self, id: &str) -> Document {
        self.db
            .collection::<Document>("users")
            .find_one(doc! { "_id": id })
            .await
            .expect("leer usuario")
            .expect("el usuario existe en Mongo")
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

    fn message(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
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

/// Petición autenticada con bearer y, si hay cuerpo, JSON.
async fn api(app: &Router, method: Method, uri: &str, token: &str, body: Option<&str>) -> Reply {
    let mut headers = vec![bearer(token)];
    if body.is_some() {
        headers.push(json_headers());
    }

    call(app, method, uri, &headers, body).await
}

// ---------------------------------------------------------------------------
// Autorización
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_member_gets_forbidden_on_every_users_route_and_anonymous_gets_401() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let member = harness
        .create_user("member@example.com", Role::Member)
        .await;

    let app = harness.app();
    let member_token = token_for(&member);
    let admin_token = token_for(&admin);

    let cases = [
        (Method::GET, "/api/users".to_owned(), None::<&str>),
        (
            Method::POST,
            "/api/users".to_owned(),
            Some(r#"{"email":"nuevo@example.com","name":"Nuevo"}"#),
        ),
        (
            Method::PATCH,
            format!("/api/users/{}", admin.id),
            Some(r#"{"name":"Otro"}"#),
        ),
        (
            Method::POST,
            format!("/api/users/{}/reset-password", member.id),
            None,
        ),
    ];

    for (method, uri, body) in &cases {
        let reply = api(&app, method.clone(), uri, &member_token, *body).await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "{} {uri} debe ser 403 para un member: {}",
            method,
            reply.raw
        );
        assert_eq!(reply.code(), "forbidden");
    }

    // Sin credenciales, 401 uniforme antes de mirar el rol.
    let anonymous = call(&app, Method::GET, "/api/users", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    // Y el admin pasa la puerta.
    let as_admin = api(&app, Method::GET, "/api/users", &admin_token, None).await;
    assert_eq!(as_admin.status, StatusCode::OK, "{}", as_admin.raw);
}

// ---------------------------------------------------------------------------
// Alta
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_admin_creates_a_user_with_a_normalized_email_and_a_hashed_password() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let payload = json!({
        "email": "  Marta.Ruiz@Acme.ES ",
        "name": "  Marta   Ruiz ",
        "role": "member",
        "password": INITIAL_PASSWORD,
    })
    .to_string();

    let reply = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(payload.as_str()),
    )
    .await;

    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.raw);
    let body = reply.body.as_ref().expect("cuerpo JSON");
    assert!(
        body.get("temporary_password").is_none(),
        "con contraseña propia no se devuelve ninguna temporal"
    );

    let user = &body["user"];
    assert_eq!(user["email"], "marta.ruiz@acme.es");
    assert_eq!(user["name"], "Marta Ruiz");
    assert_eq!(user["role"], "member");
    assert_eq!(user["locale"], "es");
    assert_eq!(user["active"], true);
    assert_eq!(user["must_change_password"], false);

    // La respuesta no filtra secretos.
    assert!(!reply.raw.contains("password_hash"), "{}", reply.raw);
    assert!(!reply.raw.contains("token_version"), "{}", reply.raw);
    assert!(!reply.raw.contains("argon2"), "{}", reply.raw);

    let id = user["id"].as_str().expect("id").to_owned();
    assert_eq!(
        Uuid::parse_str(&id).expect("uuid").get_version_num(),
        7,
        "los ids son UUIDv7"
    );

    let raw = harness.raw_user(&id).await;
    let hash = raw.get_str("password_hash").expect("hash guardado");
    assert!(hash.starts_with("$argon2id$v=19$"), "{hash}");
    assert_ne!(hash, INITIAL_PASSWORD, "nunca se guarda en claro");
    assert!(verify_password(INITIAL_PASSWORD, hash).expect("hash válido"));
    assert_eq!(
        raw.get("token_version").and_then(Bson::as_i64),
        Some(0),
        "el alta nace en 0"
    );
    assert!(raw.get_bool("active").expect("active"));
    assert_eq!(raw.get_str("created_by").expect("created_by"), admin.id);
    assert_eq!(raw.get_str("updated_by").expect("updated_by"), admin.id);
    assert_eq!(raw.get_str("locale").expect("locale"), "es");
}

#[tokio::test]
async fn an_alta_without_password_returns_a_temporary_that_logs_in() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let reply = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"nuevo@acme.es","name":"Nuevo"}"#),
    )
    .await;

    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.raw);
    let body = reply.body.as_ref().expect("cuerpo");
    let temporary = body["temporary_password"]
        .as_str()
        .expect("la temporal viene en la respuesta")
        .to_owned();

    assert_eq!(temporary.chars().count(), 20);
    assert_eq!(body["user"]["role"], "member", "rol por defecto");
    assert_eq!(body["user"]["must_change_password"], true);

    // Lo que hará el login de F2-04B: buscar por email (normalizando) y
    // verificar la contraseña. Con la temporal funciona y queda marcado el
    // cambio pendiente.
    let stored = harness
        .service
        .find_by_email("  NUEVO@Acme.es ")
        .await
        .expect("buscar por email")
        .expect("el usuario existe");
    assert_eq!(stored.email, "nuevo@acme.es");
    assert!(stored.must_change_password);
    assert!(
        verify_password(&temporary, &stored.password_hash).expect("hash válido"),
        "la temporal debe autenticar"
    );
    assert!(!verify_password("otra-cosa", &stored.password_hash).expect("hash válido"));
}

#[tokio::test]
async fn a_duplicate_email_is_a_conflict_including_against_a_deactivated_user() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let created = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"dup@acme.es","name":"Dup","password":"contrasena-larga-1"}"#),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.raw);
    let id = created.body.as_ref().unwrap()["user"]["id"]
        .as_str()
        .expect("id")
        .to_owned();

    // Mismo email con otras mayúsculas y espacios: es el mismo usuario.
    let duplicate = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"  DUP@Acme.es ","name":"Otro","password":"contrasena-larga-2"}"#),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT, "{}", duplicate.raw);
    assert_eq!(duplicate.code(), "conflict");
    assert!(
        duplicate.message().contains(&id),
        "el mensaje debe llevar el id existente: {}",
        duplicate.message()
    );

    // Desactivar no libera el email: el índice es total y reactivar es el
    // camino correcto.
    let deactivated = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{id}"),
        &admin_token,
        Some(r#"{"active":false}"#),
    )
    .await;
    assert_eq!(deactivated.status, StatusCode::OK, "{}", deactivated.raw);

    let again = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"dup@acme.es","name":"Tercero"}"#),
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.raw);
}

// ---------------------------------------------------------------------------
// Reset de contraseña
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reset_password_returns_the_temporary_once_and_kills_the_previous_token() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let member = harness
        .create_user("member@example.com", Role::Member)
        .await;
    let app = harness.app();
    let admin_token = token_for(&admin);
    let old_token = token_for(&member);

    // El token viejo funciona (autentica; el 403 es por rol, no por sesión).
    let before = api(&app, Method::GET, "/api/users", &old_token, None).await;
    assert_eq!(before.status, StatusCode::FORBIDDEN, "{}", before.raw);

    let reply = api(
        &app,
        Method::POST,
        &format!("/api/users/{}/reset-password", member.id),
        &admin_token,
        None,
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    let body = reply.body.as_ref().expect("cuerpo");
    let temporary = body["temporary_password"]
        .as_str()
        .expect("la temporal se devuelve una vez")
        .to_owned();
    assert_eq!(temporary.chars().count(), 20);
    assert_eq!(body["user"]["must_change_password"], true);
    assert!(
        body["user"].get("token_version").is_none(),
        "la versión de token no se expone"
    );
    assert!(!reply.raw.contains("argon2"), "{}", reply.raw);

    // `token_version` sube y el token anterior deja de valer.
    let raw = harness.raw_user(&member.id).await;
    assert_eq!(
        raw.get("token_version").and_then(Bson::as_i64),
        Some(1),
        "el reset sube la versión una vez: {raw:?}"
    );

    let stale = api(&app, Method::GET, "/api/users", &old_token, None).await;
    assert_eq!(stale.status, StatusCode::UNAUTHORIZED, "{}", stale.raw);
    assert_eq!(stale.code(), "unauthenticated");

    // El login posterior con la temporal funciona y pide cambio.
    let stored = harness
        .service
        .find_by_email(&member.email)
        .await
        .expect("buscar")
        .expect("existe");
    assert!(verify_password(&temporary, &stored.password_hash).expect("hash"));
    assert!(stored.must_change_password);

    // Una segunda llamada entrega otra temporal: la primera ya no sirve.
    let second = api(
        &app,
        Method::POST,
        &format!("/api/users/{}/reset-password", member.id),
        &admin_token,
        Some("{}"),
    )
    .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    let second_temporary = second.body.as_ref().unwrap()["temporary_password"]
        .as_str()
        .expect("temporal")
        .to_owned();
    assert_ne!(second_temporary, temporary);

    let stored = harness.repo().get(&member.id).await.unwrap().unwrap();
    assert_eq!(stored.token_version, 2);
    assert!(
        verify_password(&second_temporary, &stored.password_hash).expect("hash"),
        "la temporal vigente es la última"
    );
    assert!(
        !verify_password(&temporary, &stored.password_hash).expect("hash"),
        "la temporal anterior ya no autentica"
    );
}

#[tokio::test]
async fn reset_password_refuses_a_body_that_tries_to_choose_the_password() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let reply = api(
        &app,
        Method::POST,
        &format!("/api/users/{}/reset-password", admin.id),
        &admin_token,
        Some(r#"{"password":"la-elijo-yo"}"#),
    )
    .await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.raw);
    assert_eq!(reply.code(), "validation_failed");

    // El token sigue valiendo: el reset rechazado no tocó nada.
    let still_valid = api(&app, Method::GET, "/api/users", &admin_token, None).await;
    assert_eq!(still_valid.status, StatusCode::OK, "{}", still_valid.raw);
}

// ---------------------------------------------------------------------------
// Reglas de edición
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_last_active_admin_can_be_neither_demoted_nor_deactivated() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);
    let path = format!("/api/users/{}", admin.id);

    for body in [r#"{"role":"member"}"#, r#"{"active":false}"#] {
        let reply = api(&app, Method::PATCH, &path, &admin_token, Some(body)).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body} → {}",
            reply.raw
        );
        assert_eq!(reply.code(), "rule_violation");
        assert!(reply.message().contains("último administrador"));
    }

    // Nada cambió.
    let raw = harness.raw_user(&admin.id).await;
    assert_eq!(raw.get_str("role").expect("role"), "admin");
    assert!(raw.get_bool("active").expect("active"));

    // Con un segundo admin, degradar al primero es legítimo.
    let second = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(
            r#"{"email":"admin2@acme.es","name":"Admin Dos","role":"admin",
                "password":"otra-contrasena-larga"}"#,
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.raw);

    let demoted = api(
        &app,
        Method::PATCH,
        &path,
        &admin_token,
        Some(r#"{"role":"member"}"#),
    )
    .await;
    assert_eq!(demoted.status, StatusCode::OK, "{}", demoted.raw);
    assert_eq!(demoted.body.as_ref().unwrap()["role"], "member");

    // Ahora el que queda es el segundo: desactivarlo es un 422. Su token hay
    // que firmarlo de nuevo: el anterior era del admin degradado, cuyo rol ya
    // se lee de la base (`member` → 403 en la siguiente petición).
    let forbidden = api(&app, Method::GET, "/api/users", &admin_token, None).await;
    assert_eq!(
        forbidden.status,
        StatusCode::FORBIDDEN,
        "degradar surte efecto sin esperar a que caduque el token"
    );

    let second_id = second.body.as_ref().unwrap()["user"]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let second_user = harness
        .repo()
        .get(&second_id)
        .await
        .expect("leer el segundo admin")
        .expect("existe");
    let second_token = token_for(&second_user);

    let blocked = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{second_id}"),
        &second_token,
        Some(r#"{"active":false}"#),
    )
    .await;
    assert_eq!(
        blocked.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        blocked.raw
    );
    assert_eq!(blocked.code(), "rule_violation");
}

#[tokio::test]
async fn patching_rejects_empty_or_unknown_bodies_and_a_missing_user_is_404() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let empty = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{}", admin.id),
        &admin_token,
        Some("{}"),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.raw);
    assert_eq!(empty.code(), "validation_failed");

    let unknown = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{}", admin.id),
        &admin_token,
        Some(r#"{"password_hash":"x"}"#),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.raw);
    assert_eq!(unknown.code(), "validation_failed");

    let missing = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{}", Uuid::now_v7()),
        &admin_token,
        Some(r#"{"name":"Nadie"}"#),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.raw);
    assert_eq!(missing.code(), "not_found");
}

#[tokio::test]
async fn deactivating_bumps_the_token_version_revokes_sessions_and_blocks_access() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let member = harness
        .create_user("member@example.com", Role::Member)
        .await;
    let app = harness.app();
    let admin_token = token_for(&admin);
    let member_token = token_for(&member);

    // Una sesión de refresh viva antes de desactivar.
    SessionRepo::new(&harness.db)
        .create(&member.id, Some("test"), None)
        .await
        .expect("crear sesión");

    let reply = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{}", member.id),
        &admin_token,
        Some(r#"{"active":false}"#),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    assert_eq!(reply.body.as_ref().unwrap()["active"], false);

    let raw = harness.raw_user(&member.id).await;
    assert!(!raw.get_bool("active").expect("active"));
    assert_eq!(
        raw.get("token_version").and_then(Bson::as_i64),
        Some(1),
        "desactivar sube la versión una vez: {raw:?}"
    );
    assert_eq!(
        raw.get_str("created_by").expect("created_by"),
        "seed",
        "la autoría histórica se conserva"
    );

    let live_sessions = harness
        .db
        .collection::<Document>("sessions")
        .count_documents(doc! { "user_id": &member.id, "revoked_at": Bson::Null })
        .await
        .expect("contar sesiones");
    assert_eq!(live_sessions, 0, "desactivar revoca las sesiones vivas");

    let blocked = api(&app, Method::GET, "/api/users", &member_token, None).await;
    assert_eq!(blocked.status, StatusCode::UNAUTHORIZED, "{}", blocked.raw);
}

// ---------------------------------------------------------------------------
// Listado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_listing_never_serializes_secrets_and_honours_filters_and_cursor() {
    let harness = Harness::start().await;
    let admin = harness.admin("admin@example.com").await;
    let app = harness.app();
    let admin_token = token_for(&admin);

    let active = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"a@acme.es","name":"Ana","password":"contrasena-larga-a"}"#),
    )
    .await;
    assert_eq!(active.status, StatusCode::CREATED, "{}", active.raw);

    let inactive = api(
        &app,
        Method::POST,
        "/api/users",
        &admin_token,
        Some(r#"{"email":"b@acme.es","name":"Bea","password":"contrasena-larga-b"}"#),
    )
    .await;
    assert_eq!(inactive.status, StatusCode::CREATED, "{}", inactive.raw);
    let inactive_id = inactive.body.as_ref().unwrap()["user"]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let deactivated = api(
        &app,
        Method::PATCH,
        &format!("/api/users/{inactive_id}"),
        &admin_token,
        Some(r#"{"active":false}"#),
    )
    .await;
    assert_eq!(deactivated.status, StatusCode::OK, "{}", deactivated.raw);

    let listing = api(&app, Method::GET, "/api/users?limit=50", &admin_token, None).await;
    assert_eq!(listing.status, StatusCode::OK, "{}", listing.raw);

    assert!(!listing.raw.contains("password_hash"), "{}", listing.raw);
    assert!(!listing.raw.contains("token_version"), "{}", listing.raw);
    assert!(!listing.raw.contains("$argon2id"), "{}", listing.raw);

    let body = listing.body.as_ref().expect("cuerpo");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 3);
    assert_eq!(body["total"], 3);
    assert_eq!(body["next_cursor"], Value::Null);

    for item in items {
        let object = item.as_object().expect("objeto");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "active",
                "created_at",
                "email",
                "id",
                "kind",
                "last_login_at",
                "locale",
                "must_change_password",
                "name",
                "role",
                "theme",
                "updated_at"
            ],
            "la fila no incluye ningún campo fuera de AdminUser"
        );
    }

    // Filtros: `active` y prefijo de email/nombre.
    let only_active = api(
        &app,
        Method::GET,
        "/api/users?active=true",
        &admin_token,
        None,
    )
    .await;
    assert_eq!(only_active.status, StatusCode::OK, "{}", only_active.raw);
    let active_items = only_active.body.as_ref().unwrap()["items"]
        .as_array()
        .expect("items");
    assert_eq!(active_items.len(), 2);
    assert!(active_items.iter().all(|item| item["active"] == true));

    let by_name = api(&app, Method::GET, "/api/users?q=Bea", &admin_token, None).await;
    assert_eq!(by_name.status, StatusCode::OK, "{}", by_name.raw);
    let names: Vec<&str> = by_name.body.as_ref().unwrap()["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    assert_eq!(names, ["Bea"]);

    // Paginación keyset: dos páginas de uno, sin repetir el mismo usuario.
    let first = api(&app, Method::GET, "/api/users?limit=1", &admin_token, None).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.raw);
    let first_body = first.body.as_ref().expect("cuerpo");
    assert_eq!(first_body["items"].as_array().expect("items").len(), 1);
    let cursor = first_body["next_cursor"]
        .as_str()
        .expect("hay página siguiente")
        .to_owned();

    let second = api(
        &app,
        Method::GET,
        &format!("/api/users?limit=1&cursor={cursor}"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    let second_body = second.body.as_ref().expect("cuerpo");
    assert_ne!(
        first_body["items"][0]["id"], second_body["items"][0]["id"],
        "el cursor no repite la primera fila"
    );

    let corrupt = api(
        &app,
        Method::GET,
        "/api/users?cursor=no-es-un-cursor",
        &admin_token,
        None,
    )
    .await;
    assert_eq!(corrupt.status, StatusCode::BAD_REQUEST, "{}", corrupt.raw);
    assert_eq!(corrupt.code(), "invalid_cursor");
}
