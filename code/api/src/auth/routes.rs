//! HTTP surface of authentication (docs/API.md §Autenticación).
//!
//! | Método  | Ruta                        | Efecto |
//! |---------|-----------------------------|--------|
//! | `POST`  | `/api/auth/login`           | `{email, password}` → cookies + `{user}` |
//! | `POST`  | `/api/auth/refresh`         | rota el refresh opaco y emite cookies nuevas |
//! | `POST`  | `/api/auth/logout`          | revoca la sesión del refresh y **siempre** borra cookies |
//! | `GET`   | `/api/auth/me`              | `{user}` del token actual |
//! | `PATCH` | `/api/auth/me`              | `{name?, locale?, theme?}` del propio usuario |
//! | `POST`  | `/api/auth/change-password` | `{current_password, new_password}`; invalida todas las sesiones |
//!
//! Three rules decide the shape of this module:
//!
//! 1. **Login failures are indistinguishable.** Unknown email, wrong password
//!    and a deactivated user all answer the byte-identical `401` built by
//!    [`login_failed`]. The password is verified *before* `active` is looked at,
//!    and an unknown email is verified against a dummy Argon2 hash so the
//!    response time does not become the oracle the body refuses to be.
//! 2. **The session lives on the server.** Login and refresh create a row in
//!    `sessions` and hand the client only an opaque token (hashed in Mongo);
//!    `change-password` bumps `users.token_version` and revokes every session,
//!    which is what closes the ≤15 min window of an already issued access JWT.
//! 3. **Cookies are built by [`crate::auth::session`], never here.** `Secure` is
//!    decided by [`cookie_environment`] (`CRM_ENV=prod|production`), so
//!    development over plain HTTP keeps working.
//!
//! `POST …/login` is rate limited by [`crate::http::middleware::login_rate_limit`],
//! already installed on `/api` in [`crate::router::build`]; the handler only
//! resets the bucket after a successful login so a user who mistyped the
//! password four times does not start the session one attempt from a lockout.

use std::sync::OnceLock;
use std::time::Duration;

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header::{SET_COOKIE, USER_AGENT};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::bson::{DateTime as BsonDateTime, Document, doc};
use serde::{Deserialize, Serialize};

use crate::auth::AuthUser;
use crate::auth::extractors::{cookie_value, login_failed, unauthenticated};
use crate::auth::jwt::{DEFAULT_ACCESS_TTL, TokenIssuer};
use crate::auth::password::{self, PasswordError};
use crate::auth::rate_limit;
use crate::auth::session::{
    Environment, REFRESH_COOKIE, SESSION_TTL_DAYS, SessionError, SessionRepo, access_cookie,
    clear_access_cookie, clear_refresh_cookie, refresh_cookie,
};
use crate::domain::users::model::{AdminUser, User};
use crate::domain::users::normalize;
use crate::domain::users::repo::UserRepo;
use crate::domain::users::service::UserService;
use crate::domain::users::{CreateUser, UpdateUser, bad_request};
use crate::error::AppError;
use crate::http::middleware::client_ip;
use crate::state::AppState;

/// Collection that holds users; `theme` is written here because the public
/// projection ([`AdminUser`]) intentionally has no preference fields yet.
const USERS_COLLECTION: &str = "users";

/// Longest `User-Agent` kept in a session row: enough to identify a browser,
/// short enough that a giant header cannot bloat the document.
const MAX_USER_AGENT_CHARS: usize = 256;

/// Password used to build the dummy hash that equalizes the timing of an
/// unknown email. Never accepted for login: it belongs to no user.
const DUMMY_PASSWORD: &str = "dummy-password-for-timing-only";

/// Values accepted for `users.theme` (docs/UI_UX §8).
const THEMES: [&str; 3] = ["light", "dark", "system"];

/// Router of the authentication surface, mounted under `/api/auth` by
/// [`crate::router::build`].
pub fn auth_routes() -> Router<AppState> {
    Router::new()
        .route("/register", post(register))
        .route("/login", post(login))
        .route("/refresh", post(refresh))
        .route("/logout", post(logout))
        .route("/me", get(me).patch(update_me))
        .route("/change-password", post(change_password))
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

/// `POST /api/auth/login`.
///
/// `deny_unknown_fields` keeps a client from guessing at extra knobs (there are
/// none) and a typo from being silently ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginBody {
    email: String,
    password: String,
}

