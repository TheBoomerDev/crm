//! Cross-cutting HTTP layers.
//!
//! Ordering (outermost first) is decided in `router.rs`; this module only knows
//! *what* each layer does:
//!
//! 1. [`request_id`] — a fresh `UUIDv7` per request, stored in the request
//!    extensions, echoed as `x-request-id` and picked up by the tracing span so
//!    **every log line emitted while handling the request carries it**.
//! 2. `TraceLayer` — one span per request built by [`make_span`]; it is what
//!    turns the id into a structured field (`request_id=…`) instead of a
//!    message prefix.
//! 3. [`cors_layer`] — only when `CRM_CORS_ORIGINS` is not empty (development).
//!    In production the SPA and the API share the origin, so no CORS headers
//!    are emitted at all.
//! 4. [`origin_guard`] — CSRF: a mutating request that carries a session cookie
//!    must also carry an `Origin` from the allowlist (or from this very host).
//!    Cookies are sent by the browser automatically, so the cookie alone is not
//!    proof that the request was intentional; `SameSite=Lax` covers most of it,
//!    and this check closes the rest.
//! 5. [`login_rate_limit`] — 5 attempts / 15 min per IP+email, **before** the
//!    handler runs, so a brute force never reaches Argon2. Keyed on the email in
//!    the (small, bounded) login body.
//! 6. [`api_key_rate_limit`] — 600 requests / min per API key prefix. Header
//!    only: it budgets a request without reading its body.
//!
//! Nothing here logs a password, a token, a cookie or a request body: rejections
//! are logged by class (`origin_missing`, `rate_limited`, …) plus the path.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{
    ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, HeaderName, HeaderValue, ORIGIN, REFERRER_POLICY,
    RETRY_AFTER, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer, ExposeHeaders};
use uuid::Uuid;

use crate::auth::extractors::{cookie_value, request_api_key_prefix};
use crate::auth::rate_limit;
use crate::auth::session::{ACCESS_COOKIE, REFRESH_COOKIE};
use crate::error::AppError;

/// Response header that carries the request id (both directions).
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// `X-Content-Type-Options`: the browser must not sniff a different type.
pub const CONTENT_TYPE_OPTIONS: &str = "nosniff";

/// `X-Frame-Options`: the CRM must never be framed (clickjacking).
pub const FRAME_OPTIONS: &str = "DENY";

/// `Referrer-Policy`: no origin leaks to third parties from contact links.
pub const REFERRER_POLICY_VALUE: &str = "no-referrer";

/// Machine code of a `429` (docs/API.md §Convenciones).
pub const RATE_LIMITED_CODE: &str = "rate_limited";

/// Body of a `429`. Never says which budget was hit nor how many attempts are
/// left: that would turn the limiter into an account oracle.
pub const RATE_LIMITED_MESSAGE: &str = "demasiados intentos; espera antes de reintentar";

/// Machine code of a rejected `Origin` / missing `Origin` on a mutating request.
pub const ORIGIN_REJECTED_CODE: &str = "forbidden";

/// Body of a CSRF rejection.
pub const ORIGIN_REJECTED_MESSAGE: &str = "origen no permitido para una petición con cookie";

/// How long a browser may cache the CORS preflight, in seconds.
const CORS_MAX_AGE: Duration = Duration::from_secs(600);

/// Custom headers the SPA is allowed to send when it runs on another origin.
const CORS_EXTRA_HEADERS: [&str; 2] = ["idempotency-key", "x-request-id"];

/// Largest small auth body the rate limiters buffer to find the email.
/// A login or registration payload is short; anything bigger is rejected before
/// it reaches password hashing or user creation.
const MAX_AUTH_BODY_BYTES: usize = 8 * 1024;

/// Header names as constants so the router and the tests cannot drift.
pub fn request_id_header() -> HeaderName {
    HeaderName::from_static(REQUEST_ID_HEADER)
}

pub const CONTENT_TYPE_OPTIONS_HEADER: HeaderName = X_CONTENT_TYPE_OPTIONS;
pub const FRAME_OPTIONS_HEADER: HeaderName = X_FRAME_OPTIONS;
pub const REFERRER_POLICY_HEADER: HeaderName = REFERRER_POLICY;

