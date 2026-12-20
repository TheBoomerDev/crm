//! HTTP extractors: *who* is calling and *what* they may do.
//!
//! Three extractors, one rule each:
//!
//! - [`AuthUser`] — a browser session. Reads the `crm_access` cookie or
//!   `Authorization: Bearer <jwt>`, verifies signature, expiry and `tv`, then
//!   confirms the user in Mongo (`token_version`, `active`, `role`). Exposing the
//!   DB check is deliberate: `tv` only invalidates tokens if somebody compares
//!   it, and a deactivated user must stop working now, not in 15 minutes.
//! - [`RequireAdmin`] — [`AuthUser`] with `role=admin`. `403` otherwise.
//! - [`ApiKeyAuth`] — `Authorization: Bearer crm_<env>_<prefix>_<secret>` for
//!   agents. Looks the key up **by prefix**, compares the SHA-256 in constant
//!   time, refuses revoked keys and exposes the scopes.
//!
//! All authentication failures answer with the *same* `401` body
//! ([`UNAUTHENTICATED_CODE`]): telling "no such email" apart from "wrong
//! password" or "account disabled" is exactly the oracle a login endpoint must
//! not provide.
//!
//! The `api_keys` collection is owned by F2-05
//! ([`crate::domain::api_keys`]: creation, revocation, listing). This module is
//! the **read + touch** half: it declares [`ApiKeyRepo`] and ships
//! [`MongoApiKeys`], which delegates the queries to the domain repository so
//! there is exactly one copy of the collection constant and of the
//! `last_used_at` filter.
//!
//! `last_used_at` is written **at most once per minute per key** (see
//! [`API_KEY_LAST_USED_INTERVAL_MS`]): a fresh timestamp already read from the
//! row skips the write entirely, and the update itself is conditional in Mongo,
//! so two processes serving the same key cannot write twice in the same minute.
//! The touch is best effort: bookkeeping must never turn a valid key into a
//! `500`.
//!
//! Nothing here ever logs a token, a cookie or a password hash: rejected
//! credentials are logged with their *class* (`expired`, `no_credentials`,
//! `stale_token_version`) and nothing else.

use std::fmt;
use std::hint::black_box;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use futures_util::future::BoxFuture;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::{Collection, Database};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::auth::jwt::{TokenError, TokenIssuer, verify_clerk_token};
use crate::auth::session::ACCESS_COOKIE;
use crate::error::AppError;
use crate::state::AppState;

/// Machine code of every `401` this module produces (docs/API.md §Convenciones).
pub const UNAUTHENTICATED_CODE: &str = "unauthenticated";

/// Message of every `401` issued by an extractor. Constant on purpose: see the
/// module docs.
pub const UNAUTHENTICATED_MESSAGE: &str = "No autenticado";

/// The one and only message the login endpoint may return (docs/API.md
/// §Autenticación): unknown email, wrong password and deactivated user must be
/// indistinguishable. F2-04 uses [`login_failed`] for all three.
pub const LOGIN_FAILED_MESSAGE: &str = "Credenciales incorrectas";

/// Machine code of a surface that needs `role=admin`.
pub const FORBIDDEN_CODE: &str = "forbidden";

/// Machine code of an API key that does not work (unknown, revoked or forged).
pub const INVALID_API_KEY_CODE: &str = "invalid_api_key";

/// Machine code of a valid API key without the scope the route demands.
pub const INSUFFICIENT_SCOPE_CODE: &str = "insufficient_scope";

/// Prefix every API key starts with (`crm_live_…`, `crm_test_…`).
pub const API_KEY_TOKEN_PREFIX: &str = "crm_";

/// Minimum length of the secret part of an API key.
///
/// A short secret is brute-forceable, and the hash comparison only helps if the
/// input space is large. F2-05 generates 32 random bytes (43 base64url chars),
/// so this is a floor, not a target.
pub const API_KEY_MIN_SECRET_CHARS: usize = 16;

/// Upper bound for the key prefix (`crm_<env>_<id>`), so a giant header cannot
/// turn the Mongo lookup into work.
pub const API_KEY_MAX_PREFIX_CHARS: usize = 64;

/// Minimum time between two `api_keys.last_used_at` writes for the same key.
///
/// One minute is enough to answer "when was this key last used?" without
/// turning every agent request into an extra Mongo write. The extractor skips
/// the write when the row it just read is already fresher than this, and the
/// update itself is conditional, so concurrent processes agree.
pub const API_KEY_LAST_USED_INTERVAL_MS: i64 = 60_000;

