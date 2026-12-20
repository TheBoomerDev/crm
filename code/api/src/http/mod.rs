//! HTTP surface: the pieces the router composes.
//!
//! One module per concern so `router.rs` reads as a wiring list and each file
//! can be tested (or replaced) on its own:
//!
//! - [`health`]: `/health`, a truthfulness probe against MongoDB.
//! - [`meta`]: `/api/meta`, the boot payload of the UI shell.
//! - [`middleware`]: request id, tracing, security headers, compression, CORS.
//! - [`spa`]: `ServeDir` over the built frontend, with a selective SPA fallback.

pub mod health;
pub mod meta;
pub mod middleware;
pub mod spa;
