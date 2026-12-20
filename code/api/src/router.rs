//! Router composition: the single place where the HTTP surface is wired.
//!
//! Surfaces (ARQUITECTURA §1, decision D1):
//!
//! | path        | owner                          |
//! |-------------|--------------------------------|
//! | `/health`   | [`health`] — pings MongoDB     |
//! | `/api/*`    | REST JSON: `/api/meta`, `/api/users` (F2-04), `/api/auth/*` (F2-04B), `/api/api-keys` (F2-05), `/api/companies` y `/api/contacts` (F3-06), `/api/activities` (F4-02), `/api/business-lines` (F5-01) |
//! | `/mcp`      | MCP Streamable HTTP (API key + scope) |
//! | everything else | the SPA in `CRM_STATIC_DIR` |
//!
//! Two details are easy to break later, so they are enforced here:
//!
//! - `/api` is its **own** router with its own fallback, so a typo in a client
//!   call returns `404 application/json` and never `index.html`. A SPA fallback
//!   that swallows `/api/*` produces the classic bug: `200 text/html` for a
//!   missing endpoint, and the frontend failing with `Unexpected token '<'`.
//! - `/mcp` is routed *before* the SPA fallback: without it, the fallback would
//!   answer `/mcp` with HTML and mask a bad API key or a transport error from
//!   the agents connecting to it.
//!
//! Layer order, outermost first: request id → trace → security headers →
//! compression → `ApiKeys` extension → CSRF origin guard → routes. The two rate
//! limits are inside, on `/api`: [`mw::login_rate_limit`] (5 attempts / 15 min
//! per IP+email, only on `POST …/login`) and [`mw::api_key_rate_limit`]
//! (600 requests / min per key prefix).
//!
//! The CSRF guard sits inside the security headers on purpose: a rejected
//! request still gets `x-request-id` and its structured log line, which is what
//! makes an incident reviewable.