/// Collection that holds users (MODELO_DATOS §6).
const USERS_COLLECTION: &str = "users";

// ---------------------------------------------------------------------------
// Uniform failures
// ---------------------------------------------------------------------------

/// The one `401` body of the whole authentication surface.
pub fn unauthenticated() -> AppError {
    AppError::new(
        UNAUTHENTICATED_CODE,
        StatusCode::UNAUTHORIZED,
        UNAUTHENTICATED_MESSAGE,
    )
}

/// The single `401` of `POST /api/auth/login`, for all three failure causes.
pub fn login_failed() -> AppError {
    AppError::new(
        UNAUTHENTICATED_CODE,
        StatusCode::UNAUTHORIZED,
        LOGIN_FAILED_MESSAGE,
    )
}

/// `401` for API keys: same body for unknown prefix, wrong hash and revocation.
pub fn invalid_api_key() -> AppError {
    AppError::new(
        INVALID_API_KEY_CODE,
        StatusCode::UNAUTHORIZED,
        "API key no válida",
    )
}

// ---------------------------------------------------------------------------
// Header parsing (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Value of cookie `name` in the request headers, if present.
///
/// The `Cookie` header can legally appear more than once and carries
/// `a=1; b=2`, so both axes are walked. Values are returned as-is: a quoted
/// cookie value is not something this API sets, and unquoting here would hide a
/// malformed token instead of rejecting it.
pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for header in headers.get_all(COOKIE) {
        let Ok(raw) = header.to_str() else {
            continue;
        };

        for pair in raw.split(';') {
            let Some((key, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if key.trim() == name {
                return Some(value.trim());
            }
        }
    }

    None
}

/// Token of a `Authorization: Bearer <token>` header.
///
/// Scheme comparison is case-insensitive (RFC 9110) and the scheme word must be
/// followed by a non-empty token; `Basic …` and a bare `Bearer` are `None`.
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.trim().split_once(' ')?;

    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }

    let token = token.trim();
    if token.is_empty() {
        return None;
    }

    Some(token)
}

/// The access token of the request: cookie first, then bearer.
///
/// A bearer that looks like an API key (`crm_…`) is *not* an access token; it is
/// returned and the signature check rejects it, which keeps the two credential
/// families from being tried against each other.
pub fn access_token(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, ACCESS_COOKIE)
        .filter(|value| !value.is_empty())
        .or_else(|| bearer_token(headers))
}

/// An API key split into the part that indexes it and the part that proves it.
///
/// Format (ARQUITECTURA §6): `crm_<env>_<id>_<secret>`. Everything after the
/// third underscore is the secret and may itself contain `_` (base64url uses it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiKeyParts<'a> {
    /// `crm_<env>_<id>`: stored in clear in `api_keys.prefix` to be searchable.
    pub prefix: &'a str,
    /// The part that is only ever stored as a SHA-256.
    pub secret: &'a str,
}

/// Splits and validates an API key. `None` means "not even well formed", which
/// is a `401` with the same body as a key that does not exist.
pub fn parse_api_key(token: &str) -> Option<ApiKeyParts<'_>> {
    let token = token.trim();

    if !token.starts_with(API_KEY_TOKEN_PREFIX) {
        return None;
    }

    // Third underscore: `crm` | `env` | `id` | `secret…`.
    let mut seen = 0;
    let mut cut = None;
    for (index, character) in token.char_indices() {
        if character == '_' {
            seen += 1;
            if seen == 3 {
                cut = Some(index);
                break;
            }
        }
    }

    let cut = cut?;
    let prefix = &token[..cut];
    let secret = &token[cut + 1..];

    if prefix.len() > API_KEY_MAX_PREFIX_CHARS || secret.len() < API_KEY_MIN_SECRET_CHARS {
        return None;
    }
    if prefix.split('_').any(|part| part.is_empty()) {
        return None;
    }
    if !prefix
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return None;
    }

    Some(ApiKeyParts { prefix, secret })
}

/// `SHA-256` of an API key, hex. This is `api_keys.key_hash`.
///
/// The digest covers the **whole** key (prefix included), so a row cannot be
/// recombined with a different prefix.
pub fn hash_api_key(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Equality that does not leak where the first difference is.
///
/// Lengths are compared first: both sides are hex digests of the same length, so
/// the early return on length cannot be used to learn anything about a secret.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }

    // Keep the optimiser from turning the loop into a branch on the first
    // difference, which would defeat the point.
    black_box(difference) == 0
}

