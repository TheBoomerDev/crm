//! Shared application state handed to every handler.
//!
//! `AppState` is what the router carries: the validated configuration, the
//! MongoDB handle and the instant the process was created (used by `/health`
//! to report `uptime_s`). The clock is a plain [`Instant`] on purpose: the
//! domain-level clock abstraction lands with the services that actually need
//! to be time-traveled in tests.

use std::sync::Arc;
use std::time::Instant;

use mongodb::Database;

use crate::config::Config;

/// Cheap to clone: the configuration sits behind an `Arc` and `Database` is a
/// handle to the driver's connection pool, not a connection itself.
#[derive(Clone, Debug)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Database,
    started_at: Instant,
}

impl AppState {
    pub fn new(config: Config, db: Database) -> Self {
        Self {
            config: Arc::new(config),
            db,
            started_at: Instant::now(),
        }
    }

    /// Whole seconds since the state (i.e. the process) was built.
    pub fn uptime_s(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }
}
