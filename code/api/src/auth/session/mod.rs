//! Server-side sessions and the opaque refresh token that keeps them alive.
//!
//! Model (docs/MODELO_DATOS §7): one `sessions` document per logged-in client.
//! The client holds the refresh token; the database holds **only** its SHA-256
//! in hex. A dump of `sessions` is therefore useless: 32 random bytes cannot be
//! reversed from the digest, and the digest is not a bearer value.
//!
//! Lifetime: 30 days, extended on every rotation. The TTL index on `expires_at`
//! (declared in [`crate::db::indexes`]) removes dead rows, and
//! [`repo::SessionRepo::purge_expired`] does the same on demand for tests and
//! operators.
//!
//! Rotation is the security-critical operation: the old token is claimed with a
//! single atomic update that only succeeds while the session is live, so a
//! replayed token loses the race and is reported as reuse.

pub mod cookies;
pub mod repo;

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use mongodb::bson::DateTime as BsonDateTime;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::error::AppError;

pub use cookies::Environment;
pub use cookies::{
    ACCESS_COOKIE, REFRESH_COOKIE, access_cookie, clear_access_cookie, clear_refresh_cookie,
    refresh_cookie,
};
pub use repo::{IssuedSession, RotatedSession, SessionRepo};

/// Entropy in a refresh token: 256 bits, the same order as the JWT secret.
pub const REFRESH_TOKEN_BYTES: usize = 32;

/// Days a session lives (docs/ARQUITECTURA §6: refresh de 30 días).
pub const SESSION_TTL_DAYS: i64 = 30;

/// A refresh token as the client receives it: 32 random bytes in base64url
/// without padding (43 characters, cookie-safe).
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; REFRESH_TOKEN_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Digest stored in `sessions.refresh_hash`.
///
/// Hex is used instead of base64 because it is deterministic, lowercase and
/// trivially comparable in `mongosh` when debugging a session.
pub fn hash_refresh_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// One row of the `sessions` collection.
///
/// Dates are BSON dates (the TTL index needs a real date), so they are stored
/// as [`BsonDateTime`] and compared through millisecond timestamps. `Debug` is
/// hand written: `refresh_hash` must never reach a log line, even hashed.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    /// UUIDv7 string, like every `_id` in this database.
    #[serde(rename = "_id")]
    pub id: String,
    pub user_id: String,
    /// SHA-256 hex of the refresh token. Never the token itself.
    pub refresh_hash: String,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
    pub expires_at: BsonDateTime,
    #[serde(default)]
    pub revoked_at: Option<BsonDateTime>,
    pub created_at: BsonDateTime,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .field("refresh_hash", &"<redacted>")
            .field("user_agent", &self.user_agent)
            .field("ip", &self.ip)
            .field("expires_at", &self.expires_at)
            .field("revoked_at", &self.revoked_at)
            .field("created_at", &self.created_at)
            .finish()
    }
}

impl Session {
    /// True once an explicit revocation (logout, rotation, password change) hit it.
    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }

    /// True when the clock passed `expires_at`.
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.timestamp_millis() <= now.timestamp_millis()
    }

    /// Usable right now: neither revoked nor expired.
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        !self.is_revoked() && !self.is_expired(now)
    }
}

/// Failures of the session lifecycle.
///
/// `NotFound`, `Expired` and `Reused` all end as `401` for the client (a
/// refresh token that cannot be used is just "log in again"), but they are
/// distinct here because `Reused` also triggers the revocation of every session
/// of that user, and because metrics want to count them apart.
#[derive(Debug, Error)]
pub enum SessionError {
    /// No session carries that hash (never issued, purged, or invented).
    #[error("la sesión no existe")]
    NotFound,
    /// A token that had already been rotated or revoked was presented again.
    /// The whole session family of that user was revoked.
    #[error("el refresh token ya se había usado; se han revocado las sesiones del usuario")]
    Reused,
    /// The session exists but its 30 days are over.
    #[error("la sesión ha caducado")]
    Expired,
    /// MongoDB failed. The inner error is a 500-class failure, not a 401.
    #[error(transparent)]
    Storage(#[from] AppError),
}

impl From<SessionError> for AppError {
    fn from(err: SessionError) -> Self {
        match err {
            SessionError::Storage(err) => err,
            SessionError::NotFound => AppError::unauthorized("sesión no válida"),
            SessionError::Reused => AppError::unauthorized("sesión no válida"),
            SessionError::Expired => AppError::new(
                "session_expired",
                axum::http::StatusCode::UNAUTHORIZED,
                "la sesión ha caducado",
            ),
        }
    }
}

/// Converts a `chrono` instant into the BSON date stored in Mongo.
pub(super) fn to_bson(dt: DateTime<Utc>) -> BsonDateTime {
    BsonDateTime::from_millis(dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_tokens_are_256_bits_of_base64url() {
        let token = generate_refresh_token();

        assert_eq!(token.len(), 43, "32 bytes en base64url sin relleno");
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "solo caracteres seguros en una cookie: {token}"
        );
        assert_eq!(
            URL_SAFE_NO_PAD.decode(&token).expect("base64url").len(),
            REFRESH_TOKEN_BYTES
        );
    }

    #[test]
    fn refresh_tokens_do_not_repeat() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            assert!(seen.insert(generate_refresh_token()), "token repetido");
        }
    }

    #[test]
    fn the_stored_hash_is_sha256_hex_and_never_the_token() {
        let token = "un-refresh-token-cualquiera";
        let hash = hash_refresh_token(token);

        assert_eq!(hash.len(), 64, "SHA-256 en hex");
        assert!(
            hash.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
        );
        assert_ne!(hash, token);
        assert_eq!(hash, hash_refresh_token(token), "determinista");
        assert_ne!(hash, hash_refresh_token("otro-token"));
    }

    #[test]
    fn session_state_combines_revocation_and_expiry() {
        let now = Utc::now();
        let hash = hash_refresh_token("t");

        let mut session = Session {
            id: "s1".to_owned(),
            user_id: "u1".to_owned(),
            refresh_hash: hash,
            user_agent: None,
            ip: None,
            expires_at: to_bson(now + chrono::Duration::days(1)),
            revoked_at: None,
            created_at: to_bson(now),
        };

        assert!(session.is_active(now));
        assert!(!session.is_expired(now));

        session.revoked_at = Some(to_bson(now));
        assert!(session.is_revoked());
        assert!(!session.is_active(now));

        session.revoked_at = None;
        session.expires_at = to_bson(now);
        assert!(session.is_expired(now), "expires_at == now ya no vale");
        assert!(!session.is_active(now));
    }

    #[test]
    fn debug_does_not_leak_the_refresh_hash() {
        let now = Utc::now();
        let session = Session {
            id: "s1".to_owned(),
            user_id: "u1".to_owned(),
            refresh_hash: hash_refresh_token("token-secreto"),
            user_agent: None,
            ip: None,
            expires_at: to_bson(now),
            revoked_at: None,
            created_at: to_bson(now),
        };

        let rendered = format!("{session:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains(&hash_refresh_token("token-secreto")));
    }
}