// ---------------------------------------------------------------------------
// Roles and scopes
// ---------------------------------------------------------------------------

/// `users.role`. Two values today; `Role::parse` is the single place that maps
/// the wire strings, so a typo in a document cannot silently become `admin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Member,
}

impl Role {
    /// Wire and database spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    /// Parses `admin` / `member` (case-insensitive). Anything else is unknown and
    /// the caller decides (the extractor rejects the session).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "admin" => Some(Self::Admin),
            "member" => Some(Self::Member),
            _ => None,
        }
    }

    /// True only for `admin`. Every privileged route goes through this.
    pub const fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }
}

/// `api_keys.scopes`. `admin` implies both of the others; `write` does **not**
/// imply `read` (least privilege: a key minted to push data should not be able
/// to pull the whole CRM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Read,
    Write,
    Admin,
}

impl Scope {
    /// Wire spelling (`scopes: ["read", "write"]`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Admin => "admin",
        }
    }

    /// Parses a scope; unknown values are dropped by the caller.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// AuthUser
// ---------------------------------------------------------------------------

/// The authenticated browser user of the current request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthUser {
    /// `_id` of the user, UUIDv7 string.
    pub id: String,
    /// Email, for audit trails. It is already in every `/api/auth/me` response,
    /// so it is not treated as a secret here.
    pub email: Option<String>,
    /// Role read from the **database**, not from the token: a role change must
    /// take effect even if the 15-minute token still says otherwise.
    pub role: Role,
    /// `users.token_version` the token was checked against.
    pub token_version: u32,
}

impl AuthUser {
    /// Convenience for handlers that gate on admin but did not use
    /// [`RequireAdmin`].
    pub fn is_admin(&self) -> bool {
        self.role.is_admin()
    }
}

/// Projection of `users` this module needs. A missing `active` is `false`:
/// deny by default when a document predates the field.
#[derive(Debug, Deserialize)]
struct UserAuthDoc {
    #[serde(rename = "_id")]
    id: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    token_version: u32,
}

impl AuthUser {
    /// Resolves the session of `claims` against `db`.
    ///
    /// Split from the extractor so handlers (F2-04) can reuse it and so the
    /// failure classes are readable: every branch that means "I do not believe
    /// you" ends in [`unauthenticated`], and only a storage failure is a `5xx`.
    pub async fn from_claims(
        db: &Database,
        claims: &crate::auth::jwt::Claims,
    ) -> Result<Self, AppError> {
        let users: Collection<UserAuthDoc> = db.collection(USERS_COLLECTION);

        let user = users
            .find_one(doc! { "$or": [{ "_id": &claims.sub }, { "clerk_user_id": &claims.sub }] })
            .await
            .map_err(|err| {
                tracing::error!(error = %err, "fallo de Mongo al autenticar un token de acceso");
                AppError::service("no se pudo verificar la sesión")
            })?
            .ok_or_else(|| {
                tracing::debug!(
                    reason = "unknown_user",
                    "token firmado para un usuario que no existe"
                );
                unauthenticated()
            })?;

        if !user.active {
            tracing::debug!(reason = "user_inactive", "usuario desactivado");
            return Err(unauthenticated());
        }

        if claims.tv != 0 && user.token_version != claims.tv {
            tracing::debug!(
                reason = "stale_token_version",
                "token emitido con un token_version anterior"
            );
            return Err(unauthenticated());
        }

        let role = user.role.as_deref().and_then(Role::parse).ok_or_else(|| {
            tracing::warn!(
                reason = "unknown_role",
                "usuario sin rol válido en `users.role`"
            );
            unauthenticated()
        })?;

        if Role::parse(&claims.role) != Some(role) {
            // The DB wins. `tv` should have been bumped on a role change; if it
            // was not, at least the gate uses the current role.
            tracing::info!(
                reason = "role_changed",
                "el rol del token no coincide con el de la base; se usa el de la base"
            );
        }

        Ok(Self {
            id: user.id,
            email: user.email,
            role,
            token_version: user.token_version,
        })
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = access_token(&parts.headers).ok_or_else(|| {
            tracing::debug!(
                reason = "no_credentials",
                path = %parts.uri.path(),
                "petición sin cookie de sesión ni bearer"
            );
            unauthenticated()
        })?;

        if state.config.billing_mode == crate::config::BillingMode::Managed {
            let clerk = verify_clerk_token(
                token,
                state.config.clerk_jwks_url.as_deref().ok_or_else(unauthenticated)?,
                state.config.clerk_issuer.as_deref().ok_or_else(unauthenticated)?,
                &state.config.clerk_authorized_parties,
            ).await.map_err(|reason| {
                tracing::debug!(reason = ?reason, path = %parts.uri.path(), "token Clerk rechazado");
                unauthenticated()
            })?;
            let claims = crate::auth::jwt::Claims {
                sub: clerk.sub,
                role: String::new(),
                tv: 0,
                iat: 0,
                exp: clerk.exp,
            };
            return Self::from_claims(&state.db, &claims).await;
        }

        let issuer = TokenIssuer::with_secret(state.config.jwt_secret()).map_err(|err| {
            tracing::error!(error = %err, "la clave de firma configurada no sirve para verificar");
            AppError::internal("no se pudo verificar la sesión")
        })?;

        let claims = issuer.verify(token).map_err(|reason| {
            let class = match reason {
                TokenError::Expired => "expired",
                TokenError::Invalid => "invalid_signature",
            };
            tracing::debug!(
                reason = class,
                path = %parts.uri.path(),
                "token de acceso rechazado"
            );
            unauthenticated()
        })?;

        Self::from_claims(&state.db, &claims).await
    }
}

