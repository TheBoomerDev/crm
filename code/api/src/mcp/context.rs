//! Authenticated per-request context shared by MCP tools.

use std::sync::OnceLock;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{FromRequestParts, State};
use axum::http::{Request, StatusCode, request::Parts};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::RoleServer;
use rmcp::model::{ErrorCode, ErrorData};
use rmcp::service::RequestContext;

use crate::auth::extractors::{ApiKeyAuth, ApiKeys, Scope, request_api_key_prefix};
use crate::auth::rate_limit::RateLimiter;
use crate::error::AppError;
use crate::state::AppState;

/// MCP's independent API-key budget: 300 requests per minute per key prefix.
pub const MCP_MAX_REQUESTS: u32 = 300;
pub const MCP_WINDOW: Duration = Duration::from_secs(60);

static MCP_LIMITER: OnceLock<RateLimiter> = OnceLock::new();

fn limiter() -> &'static RateLimiter {
    MCP_LIMITER.get_or_init(|| RateLimiter::new(MCP_MAX_REQUESTS, MCP_WINDOW))
}

/// User and credential identity carried into each tool call.
#[derive(Clone)]
pub struct McpContext {
    pub state: AppState,
    pub auth: ApiKeyAuth,
}

impl McpContext {
    /// Resolves the HTTP-authenticated context injected by [`mcp_auth`].
    pub fn from_request(context: &RequestContext<RoleServer>) -> Result<Self, ErrorData> {
        let parts = context
            .extensions
            .get::<Parts>()
            .ok_or_else(|| internal_error("MCP request parts are unavailable"))?;
        let state = parts
            .extensions
            .get::<AppState>()
            .cloned()
            .ok_or_else(|| internal_error("MCP application state is unavailable"))?;
        let auth = parts
            .extensions
            .get::<ApiKeyAuth>()
            .cloned()
            .ok_or_else(|| internal_error("MCP API-key identity is unavailable"))?;
        Ok(Self { state, auth })
    }

    /// Enforces a scope and returns an MCP-safe protocol error on denial.
    pub fn require(&self, scope: Scope) -> Result<(), ErrorData> {
        require_scope(&self.auth, scope)
    }

    /// The credential ID, not the user ID, is the audit actor for MCP writes.
    pub fn actor_id(&self) -> &str {
        audit_actor_id(&self.auth)
    }
}

pub fn require_scope(auth: &ApiKeyAuth, scope: Scope) -> Result<(), ErrorData> {
    auth.require(scope).map_err(|error| {
        ErrorData::new(
            ErrorCode::INVALID_REQUEST,
            format!("{}: {}", error.code, error.message),
            None,
        )
    })
}

pub fn audit_actor_id(auth: &ApiKeyAuth) -> &str {
    &auth.key_id
}

/// Authenticates every Streamable HTTP request before rmcp sees it.
pub async fn mcp_auth(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if let Some(response) = rate_limited(request.headers()) {
        return response;
    }

    let (mut parts, body) = request.into_parts();
    parts.extensions.insert(ApiKeys::mongo(state.db.clone()));
    let auth = match ApiKeyAuth::from_request_parts(&mut parts, &state).await {
        Ok(auth) => auth,
        Err(error) => return error.into_response(),
    };
    parts.extensions.insert(state);
    parts.extensions.insert(auth);
    next.run(Request::from_parts(parts, body)).await
}

fn internal_error(message: &'static str) -> ErrorData {
    ErrorData::new(ErrorCode::INTERNAL_ERROR, message, None)
}

/// The `429` answer when the MCP key exhausted its budget, or `None`.
///
/// Extracted from [`mcp_auth`] so the middleware is a flat sequence of guards:
/// clippy rejects the nested `if let { if let { } }` this used to be.
fn rate_limited(headers: &axum::http::HeaderMap) -> Option<Response> {
    let prefix = request_api_key_prefix(headers)?;
    let limited = limiter().check(&format!("mcp:{prefix}")).err()?;

    let mut response = AppError::new(
        "rate_limited",
        StatusCode::TOO_MANY_REQUESTS,
        "Se alcanzó el límite de solicitudes MCP",
    )
    .into_response();
    if let Ok(value) = limited.retry_after_secs().to_string().parse() {
        response.headers_mut().insert("retry-after", value);
    }
    Some(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_budget_is_300_requests_per_minute() {
        assert_eq!(limiter().limit(), 300);
        assert_eq!(limiter().window(), Duration::from_secs(60));
    }

    #[test]
    fn mcp_budget_rejects_the_301st_request_for_one_key() {
        let limiter = RateLimiter::new(MCP_MAX_REQUESTS, MCP_WINDOW);
        for _ in 0..MCP_MAX_REQUESTS {
            assert!(limiter.check("mcp-key").is_ok());
        }
        assert!(limiter.check("mcp-key").is_err());
        assert!(limiter.check("another-key").is_ok());
    }

    #[test]
    fn read_only_key_is_denied_write_scope() {
        let auth = ApiKeyAuth {
            key_id: "key-123".to_owned(),
            user_id: "agent-456".to_owned(),
            scopes: vec![Scope::Read],
        };
        let error = require_scope(&auth, Scope::Write).expect_err("read key must not write");
        assert!(error.message.contains("insufficient_scope"));
    }

    #[test]
    fn actor_is_the_api_key_not_its_owner() {
        let auth = ApiKeyAuth {
            key_id: "key-123".to_owned(),
            user_id: "agent-456".to_owned(),
            scopes: vec![Scope::Read, Scope::Write],
        };
        assert_eq!(audit_actor_id(&auth), "key-123");
    }
}
