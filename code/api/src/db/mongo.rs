//! MongoDB client: connection, ping and bounded reconnection.
//!
//! Startup must not serve `/health` before Mongo answers (ARQUITECTURA §8), so
//! [`connect`] pings the server and retries with exponential backoff. Running
//! out of retries is a normal `AppError`, never a panic.

use std::time::Duration;

use mongodb::bson::doc;
use mongodb::options::ClientOptions;
use mongodb::{Client, Database};

use crate::config::Config;
use crate::error::AppError;

/// Retries *after* the first failed attempt, so the total is `6` attempts.
pub const MAX_RETRIES: usize = 5;

/// Delay before the first retry. It doubles on every retry:
/// 100, 200, 400, 800 and 1600 ms.
pub const RETRY_BASE_DELAY_MS: u64 = 100;

/// Upper bound for a single attempt (server selection + connect). Without it
/// the driver waits 30 s per attempt and the whole retry budget is meaningless.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);

/// Client plus the database handle. Both inner values are cheap to clone, so
/// this struct can travel inside `AppState`.
#[derive(Clone, Debug)]
pub struct MongoConnection {
    pub client: Client,
    pub db: Database,
}

/// Connects using the validated configuration.
pub async fn connect(config: &Config) -> Result<MongoConnection, AppError> {
    connect_with(&config.mongodb_uri, &config.mongodb_db).await
}

/// Connects to `uri`/`database`, retrying the ping with exponential backoff.
///
/// The URI is never echoed in an error or a log line: it may carry credentials.
pub async fn connect_with(uri: &str, database: &str) -> Result<MongoConnection, AppError> {
    connect_with_timeout(uri, database, ATTEMPT_TIMEOUT).await
}

/// Same as [`connect_with`] with an explicit per-attempt timeout. Exposed so
/// tests (and short-lived CLIs) can keep the retry budget bounded.
pub async fn connect_with_timeout(
    uri: &str,
    database: &str,
    attempt_timeout: Duration,
) -> Result<MongoConnection, AppError> {
    let mut options = ClientOptions::parse(uri).await.map_err(|_| {
        AppError::config(
            "MONGODB_URI no es una cadena de conexión válida. Formato esperado: \
             mongodb://usuario:contraseña@host:puerto/base (ver code/api/.env.example).",
        )
    })?;

    options.app_name = Some("crm-api".to_owned());
    options.server_selection_timeout = Some(attempt_timeout);
    options.connect_timeout = Some(attempt_timeout);

    let client = Client::with_options(options).map_err(|err| {
        AppError::config(format!("no se pudo construir el cliente de MongoDB: {err}"))
    })?;

    let db = client.database(database);
    let mut last_error = String::from("sin intentos registrados");

    for attempt in 0..=MAX_RETRIES {
        match db.run_command(doc! { "ping": 1 }).await {
            Ok(_) => {
                tracing::info!(
                    database,
                    attempt = attempt + 1,
                    "MongoDB disponible (ping correcto)"
                );
                return Ok(MongoConnection { client, db });
            }
            Err(err) => {
                last_error = err.to_string();
                if attempt < MAX_RETRIES {
                    let delay = retry_delay(attempt);
                    tracing::warn!(
                        database,
                        attempt = attempt + 1,
                        total_attempts = MAX_RETRIES + 1,
                        retry_in_ms = delay.as_millis() as u64,
                        error = %last_error,
                        "MongoDB no responde al ping; reintentando"
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    Err(AppError::service(format!(
        "MongoDB no respondió tras {} intentos (backoff de 100 a 1600 ms). \
         Último error: {last_error}. Revisa MONGODB_URI, que el servidor esté en \
         marcha y que el puerto sea accesible desde este proceso. No se arranca.",
        MAX_RETRIES + 1
    )))
}

/// Pings the database. Used by `/health` to report a truthful status.
pub async fn ping(db: &Database) -> Result<(), AppError> {
    db.run_command(doc! { "ping": 1 })
        .await
        .map(|_| ())
        .map_err(|err| AppError::service(format!("MongoDB no responde al ping: {err}")))
}

/// Delay before retry `attempt` (0-based): 100, 200, 400, 800, 1600 ms.
///
/// Public so tests can pin the backoff schedule without waiting for it.
pub fn retry_delay(attempt: usize) -> Duration {
    let shift = u32::try_from(attempt).unwrap_or(u32::MAX).min(20);
    Duration::from_millis(RETRY_BASE_DELAY_MS.saturating_mul(1u64 << shift))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_from_one_hundred_milliseconds() {
        let delays: Vec<u64> = (0..MAX_RETRIES)
            .map(|attempt| retry_delay(attempt).as_millis() as u64)
            .collect();
        assert_eq!(delays, vec![100, 200, 400, 800, 1600]);
    }

    #[test]
    fn backoff_is_saturated_for_absurd_attempts() {
        assert_eq!(
            retry_delay(usize::MAX),
            Duration::from_millis(RETRY_BASE_DELAY_MS << 20)
        );
    }

    #[tokio::test]
    async fn invalid_uri_is_a_config_error_without_echoing_it() {
        let err = connect_with("no-es-una-uri", "crm")
            .await
            .expect_err("una URI sin esquema debe fallar");
        assert_eq!(err.code, "invalid_config");
        assert!(!err.message.contains("no-es-una-uri"));
    }

    #[tokio::test]
    async fn unreachable_server_returns_service_error_not_a_panic() {
        // Port 1 is reserved and never listening. The short attempt timeout keeps
        // the test fast while still walking the whole retry ladder.
        let err = connect_with_timeout(
            "mongodb://127.0.0.1:1/?directConnection=true",
            "crm",
            Duration::from_millis(50),
        )
        .await
        .expect_err("debe agotar los reintentos");
        assert_eq!(err.code, "service_unavailable");
        assert!(err.message.contains("6 intentos"), "{}", err.message);
    }
}
