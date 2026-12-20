//! End-to-end contract test of authentication (docs/API.md §Autenticación and
//! §Usuarios, docs/PLAN_FASES.md §F2).
//!
//! This is the one file that exercises the surface **as a client sees it**:
//! the production router ([`crm::router::build`]) bound to a real TCP port, a
//! hand-written HTTP/1.1 client over `tokio` (no HTTP crate added to the
//! dependency surface), a real cookie jar driven by the server's `Set-Cookie`
//! headers, and a real `mongo:7` container from [`common`].
//!
//! Why a real socket instead of `oneshot`: `oneshot` never serializes the
//! request, so it cannot notice a cookie the server formats in a way no browser
//! would send back, a `Content-Length` mismatch, or chunked framing. The
//! browser flow this suite claims to cover (login → me → refresh → logout) is a
//! wire-level flow; asserting it on the wire is the point.
//!
//! Covered, in six independent scenarios (each starts its own database, so no
//! test asserts anything about host-global state):
//!
//! 1. first boot with an empty `users` collection: `seed_admin` creates exactly
//!    one administrator and its credentials open a session; a second seed is a
//!    no-op.
//! 2. login → me → refresh → **the old access still works** (stateless JWT) →
//!    logout → the old refresh tokens are `401`.
//! 3. wrong password, unknown email and a deactivated user answer with
//!    **byte-identical** bodies.
//! 4. six failed logins in a row: the sixth is `429` with `Retry-After`, and the
//!    burst demonstrably fits inside the sliding window.
//! 5. `change-password` invalidates access tokens issued before it and lets the
//!    new password in.
//! 6. the login budget is keyed on IP **and email**: failures against another
//!    address do not lock the correct user out.
//!
//! The login limiter is process-wide (`OnceLock`), so the tests that spend a
//! budget send `X-Forwarded-For` with an address reserved for that scenario
//! (TEST-NET-3, RFC 5737) — the same header a proxy would supply in
//! deployment. Distinct keys keep the parallel test threads independent without
//! resetting a limiter the other tests are using.

mod common;

use std::net::SocketAddr;
use std::time::Instant;

use common::MongoContainer;
use mongodb::bson::{Document, doc};
use mongodb::{Client as MongoClient, Database};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crm::auth::rate_limit::{LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW};
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::router;
use crm::seed::{SeedOutcome, seed_admin};
use crm::state::AppState;

const DATABASE: &str = "crm_auth_e2e";

/// Above the 32-byte minimum the configuration validates.
const SECRET: &str = "auth-e2e-secret-0123456789abcdef";

const ADMIN_EMAIL: &str = "admin.e2e@example.com";
const ADMIN_PASSWORD: &str = "admin-e2e-2026-larga";
const NEW_ADMIN_PASSWORD: &str = "admin-e2e-2026-nueva";
const MEMBER_EMAIL: &str = "miembro.e2e@example.com";
const MEMBER_PASSWORD: &str = "miembro-e2e-2026";

/// Usado por el escenario 1 y por cualquier login correcto del administrador.
const IP_ADMIN: &str = "203.0.113.10";
const IP_FLOW: &str = "203.0.113.20";
const IP_IDENTICAL: &str = "203.0.113.30";
const IP_LIMITED: &str = "203.0.113.40";
const IP_PASSWORD: &str = "203.0.113.50";
const IP_PER_EMAIL: &str = "203.0.113.60";

// ---------------------------------------------------------------------------
// Harness: real Mongo, production router, real TCP listener
// ---------------------------------------------------------------------------

