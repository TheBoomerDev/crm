//! End-to-end smoke of the real HTTP surface: routing, state and the Mongo
//! ping behind `GET /health`.
//!
//! No mocks and no `oneshot` faking: the router is built exactly like `main`
//! builds it, bound to a real TCP port and queried with a real HTTP/1.1
//! request, against a real `mongo:7` container from [`common`]. The test also
//! asserts that the process leaves no container behind — a suite that leaks a
//! database per run eventually fills the host.

use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crm::config::{Config, ConfigInput};
use crm::db::mongo::connect_with;
use crm::router;
use crm::state::AppState;

mod common;

use common::MongoContainer;

const DATABASE: &str = "crm_smoke";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_answers_200_against_real_mongo_and_the_test_leaves_no_container() {
    // 1. Real database, on its own port, removed even if an assertion panics.
    let container = MongoContainer::start();
    container.wait_until_ready().await;

    let connection = connect_with(&container.uri(), DATABASE)
        .await
        .expect("el router debe poder usar una conexión real");
    crm::db::mongo::ping(&connection.db)
        .await
        .expect("ping contra el contenedor antes de levantar el router");

    // 2. Real listener on a port the OS picked, so the suite never collides
    //    with the dev server (8090) or with another test.
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("debe poder abrirse un puerto efímero para el test");
    let addr = listener.local_addr().expect("dirección del listener");

    let config = test_config(&container, addr);
    let app = router::build(AppState::new(config, connection.db));

    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("el servidor de test no debe terminar con error");
    });

    // 3. The documented contract (API.md §Sistema): 200 and a JSON body that
    //    reports the database it actually reached.
    let (status, body) = http_get(addr, "/health").await;

    assert_eq!(
        status, 200,
        "GET /health debe responder 200 con Mongo arriba; cuerpo: {body}"
    );

    let health: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|err| panic!("cuerpo no JSON ({err}): {body}"));

    assert_eq!(health["status"], "ok");
    assert_eq!(health["mongo"], "up");
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        health["uptime_s"].is_u64() || health["uptime_s"].is_i64(),
        "uptime_s debe ser un entero de segundos, llegó {}",
        health["uptime_s"]
    );

    // 4. Cleanup: server task, then the container, then verify from docker.
    server.abort();
    let _ = server.await;

    container.remove();
    assert!(
        !container.exists(),
        "el contenedor `{}` no se eliminó al acabar el test",
        container.name()
    );
    // No se asserta `leftover_test_containers().is_empty()` aquí a propósito:
    // `cargo test` corre varios targets en paralelo y esa comprobación global
    // fallaría por contenedores de OTROS tests que aún están vivos (pasó de
    // verdad y hacía el gate no determinista). La limpieza global se verifica
    // en `make gate`, que corre con el host en reposo.
}

/// Validated configuration built from values, never from the process
/// environment: the harness shares it across test threads.
fn test_config(container: &MongoContainer, addr: SocketAddr) -> Config {
    Config::from_input(ConfigInput {
        crm_bind: Some(addr.to_string()),
        mongodb_uri: Some(container.uri()),
        mongodb_db: Some(DATABASE.to_owned()),
        // 48 bytes: above the 32-byte minimum the validation enforces.
        crm_jwt_secret: Some("test-secret-".repeat(4)),
        crm_default_locale: Some("en".to_owned()),
        crm_static_dir: Some(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../app/dist")
                .to_string_lossy()
                .into_owned(),
        ),
        ..ConfigInput::default()
    })
    .expect("la configuración de test debe validar")
}

/// Minimal HTTP/1.1 GET: one request, `Connection: close`, read to EOF.
///
/// Deliberately dependency-free: the crate has no HTTP client and adding one
/// just for a smoke test would widen the dependency surface for no gain.
async fn http_get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("el servidor de test debe aceptar conexiones");

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );

    stream
        .write_all(request.as_bytes())
        .await
        .expect("escribir la petición");
    stream.flush().await.expect("vaciar el buffer");

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("leer la respuesta completa");

    let response = String::from_utf8_lossy(&raw).into_owned();
    let status = status_code(&response);
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();

    (status, body)
}

/// `HTTP/1.1 200 OK` → `200`.
fn status_code(response: &str) -> u16 {
    response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("respuesta HTTP ilegible:\n{response}"))
}
