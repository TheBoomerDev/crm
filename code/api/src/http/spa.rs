//! SPA delivery: `ServeDir` over `CRM_STATIC_DIR` plus a *selective* fallback.
//!
//! The rule (ARQUITECTURA §1, D1): one origin serves the SPA, the API and MCP.
//! A request that matches no route and no file is either a client-side route
//! (`/companies/abc`) or a real 404, and the difference matters:
//!
//! - `/api/*`, `/mcp/*` and `/health` **never** fall back to HTML: an agent
//!   asking for a missing endpoint must get a JSON error, not `index.html`.
//! - A path with a file extension (`/assets/app-3f2a.js`) is a missing asset,
//!   so it is a 404, not a route.
//! - Any other extension-less path is a React Router route: serve `index.html`
//!   and let the client render (or its own 404 page).
//!
//! When `CRM_STATIC_DIR` does not exist the API still starts: `router.rs` logs a
//! warning once and this handler keeps answering JSON 404s.

use std::path::Path;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use tower::ServiceExt;
use tower_http::services::ServeDir;

use crate::error::AppError;
use crate::state::AppState;

/// Paths owned by the server, never by the SPA fallback.
const RESERVED_PREFIXES: [&str; 3] = ["/api", "/mcp", "/health"];

/// `Router::fallback` handler: static file, `index.html`, or JSON 404.
pub async fn fallback(State(state): State<AppState>, request: Request) -> Response {
    let path = request.uri().path().to_owned();

    if is_reserved(&path) {
        return AppError::not_found("ruta del servidor no encontrada").into_response();
    }

    let dir = &state.config.static_dir;

    match ServeDir::new(dir).oneshot(request).await {
        Ok(response) if response.status() != StatusCode::NOT_FOUND => {
            return response.map(Body::new);
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(
                path = %path,
                error = %err,
                "no se pudo servir el estático; se responde 500"
            );
            return AppError::internal("no se pudo leer el fichero estático").into_response();
        }
    }

    if Path::new(&path).extension().is_some() {
        return AppError::not_found(format!("no existe el recurso estático {path}"))
            .into_response();
    }

    index_html(dir).await
}

/// `index.html` from the build, read on demand so a rebuild is picked up
/// without restarting the API (`Cache-Control: no-cache` covers the browser).
async fn index_html(dir: &Path) -> Response {
    let index = dir.join("index.html");

    match tokio::fs::read(&index).await {
        Ok(bytes) => {
            let headers = [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ];
            (headers, bytes).into_response()
        }
        Err(_) => {
            tracing::debug!(
                path = %index.display(),
                "la SPA no está disponible (falta index.html)"
            );
            AppError::not_found("la SPA no está construida en esta instancia").into_response()
        }
    }
}

/// `true` for the path itself or anything below it.
fn is_reserved(path: &str) -> bool {
    RESERVED_PREFIXES.iter().any(|prefix| {
        path == *prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_paths_are_reserved() {
        for path in [
            "/api",
            "/api/meta",
            "/api/companies/abc",
            "/mcp",
            "/mcp/tools",
            "/health",
        ] {
            assert!(is_reserved(path), "`{path}` debe quedar fuera del fallback");
        }
    }

    #[test]
    fn client_routes_are_not_reserved() {
        for path in ["/", "/companies", "/companies/abc", "/apix", "/healthz"] {
            assert!(
                !is_reserved(path),
                "`{path}` debe llegar al fallback de la SPA"
            );
        }
    }
}
