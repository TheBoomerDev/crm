//! Shared harness for the integration tests.
//!
//! The rule for this crate is **no Mongo mocks**: every integration test talks
//! to a real `mongo:7` server. This module owns the whole lifecycle of that
//! server so each test file does not re-implement it:
//!
//! 1. reserve a free port in [`PORT_RANGE`] (never the dev server on 27027),
//! 2. `docker run -d --rm` with a name derived from the test process (`crm-test-<pid>-<millis>`),
//! 3. wait until `ping` answers,
//! 4. expose the connection URI,
//! 5. remove the container explicitly, and again in [`Drop`] if a panic
//!    unwinds the test before that point.
//!
//! Removing in `Drop` is what makes the suite safe to interrupt: a failing
//! assertion still leaves `docker ps` clean.
//!
//! Included with `mod common;` from each integration test target. Because every
//! test target is its own crate, the compiler sees some items as unused in one
//! target and used in another, hence the `dead_code` allow.

#![allow(dead_code)]

use std::net::TcpListener;
use std::ops::Range;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mongodb::bson::doc;
use mongodb::options::ClientOptions;

/// Image used by the tests. Pinned: the suite verifies the same server the
/// compose file runs in development.
pub const MONGO_IMAGE: &str = "mongo:7";

/// Port MongoDB listens on *inside* the container.
pub const MONGO_INNER_PORT: u16 = 27017;

/// Ports the tests may publish on the host. Starts at 27100 so it can never
/// collide with the development instance on 27027.
pub const PORT_RANGE: Range<u16> = 27100..27200;

/// How long to wait for the container to answer `ping` before giving up.
const READY_TIMEOUT: Duration = Duration::from_secs(60);

/// One ephemeral `mongo:7` container, alive for as long as the value is.
pub struct MongoContainer {
    name: String,
    port: u16,
}

impl MongoContainer {
    /// Reserves a free port and starts the container. Panics with the docker
    /// output when docker is missing or the image cannot be started: a silent
    /// skip would turn "no database" into a green test run.
    ///
    /// Test binaries run their tests in parallel, so two of them can race for
    /// the same port between [`free_port`] and `docker run`. Losing that race is
    /// retried with a new port instead of failing the suite: the container is
    /// never created, only its endpoint reservation fails.
    pub fn start() -> Self {
        const ATTEMPTS: usize = 5;

        let mut last_failure = String::new();

        for attempt in 0..ATTEMPTS {
            let port = free_port();
            let name = format!("crm-test-{}-{}", std::process::id(), unique_suffix());

            let output = Command::new("docker")
                .args([
                    "run",
                    "-d",
                    "--rm",
                    "-p",
                    &format!("{port}:{MONGO_INNER_PORT}"),
                    "--name",
                    &name,
                    MONGO_IMAGE,
                ])
                .output()
                .expect(
                    "docker debe estar disponible: los tests de integración corren contra MongoDB real",
                );

            if output.status.success() {
                return Self { name, port };
            }

            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            last_failure = format!(
                "stdout: {}\nstderr: {stderr}",
                String::from_utf8_lossy(&output.stdout)
            );

            // A failed `docker run` can leave the container behind in `created`
            // state; it must not poison the next attempt or `docker ps`.
            let _ = Command::new("docker").args(["rm", "-f", &name]).output();

            if !stderr.contains("port is already allocated") || attempt + 1 == ATTEMPTS {
                break;
            }
        }

        panic!("`docker run {MONGO_IMAGE}` falló:\n{last_failure}");
    }

    /// URI for the driver. `directConnection` keeps the driver from trying to
    /// discover a replica set that does not exist.
    pub fn uri(&self) -> String {
        format!("mongodb://127.0.0.1:{}/?directConnection=true", self.port)
    }

    /// Container name, also the prefix used to assert the test left nothing.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Host port published for this container.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Polls `ping` against the admin database until the server answers.
    pub async fn wait_until_ready(&self) {
        let mut options = ClientOptions::parse(self.uri())
            .await
            .expect("la URI del contenedor debe ser válida");
        options.server_selection_timeout = Some(Duration::from_millis(1_000));
        options.connect_timeout = Some(Duration::from_millis(1_000));

        let client = mongodb::Client::with_options(options).expect("cliente de espera");
        let admin = client.database("admin");

        let attempts = READY_TIMEOUT.as_millis() / 500;
        for _ in 0..attempts {
            if admin.run_command(doc! { "ping": 1 }).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        panic!(
            "MongoDB no respondió en {} s; últimos logs del contenedor:\n{}",
            READY_TIMEOUT.as_secs(),
            self.logs()
        );
    }

    /// Last lines of the container log, used to explain a failed startup.
    pub fn logs(&self) -> String {
        Command::new("docker")
            .args(["logs", "--tail", "20", &self.name])
            .output()
            .map(|output| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            })
            .unwrap_or_else(|err| format!("no se pudieron leer los logs: {err}"))
    }

    /// True while a container with this name exists (running or not).
    pub fn exists(&self) -> bool {
        let output = Command::new("docker")
            .args(["ps", "-a", "--format", "{{.Names}}"])
            .output()
            .expect("`docker ps -a` debe funcionar");

        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim() == self.name)
    }

    /// Names of every container created by this harness (prefix `crm-test-`).
    pub fn leftover_test_containers() -> Vec<String> {
        let output = Command::new("docker")
            .args(["ps", "-a", "--format", "{{.Names}}"])
            .output()
            .expect("`docker ps -a` debe funcionar");

        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("crm-test-"))
            .map(str::to_owned)
            .collect()
    }

    /// Removes the container now. Idempotent and never panics: it also runs
    /// from `Drop`, where panicking during an unwind would abort the process.
    pub fn remove(&self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", "--volumes", &self.name])
            .output();
    }
}

impl Drop for MongoContainer {
    fn drop(&mut self) {
        self.remove();
    }
}

/// A port in the test range, never the development MongoDB on 27027.
///
/// The starting point rotates with the clock so two tests that race here do not
/// all aim at the lowest free port at the same time.
pub fn free_port() -> u16 {
    let span = PORT_RANGE.end - PORT_RANGE.start;
    let offset = (unique_suffix() % u128::from(span)) as u16;

    (0..span)
        .map(|step| PORT_RANGE.start + (offset + step) % span)
        .find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .expect("debe haber un puerto libre en el rango de test (27100-27199)")
}

/// Nanoseconds since the epoch: unique enough to keep two containers started by
/// the same process (or by parallel tests) from sharing a name.
pub fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default()
}