/// [`AuthUser`] plus `role=admin`, or `403`.
///
/// Implemented as an extractor rather than a helper so a privileged handler
/// cannot forget the check: the argument type *is* the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequireAdmin(pub AuthUser);

impl FromRequestParts<AppState> for RequireAdmin {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;

        if !user.role.is_admin() {
            tracing::debug!(
                reason = "role_not_admin",
                path = %parts.uri.path(),
                "acceso a una ruta de administración sin rol admin"
            );
            return Err(AppError::new(
                FORBIDDEN_CODE,
                StatusCode::FORBIDDEN,
                "se requiere rol de administrador",
            ));
        }

        Ok(Self(user))
    }
}

// ---------------------------------------------------------------------------
// ApiKeyAuth
// ---------------------------------------------------------------------------

/// One `api_keys` row, reduced to what authentication needs.
///
/// Built from a [`Document`] because the collection is owned by F2-05 and may
/// grow fields; only these are required, and a row missing one of them is
/// treated as unusable instead of failing the request with a `500`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyRecord {
    pub id: String,
    pub user_id: String,
    pub prefix: String,
    /// SHA-256 hex of the whole key.
    pub key_hash: String,
    pub scopes: Vec<Scope>,
    pub revoked: bool,
    /// Last recorded use, used to decide whether a new `last_used_at` write is
    /// due (see [`API_KEY_LAST_USED_INTERVAL_MS`]).
    pub last_used_at: Option<DateTime>,
}

impl ApiKeyRecord {
    /// Reads the fields this module needs out of an `api_keys` document.
    pub fn from_document(document: Document) -> Option<Self> {
        let id = document.get("_id").and_then(Bson::as_str)?.to_owned();
        let user_id = document.get("user_id").and_then(Bson::as_str)?.to_owned();
        let prefix = document.get("prefix").and_then(Bson::as_str)?.to_owned();
        let key_hash = document.get("key_hash").and_then(Bson::as_str)?.to_owned();

        let scopes = document
            .get_array("scopes")
            .map(|values| {
                values
                    .iter()
                    .filter_map(Bson::as_str)
                    .filter_map(Scope::parse)
                    .collect()
            })
            .unwrap_or_default();

        let revoked = document
            .get("revoked_at")
            .is_some_and(|value| !matches!(value, Bson::Null));

        let last_used_at = document
            .get("last_used_at")
            .and_then(Bson::as_datetime)
            .copied();

        Some(Self {
            id,
            user_id,
            prefix,
            key_hash,
            scopes,
            revoked,
            last_used_at,
        })
    }

    /// True while the key is usable.
    pub fn is_revoked(&self) -> bool {
        self.revoked
    }
}

/// Read side of the `api_keys` collection, plus the `last_used_at` touch.
///
/// The writes that belong to the management surface (create, revoke, list) live
/// in [`crate::domain::api_keys`]; authentication only needs to find the row by
/// prefix and to stamp its use. Keeping it a trait means the authentication path
/// can be tested without Mongo and a test can inject another implementation.
pub trait ApiKeyRepo: fmt::Debug + Send + Sync {
    /// Row whose `prefix` is exactly `prefix`, or `None`.
    fn find_by_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Option<ApiKeyRecord>, AppError>>;