/// `POST /api/auth/register`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterBody {
    email: String,
    name: String,
    password: String,
}

/// `POST /api/auth/change-password`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangePasswordBody {
    current_password: String,
    new_password: String,
}

/// `PATCH /api/auth/me`. Only the owner's own preferences: role, email and
/// `active` are administration and live under `/api/users`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateMeBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    locale: Option<String>,
    /// `light`, `dark` or `system` (docs/UI_UX §8).
    #[serde(default)]
    theme: Option<String>,
}

impl UpdateMeBody {
    /// `true` when the body asks for nothing (`PATCH {}` is a `400`).
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.locale.is_none() && self.theme.is_none()
    }
}

/// Every response that carries a user: `{ "user": { … } }`.
#[derive(Debug, Clone, Serialize)]
struct SessionBody {
    user: AdminUser,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `POST /api/auth/register` — create a member and start its session.
///
/// The public registration surface intentionally has no role field: the service
/// default is `member`, while `deny_unknown_fields` rejects attempts to smuggle
/// `role`, `active`, or credential internals into the request. Duplicate emails
/// use one generic conflict message so the endpoint does not disclose the
/// existing account's id or other user details.
async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<RegisterBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let Json(body) = payload.map_err(json_rejection)?;
    let service = UserService::from_db(&state.db);

    let (user, _) = service
        .create(
            CreateUser {
                email: body.email,
                name: body.name,
                role: None,
                kind: None,
                locale: None,
                password: Some(body.password),
            },
            "self-register",
        )
        .await
        .map_err(|error| {
            if error.code == "conflict" {
                AppError::conflict("no se pudo crear la cuenta")
            } else {
                error
            }
        })?;

    let ip = client_ip(&headers);
    let user_agent = user_agent(&headers);
    let issued = SessionRepo::new(&state.db)
        .create(&user.id, user_agent.as_deref(), Some(ip.as_str()))
        .await?;
    let access = issuer(&state)?.issue(&user.id, user.role.as_str(), user.token_version)?;

    tracing::info!(user_id = %user.id, "registro self-hosted correcto");
    Ok(session_response(
        &user,
        &access,
        &issued.token,
        cookie_environment(),
    ))
}

/// `POST /api/auth/login` — password → session.
async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<LoginBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let Json(body) = payload.map_err(json_rejection)?;

    // A malformed email cannot belong to a user; it gets the same `401` as an
    // unknown one instead of a `400` that would confirm the rejection reason.
    let Ok(email) = normalize::email(&body.email) else {
        tracing::debug!(reason = "malformed_email", "login con email no válido");
        return Err(login_failed());
    };

    let repo = UserRepo::new(&state.db);
    let Some(user) = repo.find_by_email(&email).await? else {
        verify_against_dummy(&body.password);
        tracing::debug!(reason = "unknown_email", "login con email inexistente");
        return Err(login_failed());
    };

    let matches = password::verify_password(&body.password, &user.password_hash).map_err(
        |error| match error {
            PasswordError::StoredHash | PasswordError::Hashing => {
                tracing::error!(user_id = %user.id, "hash de contraseña ilegible en `users`");
                AppError::internal("no se pudo verificar la contraseña")
            }
            PasswordError::Policy(policy) => AppError::internal(policy.to_string()),
        },
    )?;

    // The order matters: verify first, then look at `active`, so a deactivated
    // account costs the same Argon2 work as an active one.
    if !matches || !user.active || user.kind.is_agent() {
        let reason = if matches {
            "user_inactive"
        } else {
            "wrong_password"
        };
        tracing::debug!(reason, "login rechazado");
        return Err(login_failed());
    }

    // `last_login_at` is the only field login touches: bumping `updated_at`
    // here would make every login look like an edit in the audit trail.
    let touched = repo
        .update(
            &user.id,
            doc! { "last_login_at": BsonDateTime::now() },
            false,
        )
        .await?;
    let user = touched.unwrap_or(user);

    let ip = client_ip(&headers);
    let user_agent = user_agent(&headers);
    let sessions = SessionRepo::new(&state.db);
    let issued = sessions
        .create(&user.id, user_agent.as_deref(), Some(ip.as_str()))
        .await?;

    let access = issuer(&state)?.issue(&user.id, user.role.as_str(), user.token_version)?;

    // A successful login gives the bucket back (see the middleware docs).
    rate_limit::login_limiter().reset(&rate_limit::login_key(&ip, &email));

    tracing::info!(user_id = %user.id, "login correcto");
    Ok(session_response(
        &user,
        &access,
        &issued.token,
        cookie_environment(),
    ))
}