/// Request id generated for this request. Lives in the extensions so the
/// tracing span (a layer further in) can read it without touching headers.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Assigns a request id before anything else runs and echoes it on the way out.
///
/// The id is always regenerated: a client cannot inject its own, so two rows in
/// the log with the same id belong to the same request, not to whatever the
/// caller felt like sending.
pub async fn request_id(mut request: Request, next: Next) -> Response {
    let id = Uuid::now_v7().to_string();
    request.extensions_mut().insert(RequestId(id.clone()));

    let mut response = next.run(request).await;

    if let Ok(value) = HeaderValue::from_str(&id) {
        response.headers_mut().insert(request_id_header(), value);
    }

    response
}

/// Span shared by every event emitted while the request is in flight.
pub fn make_span(request: &Request) -> tracing::Span {
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .map_or("missing", |id| id.0.as_str());

    tracing::info_span!(
        "http",
        request_id = %request_id,
        method = %request.method(),
        path = %request.uri().path(),
    )
}

/// Development CORS: explicit origins, credentials allowed, the methods the API
/// uses. `None` means "no CORS layer at all", which is the production case.
pub fn cors_layer(origins: &[String]) -> Option<CorsLayer> {
    if origins.is_empty() {
        return None;
    }

    let mut allowed = Vec::with_capacity(origins.len());
    for origin in origins {
        match parse_origin(origin) {
            Some(value) => allowed.push(value),
            None => {
                tracing::warn!(
                    origin = %origin,
                    "CRM_CORS_ORIGINS contiene un valor que no es un origen válido; se ignora"
                );
            }
        }
    }

    if allowed.is_empty() {
        tracing::warn!("CRM_CORS_ORIGINS no tiene ningún origen válido: CORS deshabilitado");
        return None;
    }

    let mut headers: Vec<HeaderName> = vec![AUTHORIZATION, CONTENT_TYPE, ACCEPT];
    headers.extend(CORS_EXTRA_HEADERS.map(HeaderName::from_static));

    tracing::info!(
        origins = allowed.len(),
        "CORS de desarrollo habilitado (solo para los orígenes declarados)"
    );

    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(allowed))
            .allow_credentials(true)
            .allow_methods(AllowMethods::list(vec![
                Method::GET,
                Method::POST,
                Method::PATCH,
                Method::DELETE,
                Method::OPTIONS,
            ]))
            .allow_headers(AllowHeaders::list(headers))
            .expose_headers(ExposeHeaders::list(vec![request_id_header()]))
            .max_age(CORS_MAX_AGE),
    )
}

/// An origin is exactly `http(s)://host[:port]`.
///
/// `HeaderValue::from_str` accepts far too much (spaces included), so a typo in
/// `CRM_CORS_ORIGINS` would otherwise produce a layer that the browser silently
/// ignores. Rejecting here turns that into a startup warning.
fn parse_origin(origin: &str) -> Option<HeaderValue> {
    let origin = origin.trim();
    let uri: Uri = origin.parse().ok()?;

    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return None;
    }
    if uri
        .authority()
        .is_none_or(|authority| authority.host().is_empty())
    {
        return None;
    }
    // An origin never carries a path, a query or a fragment.
    if !matches!(uri.path(), "" | "/") {
        return None;
    }

    HeaderValue::from_str(origin).ok()
}

// ---------------------------------------------------------------------------
// CSRF: Origin guard
// ---------------------------------------------------------------------------

/// Origins accepted on top of the request's own host, from `CRM_CORS_ORIGINS`.
///
/// Cheap to clone (one `Arc`) so it can travel as layer state.
#[derive(Clone, Debug, Default)]
pub struct AllowedOrigins(Arc<Vec<String>>);

impl AllowedOrigins {
    /// Trims and drops empty entries; nothing else is validated here — a value
    /// that is not an origin simply never matches in [`origin_allowed`].
    pub fn new(origins: &[String]) -> Self {
        let cleaned: Vec<String> = origins
            .iter()
            .map(|origin| origin.trim().to_owned())
            .filter(|origin| !origin.is_empty())
            .collect();
        Self(Arc::new(cleaned))
    }

