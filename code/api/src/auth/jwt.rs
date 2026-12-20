//! Access tokens: HS256 JWTs with the claims the API and the SPA need.
//!
//! The token is *not* the session. It is a 15-minute proof that a session was
//! valid when it was issued; the refresh token in `sessions` is what can be
//! revoked. Three claims carry the invariants:
//!
//! - `sub`: the user id (a UUIDv7 string, never an email),
//! - `role`: the role at issue time, so a handler can gate without a query,
//! - `tv`: the user's `token_version` at issue time. Changing the password or
//!   deactivating the user bumps it, which invalidates every token already
//!   issued without keeping a denylist.
//!
//! Verification is deliberately strict on time: `exp` is enforced with no
//! leeway, because the issuer and the verifier are the same process family and
//! share a clock. Only the algorithm used to sign is accepted, so a token
//! cannot be downgraded to `none` or to an asymmetric algorithm.

use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::MIN_JWT_SECRET_BYTES;
use crate::error::AppError;

/// Access token lifetime (docs/ARQUITECTURA §6: 15 minutes).
pub const DEFAULT_ACCESS_TTL: Duration = Duration::from_secs(15 * 60);

/// Claims of an access token. Field names are part of the wire contract, so
/// they are short on purpose (`tv`, not `token_version`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// User id (UUIDv7 string).
    pub sub: String,
    /// Role at issue time: `admin` or `member`.
    pub role: String,
    /// `users.token_version` at issue time.
    pub tv: u32,
    /// Issued at, seconds since the epoch.
    pub iat: i64,
    /// Expires at, seconds since the epoch.
    pub exp: i64,
}

/// Claims issued by Clerk for managed authentication.
#[derive(Debug, Clone, Deserialize)]
pub struct ClerkClaims {
    pub sub: String,
    pub exp: i64,
    pub iss: String,
    pub azp: String,
}

/// Why a token was rejected. Both variants map to `401` at the HTTP layer, but
/// the split lets tests and metrics tell "expired" from "forged".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TokenError {
    /// `exp` is in the past (`TokenExpired`).
    #[error("el token ha caducado")]
    Expired,
    /// Malformed, wrong signature, wrong algorithm or missing required claim
    /// (`TokenInvalid`).
    #[error("el token no es válido")]
    Invalid,
}

/// Issues and verifies access tokens for one secret.
///
/// Cheap to clone (`EncodingKey`/`DecodingKey` are small HMAC keys); the secret
/// itself is never exposed, and `Debug` prints only the TTL.
#[derive(Clone)]
pub struct TokenIssuer {
    encoding: EncodingKey,
    decoding: DecodingKey,
    ttl: Duration,
}

impl fmt::Debug for TokenIssuer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenIssuer")
            .field("secret", &"<redacted>")
            .field("ttl", &self.ttl)
            .finish()
    }
}

impl TokenIssuer {
    /// Builds an issuer with an explicit lifetime (tests, short-lived tokens).
    ///
    /// The secret is validated here as well as in [`crate::config`]: the
    /// constructor is public, so a 10-byte secret must never reach HS256 even
    /// if a caller bypasses the configuration loader.
    pub fn new(secret: &str, ttl: Duration) -> Result<Self, AppError> {
        if secret.len() < MIN_JWT_SECRET_BYTES {
            return Err(AppError::config(format!(
                "CRM_JWT_SECRET demasiado corto para firmar tokens: {} bytes, mínimo {}",
                secret.len(),
                MIN_JWT_SECRET_BYTES
            )));
        }

        let encoding = EncodingKey::from_secret(secret.as_bytes())
            .map_err(|_| AppError::config("CRM_JWT_SECRET no sirve como clave HS256"))?;
        let decoding = DecodingKey::from_secret(secret.as_bytes())
            .map_err(|_| AppError::config("CRM_JWT_SECRET no sirve como clave HS256"))?;

        Ok(Self {
            encoding,
            decoding,
            ttl,
        })
    }

    /// Issuer with the documented 15-minute lifetime.
    pub fn with_secret(secret: &str) -> Result<Self, AppError> {
        Self::new(secret, DEFAULT_ACCESS_TTL)
    }

    /// Configured access token lifetime.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Signs a token for `subject` with the current time.
    pub fn issue(&self, subject: &str, role: &str, token_version: u32) -> Result<String, AppError> {
        self.issue_at(subject, role, token_version, Utc::now(), self.ttl)
    }

    /// Same as [`TokenIssuer::issue`] with an injected clock and lifetime.
    ///
    /// Public because the tests need to mint an already-expired token without
    /// waiting 15 minutes; production code uses [`TokenIssuer::issue`].
    pub fn issue_at(
        &self,
        subject: &str,
        role: &str,
        token_version: u32,
        now: DateTime<Utc>,
        ttl: Duration,
    ) -> Result<String, AppError> {
        let iat = now.timestamp();
        let ttl_secs = i64::try_from(ttl.as_secs())
            .map_err(|_| AppError::internal("el TTL del token no cabe en segundos"))?;

        let claims = Claims {
            sub: subject.to_owned(),
            role: role.to_owned(),
            tv: token_version,
            iat,
            exp: iat + ttl_secs,
        };

        encode(&Header::new(Algorithm::HS256), &claims, &self.encoding)
            .map_err(|_| AppError::internal("no se pudo firmar el token de acceso"))
    }