/// `POST /api/auth/refresh` — rotate the opaque refresh token.
///
/// Every failure ends in the same `401` body and clears both cookies: a client
/// holding a dead refresh token must be sent to the login screen, not have its
/// broken state replayed. A storage failure is a `500`, never a `401`.
async fn refresh(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, AppError> {
    let env = cookie_environment();

    let Some(token) = cookie_value(&headers, REFRESH_COOKIE)
        .map(str::to_owned)
        .filter(|token| !token.is_empty())
    else {
        tracing::debug!(reason = "no_refresh_cookie", "refresh sin cookie");
        return Ok(rejected_session(env));
    };

    let ip = client_ip(&headers);
    let user_agent = user_agent(&headers);
    let sessions = SessionRepo::new(&state.db);

    let rotated = match sessions
        .rotate(&token, user_agent.as_deref(), Some(ip.as_str()))
        .await
    {
        Ok(rotated) => rotated,
        Err(SessionError::Storage(error)) => return Err(error),
        Err(SessionError::Expired) => {
            tracing::debug!(reason = "session_expired", "refresh caducado");
            return Ok(rejected_session(env));
        }
        Err(SessionError::NotFound) => {
            tracing::debug!(reason = "unknown_refresh", "refresh desconocido");
            return Ok(rejected_session(env));
        }
        Err(SessionError::Reused) => {
            tracing::warn!(
                reason = "refresh_reused",
                "refresh reutilizado: se han revocado las sesiones del usuario"
            );
            return Ok(rejected_session(env));
        }
    };

    let Some(user) = UserRepo::new(&state.db)
        .get(&rotated.session.user_id)
        .await?
    else {
        // The user disappeared between rotation and this read: the new row is
        // useless, so it is revoked instead of left alive for 30 days.
        sessions.revoke(&rotated.session.id).await?;
        tracing::debug!(reason = "unknown_user", "refresh de un usuario inexistente");
        return Ok(rejected_session(env));
    };

    if !user.active {
        sessions.revoke(&rotated.session.id).await?;
        tracing::debug!(
            reason = "user_inactive",
            "refresh de un usuario desactivado"
        );
        return Ok(rejected_session(env));
    }

    let access = issuer(&state)?.issue(&user.id, user.role.as_str(), user.token_version)?;

    Ok(session_response(&user, &access, &rotated.token, env))
}

/// `POST /api/auth/logout` — revoke the current refresh session.
///
/// Idempotent: no cookie, an unknown token or an already revoked session all
/// answer `204`. The cookies are cleared on **every** path, including a storage
/// failure (the response then carries the error, but the browser still forgets
/// the session).
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let env = cookie_environment();
    let mut response = StatusCode::NO_CONTENT.into_response();

    if let Some(token) = cookie_value(&headers, REFRESH_COOKIE)
        .map(str::to_owned)
        .filter(|token| !token.is_empty())
    {
        let sessions = SessionRepo::new(&state.db);

        match sessions.find_by_refresh(&token).await {
            Ok(Some(session)) => {
                if let Err(error) = sessions.revoke(&session.id).await {
                    tracing::error!(error = %error, "no se pudo revocar la sesión al cerrar sesión");
                    response = error.into_response();
                }
            }
            Ok(None) => {
                tracing::debug!(reason = "unknown_refresh", "logout con refresh desconocido");
            }
            Err(error) => {
                tracing::error!(error = %error, "fallo de Mongo al cerrar sesión");
                response = error.into_response();
            }
        }
    }

    clear_cookies(response, env)
}