    /// Configured entries.
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// True when no development origin was configured (production).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Scheme + host + effective port of an `Origin` header (or of an allowlist
/// entry). Comparing *parts* keeps `https://a.example` equal to
/// `https://a.example:443` and immune to case differences in the host.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    /// Always `http` or `https`, lowercased.
    scheme: String,
    /// Lowercased host, IPv6 brackets stripped.
    host: String,
    /// Effective port: the explicit one, or the scheme default.
    port: u16,
}

impl Origin {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();

        // `Origin: null` comes from sandboxed iframes and `file://` documents.
        // It is a real value but never a trusted one.
        if raw.eq_ignore_ascii_case("null") {
            return None;
        }

        let uri: Uri = raw.parse().ok()?;
        let scheme = uri.scheme_str()?;
        let scheme = if scheme.eq_ignore_ascii_case("https") {
            "https"
        } else if scheme.eq_ignore_ascii_case("http") {
            "http"
        } else {
            return None;
        };

        if !matches!(uri.path(), "" | "/") || uri.query().is_some() {
            return None;
        }

        let authority = uri.authority()?;
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']');
        if host.is_empty() {
            return None;
        }

        let port = authority.port_u16().unwrap_or(default_port(scheme));

        // `Uri` borrows from this scope, so the two strings are copied here: one
        // mutating request pays two small allocations, and the comparison
        // afterwards needs no lifetime plumbing.
        Some(Self {
            scheme: scheme.to_owned(),
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// True when the origin is this very host (`Host` header of the request),
    /// which is the production case: SPA and API share an origin, so CSRF is
    /// impossible by construction and no dev allowlist is involved.
    fn is_same_host(&self, host_header: &str) -> bool {
        let (host, port) = split_host_header(host_header);
        let port = port.unwrap_or(default_port(&self.scheme));

        self.host.eq_ignore_ascii_case(host) && self.port == port
    }
}

fn default_port(scheme: &str) -> u16 {
    if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    }
}

/// Splits a `Host` header into host and optional port, brackets included for
/// IPv6 (`[::1]:8090`).
fn split_host_header(raw: &str) -> (&str, Option<u16>) {
    let raw = raw.trim();

    if let Some(rest) = raw.strip_prefix('[')
        && let Some((host, tail)) = rest.split_once(']')
    {
        let port = tail
            .strip_prefix(':')
            .and_then(|port| port.parse::<u16>().ok());
        return (host, port);
    }

    match raw.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => (host, Some(port)),
            Err(_) => (raw, None),
        },
        None => (raw, None),
    }
}

/// True when `origin` may drive a mutating request that carries a cookie.
///
/// Allowed: the request's own host (same-origin, the production case) and any
/// origin listed in `CRM_CORS_ORIGINS` (development SPA on another port).
/// Everything else — including a missing/invalid value and `null` — is rejected.
pub fn origin_allowed(origin: &str, host: Option<&str>, allowlist: &[String]) -> bool {
    let Some(origin) = Origin::parse(origin) else {
        return false;
    };

    if host.is_some_and(|host| origin.is_same_host(host)) {
        return true;
    }

    allowlist
        .iter()
        .filter_map(|allowed| Origin::parse(allowed))
        .any(|allowed| allowed == origin)
}

/// CSRF guard: mutating request + session cookie ⇒ `Origin` must be allowed.
///
/// `GET`/`HEAD`/`OPTIONS` are exempt because they must not change state, and
/// requests without a session cookie are exempt because a bearer token is not
/// sent automatically by the browser: there is nothing to forge.
///
/// A missing `Origin` on a mutating request that *does* carry a cookie is
/// rejected. Every current browser sends `Origin` on `POST`/`PATCH`/`DELETE`
/// (fetch, XHR and forms alike), so this cannot break a legitimate client, and
/// accepting the absence would let an attacker strip the header and skip the
/// check. A non-browser client authenticating with a cookie must send `Origin`
/// explicitly.
pub async fn origin_guard(
    State(allowed): State<AllowedOrigins>,
    request: Request,
    next: Next,
) -> Response {
    if !is_mutating(request.method()) || !has_session_cookie(request.headers()) {
        return next.run(request).await;
    }

    let path = request.uri().path().to_owned();
    let headers = request.headers();
    let host = header_str(headers, HOST);
    let mut origins = headers
        .get_all(ORIGIN)
        .iter()
        .filter_map(|v| v.to_str().ok());
    let first = origins.next().map(str::to_owned);
    let duplicated = origins.next().is_some();

    let missing_origin = first.is_none();
    let verdict = match (first, duplicated) {
        (Some(origin), false) => origin_allowed(&origin, host, allowed.as_slice()),
        _ => false,
    };

    if !verdict {
        let reason = if missing_origin {
            "origin_missing"
        } else {
            "origin_not_allowed"
        };
        tracing::warn!(path = %path, reason, "CSRF: petición con cookie rechazada");
        return AppError::new(
            ORIGIN_REJECTED_CODE,
            StatusCode::FORBIDDEN,
            ORIGIN_REJECTED_MESSAGE,
        )
        .into_response();
    }

    next.run(request).await
}