use axum::Extension;
use axum::http::HeaderValue;
use axum::routing::get;
use axum::{Router, middleware};
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::{DefaultOnFailure, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::auth::extractors::ApiKeys;
use crate::error::AppError;
use crate::http::middleware as mw;
use crate::http::spa;
use crate::http::{health, meta};
use crate::state::AppState;

/// Builds the router for `state`. `main` calls this once; the tests call it
/// once per case, which is why it takes the state instead of reading the env.
pub fn build(state: AppState) -> Router {
    if !state.config.static_dir.is_dir() {
        // Once, at startup: not on every request. The API must keep working
        // (`cargo run` before `npm run build`, or an API-only deployment).
        tracing::warn!(
            static_dir = %state.config.static_dir.display(),
            "CRM_STATIC_DIR no existe: la API arranca igualmente y la SPA responderá 404 \
             hasta que se construya el frontend (npm run build en code/app)"
        );
    }

    let cors = mw::cors_layer(&state.config.cors_origins);
    let allowed_origins = mw::AllowedOrigins::new(&state.config.cors_origins);

    // One repository handle for every request: the read side of `api_keys`
    // (F2-05 owns the collection; the extractor only needs the lookup).
    let api_keys = ApiKeys::mongo(state.db.clone());

    let api = Router::new()
        .route("/meta", get(meta::meta))
        // `/api/auth/*` (docs/API.md §Autenticación, F2-04B). El router del
        // agregado declara rutas relativas (`/login`, `/me`, …) y se anida aquí
        // para que el rate limit de login y el guard de CSRF, instalados sobre
        // `/api`, cubran todas ellas sin duplicar capas.
        .nest("/auth", crate::auth::routes::auth_routes())
        // `/api/users` (docs/API.md §Usuarios). El agregado monta sus propias
        // rutas y todas exigen `RequireAdmin` en el handler.
        .merge(crate::domain::users::routes::users_routes())
        // `/api/api-keys` (docs/API.md §Usuarios). Mismo patrón que `users`: el
        // router del agregado declara `/api-keys` y `/api-keys/{id}`, y todas
        // exigen `AuthUser` en el handler. Una API key no puede gestionar API
        // keys: aquí solo vale la sesión de una persona.
        .merge(crate::domain::api_keys::routes::api_keys_routes())
        // `/api/companies` (docs/API.md §Empresas, F3-06). Cada agregado declara
        // rutas relativas (`/`, `/{id}`, `/{id}/timeline`, `/merge`) y las
        // exigen `AuthUser` en el handler; el prefijo lo pone `nest`, así que la
        // ruta de la API es la misma que la de los tests del agregado.
        .nest(
            "/companies",
            crate::domain::companies::routes::companies_routes(),
        )
        // `/api/contacts` (docs/API.md §Contactos, F3-06). Mismo patrón: el
        // subrouter declara `/`, `/{id}`, `/{id}/restore`, `/{id}/timeline` y el
        // prefijo lo aporta el `nest`.
        .nest(
            "/contacts",
            crate::domain::contacts::routes::contacts_routes(),
        )
        // `/api/business-lines` (docs/API.md §Líneas de negocio, F5-01). Catálogo
        // pequeño y sin paginación: el subrouter declara `/`, `/{id}` y
        // `/{id}/restore`, y todas las rutas exigen `AuthUser`.
        .nest(
            "/business-lines",
            crate::domain::business_lines::routes::business_lines_routes(),
        )
        // `/api/deals` (docs/API.md §Oportunidades y pipeline, F5). El subrouter
        // declara `/`, `/{id}` y `/{id}/close`; el prefijo lo aporta el `nest`.
        .nest("/deals", crate::domain::deals::routes::deals_routes())
        // `/api/pipeline` es una vista de solo lectura sobre `deals` y va suelta
        // porque su ruta documentada no cuelga de `/deals`. Comparte el router
        // `/api`, así que hereda auth, rate limits y el fallback JSON.
        .merge(crate::domain::deals::pipeline::pipeline_routes())
        // `/api/imports` (docs/IMPORTACION.md §4). Solo admin: `preview` no
        // escribe y `run` deja un `import_job` durable. El prefijo lo pone
        // `nest`; las rutas viven en `domain::imports::routes`.
        .nest("/imports", crate::domain::imports::routes::imports_routes())
        // Catálogo, descuentos y ofertas comerciales.
        .merge(crate::domain::offers::offers_routes())
        .nest("/billing", crate::billing::routes())
        // `/api/activities` (docs/API.md §Actividades, F4-02). Mismo stack y
        // mismo patrón que empresas y contactos: el subrouter declara `/`,
        // `/{id}`, `/{id}/complete`, `/{id}/reschedule`, `/{id}/cancel` y
        // `/{id}/restore`, y el prefijo lo aporta el `nest`. El calendario
        // (`/api/calendar`, `/api/next-actions`) es otra tarea y se monta aquí
        // cuando exista.
        .nest(
            "/activities",
            crate::domain::activities::routes::activities_routes(),
        )
        // `/api/calendar` y `/api/next-actions` (docs/API.md §Calendario, F4-03).
        // Son de solo lectura y comparten el mismo subrouter `/api`, así que
        // heredan auth, rate limits y el fallback JSON.
        .merge(crate::domain::activities::calendar::calendar_routes())
        .layer(middleware::from_fn(mw::login_rate_limit))
        .layer(middleware::from_fn(mw::register_rate_limit))
        .layer(middleware::from_fn(mw::api_key_rate_limit))
        .fallback(api_not_found);

    let mut app = Router::new()
        .route("/health", get(health::health))
        .nest("/api", api)
        // MCP (F6): Streamable HTTP on `/mcp`. The router brings its own
        // authentication middleware (API key + scope + rate limit), so the path
        // is mounted *before* the SPA fallback: an agent that asks for `/mcp`
        // gets JSON-RPC or a `401`, never the HTML of the app.
        .merge(crate::mcp::router(state.clone()))
        .fallback(spa::fallback)
        .with_state(state);

    // Production: no CORS layer at all — the SPA is served from this origin.
    if let Some(cors) = cors {
        app = app.layer(cors);
    }

    app.layer(middleware::from_fn_with_state(
        allowed_origins,
        mw::origin_guard,
    ))
    .layer(Extension(api_keys))
    .layer(CompressionLayer::new())
    .layer(SetResponseHeaderLayer::overriding(
        mw::CONTENT_TYPE_OPTIONS_HEADER,
        HeaderValue::from_static(mw::CONTENT_TYPE_OPTIONS),
    ))
    .layer(SetResponseHeaderLayer::overriding(
        mw::FRAME_OPTIONS_HEADER,
        HeaderValue::from_static(mw::FRAME_OPTIONS),
    ))
    .layer(SetResponseHeaderLayer::overriding(
        mw::REFERRER_POLICY_HEADER,
        HeaderValue::from_static(mw::REFERRER_POLICY_VALUE),
    ))
    .layer(
        TraceLayer::new_for_http()
            .make_span_with(mw::make_span)
            .on_response(DefaultOnResponse::new().level(Level::INFO))
            .on_failure(DefaultOnFailure::new().level(Level::WARN)),
    )
    .layer(middleware::from_fn(mw::request_id))
}

/// Any unmatched path under `/api` is a JSON 404, never the SPA.
async fn api_not_found() -> AppError {
    AppError::not_found("ruta de API no encontrada")
}
