//! Translation between the CRM domain and MCP wire types.
//!
//! Two rules live here, and both exist so every tool behaves the same:
//!
//! - A domain [`AppError`] becomes a **tool-level** error (`is_error: true`)
//!   whose payload keeps `{code, status, message}`. MCP renders protocol errors
//!   opaquely, so a domain failure that travelled as `Err(ErrorData)` would
//!   reach the user as "internal error"; the code and the message would be lost.
//! - `limit` is clamped to [`MAX_TOOL_LIMIT`] before it reaches a service, and
//!   the answer says so with `truncated: true`.

use mongodb::Database;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

use super::context::McpContext;
use crate::auth::extractors::Scope;
use crate::domain::business_lines::BusinessLineService;
use crate::error::AppError;

/// Hard ceiling of items per MCP call (docs/MCP.md §6).
pub const MAX_TOOL_LIMIT: u32 = 50;

/// `requested` clamped to `1..=MAX_TOOL_LIMIT`, or `default` when absent.
pub fn clamp_limit(requested: Option<u32>, default: u32) -> u32 {
    requested
        .filter(|value| *value > 0)
        .unwrap_or(default)
        .min(MAX_TOOL_LIMIT)
}

/// True when the caller asked for more than [`MAX_TOOL_LIMIT`].
pub fn was_truncated(requested: Option<u32>) -> bool {
    requested.is_some_and(|value| value > MAX_TOOL_LIMIT)
}

/// Successful tool answer with structured content.
pub fn ok(value: Value) -> CallToolResult {
    CallToolResult::structured(value)
}

/// Failed tool answer carrying the same envelope as the REST API.
pub fn fail(error: AppError) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "error": {
            "code": error.code,
            "status": error.status,
            "message": error.message,
            "details": error.details,
        }
    }))
}

/// `403 insufficient_scope` in the CRM envelope when the key lacks `scope`.
///
/// `CallToolResult` is rmcp's type and is passed by value (boxing it would make
/// every call site unwrap a `Box` for no gain), so the lint is allowed here with
/// the same reasoning the crate already applies to `AppError`.
#[allow(clippy::result_large_err)]
pub fn require(context: &McpContext, scope: Scope) -> Result<(), CallToolResult> {
    match context.auth.require(scope) {
        Ok(()) => Ok(()),
        Err(error) => Err(fail(error)),
    }
}

/// A domain error as an MCP protocol error.
///
/// Used where the protocol itself has to fail (`resources/read`), not the tool
/// call: the message keeps the CRM code so the client can tell a `404` from a
/// `403`.
pub fn to_error_data(error: AppError) -> rmcp::ErrorData {
    rmcp::ErrorData::new(
        rmcp::model::ErrorCode::INTERNAL_ERROR,
        format!("{}: {}", error.code, error.message),
        None,
    )
}

/// Resolves a business line given its id **or** its slug.
///
/// Agents hold no catalog in memory: they copy the value they read from
/// `crm_business_lines`, which is a slug in every example of docs/MCP.md. The
/// REST API only filters by id, so the translation belongs here and not in five
/// different tools.
pub async fn resolve_business_line(db: &Database, reference: &str) -> Result<String, AppError> {
    let needle = reference.trim();
    let lines = BusinessLineService::from_db(db).list(false).await?;
    let found = lines
        .iter()
        .find(|line| line.id == needle || line.slug.eq_ignore_ascii_case(needle))
        .ok_or_else(|| {
            AppError::not_found(format!("línea de negocio no encontrada: {reference}"))
        })?;
    Ok(found.id.clone())
}
