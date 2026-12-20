//! The two session cookies, built as ready-to-send `Set-Cookie` values.
//!
//! Attributes are fixed by docs/ARQUITECTURA §6 and are identical for both
//! cookies:
//!
//! - `HttpOnly` — JavaScript never sees a token, so an XSS cannot steal one,
//! - `Path=/` — one cookie for the whole app, no path games,
//! - `SameSite=Lax` — the browser stops cross-site POSTs from carrying them,
//!   which is the CSRF mitigation documented for this project,
//! - `Secure` — only in production, where the app is served over HTTPS. In
//!   development the SPA runs on `http://localhost:5173`, and a `Secure` cookie
//!   there would simply be dropped by the browser.
//!
//! Nothing here touches HTTP: the helpers return the header **value** (`&str`),
//! so the handler (F2-03) only has to wrap it in a `Set-Cookie` header. Keeping
//! the formatting pure is what makes the attributes assertable in a unit test.

use std::time::Duration;

/// Cookie that carries the access JWT (15 min).
pub const ACCESS_COOKIE: &str = "crm_access";

/// Cookie that carries the opaque refresh token (30 days).
pub const REFRESH_COOKIE: &str = "crm_refresh";

/// Where the process runs. The only thing it changes is `Secure`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    /// Local development over plain HTTP (`Secure` omitted).
    Dev,
    /// Production behind TLS (`Secure` included).
    Prod,
}

impl Environment {
    /// `true` when cookies must carry `Secure`.
    pub fn is_prod(self) -> bool {
        matches!(self, Self::Prod)
    }

    /// Resolves the environment from a flag such as `CRM_ENV=prod`.
    ///
    /// Unknown values fall back to [`Environment::Dev`] on purpose: a typo must
    /// not silently pretend production security is on, and the startup
    /// configuration is the place that decides (and logs) it.
    pub fn from_label(label: &str) -> Self {
        if label.trim().eq_ignore_ascii_case("prod")
            || label.trim().eq_ignore_ascii_case("production")
        {
            Self::Prod
        } else {
            Self::Dev
        }
    }
}

/// `Set-Cookie` value for the access token.
pub fn access_cookie(env: Environment, token: &str, max_age: Duration) -> String {
    build(ACCESS_COOKIE, token, env, max_age.as_secs())
}

/// `Set-Cookie` value for the refresh token.
pub fn refresh_cookie(env: Environment, token: &str, max_age: Duration) -> String {
    build(REFRESH_COOKIE, token, env, max_age.as_secs())
}

/// `Set-Cookie` value that deletes the access cookie (`Max-Age=0`).
pub fn clear_access_cookie(env: Environment) -> String {
    build(ACCESS_COOKIE, "", env, 0)
}

/// `Set-Cookie` value that deletes the refresh cookie (`Max-Age=0`).
pub fn clear_refresh_cookie(env: Environment) -> String {
    build(REFRESH_COOKIE, "", env, 0)
}

/// Single formatter for both cookies: one place where the attribute list lives.
fn build(name: &str, value: &str, env: Environment, max_age_secs: u64) -> String {
    // Tokens are base64url (JWT and opaque refresh), so they never contain a
    // separator, whitespace or a control character. Assert it in debug builds
    // instead of silently producing a broken header.
    debug_assert!(
        !value.contains([';', ',', ' ', '\r', '\n']),
        "el valor de la cookie {name} no es un token válido"
    );

    let secure = if env.is_prod() { "; Secure" } else { "" };

    format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3_600);

    #[test]
    fn access_cookie_carries_the_documented_attributes_in_dev() {
        let cookie = access_cookie(Environment::Dev, "jwt.value", HOUR);

        assert_eq!(
            cookie,
            "crm_access=jwt.value; Path=/; HttpOnly; SameSite=Lax; Max-Age=3600"
        );
        assert!(!cookie.contains("Secure"), "en dev no hay TLS");
    }

    #[test]
    fn prod_adds_secure_to_both_cookies() {
        let access = access_cookie(Environment::Prod, "jwt.value", HOUR);
        let refresh = refresh_cookie(Environment::Prod, "opaque-token", HOUR);

        assert!(access.ends_with("; Secure"), "access: {access}");
        assert!(refresh.ends_with("; Secure"), "refresh: {refresh}");
        assert!(refresh.starts_with("crm_refresh=opaque-token; Path=/; HttpOnly; SameSite=Lax"));
    }

    #[test]
    fn clearing_expires_the_cookie_immediately() {
        for env in [Environment::Dev, Environment::Prod] {
            let access = clear_access_cookie(env);
            let refresh = clear_refresh_cookie(env);

            assert_eq!(access, access_cookie(env, "", Duration::ZERO));
            assert_eq!(refresh, refresh_cookie(env, "", Duration::ZERO));
            assert!(access.starts_with("crm_access=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"));
            assert!(refresh.starts_with("crm_refresh=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"));
            assert_eq!(access.ends_with("Secure"), env.is_prod());
        }
    }

    #[test]
    fn names_are_the_ones_the_spa_and_the_docs_use() {
        assert_eq!(ACCESS_COOKIE, "crm_access");
        assert_eq!(REFRESH_COOKIE, "crm_refresh");
    }

    #[test]
    fn environment_labels_map_conservatively() {
        assert_eq!(Environment::from_label("prod"), Environment::Prod);
        assert_eq!(Environment::from_label("PRODUCTION"), Environment::Prod);
        assert_eq!(Environment::from_label("dev"), Environment::Dev);
        assert_eq!(Environment::from_label(""), Environment::Dev);
        assert_eq!(Environment::from_label("prod-ish"), Environment::Dev);
    }
}