struct Harness {
    /// Dropped last: its `Drop` deletes the container even after a panic.
    _container: MongoContainer,
    db: Database,
    config: Config,
    addr: SocketAddr,
    seed: SeedOutcome,
    server: JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Harness {
    /// Boots an empty database, seeds the administrator exactly the way `main`
    /// does and serves the production router on an ephemeral port.
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let mongo = MongoClient::with_uri_str(container.uri())
            .await
            .expect("el cliente de test debe conectar al contenedor");
        let db = mongo.database(DATABASE);

        // Same indexes `main` creates at startup; the unique email index is what
        // makes the seed idempotent, so it must exist before seeding.
        ensure_indexes(&db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("debe poder abrirse un puerto efímero para el test");
        let addr = listener.local_addr().expect("dirección del listener");

        let config = Config::from_input(ConfigInput {
            crm_bind: Some(addr.to_string()),
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_admin_email: Some(ADMIN_EMAIL.to_owned()),
            crm_admin_password: Some(ADMIN_PASSWORD.to_owned()),
            crm_admin_name: Some("Admin E2E".to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe validar");

        let seed = seed_admin(&db, &config)
            .await
            .expect("el primer arranque con `users` vacía debe crear el administrador");

        let app = router::build(AppState::new(config.clone(), db.clone()));
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("el servidor de test no debe terminar con error");
        });

        Self {
            _container: container,
            db,
            config,
            addr,
            seed,
            server,
        }
    }

    /// A client with its own cookie jar and its own `X-Forwarded-For`.
    fn client(&self, ip: &'static str) -> Client {
        Client::new(self.addr, ip)
    }

    async fn user_count(&self) -> u64 {
        self.db
            .collection::<Document>("users")
            .count_documents(doc! {})
            .await
            .expect("contar usuarios")
    }
}

fn login_body(email: &str, password: &str) -> String {
    json!({ "email": email, "password": password }).to_string()
}

// ---------------------------------------------------------------------------
// HTTP/1.1 client over tokio (no new dependencies)
// ---------------------------------------------------------------------------

struct Client {
    addr: SocketAddr,
    ip: &'static str,
    /// Cookies as the browser would keep them, in arrival order.
    jar: Vec<(String, String)>,
}

impl Client {
    fn new(addr: SocketAddr, ip: &'static str) -> Self {
        Self {
            addr,
            ip,
            jar: Vec::new(),
        }
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.jar
            .iter()
            .find(|(kept, _)| kept == name)
            .map(|(_, value)| value.as_str())
    }

    fn access(&self) -> String {
        self.cookie("crm_access")
            .expect("el cliente debe tener la cookie crm_access")
            .to_owned()
    }

    fn refresh(&self) -> String {
        self.cookie("crm_refresh")
            .expect("el cliente debe tener la cookie crm_refresh")
            .to_owned()
    }

    fn cookie_header(&self) -> Option<String> {
        (!self.jar.is_empty()).then(|| {
            self.jar
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    /// Applies the `Set-Cookie` headers exactly as a browser does: a value with
    /// `Max-Age=0` (or an empty one) deletes the cookie, anything else replaces
    /// it.
    fn store(&mut self, set_cookies: &[String]) {
        for raw in set_cookies {
            let Some((pair, attributes)) = raw.split_once(';') else {
                continue;
            };
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();

            let expired = value.is_empty()
                || attributes
                    .split(';')
                    .any(|attribute| attribute.trim().eq_ignore_ascii_case("max-age=0"));

            let existing = self.jar.iter().position(|(kept, _)| kept == name);

            match (existing, expired) {
                (Some(index), true) => {
                    self.jar.remove(index);
                }
                (Some(index), false) => self.jar[index].1 = value.to_owned(),
                (None, false) => self.jar.push((name.to_owned(), value.to_owned())),
                (None, true) => {}
            }
        }
    }

    /// Sends the request, keeps the cookies the server set, returns the reply.
    async fn send(&mut self, method: &str, path: &str, body: Option<&str>) -> Reply {
        let cookie = self.cookie_header();
        let reply = self.request(method, path, body, cookie.as_deref()).await;

        let set_cookies = reply.set_cookie_values();
        self.store(&set_cookies);

        reply
    }

    async fn get(&mut self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }

    async fn post(&mut self, path: &str) -> Reply {
        self.send("POST", path, None).await
    }

    async fn post_json(&mut self, path: &str, body: &str) -> Reply {
        self.send("POST", path, Some(body)).await
    }

    async fn patch_json(&mut self, path: &str, body: &str) -> Reply {
        self.send("PATCH", path, Some(body)).await
    }

    /// A request with an explicit cookie header, as a *second* browser holding
    /// a stale token would send. It never touches the jar.
    async fn get_with_cookie(&self, path: &str, cookie: &str) -> Reply {
        self.request("GET", path, None, Some(cookie)).await
    }

    /// Same, for the endpoints that only read the refresh cookie.
    async fn post_with_cookie(&self, path: &str, cookie: &str) -> Reply {
        self.request("POST", path, None, Some(cookie)).await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        cookie: Option<&str>,
    ) -> Reply {
        let addr = self.addr;
        let mut stream = TcpStream::connect(addr)
            .await
            .expect("el servidor de test debe aceptar conexiones");
        let _ = stream.set_nodelay(true);

        // `Origin` is what a browser sends on every mutating request and what
        // the CSRF guard requires whenever a session cookie travels with it.
        // Same host as `Host`, which is the production (SPA + API) case.
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\n\
             Origin: http://{addr}\r\nX-Forwarded-For: {}\r\nConnection: close\r\n",
            self.ip
        );

        if let Some(cookie) = cookie {
            head.push_str(&format!("Cookie: {cookie}\r\n"));
        }
        if let Some(body) = body {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        head.push_str("\r\n");

        stream
            .write_all(head.as_bytes())
            .await
            .expect("escribir la cabecera de la petición");
        if let Some(body) = body {
            stream
                .write_all(body.as_bytes())
                .await
                .expect("escribir el cuerpo de la petición");
        }
        stream
            .flush()
            .await
            .expect("vaciar el buffer de la petición");

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .expect("leer la respuesta completa");

        parse_reply(&raw)
    }
}

/// One parsed HTTP response: status, lowercased headers, decoded body.
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("cuerpo no JSON ({error}): {:?}", self.body))
    }

    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_owned()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every `Set-Cookie` header, verbatim and in order.
    fn set_cookie_values(&self) -> Vec<String> {
        self.headers
            .iter()
            .filter(|(header, _)| header == "set-cookie")
            .map(|(_, value)| value.clone())
            .collect()
    }

    fn retry_after(&self) -> u64 {
        self.header("retry-after")
            .unwrap_or_else(|| panic!("el 429 debe traer Retry-After; cuerpo: {}", self.body))
            .parse()
            .expect("Retry-After son segundos enteros")
    }
}

fn parse_reply(raw: &[u8]) -> Reply {
    let Some(split) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
        panic!(
            "respuesta HTTP sin fin de cabeceras: {:?}",
            String::from_utf8_lossy(raw)
        );
    };

    let head_end = split;
    let body_start = split + 4;

    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.lines();

    let status_line = lines.next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("respuesta HTTP ilegible: {status_line:?}"));

    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();