/// `GET /api/auth/me` — the user behind the access token.
async fn me(
    AuthUser { id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<SessionBody>, AppError> {
    let user = UserRepo::new(&state.db).get(&id).await?.ok_or_else(|| {
        tracing::debug!(
            reason = "unknown_user",
            "`/me` de un usuario que ya no existe"
        );
        unauthenticated()
    })?;

    Ok(Json(SessionBody {
        user: AdminUser::from_user(&user),
    }))
}

/// `PATCH /api/auth/me` — the owner edits their own profile and preferences.
///
/// `name` and `locale` go through [`UserService::update`], which normalizes and
/// validates them (and records the actor). `theme` is persisted directly: the
/// document field is documented (docs/UI_UX §8) but [`AdminUser`] — owned by the
/// users aggregate — does not project it yet.
async fn update_me(
    AuthUser { id, .. }: AuthUser,
    State(state): State<AppState>,
    payload: Result<Json<UpdateMeBody>, JsonRejection>,
) -> Result<Json<SessionBody>, AppError> {
    let Json(patch) = payload.map_err(json_rejection)?;

    if patch.is_empty() {
        return Err(bad_request(
            "validation_failed",
            "la actualización no incluye ningún campo",
        ));
    }

    let theme = patch.theme.as_deref().map(validate_theme).transpose()?;

    let user = if patch.name.is_some() || patch.locale.is_some() {
        UserService::from_db(&state.db)
            .update(
                &id,
                UpdateUser {
                    name: patch.name,
                    role: None,
                    locale: patch.locale,
                    active: None,
                },
                &id,
            )
            .await?
    } else {
        UserRepo::new(&state.db)
            .get(&id)
            .await?
            .ok_or_else(unauthenticated)?
    };

    if let Some(theme) = theme {
        write_theme(&state, &id, theme).await?;
    }

    Ok(Json(SessionBody {
        user: AdminUser::from_user(&user),
    }))
}

/// `POST /api/auth/change-password` — prove the current password, then rotate
/// every credential.
///
/// `set_credentials` bumps `token_version`, which invalidates every access token
/// already issued; revoking the sessions kills the refresh tokens, and the
/// client gets a fresh pair so it does not have to log in again.
async fn change_password(
    AuthUser { id, .. }: AuthUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ChangePasswordBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let Json(body) = payload.map_err(json_rejection)?;

    let repo = UserRepo::new(&state.db);
    let user = repo.get(&id).await?.ok_or_else(unauthenticated)?;

    let matches = password::verify_password(&body.current_password, &user.password_hash).map_err(
        |error| match error {
            PasswordError::StoredHash | PasswordError::Hashing => {
                tracing::error!(user_id = %user.id, "hash de contraseña ilegible en `users`");
                AppError::internal("no se pudo verificar la contraseña")
            }
            PasswordError::Policy(policy) => AppError::internal(policy.to_string()),
        },
    )?;

    if !matches {
        tracing::debug!(
            reason = "wrong_current_password",
            "cambio de contraseña rechazado"
        );
        return Err(bad_request(
            "validation_failed",
            "la contraseña actual no es correcta",
        ));
    }

    let hash = hash_new_password(&body.new_password)?;

    let updated = repo
        .set_credentials(&user.id, &hash, false, Some(&user.id), BsonDateTime::now())
        .await?
        .ok_or_else(unauthenticated)?;

    let sessions = SessionRepo::new(&state.db);
    sessions.revoke_all_for_user(&user.id).await?;

    let issued = sessions
        .create(
            &user.id,
            user_agent(&headers).as_deref(),
            Some(client_ip(&headers).as_str()),
        )
        .await?;

    let access =
        issuer(&state)?.issue(&updated.id, updated.role.as_str(), updated.token_version)?;

    tracing::info!(user_id = %updated.id, "contraseña cambiada: sesiones revocadas");
    Ok(session_response(
        &updated,
        &access,
        &issued.token,
        cookie_environment(),
    ))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `Set-Cookie` pair for a fresh login, refresh or password change.
fn session_response(user: &User, access: &str, refresh: &str, env: Environment) -> Response {
    let mut response = Json(SessionBody {
        user: AdminUser::from_user(user),
    })
    .into_response();

    append_cookie(
        &mut response,
        access_cookie(env, access, DEFAULT_ACCESS_TTL),
    );
    append_cookie(
        &mut response,
        refresh_cookie(
            env,
            refresh,
            Duration::from_secs(SESSION_TTL_DAYS.unsigned_abs() * 86_400),
        ),
    );

    response
}

/// `401` of a refresh that cannot be used, with both cookies cleared.
fn rejected_session(env: Environment) -> Response {
    clear_cookies(unauthenticated().into_response(), env)
}

/// Deletes both session cookies from `response`.
fn clear_cookies(mut response: Response, env: Environment) -> Response {
    append_cookie(&mut response, clear_access_cookie(env));
    append_cookie(&mut response, clear_refresh_cookie(env));
    response
}

/// Adds one `Set-Cookie` header, keeping any previous one (login sends two).
///
/// A cookie value is a base64url token, so `HeaderValue::from_str` cannot fail;
/// if it somehow did, the token is dropped rather than a half-written header.
fn append_cookie(response: &mut Response, value: String) {
    match axum::http::HeaderValue::from_str(&value) {
        Ok(header) => {
            response.headers_mut().append(SET_COOKIE, header);
        }
        Err(_) => tracing::error!("no se pudo construir una cabecera Set-Cookie"),
    }
}

/// Deployment environment of the process, which only decides `Secure`.
///
/// `Config` has no environment flag yet; `CRM_ENV=prod` (or `production`) turns
/// `Secure` on and anything else — including a typo — stays in development,
/// where `Secure` would make the browser drop the cookies over plain HTTP.
fn cookie_environment() -> Environment {
    match std::env::var("CRM_ENV") {
        Ok(label) => Environment::from_label(&label),
        Err(_) => Environment::Dev,
    }
}

/// Issues access tokens with the configured secret and the documented TTL.
fn issuer(state: &AppState) -> Result<TokenIssuer, AppError> {
    TokenIssuer::with_secret(state.config.jwt_secret())
}

/// Argon2 hash used to burn the same time as a real verification when the email
/// does not exist. Built once per process.
fn dummy_hash() -> Option<&'static str> {
    static HASH: OnceLock<Option<String>> = OnceLock::new();

    HASH.get_or_init(|| password::hash_password(DUMMY_PASSWORD).ok())
        .as_deref()
}

/// Verifies `password` against the dummy hash and discards the result.
fn verify_against_dummy(password: &str) {
    if let Some(hash) = dummy_hash() {
        let _ = password::verify_password(password, hash);
    }
}

/// `User-Agent` trimmed to a storable length; empty values are `None`.
fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(MAX_USER_AGENT_CHARS).collect::<String>())
        .filter(|value| !value.trim().is_empty())
}

