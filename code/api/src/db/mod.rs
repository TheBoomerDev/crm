//! Persistence layer: MongoDB client, indexes and schema migrations.
//!
//! Nothing in here knows about HTTP. The domain repositories and the MCP tools
//! use these primitives, so a change in the connection or index policy lands in
//! one place.

pub mod indexes;
pub mod migrations;
pub mod mongo;

pub use indexes::{IndexReport, ensure_indexes, specified_indexes};
pub use migrations::{MigrationReport, apply_pending_migrations, load_migrations};
pub use mongo::{MongoConnection, connect, connect_with, ping};
