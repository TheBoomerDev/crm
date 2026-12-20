//! MCP transport (F6): Streamable HTTP on `/mcp`.
//!
//! Layers, outermost first:
//!
//! 1. `mcp_auth` (middleware): resolves the `Authorization: Bearer crm_…` into
//!    an [`ApiKeyAuth`](crate::auth::extractors::ApiKeyAuth), spends the MCP
//!    rate-limit budget and rejects anything else with `401`.
//! 2. [`StreamableHttpService`] (rmcp): the JSON-RPC transport itself.
//! 3. [`CrmServer`]: the 19 tools and the 4 resources.
//!
//! The authentication happens **before** rmcp sees the request, so an
//! unauthenticated client never gets a session and never reaches a tool.

pub mod context;
pub mod convert;
pub mod resources;
pub mod server;
pub mod tools;

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::Router;
use axum::body::Body;
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use tower::Service;

use crate::state::AppState;

use self::server::CrmServer;

/// Router with the MCP transport mounted on `/mcp` and `/mcp/{*rest}`.
pub fn router(state: AppState) -> Router<AppState> {
    let handler = CrmServer::new(state.clone());

    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(state.config.mcp_allowed_hosts.clone())
        .with_json_response(true);

    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let transport = McpTransport::new(service);

    Router::new()
        .route_service("/mcp", transport.clone())
        .route_service("/mcp/{*rest}", transport)
        .layer(axum::middleware::from_fn_with_state(
            state,
            context::mcp_auth,
        ))
}

/// Adapter between rmcp's transport and Axum.
///
/// rmcp answers with `http::Response<BoxBody<Bytes, Infallible>>`; Axum needs
/// `Response<axum::body::Body>`. The adapter is the only place that knows
/// about that difference, so the rest of the crate never sees rmcp's HTTP types.
#[derive(Clone)]
struct McpTransport {
    inner: StreamableHttpService<CrmServer, LocalSessionManager>,
}

impl McpTransport {
    fn new(inner: StreamableHttpService<CrmServer, LocalSessionManager>) -> Self {
        Self { inner }
    }
}

impl Service<axum::http::Request<Body>> for McpTransport {
    type Response = axum::response::Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: axum::http::Request<Body>) -> Self::Future {
        let mut inner = self.inner.clone();
        Box::pin(async move {
            match inner.call(request).await {
                Ok(response) => {
                    let (parts, body) = response.into_parts();
                    Ok(axum::response::Response::from_parts(parts, Body::new(body)))
                }
                Err(never) => match never {},
            }
        })
    }
}