/// Validates a `theme` value, returning its canonical spelling.
fn validate_theme(raw: &str) -> Result<String, AppError> {
    let theme = raw.trim().to_ascii_lowercase();

    if THEMES.contains(&theme.as_str()) {
        Ok(theme)
    } else {
        Err(bad_request(
            "validation_failed",
            format!(
                "theme inválido: «{raw}»; valores admitidos: {}",
                THEMES.join(", ")
            ),
        ))
    }
}

/// Persists `users.theme` for the owner.
///
/// Written here instead of the users aggregate because [`AdminUser`] has no
/// preference field in this wave; one `$set` on one `_id` needs no service.
async fn write_theme(state: &AppState, user_id: &str, theme: String) -> Result<(), AppError> {
    let users = state.db.collection::<Document>(USERS_COLLECTION);

    let result = users
        .update_one(doc! { "_id": user_id }, doc! { "$set": { "theme": theme } })
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "fallo de Mongo al guardar la preferencia de tema");
            AppError::internal("no se pudo guardar la preferencia")
        })?;

    if result.matched_count == 0 {
        tracing::debug!(
            reason = "unknown_user",
            "preferencia para un usuario inexistente"
        );
        return Err(unauthenticated());
    }

    Ok(())
}

/// Policy violation → `400 validation_failed`; anything else → generic `500`.
fn hash_new_password(password: &str) -> Result<String, AppError> {
    password::hash_password(password).map_err(|error| match error {
        PasswordError::Policy(policy) => bad_request("validation_failed", policy.to_string()),
        PasswordError::Hashing | PasswordError::StoredHash => {
            AppError::internal("no se pudo proteger la contraseña")
        }
    })
}

