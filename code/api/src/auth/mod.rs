//! Authentication: password hashing, access tokens, server-side refresh
//! sessions, the HTTP extractors and the login/API-key rate limits.
//!
//! Scope: everything that is *not* a handler. The routes (`/api/auth/*`) land
//! with F2-04 and the user repository with F2-04 as well; both are thin layers
//! over these building blocks, which keeps the security rules — the minimum
//! length, the token lifetime, the cookie attributes, the rotation semantics, the
//! uniform `401` — in one tested place instead of duplicated per endpoint.
//!
//! ```text
//! password  -> Argon2id PHC string          (users.password_hash)
//! access    -> HS256 JWT, 15 min            (cookie crm_access)
//! refresh   -> 32 random bytes, 30 days     (cookie crm_refresh, SHA-256 in sessions)
//! ```
//!
//! The flow the handlers will implement:
//!
//! 1. `verify_password` + `SessionRepo::create` on login,
//! 2. `TokenIssuer::issue` for the access cookie,
//! 3. `SessionRepo::rotate` on refresh (revoke + create in one step),
//! 4. `SessionRepo::revoke` on logout and `revoke_all_for_user` when a password
//!    changes or a user is deactivated.

pub mod extractors;
pub mod jwt;
pub mod password;
pub mod rate_limit;
pub mod routes;
pub mod session;

pub use extractors::{
    API_KEY_LAST_USED_INTERVAL_MS, API_KEY_TOKEN_PREFIX, ApiKeyAuth, ApiKeyRecord, ApiKeyRepo,
    ApiKeys, AuthUser, LOGIN_FAILED_MESSAGE, RequireAdmin, Role, Scope, UNAUTHENTICATED_CODE,
    UNAUTHENTICATED_MESSAGE, hash_api_key, last_used_is_fresh, login_failed, parse_api_key,
    unauthenticated,
};
pub use jwt::{Claims, DEFAULT_ACCESS_TTL, TokenError, TokenIssuer};
pub use password::{
    MIN_PASSWORD_CHARS, PasswordError, PasswordPolicy, hash_password, validate_password,
    verify_password,
};
pub use rate_limit::{
    API_MAX_REQUESTS, API_WINDOW, LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW, REGISTER_MAX_ATTEMPTS,
    REGISTER_WINDOW, RateLimited, RateLimiter, api_limiter, login_limiter, register_limiter,
};
pub use session::{
    ACCESS_COOKIE, Environment, REFRESH_COOKIE, REFRESH_TOKEN_BYTES, SESSION_TTL_DAYS, Session,
    SessionError, SessionRepo, access_cookie, clear_access_cookie, clear_refresh_cookie,
    generate_refresh_token, hash_refresh_token, refresh_cookie,
};
