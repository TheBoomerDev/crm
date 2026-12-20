//! Integration tests for the MCP Streamable HTTP transport on `/mcp` (F6),
//! against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (ephemeral port,
//! removed on `Drop`), applies the production indexes and mounts the *real*
//! router ([`crm::router::build`]), which already carries the MCP routes, the
//! API-key extractor and the scope rules.
//!
//! What is proven here, in order:
//!
//! 1. An unauthenticated POST is rejected by the middleware **before** rmcp: the
//!    same JSON `401 invalid_api_key` as the REST surface, and no session id.
//! 2. A `read` key completes the `initialize` handshake and gets a session.
//! 3. `tools/list` inside that session returns the 19 documented tools.
//! 4. A `read` key calling a write tool gets an `insufficient_scope` protocol
//!    error (not an HTTP error: the transport itself is fine).
//! 5. `DELETE /mcp` closes the session with `202`.
//!
//! Notes for whoever edits this file:
//!
//! - Every request must carry `Host: localhost`: the transport's `allowed_hosts`
//!   check runs before the JSON-RPC layer and answers `400`/`403` otherwise.
//! - `Accept` must include `text/event-stream`. rmcp answers POSTs with SSE in
//!   the default (legacy session) mode, so this file parses `data:` frames
//!   instead of expecting a single JSON body.

mod common;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use common::MongoContainer;
use mongodb::Client;
use serde_json::{Value, json};
use tower::ServiceExt;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::users::{CreateUser, Role, User, UserService};
use crm::router;
use crm::state::AppState;

const SECRET: &str = "mcp-transport-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_mcp_transport_test";
const ALLOWED_ORIGIN: &str = "http://localhost:5173";
const INITIAL_PASSWORD: &str = "inicial-2026-larga";
const PROTOCOL_VERSION: &str = "2025-06-18";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    container: MongoContainer,
    state: AppState,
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

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_cors_origins: Some(ALLOWED_ORIGIN.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            crm_mcp_allowed_hosts: Some("localhost".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        Self {
            container,
            state: AppState::new(config, db.clone()),
            users: UserService::from_db(&db),
        }
    }

    fn app(&self) -> axum::Router {
        router::build(self.state.clone())
    }

    async fn admin(&self, email: &str) -> User {
        self.users
            .create(
                CreateUser {
                    email: email.to_owned(),
                    name: "Admin de test".to_owned(),
                    role: Some(Role::Admin),
                    kind: None,
                    locale: None,
                    password: Some(INITIAL_PASSWORD.to_owned()),
                },
                "seed",
            )
            .await
            .expect("crear el admin de test")
            .0
    }
}

fn token_for(user: &User) -> String {
    TokenIssuer::with_secret(SECRET)
        .expect("el secreto de test mide más de 32 bytes")
        .issue(&user.id, user.role.as_str(), user.token_version)
        .expect("firmar el token de test")
}

/// Respuesta de una petición: estado, cabeceras y texto crudo.
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    raw: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// First JSON-RPC payload of an SSE body (`data: {...}`), if any.
    fn sse_json(&self) -> Option<Value> {
        self.raw
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .find_map(|payload| serde_json::from_str::<Value>(payload).ok())
    }
}

async fn send(app: &axum::Router, request: Request<Body>) -> Reply {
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
        raw: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// `POST /mcp` with the headers the transport requires.
fn post_mcp(key: Option<&str>, session: Option<&str>, body: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");

    if let Some(key) = key {
        builder = builder.header("authorization", format!("Bearer {key}"));
    }
    if let Some(session) = session {
        builder = builder
            .header("mcp-session-id", session)
            .header("mcp-protocol-version", PROTOCOL_VERSION);
    }

    builder.body(Body::from(body.to_owned())).expect("petición")
}

fn initialize_body() -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "crm-tests", "version": "0" }
        }
    })
    .to_string()
}

fn rpc_body(id: u64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

/// Opens a session and returns its id.
async fn open_session(app: &axum::Router, key: &str) -> String {
    let reply = send(app, post_mcp(Some(key), None, &initialize_body())).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "initialize debe responder 200: {}",
        reply.raw
    );
    reply
        .header("mcp-session-id")
        .expect("initialize devuelve mcp-session-id")
        .to_owned()
}