    /// Records a use of the key at `at`, but only if the stored `last_used_at`
    /// is empty or older than `stale_before`. `true` if this call wrote.
    ///
    /// The default implementation does nothing, so a read-only test double does
    /// not have to implement bookkeeping it never uses.
    fn touch_last_used<'a>(
        &'a self,
        _key_id: &'a str,
        _at: DateTime,
        _stale_before: DateTime,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Ok(false) })
    }
}

/// [`ApiKeyRepo`] over the real collection: one indexed lookup (`prefix` is
/// unique, MODELO_DATOS §11) and one conditional update for `last_used_at`.
///
/// Both queries are delegated to [`crate::domain::api_keys::repo::ApiKeyRepo`]
/// so the collection name and the touch filter have a single owner.
#[derive(Debug, Clone)]
pub struct MongoApiKeys {
    repo: crate::domain::api_keys::repo::ApiKeyRepo,
}

impl MongoApiKeys {
    /// Builds the repository over `db`.
    pub fn new(db: Database) -> Self {
        Self {
            repo: crate::domain::api_keys::repo::ApiKeyRepo::new(&db),
        }
    }
}

impl ApiKeyRepo for MongoApiKeys {
    fn find_by_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Option<ApiKeyRecord>, AppError>> {
        Box::pin(async move {
            let found = self.repo.find_document_by_prefix(prefix).await?;

            Ok(found.and_then(|document| {
                let record = ApiKeyRecord::from_document(document);
                if record.is_none() {
                    tracing::warn!("api_keys tiene una fila sin los campos de autenticación");
                }
                record
            }))
        })
    }

    fn touch_last_used<'a>(
        &'a self,
        key_id: &'a str,
        at: DateTime,
        stale_before: DateTime,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move { self.repo.touch_last_used(key_id, at, stale_before).await })
    }
}

/// Repository handle carried in the request extensions.
///
/// The router installs it once (`Extension(ApiKeys::mongo(db))`), so the
/// extractor does not need to build a repository per request and a test can
/// inject another implementation.
#[derive(Clone)]
pub struct ApiKeys(pub Arc<dyn ApiKeyRepo>);

impl ApiKeys {
    /// Wraps any implementation.
    pub fn new(repo: impl ApiKeyRepo + 'static) -> Self {
        Self(Arc::new(repo))
    }

    /// The production implementation over `db`.
    pub fn mongo(db: Database) -> Self {
        Self::new(MongoApiKeys::new(db))
    }
}

impl fmt::Debug for ApiKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ApiKeys").field(&self.0).finish()
    }
}

/// The agent of the current request, authenticated with an API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyAuth {
    /// `api_keys._id`, for audit and `last_used_at` (F2-05).
    pub key_id: String,
    /// Owner of the key. Every write is attributed to this user.
    pub user_id: String,
    /// Scopes granted to the key.
    pub scopes: Vec<Scope>,
}

impl ApiKeyAuth {
    /// True if `scope` is granted (or if the key is `admin`).
    pub fn allows(&self, scope: Scope) -> bool {
        self.scopes
            .iter()
            .any(|granted| *granted == scope || *granted == Scope::Admin)
    }

    /// `403 insufficient_scope` unless the key has `scope`.
    ///
    /// A handler that only *reads* does not need to call this if the route
    /// already requires [`ApiKeyAuth`] and an admin key exists, but any route
    /// reachable with a `read` key must gate writes through it.
    pub fn require(&self, scope: Scope) -> Result<(), AppError> {
        if self.allows(scope) {
            return Ok(());
        }

        tracing::debug!(
            key_id = %self.key_id,
            granted = ?self.scopes,
            required = scope.as_str(),
            "API key sin el scope necesario"
        );

        Err(AppError::new(
            INSUFFICIENT_SCOPE_CODE,
            StatusCode::FORBIDDEN,
            format!(
                "la API key no tiene el scope `{}` que exige esta ruta",
                scope.as_str()
            ),
        ))
    }
}