    /// Verifies signature, algorithm and expiry, returning the claims.
    ///
    /// Required claims: `exp` and `sub`. `exp` is checked without leeway and
    /// only HS256 is accepted (the algorithm list comes from [`Validation`], not
    /// from the token header).
    pub fn verify(&self, token: &str) -> Result<Claims, TokenError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        validation.validate_exp = true;
        validation.set_required_spec_claims(&["exp", "sub"]);

        let data = decode::<Claims>(token, &self.decoding, &validation).map_err(|err| match err
            .kind()
        {
            ErrorKind::ExpiredSignature => TokenError::Expired,
            _ => TokenError::Invalid,
        })?;

        if data.claims.sub.is_empty() {
            return Err(TokenError::Invalid);
        }

        Ok(data.claims)
    }
}

/// Verifies a Clerk JWT against the configured remote JWKS document.
pub async fn verify_clerk_token(
    token: &str,
    jwks_url: &str,
    issuer: &str,
    authorized_parties: &[String],
) -> Result<ClerkClaims, TokenError> {
    let header = decode_header(token).map_err(|_| TokenError::Invalid)?;
    if header.alg != Algorithm::RS256 {
        return Err(TokenError::Invalid);
    }
    let kid = header.kid.as_deref().ok_or(TokenError::Invalid)?;
    let jwks = reqwest::Client::new()
        .get(jwks_url)
        .send()
        .await
        .map_err(|_| TokenError::Invalid)?
        .error_for_status()
        .map_err(|_| TokenError::Invalid)?
        .json::<JwkSet>()
        .await
        .map_err(|_| TokenError::Invalid)?;
    let jwk = jwks.find(kid).ok_or(TokenError::Invalid)?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| TokenError::Invalid)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = 0;
    validation.set_issuer(&[issuer]);
    validation.set_required_spec_claims(&["exp", "sub", "iss"]);
    let claims = decode::<ClerkClaims>(token, &key, &validation)
        .map_err(|err| {
            if err.kind() == &ErrorKind::ExpiredSignature {
                TokenError::Expired
            } else {
                TokenError::Invalid
            }
        })?
        .claims;
    if claims.sub.is_empty()
        || claims.iss != issuer
        || !authorized_parties.iter().any(|party| party == &claims.azp)
    {
        return Err(TokenError::Invalid);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret-0123456789abcdef-32b!";
    const OTHER_SECRET: &str = "otro-secret-0123456789abcdef-32!";

    fn issuer() -> TokenIssuer {
        TokenIssuer::with_secret(SECRET).expect("el secreto de test mide más de 32 bytes")
    }

    #[test]
    fn issues_and_verifies_with_the_documented_claims() {
        let token = issuer()
            .issue("0190f5a2-0000-7000-8000-000000000001", "admin", 3)
            .expect("firmar");

        let claims = issuer()
            .verify(&token)
            .expect("el token recién emitido es válido");

        assert_eq!(claims.sub, "0190f5a2-0000-7000-8000-000000000001");
        assert_eq!(claims.role, "admin");
        assert_eq!(claims.tv, 3);
        assert_eq!(claims.exp - claims.iat, 900, "15 minutos");
    }

    #[test]
    fn accepts_a_custom_lifetime() {
        let short = TokenIssuer::new(SECRET, Duration::from_secs(60)).expect("issuer");
        assert_eq!(short.ttl(), Duration::from_secs(60));

        let token = short.issue("user-1", "member", 1).expect("firmar");
        let claims = short.verify(&token).expect("válido");
        assert_eq!(claims.exp - claims.iat, 60);
    }

    #[test]
    fn rejects_an_expired_token() {
        let now = Utc::now();
        // Emitido hace 30 minutos, con 15 de vida: expiró hace 15.
        let token = issuer()
            .issue_at(
                "user-1",
                "member",
                1,
                now - chrono::Duration::minutes(30),
                DEFAULT_ACCESS_TTL,
            )
            .expect("firmar");

        assert_eq!(issuer().verify(&token), Err(TokenError::Expired));
    }

    #[test]
    fn rejects_a_tampered_signature() {
        let token = issuer().issue("user-1", "member", 1).expect("firmar");

        // Cambia el último carácter de la firma por otro válido en base64url.
        let mut tampered = token.clone();
        let last = tampered.pop().expect("el token no está vacío");
        let replacement = if last == 'A' { 'B' } else { 'A' };
        tampered.push(replacement);

        assert_eq!(issuer().verify(&tampered), Err(TokenError::Invalid));
    }

    #[test]
    fn rejects_a_token_signed_with_another_secret() {
        let token = TokenIssuer::with_secret(OTHER_SECRET)
            .expect("issuer")
            .issue("user-1", "admin", 1)
            .expect("firmar");

        assert_eq!(issuer().verify(&token), Err(TokenError::Invalid));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert_eq!(issuer().verify("no-es-un-jwt"), Err(TokenError::Invalid));
        assert_eq!(issuer().verify(""), Err(TokenError::Invalid));
    }

    #[test]
    fn refuses_a_short_secret() {
        let error = TokenIssuer::with_secret("demasiado-corto").expect_err("debe fallar");
        assert_eq!(error.code, "invalid_config");
    }
}
