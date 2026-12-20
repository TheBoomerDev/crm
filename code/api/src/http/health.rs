//! `GET /health` — liveness probe that actually asks MongoDB.
//!
//! A `/health` that answers `ok` without touching the database is a lie: the
//! orchestrator then keeps sending traffic to an instance that cannot serve a
//! single query. This handler pings for real, with an **explicit 2 s timeout**
//! so a stalled server can never hold the request open (the driver's default
//! server-selection timeout is 30 s).

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::db::mongo::ping;
use crate::state::AppState;

/// Hard ceiling for the ping. Above this the answer is `degraded`, regardless
/// of what the driver would eventually say.
pub const PING_TIMEOUT: Duration = Duration::from_secs(2);

/// Body of `/health`, in both the healthy and the degraded case (API.md §Sistema).
#[derive(Debug, Serialize)]
pub struct Health {
    pub status: &'static str,
    pub mongo: &'static str,
    pub version: &'static str,
    pub uptime_s: u64,
}

pub async fn health(State(state): State<AppState>) -> Response {
    let started = Instant::now();

    let (status_code, status, mongo) = match tokio::time::timeout(PING_TIMEOUT, ping(&state.db))
        .await
    {
        Ok(Ok(())) => (StatusCode::OK, "ok", "up"),
        Ok(Err(err)) => {
            tracing::warn!(
                ping_ms = started.elapsed().as_millis() as u64,
                error = %err,
                "health: MongoDB no responde al ping; la instancia está degradada"
            );
            (StatusCode::SERVICE_UNAVAILABLE, "degraded", "down")
        }
        Err(_elapsed) => {
            tracing::warn!(
                timeout_ms = PING_TIMEOUT.as_millis() as u64,
                "health: el ping a MongoDB agotó el tiempo de espera; la instancia está degradada"
            );
            (StatusCode::SERVICE_UNAVAILABLE, "degraded", "down")
        }
    };

    let body = Health {
        status,
        mongo,
        version: env!("CARGO_PKG_VERSION"),
        uptime_s: state.uptime_s(),
    };

    (status_code, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ping_ceiling_is_two_seconds() {
        assert_eq!(PING_TIMEOUT, Duration::from_secs(2));
    }

    #[test]
    fn the_body_matches_the_documented_shape() {
        let body = Health {
            status: "ok",
            mongo: "up",
            version: env!("CARGO_PKG_VERSION"),
            uptime_s: 7,
        };
        let json = serde_json::to_value(&body).expect("Health debe serializar");
        assert_eq!(json["status"], "ok");
        assert_eq!(json["mongo"], "up");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["uptime_s"], 7);
        assert_eq!(json.as_object().map(serde_json::Map::len), Some(4));
    }
}