/// Creates an API key over the real REST surface and returns the full key.
async fn create_key(app: &axum::Router, jwt: &str, name: &str, scopes: &[&str]) -> String {
    let payload = json!({ "name": name, "scopes": scopes }).to_string();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/api-keys")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {jwt}"))
        .body(Body::from(payload))
        .expect("petición");

    let reply = send(app, request).await;
    assert_eq!(
        reply.status,
        StatusCode::CREATED,
        "crear la API key: {}",
        reply.raw
    );

    let body: Value = serde_json::from_str(&reply.raw).expect("respuesta JSON");
    body["key"]
        .as_str()
        .expect("la respuesta trae la key completa")
        .to_owned()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unauthenticated_requests_get_the_rest_401_and_no_session() {
    let harness = Harness::start().await;
    let app = harness.app();

    let reply = send(&app, post_mcp(None, None, &initialize_body())).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.raw);
    assert_eq!(reply.header("content-type"), Some("application/json"));
    let body: Value = serde_json::from_str(&reply.raw).expect("el 401 es JSON");
    assert_eq!(body["code"], "invalid_api_key");
    assert!(
        reply.header("mcp-session-id").is_none(),
        "una petición no autenticada nunca abre sesión"
    );

    harness.container.remove();
}

#[tokio::test]
async fn a_read_key_completes_the_handshake_and_lists_the_tools() {
    let harness = Harness::start().await;
    let app = harness.app();
    let admin = harness.admin("mcp-init@example.com").await;
    let key = create_key(&app, &token_for(&admin), "mcp-read", &["read"]).await;

    let session = open_session(&app, &key).await;

    let init = send(&app, post_mcp(Some(&key), None, &initialize_body())).await;
    let payload = init.sse_json().expect("initialize responde un frame SSE");
    assert_eq!(payload["result"]["serverInfo"]["name"], "crm");

    let list = send(
        &app,
        post_mcp(
            Some(&key),
            Some(&session),
            &rpc_body(2, "tools/list", json!({})),
        ),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.raw);

    let payload = list.sse_json().expect("tools/list responde un frame SSE");
    let tools = payload["result"]["tools"]
        .as_array()
        .expect("tools/list devuelve un array");
    assert_eq!(
        tools.len(),
        20,
        "el catálogo documentado en docs/MCP.md tiene 20 tools"
    );

    harness.container.remove();
}

#[tokio::test]
async fn a_read_key_cannot_call_a_write_tool() {
    let harness = Harness::start().await;
    let app = harness.app();
    let admin = harness.admin("mcp-scope@example.com").await;
    let key = create_key(&app, &token_for(&admin), "mcp-read-only", &["read"]).await;
    let session = open_session(&app, &key).await;

    let reply = send(
        &app,
        post_mcp(
            Some(&key),
            Some(&session),
            &rpc_body(
                3,
                "tools/call",
                json!({ "name": "crm_create_company", "arguments": { "name": "ACME" } }),
            ),
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.raw);
    let payload = reply.sse_json().expect("tools/call responde un frame SSE");

    // A scope denial is a *tool* error, not a transport error: rmcp returns
    // `result.isError` with the CRM envelope in `structuredContent`.
    let result = &payload["result"];
    assert_eq!(
        result["isError"], true,
        "una key de lectura no puede ejecutar un write: {}",
        reply.raw
    );
    assert_eq!(
        result["structuredContent"]["error"]["code"], "insufficient_scope",
        "el error debe nombrar el scope que falta: {}",
        reply.raw
    );
    assert!(
        reply.raw.contains("insufficient_scope"),
        "el texto del error debe nombrar el scope: {}",
        reply.raw
    );

    harness.container.remove();
}

#[tokio::test]
async fn deleting_the_session_answers_202() {
    let harness = Harness::start().await;
    let app = harness.app();
    let admin = harness.admin("mcp-delete@example.com").await;
    let key = create_key(&app, &token_for(&admin), "mcp-delete", &["read"]).await;
    let session = open_session(&app, &key).await;

    let request = Request::builder()
        .method(Method::DELETE)
        .uri("/mcp")
        .header("host", "localhost")
        .header("authorization", format!("Bearer {key}"))
        .header("mcp-session-id", &session)
        .header("mcp-protocol-version", PROTOCOL_VERSION)
        .body(Body::empty())
        .expect("petición");

    let reply = send(&app, request).await;
    assert_eq!(reply.status, StatusCode::ACCEPTED, "{}", reply.raw);

    harness.container.remove();
}