/// Methods that may change state and therefore need the CSRF check.
pub fn is_mutating(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// True when the request carries either session cookie.
pub fn has_session_cookie(headers: &HeaderMap) -> bool {
    cookie_value(headers, ACCESS_COOKIE).is_some()
        || cookie_value(headers, REFRESH_COOKIE).is_some()
}

fn header_str(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

// ---------------------------------------------------------------------------
// Rate limits
// ---------------------------------------------------------------------------

/// Login limiter middleware: 5 attempts / 15 min per IP+email.
///
/// Runs on `POST …/login` only. The body is buffered (bounded, [`MAX_LOGIN_BODY_BYTES`])
/// to read the email *before* the handler verifies the password: that is the
/// point of the limit — an attacker must not get an Argon2 hash computed per
/// attempt. The body is rebuilt untouched for the handler, so the payload
/// reaches the extractors exactly as it arrived.
///
/// A body that is not JSON, or has no `email`, still counts against the IP
/// bucket (key `-`): the attempt is what is being limited, not the address.
///
/// Every attempt counts, including the successful ones. F2-04 calls
/// [`rate_limit::RateLimiter::reset`] with the same key after a successful
/// login, so a user who mistyped the password four times is not left one
/// attempt away from a lockout.
pub async fn login_rate_limit(request: Request, next: Next) -> Response {
    if request.method() != Method::POST || !request.uri().path().ends_with("/login") {
        return next.run(request).await;
    }

    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let ip = client_ip(&parts.headers);

    let bytes = match axum::body::to_bytes(body, MAX_AUTH_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return AppError::new(
                "payload_too_large",
                StatusCode::PAYLOAD_TOO_LARGE,
                "el cuerpo del login supera el tamaño máximo",
            )
            .into_response();
        }
    };

    let email = login_email(&bytes);
    let key = rate_limit::login_key(&ip, email.as_deref().unwrap_or("-"));

    if let Err(limited) = rate_limit::login_limiter().check(&key) {
        tracing::warn!(
            path = %path,
            retry_after_s = limited.retry_after_secs(),
            "rate limit de login alcanzado"
        );
        return too_many_requests(limited.retry_after());
    }

    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

/// Registration limiter middleware: 3 attempts / 15 min per IP+email.
///
/// It uses the same bounded body buffering and normalized email keying as login,
/// but keeps a separate tighter budget because registration creates durable
/// state. Every POST attempt counts, including validation failures.
pub async fn register_rate_limit(request: Request, next: Next) -> Response {
    if request.method() != Method::POST || !request.uri().path().ends_with("/register") {
        return next.run(request).await;
    }

    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let ip = client_ip(&parts.headers);

    let bytes = match axum::body::to_bytes(body, MAX_AUTH_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return AppError::new(
                "payload_too_large",
                StatusCode::PAYLOAD_TOO_LARGE,
                "el cuerpo del registro supera el tamaño máximo",
            )
            .into_response();
        }
    };

    let email = login_email(&bytes);
    let key = rate_limit::register_key(&ip, email.as_deref().unwrap_or("-"));

    if let Err(limited) = rate_limit::register_limiter().check(&key) {
        tracing::warn!(
            path = %path,
            retry_after_s = limited.retry_after_secs(),
            "rate limit de registro alcanzado"
        );
        return too_many_requests(limited.retry_after());
    }

    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

/// API key limiter middleware: 600 requests / min per key prefix.
///
/// Header only, so it works for every method and never consumes a body. A
/// request without an API key is not budgeted here (session requests are limited
/// at login, not per call).
pub async fn api_key_rate_limit(request: Request, next: Next) -> Response {
    let Some(prefix) = request_api_key_prefix(request.headers()).map(str::to_owned) else {
        return next.run(request).await;
    };

    if let Err(limited) = rate_limit::api_limiter().check(&rate_limit::api_key_key(&prefix)) {
        tracing::warn!(
            prefix = %prefix,
            retry_after_s = limited.retry_after_secs(),
            "rate limit de API key alcanzado"
        );
        return too_many_requests(limited.retry_after());
    }

    next.run(request).await
}

/// `429` with `Retry-After`, built in one place so the header cannot be
/// forgotten.
pub fn too_many_requests(retry_after: Duration) -> Response {
    let mut response = AppError::new(
        RATE_LIMITED_CODE,
        StatusCode::TOO_MANY_REQUESTS,
        RATE_LIMITED_MESSAGE,
    )
    .into_response();

    if let Ok(value) = HeaderValue::from_str(&rate_limit::retry_after_secs(retry_after).to_string())
    {
        response.headers_mut().insert(RETRY_AFTER, value);
    }

    response
}

/// Client address used as the IP half of the login key.
///
/// Behind the deployment proxy (Traefik) the socket address is the proxy, so the
/// forwarded header is what identifies the client. `X-Forwarded-For` is
/// client-writable in general; here it only chooses a bucket, and the email half
/// of the key still bounds brute force per account, so a spoofed IP buys attempts
/// on *other* addresses, not on the account being attacked.
pub fn client_ip(headers: &HeaderMap) -> String {
    for name in ["x-forwarded-for", "x-real-ip"] {
        let Some(raw) = headers.get(name).and_then(|value| value.to_str().ok()) else {
            continue;
        };

        let candidate = raw.split(',').next().map(str::trim).unwrap_or_default();
        if !candidate.is_empty() {
            return candidate.to_owned();
        }
    }

    "unknown".to_owned()
}

/// `email` of a login payload, normalized, if the body is the expected JSON.
fn login_email(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let email = value.get("email")?.as_str()?.trim().to_ascii_lowercase();

    if email.is_empty() || email.len() > 254 {
        return None;
    }

    Some(email)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_is_absent_without_origins() {
        assert!(cors_layer(&[]).is_none());
    }

    #[test]
    fn cors_ignores_values_that_are_not_origins() {
        for bogus in [
            "no es un origen",
            "localhost:5173",
            "ftp://files.example.com",
            "https://app.example.com/crm",
            "http://",
        ] {
            assert!(
                cors_layer(&[bogus.to_owned()]).is_none(),
                "`{bogus}` no es un origen y debe descartarse"
            );
        }
    }

    #[test]
    fn cors_accepts_http_and_https_origins() {
        for origin in ["http://localhost:5173", "https://crm.example.com"] {
            assert!(
                cors_layer(&[origin.to_owned()]).is_some(),
                "`{origin}` es un origen válido"
            );
        }
    }

    #[test]
    fn cors_is_built_for_valid_origins() {
        assert!(cors_layer(&["http://localhost:5173".to_owned()]).is_some());
    }

    const ALLOWED: [&str; 1] = ["http://localhost:5173"];

    fn allowlist() -> Vec<String> {
        ALLOWED.iter().map(|origin| (*origin).to_owned()).collect()
    }

    #[test]
    fn same_origin_is_allowed_even_without_a_configured_allowlist() {
        assert!(origin_allowed(
            "https://crm.example.com",
            Some("crm.example.com"),
            &[]
        ));
        assert!(origin_allowed(
            "http://127.0.0.1:8090",
            Some("127.0.0.1:8090"),
            &[]
        ));
        assert!(origin_allowed(
            "https://crm.example.com:443",
            Some("crm.example.com"),
            &[]
        ));
    }

    #[test]
    fn cross_origin_needs_the_allowlist() {
        assert!(origin_allowed(
            "http://localhost:5173",
            Some("127.0.0.1:8090"),
            &allowlist()
        ));
        assert!(
            !origin_allowed("http://localhost:5173", Some("127.0.0.1:8090"), &[]),
            "sin CRM_CORS_ORIGINS solo vale el mismo host"
        );
        assert!(!origin_allowed(
            "https://evil.example",
            Some("127.0.0.1:8090"),
            &allowlist()
        ));
    }

    #[test]
    fn a_port_difference_is_a_different_origin() {
        assert!(!origin_allowed(
            "http://localhost:5174",
            Some("127.0.0.1:8090"),
            &allowlist()
        ));
    }

    #[test]
    fn a_scheme_difference_is_a_different_origin() {
        assert!(!origin_allowed(
            "https://localhost:5173",
            Some("127.0.0.1:8090"),
            &allowlist()
        ));
    }

    #[test]
    fn opaque_and_malformed_origins_are_rejected() {
        for bogus in [
            "null",
            "NULL",
            "",
            "ftp://files.example.com",
            "https://crm.example.com/ruta",
            "https://crm.example.com?x=1",
            "crm.example.com",
        ] {
            assert!(
                !origin_allowed(bogus, Some("crm.example.com"), &allowlist()),
                "`{bogus}` no puede autorizar nada"
            );
        }
    }

    #[test]
    fn the_host_header_parsing_handles_ipv6() {
        assert_eq!(split_host_header("[::1]:8090"), ("::1", Some(8090)));
        assert_eq!(split_host_header("[::1]"), ("::1", None));
        assert_eq!(
            split_host_header("crm.example.com"),
            ("crm.example.com", None)
        );
        assert_eq!(
            split_host_header("crm.example.com:443"),
            ("crm.example.com", Some(443))
        );
        assert_eq!(split_host_header("basura:puerto"), ("basura:puerto", None));
    }

    #[test]
    fn http_and_https_have_different_default_ports() {
        assert_eq!(default_port("https"), 443);
        assert_eq!(default_port("http"), 80);
    }

    #[test]
    fn mutating_methods_are_the_ones_that_change_state() {
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert!(is_mutating(&method), "{method}");
        }
        for method in [Method::GET, Method::HEAD, Method::OPTIONS] {
            assert!(!is_mutating(&method), "{method}");
        }
    }

    #[test]
    fn only_the_session_cookies_count_for_the_csrf_check() {
        let mut headers = HeaderMap::new();
        headers.insert("cookie", HeaderValue::from_static("otra=1"));
        assert!(!has_session_cookie(&headers));

        headers.insert("cookie", HeaderValue::from_static("crm_access=x"));
        assert!(has_session_cookie(&headers));

        headers.insert("cookie", HeaderValue::from_static("crm_refresh=y"));
        assert!(has_session_cookie(&headers));
    }

    #[test]
    fn the_login_email_is_read_from_the_body() {
        assert_eq!(
            login_email(br#"{"email":" Admin@Example.com ","password":"x"}"#),
            Some("admin@example.com".to_owned())
        );
        assert_eq!(login_email(br#"{"password":"x"}"#), None);
        assert_eq!(login_email(b"email=admin@example.com"), None, "no es JSON");
        assert_eq!(login_email(br#"{"email":""}"#), None);
        assert_eq!(login_email(br#"{"email":42}"#), None);
    }

    #[test]
    fn the_client_ip_prefers_the_proxy_headers() {
        let mut headers = HeaderMap::new();
        assert_eq!(client_ip(&headers), "unknown");

        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.7, 10.0.0.1"),
        );
        assert_eq!(client_ip(&headers), "203.0.113.7");

        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.9"));
        assert_eq!(client_ip(&headers), "203.0.113.7", "XFF gana");

        headers.remove("x-forwarded-for");
        assert_eq!(client_ip(&headers), "198.51.100.9");
    }

    #[test]
    fn the_rate_limited_response_carries_retry_after() {
        let response = too_many_requests(Duration::from_secs(42));

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()),
            Some("42")
        );
    }

    #[test]
    fn allowed_origins_trims_and_drops_empty_entries() {
        let allowed = AllowedOrigins::new(&[
            " http://localhost:5173 ".to_owned(),
            "".to_owned(),
            "   ".to_owned(),
        ]);

        assert_eq!(
            allowed.as_slice().to_vec(),
            vec!["http://localhost:5173".to_owned()]
        );
        assert!(!allowed.is_empty());
        assert!(AllowedOrigins::new(&[]).is_empty());
    }
}
