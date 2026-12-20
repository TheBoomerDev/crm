//! `crm` — single binary that will serve the SPA, the REST API and the MCP
//! endpoint over one origin.
//!
//! The crate is split into a library (`crm`) plus a thin binary (`main.rs`) so
//! integration tests in `tests/` can import the same code the server runs.
//! Modules are public on purpose: they are the seam used by tests today and by
//! the MCP surface later.

#![forbid(unsafe_code)]

pub mod auth;
pub mod billing;
pub mod cli;
pub mod config;
pub mod db;
pub mod demo_seed;
pub mod domain;
pub mod error;
pub mod http;
pub mod mcp;
pub mod router;
pub mod seed;
pub mod state;
pub mod wallet;