/// Broken/invalid JSON → the uniform `400` body instead of axum's plain text.
fn json_rejection(rejection: JsonRejection) -> AppError {
    bad_request(
        "validation_failed",
        format!("cuerpo JSON inválido: {}", rejection.body_text()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Role;
    use crate::domain::users::model::UserKind;

    #[test]
    fn only_the_documented_themes_are_accepted() {
        assert_eq!(validate_theme("dark").expect("válido"), "dark");
        assert_eq!(validate_theme(" LIGHT ").expect("válido"), "light");
        assert_eq!(validate_theme("System").expect("válido"), "system");

        for bogus in ["", "solarized", "auto; drop"] {
            let error = validate_theme(bogus).expect_err("tema no admitido");
            assert_eq!(error.status, 400);
            assert_eq!(error.code, "validation_failed");
        }
    }

    #[test]
    fn an_empty_patch_is_detected() {
        assert!(UpdateMeBody::default().is_empty());
        assert!(
            !UpdateMeBody {
                theme: Some("dark".to_owned()),
                ..UpdateMeBody::default()
            }
            .is_empty()
        );
    }

    #[test]
    fn short_new_passwords_are_a_400() {
        let error = hash_new_password("corta").expect_err("demasiado corta");
        assert_eq!(error.status, 400);
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn a_user_agent_is_truncated_and_blank_ones_are_none() {
        let mut headers = HeaderMap::new();
        assert_eq!(user_agent(&headers), None);

        headers.insert(USER_AGENT, axum::http::HeaderValue::from_static("   "));
        assert_eq!(user_agent(&headers), None);

        let long = "a".repeat(MAX_USER_AGENT_CHARS + 50);
        headers.insert(
            USER_AGENT,
            axum::http::HeaderValue::from_str(&long).expect("valor válido"),
        );
        assert_eq!(
            user_agent(&headers).expect("presente").chars().count(),
            MAX_USER_AGENT_CHARS
        );
    }

    #[test]
    fn the_cookie_environment_is_development_without_crm_env() {
        // The test process does not set CRM_ENV; `Secure` off is the documented
        // development behaviour and is what lets the suite use plain HTTP.
        if std::env::var("CRM_ENV").is_err() {
            assert_eq!(cookie_environment(), Environment::Dev);
        }
    }

    #[test]
    fn register_payload_rejects_role_escalation_fields() {
        let payload = serde_json::json!({
            "email": "person@example.com",
            "name": "Person",
            "password": "a sufficiently long password",
            "role": "admin",
        });
        assert!(serde_json::from_value::<RegisterBody>(payload).is_err());
    }

    #[test]
    fn the_session_body_has_no_secrets() {
        let user = User {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            email: "admin@example.com".to_owned(),
            name: "Admin".to_owned(),
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_owned(),
            role: Role::Admin,
            kind: UserKind::Human,
            locale: "es".to_owned(),
            theme: "system".to_owned(),
            active: true,
            must_change_password: false,
            last_login_at: None,
            token_version: 4,
            created_at: BsonDateTime::from_millis(0),
            updated_at: BsonDateTime::from_millis(0),
            created_by: None,
            updated_by: None,
        };

        let json = serde_json::to_value(SessionBody {
            user: AdminUser::from_user(&user),
        })
        .expect("serializa");

        assert_eq!(json["user"]["email"], "admin@example.com");
        assert_eq!(json["user"]["role"], "admin");
        for secret in ["password_hash", "token_version", "argon2"] {
            assert!(
                !json.to_string().contains(secret),
                "la respuesta no puede contener `{secret}`"
            );
        }
    }
}