impl FromRequestParts<AppState> for ApiKeyAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let repo = parts.extensions.get::<ApiKeys>().cloned().ok_or_else(|| {
            tracing::error!(
                "falta la extensión ApiKeys: el router no instaló el repositorio de API keys"
            );
            AppError::internal("la autenticación por API key no está disponible")
        })?;

        let token = bearer_token(&parts.headers).ok_or_else(|| {
            tracing::debug!(reason = "no_api_key", "petición sin bearer de API key");
            invalid_api_key()
        })?;

        let parts_of_key = parse_api_key(token).ok_or_else(|| {
            tracing::debug!(reason = "malformed_api_key", "API key con formato inválido");
            invalid_api_key()
        })?;

        let record = repo
            .0
            .find_by_prefix(parts_of_key.prefix)
            .await?
            .ok_or_else(|| {
                tracing::debug!(
                    reason = "unknown_api_key",
                    "API key con prefijo desconocido"
                );
                invalid_api_key()
            })?;

        if !constant_time_eq(record.key_hash.as_bytes(), hash_api_key(token).as_bytes()) {
            tracing::debug!(
                reason = "api_key_hash_mismatch",
                "el hash presentado no coincide con el guardado"
            );
            return Err(invalid_api_key());
        }

        if record.is_revoked() {
            tracing::debug!(reason = "api_key_revoked", "API key revocada");
            return Err(invalid_api_key());
        }

        // La key vale: sella el uso. Best effort — un fallo de esta escritura no
        // puede convertir una credencial válida en un 500.
        record_use(&repo, &record).await;

        Ok(Self {
            key_id: record.id,
            user_id: record.user_id,
            scopes: record.scopes,
        })
    }
}

/// Prefix of the API key in the request headers, without touching the body.
///
/// Used by the rate limiter, which must budget per key before any handler runs.
pub fn request_api_key_prefix(headers: &HeaderMap) -> Option<&str> {
    bearer_token(headers).and_then(|token| parse_api_key(token).map(|key| key.prefix))
}

/// True when a stored `last_used_at` is recent enough to skip another write.
///
/// Pure so the "one write per minute" rule can be tested without a clock: the
/// extractor compares the timestamp it just read against the same threshold the
/// repository enforces.
pub fn last_used_is_fresh(last_used_at: Option<DateTime>, now: DateTime) -> bool {
    last_used_at.is_some_and(|last| {
        now.timestamp_millis() - last.timestamp_millis() < API_KEY_LAST_USED_INTERVAL_MS
    })
}