    let chunked = headers
        .iter()
        .any(|(name, value)| name == "transfer-encoding" && value.eq_ignore_ascii_case("chunked"));

    let body = if chunked {
        decode_chunked(&raw[body_start..])
    } else {
        String::from_utf8_lossy(&raw[body_start..]).into_owned()
    };

    Reply {
        status,
        headers,
        body,
    }
}

fn decode_chunked(raw: &[u8]) -> String {
    let mut decoded = Vec::new();
    let mut cursor = 0;

    loop {
        let line_end = raw[cursor..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .unwrap_or_else(|| panic!("chunk sin fin de línea en {:?}", raw));

        let size_field = String::from_utf8_lossy(&raw[cursor..cursor + line_end]).into_owned();
        let size =
            usize::from_str_radix(size_field.split(';').next().unwrap_or_default().trim(), 16)
                .unwrap_or_else(|_| panic!("tamaño de chunk ilegible: {size_field:?}"));

        cursor += line_end + 2;
        if size == 0 {
            break;
        }

        decoded.extend_from_slice(&raw[cursor..cursor + size]);
        cursor += size + 2;
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

// ---------------------------------------------------------------------------
// 1. Primer arranque: seed_admin y login con las credenciales del seed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_first_boot_seeds_one_admin_and_its_credentials_open_a_session() {
    let harness = Harness::start().await;

    // `start` already ran `seed_admin` against an empty collection.
    match &harness.seed {
        SeedOutcome::Created { email, .. } => {
            assert_eq!(email, ADMIN_EMAIL, "el seed usa el email de la config");
        }
        other => panic!("el primer arranque debe crear el administrador, fue {other:?}"),
    }
    assert_eq!(
        harness.user_count().await,
        1,
        "el primer arranque crea exactamente un usuario"
    );

    // Second boot: `users` is no longer empty, so nothing is created nor reset.
    let second = seed_admin(&harness.db, &harness.config)
        .await
        .expect("un segundo seed con usuarios existentes no puede fallar");
    assert_eq!(
        second,
        SeedOutcome::Skipped { users: 1 },
        "el segundo arranque no duplica el administrador"
    );
    assert_eq!(harness.user_count().await, 1);

    // The seeded credentials work on the real wire.
    let mut client = harness.client(IP_ADMIN);
    let login = client
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;

    assert_eq!(login.status, 200, "cuerpo: {}", login.body);

    let user = &login.json()["user"];
    assert_eq!(user["email"], ADMIN_EMAIL);
    assert_eq!(user["role"], "admin");
    assert!(
        !login.body.contains("password_hash") && !login.body.contains("token_version"),
        "la respuesta no filtra secretos: {}",
        login.body
    );

    assert_eq!(
        login.set_cookie_values().len(),
        2,
        "el login emite crm_access y crm_refresh"
    );
    assert!(client.cookie("crm_access").is_some());
    assert!(client.cookie("crm_refresh").is_some());

    let me = client.get("/api/auth/me").await;
    assert_eq!(me.status, 200, "cuerpo: {}", me.body);
    assert_eq!(me.json()["user"]["email"], ADMIN_EMAIL);
}

// ---------------------------------------------------------------------------
// 2. login → me → refresh → logout
// ---------------------------------------------------------------------------

#[tokio::test]
async fn login_me_refresh_logout_rotates_tokens_and_kills_the_old_refresh() {
    let harness = Harness::start().await;
    let mut client = harness.client(IP_FLOW);

    let login = client
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(login.status, 200, "cuerpo: {}", login.body);

    let first_access = client.access();
    let first_refresh = client.refresh();

    let me = client.get("/api/auth/me").await;
    assert_eq!(me.status, 200, "cuerpo: {}", me.body);
    assert_eq!(me.json()["user"]["role"], "admin");

    // Refresh: the opaque token rotates and a new pair replaces the jar.
    let refreshed = client.post("/api/auth/refresh").await;
    assert_eq!(refreshed.status, 200, "cuerpo: {}", refreshed.body);

    let second_access = client.access();
    let second_refresh = client.refresh();
    assert_ne!(
        second_refresh, first_refresh,
        "el refresh token gira en cada uso"
    );

    // The access token is a stateless JWT: the one issued before the rotation
    // keeps working until it expires (docs/API.md §Autenticación, "Alcance del
    // logout"). Asserting it here is what stops a later refactor from turning
    // refresh into an access revocation.
    let old_access = client
        .get_with_cookie("/api/auth/me", &format!("crm_access={first_access}"))
        .await;
    assert_eq!(
        old_access.status, 200,
        "el access anterior sigue valiendo hasta expirar: {}",
        old_access.body
    );

    let new_access_me = client
        .get_with_cookie("/api/auth/me", &format!("crm_access={second_access}"))
        .await;
    assert_eq!(new_access_me.status, 200, "cuerpo: {}", new_access_me.body);

    // Logout: 204, both cookies deleted by the response and by the jar.
    let logout = client.post("/api/auth/logout").await;
    assert_eq!(logout.status, 204, "cuerpo: {}", logout.body);
    assert!(
        client.jar.is_empty(),
        "logout borra ambas cookies; el jar conserva {:?}",
        client.jar
    );
    for raw in logout.set_cookie_values() {
        assert!(raw.contains("Max-Age=0"), "borrado inmediato: {raw}");
    }

    // The refresh that logout revoked no longer buys a session…
    let after_logout = client
        .post_with_cookie(
            "/api/auth/refresh",
            &format!("crm_refresh={second_refresh}"),
        )
        .await;
    assert_eq!(after_logout.status, 401, "cuerpo: {}", after_logout.body);
    assert_eq!(after_logout.code(), "unauthenticated");

    // …and neither does the one that was already rotated away.
    let rotated_away = client
        .post_with_cookie("/api/auth/refresh", &format!("crm_refresh={first_refresh}"))
        .await;
    assert_eq!(rotated_away.status, 401, "cuerpo: {}", rotated_away.body);
    assert_eq!(rotated_away.code(), "unauthenticated");

    // Documented compromise: the access token survives logout for its TTL.
    let orphan_access = client
        .get_with_cookie("/api/auth/me", &format!("crm_access={second_access}"))
        .await;
    assert_eq!(
        orphan_access.status, 200,
        "un JWT ya emitido no se revoca con logout: {}",
        orphan_access.body
    );
}

// ---------------------------------------------------------------------------
// 3. Los tres fallos de login son indistinguibles byte a byte
// ---------------------------------------------------------------------------

#[tokio::test]
async fn wrong_password_unknown_email_and_deactivated_user_are_byte_identical() {
    let harness = Harness::start().await;

    // An admin session creates the member through the documented endpoint, and
    // then deactivates it: no direct Mongo write for domain state.
    let mut admin = harness.client(IP_IDENTICAL);
    let login = admin
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(login.status, 200, "cuerpo: {}", login.body);

    let created = admin
        .post_json(
            "/api/users",
            &json!({
                "email": MEMBER_EMAIL,
                "name": "Miembro E2E",
                "role": "member",
                "password": MEMBER_PASSWORD,
            })
            .to_string(),
        )
        .await;
    assert_eq!(created.status, 201, "cuerpo: {}", created.body);
    let member_id = created.json()["user"]["id"]
        .as_str()
        .expect("el alta devuelve el id")
        .to_owned();

    let deactivated = admin
        .patch_json(
            &format!("/api/users/{member_id}"),
            &json!({ "active": false }).to_string(),
        )
        .await;
    assert_eq!(deactivated.status, 200, "cuerpo: {}", deactivated.body);
    assert_eq!(deactivated.json()["active"], false);

    // Three anonymous attempts, one per failure cause.
    let mut anonymous = harness.client(IP_IDENTICAL);

    let wrong_password = anonymous
        .post_json(
            "/api/auth/login",
            &login_body(ADMIN_EMAIL, "no-es-la-contraseña-2026"),
        )
        .await;
    let unknown_email = anonymous
        .post_json(
            "/api/auth/login",
            &login_body("nadie.e2e@example.com", ADMIN_PASSWORD),
        )
        .await;
    let inactive = anonymous
        .post_json(
            "/api/auth/login",
            &login_body(MEMBER_EMAIL, MEMBER_PASSWORD),
        )
        .await;

    for (label, reply) in [
        ("contraseña mala", &wrong_password),
        ("email inexistente", &unknown_email),
        ("usuario desactivado", &inactive),
    ] {
        assert_eq!(reply.status, 401, "{label}: {}", reply.body);
        assert_eq!(reply.code(), "unauthenticated", "{label}");
        assert_eq!(
            reply.set_cookie_values().len(),
            0,
            "{label}: un 401 no emite cookies"
        );
    }

    // Byte for byte: the bodies do not reveal which of the three causes fired.
    assert_eq!(
        wrong_password.body, unknown_email.body,
        "contraseña mala y email inexistente deben ser idénticos"
    );
    assert_eq!(
        unknown_email.body, inactive.body,
        "email inexistente y usuario desactivado deben ser idénticos"
    );
    assert_eq!(wrong_password.json()["message"], "Credenciales incorrectas");
}

// ---------------------------------------------------------------------------
// 4. Seis intentos fallidos → 429 con Retry-After
// ---------------------------------------------------------------------------

#[tokio::test]
async fn six_failed_logins_get_429_with_retry_after() {
    let harness = Harness::start().await;
    let mut anonymous = harness.client(IP_LIMITED);

    let started = Instant::now();

    for attempt in 1..=LOGIN_MAX_ATTEMPTS {
        let reply = anonymous
            .post_json(
                "/api/auth/login",
                &login_body(ADMIN_EMAIL, "contraseña-incorrecta-2026"),
            )
            .await;

        assert_eq!(
            reply.status, 401,
            "intento {attempt} dentro del presupuesto: {}",
            reply.body
        );
        assert!(
            reply.header("retry-after").is_none(),
            "un 401 no anuncia Retry-After"
        );
    }

    let limited = anonymous
        .post_json(
            "/api/auth/login",
            &login_body(ADMIN_EMAIL, "contraseña-incorrecta-2026"),
        )
        .await;

    assert_eq!(
        limited.status,
        429,
        "el intento {} agota el presupuesto: {}",
        LOGIN_MAX_ATTEMPTS + 1,
        limited.body
    );
    assert_eq!(limited.code(), "rate_limited");

    let retry_after = limited.retry_after();
    assert!(retry_after >= 1, "Retry-After nunca invita a reintentar ya");
    assert!(
        retry_after <= LOGIN_WINDOW.as_secs(),
        "Retry-After no puede exceder la ventana: {retry_after} s"
    );

    // F2 fixes no latency budget, but it does fix the window: if the burst had
    // outlived it, the 429 would not prove a rate limit at all.
    let elapsed = started.elapsed();
    assert!(
        elapsed < LOGIN_WINDOW,
        "los seis intentos deben caber en la ventana; tardaron {elapsed:?}"
    );

    // The correct password does not jump the spent budget.
    let correct = anonymous
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(
        correct.status, 429,
        "con el presupuesto gastado tampoco entra la contraseña buena: {}",
        correct.body
    );
}

// ---------------------------------------------------------------------------
// 5. change-password invalida los access emitidos antes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn change_password_invalidates_previously_issued_access_tokens() {
    let harness = Harness::start().await;
    let mut client = harness.client(IP_PASSWORD);

    let login = client
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(login.status, 200, "cuerpo: {}", login.body);

    let stale_access = client.access();
    let stale_refresh = client.refresh();

    let changed = client
        .post_json(
            "/api/auth/change-password",
            &json!({
                "current_password": ADMIN_PASSWORD,
                "new_password": NEW_ADMIN_PASSWORD,
            })
            .to_string(),
        )
        .await;
    assert_eq!(changed.status, 200, "cuerpo: {}", changed.body);
    assert!(
        !changed.body.contains("password_hash") && !changed.body.contains("argon2"),
        "el cambio no devuelve el hash: {}",
        changed.body
    );

    let fresh_access = client.access();
    assert!(
        !client.jar.is_empty(),
        "change-password entrega un par nuevo de cookies"
    );
    assert_ne!(client.refresh(), stale_refresh, "la sesión se renueva");

    // The token issued before the change is dead: `token_version` went up.
    let old_access = client
        .get_with_cookie("/api/auth/me", &format!("crm_access={stale_access}"))
        .await;
    assert_eq!(
        old_access.status, 401,
        "el access anterior al cambio ya no vale: {}",
        old_access.body
    );
    assert_eq!(old_access.code(), "unauthenticated");

    // The refresh issued before the change was revoked too.
    let old_refresh = client
        .post_with_cookie("/api/auth/refresh", &format!("crm_refresh={stale_refresh}"))
        .await;
    assert_eq!(old_refresh.status, 401, "cuerpo: {}", old_refresh.body);

    // The pair delivered by the change works.
    let fresh_me = client
        .get_with_cookie("/api/auth/me", &format!("crm_access={fresh_access}"))
        .await;
    assert_eq!(fresh_me.status, 200, "cuerpo: {}", fresh_me.body);

    // Login with the old password fails; with the new one it succeeds.
    let mut anonymous = harness.client(IP_PASSWORD);
    let old_password = anonymous
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(
        old_password.status, 401,
        "la contraseña anterior ya no entra: {}",
        old_password.body
    );

    let new_password = anonymous
        .post_json(
            "/api/auth/login",
            &login_body(ADMIN_EMAIL, NEW_ADMIN_PASSWORD),
        )
        .await;
    assert_eq!(
        new_password.status, 200,
        "la contraseña nueva sí entra: {}",
        new_password.body
    );

    let me = anonymous.get("/api/auth/me").await;
    assert_eq!(me.status, 200, "cuerpo: {}", me.body);
}

// ---------------------------------------------------------------------------
// 6. El presupuesto de login es por IP + email, no por IP
// ---------------------------------------------------------------------------

#[tokio::test]
async fn failures_against_another_email_do_not_lock_the_correct_user() {
    let harness = Harness::start().await;

    // One IP, two emails: the attacker burns their own bucket on a made-up
    // address, never touching the administrator's key.
    let mut attacker = harness.client(IP_PER_EMAIL);
    for attempt in 1..=LOGIN_MAX_ATTEMPTS {
        let reply = attacker
            .post_json(
                "/api/auth/login",
                &login_body("intruso.e2e@example.com", "adivinando-2026"),
            )
            .await;
        assert_eq!(
            reply.status, 401,
            "intento {attempt} del atacante: {}",
            reply.body
        );
    }

    let blocked = attacker
        .post_json(
            "/api/auth/login",
            &login_body("intruso.e2e@example.com", "adivinando-2026"),
        )
        .await;
    assert_eq!(
        blocked.status, 429,
        "el presupuesto del email atacado está gastado: {}",
        blocked.body
    );

    // Same source IP, different email ⇒ different key ⇒ the real user is in.
    let mut admin = harness.client(IP_PER_EMAIL);
    let login = admin
        .post_json("/api/auth/login", &login_body(ADMIN_EMAIL, ADMIN_PASSWORD))
        .await;
    assert_eq!(
        login.status, 200,
        "los fallos de otro email no bloquean al usuario correcto: {}",
        login.body
    );

    let me = admin.get("/api/auth/me").await;
    assert_eq!(me.status, 200, "cuerpo: {}", me.body);
    assert_eq!(me.json()["user"]["email"], ADMIN_EMAIL);

    // A successful login resets only its own key: the attacked address stays
    // limited instead of being freed by someone else's session.
    let still_blocked = admin
        .post_json(
            "/api/auth/login",
            &login_body("intruso.e2e@example.com", "adivinando-2026"),
        )
        .await;
    assert_eq!(
        still_blocked.status, 429,
        "el reset es por clave, no global: {}",
        still_blocked.body
    );
    assert!(still_blocked.retry_after() >= 1);
}