/// Stamps `api_keys.last_used_at` for a key that just authenticated.
///
/// Two levels of throttling, both cheap: the row we already read tells us
/// whether the minute has passed (no round trip when it has not), and the
/// update itself carries the same condition, so a second process cannot write
/// inside the window either. Errors are logged and swallowed: bookkeeping is
/// never a reason to reject a valid credential.
async fn record_use(repo: &ApiKeys, record: &ApiKeyRecord) {
    let now = DateTime::now();

    if last_used_is_fresh(record.last_used_at, now) {
        return;
    }

    let stale_before =
        DateTime::from_millis(now.timestamp_millis() - API_KEY_LAST_USED_INTERVAL_MS);

    match repo.0.touch_last_used(&record.id, now, stale_before).await {
        Ok(true) => tracing::trace!(key_id = %record.id, "api_keys.last_used_at actualizado"),
        Ok(false) => tracing::trace!(
            key_id = %record.id,
            "api_keys.last_used_at ya era reciente; no se escribe"
        ),
        Err(error) => tracing::warn!(
            error = %error,
            key_id = %record.id,
            "no se pudo registrar el uso de la API key"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(
                axum::http::HeaderName::from_bytes(name.as_bytes()).expect("nombre de cabecera"),
                HeaderValue::from_str(value).expect("valor de cabecera"),
            );
        }
        headers
    }

    #[test]
    fn reads_a_cookie_between_others() {
        let headers = headers(&[("cookie", "otra=1; crm_access=jwt.value; crm_refresh=opaque")]);

        assert_eq!(
            cookie_value(&headers, "crm_access"),
            Some("jwt.value"),
            "el valor no incluye el `;` siguiente"
        );
        assert_eq!(cookie_value(&headers, "crm_refresh"), Some("opaque"));
        assert_eq!(cookie_value(&headers, "crm_inexistente"), None);
    }

    #[test]
    fn reads_cookies_from_repeated_headers_and_ignores_junk() {
        let headers = headers(&[("cookie", "sin_igual"), ("cookie", "crm_access=segundo")]);

        assert_eq!(cookie_value(&headers, "crm_access"), Some("segundo"));
    }

    #[test]
    fn tolerates_spaces_around_the_pair() {
        let headers = headers(&[("cookie", "  crm_access = value-con-espacios  ")]);

        assert_eq!(
            cookie_value(&headers, "crm_access"),
            Some("value-con-espacios")
        );
    }

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        for value in [
            "Bearer abc.def.ghi",
            "bearer abc.def.ghi",
            "BEARER  abc.def.ghi",
        ] {
            let headers = headers(&[("authorization", value)]);
            assert_eq!(bearer_token(&headers), Some("abc.def.ghi"), "{value}");
        }
    }

    #[test]
    fn bearer_rejects_other_schemes_and_empty_tokens() {
        for value in ["Basic dXNlcjpwYXNz", "Bearer", "Bearer ", "token-suelto"] {
            let headers = headers(&[("authorization", value)]);
            assert_eq!(bearer_token(&headers), None, "{value}");
        }
        assert_eq!(bearer_token(&HeaderMap::new()), None);
    }

    #[test]
    fn the_cookie_wins_over_the_bearer() {
        let headers = headers(&[
            ("cookie", "crm_access=de-la-cookie"),
            ("authorization", "Bearer del-bearer"),
        ]);

        assert_eq!(access_token(&headers), Some("de-la-cookie"));
    }

    #[test]
    fn an_empty_cookie_falls_back_to_the_bearer() {
        let headers = headers(&[
            ("cookie", "crm_access="),
            ("authorization", "Bearer del-bearer"),
        ]);

        assert_eq!(access_token(&headers), Some("del-bearer"));
        assert_eq!(access_token(&HeaderMap::new()), None);
    }

    #[test]
    fn splits_an_api_key_into_prefix_and_secret() {
        let secret = "a".repeat(API_KEY_MIN_SECRET_CHARS);
        let token = format!("crm_live_a1b2c3_{secret}");

        let parts = parse_api_key(&token).expect("formato válido");

        assert_eq!(parts.prefix, "crm_live_a1b2c3");
        assert_eq!(parts.secret, secret);
        assert_eq!(hash_api_key(&token).len(), 64);
        assert_ne!(hash_api_key(&token), token);
    }

    #[test]
    fn the_secret_may_contain_underscores() {
        let token = "crm_test_abc_0123456789abcdef_extra";

        let parts = parse_api_key(token).expect("formato válido");

        assert_eq!(parts.prefix, "crm_test_abc");
        assert_eq!(parts.secret, "0123456789abcdef_extra");
    }

    #[test]
    fn rejects_keys_that_are_not_well_formed() {
        for token in [
            "",
            "no-es-una-key",
            "crm_live_a1b2c3",                 // sin secreto
            "crm_live_a1b2c3_",                // secreto vacío
            "crm_live_a1b2c3_corto",           // secreto corto
            "crm__a1b2c3_0123456789abcdef",    // segmento vacío
            "sk_live_a1b2c3_0123456789abcdef", // otro prefijo
        ] {
            assert!(
                parse_api_key(token).is_none(),
                "{token:?} no es una key válida"
            );
        }
    }

    #[test]
    fn rejects_an_oversized_prefix() {
        let prefix = format!("crm_live_{}", "a".repeat(API_KEY_MAX_PREFIX_CHARS));
        let token = format!("{prefix}_0123456789abcdef");

        assert!(parse_api_key(&token).is_none());
    }

    #[test]
    fn constant_time_eq_compares_without_short_circuiting() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn roles_and_scopes_parse_the_documented_strings() {
        assert_eq!(Role::parse("admin"), Some(Role::Admin));
        assert_eq!(Role::parse(" ADMIN "), Some(Role::Admin));
        assert_eq!(Role::parse("member"), Some(Role::Member));
        assert_eq!(Role::parse("root"), None);
        assert!(Role::Admin.is_admin());
        assert!(!Role::Member.is_admin());

        assert_eq!(Scope::parse("read"), Some(Scope::Read));
        assert_eq!(Scope::parse("Write"), Some(Scope::Write));
        assert_eq!(Scope::parse("admin"), Some(Scope::Admin));
        assert_eq!(Scope::parse("delete"), None);
    }

    #[test]
    fn admin_scope_implies_read_and_write_but_write_does_not_imply_read() {
        let reader = ApiKeyAuth {
            key_id: "k1".to_owned(),
            user_id: "u1".to_owned(),
            scopes: vec![Scope::Read],
        };
        assert!(reader.allows(Scope::Read));
        assert!(!reader.allows(Scope::Write));
        assert_eq!(
            reader.require(Scope::Write).expect_err("sin write").code,
            INSUFFICIENT_SCOPE_CODE
        );

        let admin = ApiKeyAuth {
            key_id: "k2".to_owned(),
            user_id: "u1".to_owned(),
            scopes: vec![Scope::Admin],
        };
        assert!(admin.allows(Scope::Read));
        assert!(admin.allows(Scope::Write));
        assert!(admin.allows(Scope::Admin));

        let writer = ApiKeyAuth {
            key_id: "k3".to_owned(),
            user_id: "u1".to_owned(),
            scopes: vec![Scope::Write],
        };
        assert!(!writer.allows(Scope::Read), "write no implica read");
    }

    #[test]
    fn a_record_reads_the_fields_it_needs_and_ignores_the_rest() {
        let document = doc! {
            "_id": "k1",
            "user_id": "u1",
            "prefix": "crm_live_a1b2c3",
            "key_hash": "a".repeat(64),
            "scopes": ["read", "write", "obsoleto"],
            "name": "Hermes agent",
            "revoked_at": Bson::Null,
            "last_used_at": Bson::Null,
        };

        let record = ApiKeyRecord::from_document(document).expect("fila completa");

        assert_eq!(record.id, "k1");
        assert_eq!(record.user_id, "u1");
        assert_eq!(record.scopes, vec![Scope::Read, Scope::Write]);
        assert!(!record.is_revoked());
    }

    #[test]
    fn a_revoked_record_is_detected() {
        let document = doc! {
            "_id": "k1",
            "user_id": "u1",
            "prefix": "crm_live_a1b2c3",
            "key_hash": "b".repeat(64),
            "scopes": ["read"],
            "revoked_at": mongodb::bson::DateTime::from_millis(0),
        };

        assert!(
            ApiKeyRecord::from_document(document)
                .expect("fila")
                .is_revoked()
        );
    }

    #[test]
    fn a_row_without_the_authentication_fields_is_unusable() {
        let document = doc! { "_id": "k1", "user_id": "u1" };

        assert!(ApiKeyRecord::from_document(document).is_none());
    }

    #[test]
    fn a_record_reads_last_used_at_when_it_exists() {
        let document = doc! {
            "_id": "k1",
            "user_id": "u1",
            "prefix": "crm_live_a1b2c3",
            "key_hash": "a".repeat(64),
            "scopes": ["read"],
            "last_used_at": DateTime::from_millis(1_700_000_000_000),
            "revoked_at": Bson::Null,
        };

        let record = ApiKeyRecord::from_document(document).expect("fila");

        assert_eq!(
            record.last_used_at,
            Some(DateTime::from_millis(1_700_000_000_000))
        );
    }

    #[test]
    fn last_used_at_is_fresh_only_inside_the_minute_window() {
        let now = DateTime::from_millis(1_700_000_000_000);
        let at = |offset: i64| DateTime::from_millis(now.timestamp_millis() + offset);

        assert!(last_used_is_fresh(Some(now), now), "recién escrito");
        assert!(
            last_used_is_fresh(Some(at(-(API_KEY_LAST_USED_INTERVAL_MS - 1))), now),
            "un milisegundo dentro de la ventana"
        );
        assert!(
            !last_used_is_fresh(Some(at(-API_KEY_LAST_USED_INTERVAL_MS)), now),
            "justo al minuto ya toca escribir"
        );
        assert!(
            !last_used_is_fresh(Some(at(-API_KEY_LAST_USED_INTERVAL_MS * 10)), now),
            "una marca vieja no frena la escritura"
        );
        assert!(
            !last_used_is_fresh(None, now),
            "sin marca previa siempre se escribe"
        );
    }

    #[test]
    fn the_unauthenticated_error_is_always_the_same_body() {
        let first = unauthenticated();
        let second = unauthenticated();

        assert_eq!(first.code, UNAUTHENTICATED_CODE);
        assert_eq!(first.status, 401);
        assert_eq!(first.message, UNAUTHENTICATED_MESSAGE);
        assert_eq!(first.code, second.code);
        assert_eq!(first.message, second.message);
    }

    #[test]
    fn the_login_failure_does_not_say_which_half_was_wrong() {
        let failure = login_failed();

        assert_eq!(failure.status, 401);
        assert_eq!(failure.code, UNAUTHENTICATED_CODE);
        assert_eq!(failure.message, "Credenciales incorrectas");
        assert!(
            !failure.message.to_lowercase().contains("email"),
            "el mensaje no puede insinuar si el email existe"
        );
    }
}
