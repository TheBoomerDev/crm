//! Repository over the `sessions` collection: the only code that touches the
//! session documents.
//!
//! Every method that writes takes the instant explicitly (`*_at` variants) or
//! reads it from the wall clock (`create`, `rotate`, `revoke`, ...). The split
//! exists so a test can create an already-expired session without sleeping.
//!
//! Rotation, step by step:
//!
//! 1. read the row by the SHA-256 of the presented token,
//! 2. if it is already revoked → **reuse**: every session of that user is
//!    revoked and [`SessionError::Reused`] is returned,
//! 3. if it is expired → [`SessionError::Expired`],
//! 4. claim it with one atomic `update_one` filtered on `revoked_at: null`.
//!    Only one caller can win; a loser is treated as reuse (step 2),
//! 5. insert the new session and return its token.
//!
//! Steps 4 and 5 are the "single logical operation" of the rotation: the claim
//! is atomic, and the new row is only created by the process that won it. If the
//! insert fails after a successful claim, the old session stays revoked and the
//! client logs in again — failing closed is the only acceptable direction here.

use chrono::{DateTime, Utc};
use mongodb::bson::{Bson, doc};
use mongodb::{Collection, Database};
use uuid::Uuid;

use super::{Session, SessionError, generate_refresh_token, hash_refresh_token, to_bson};
use crate::error::AppError;

/// Collection name, as documented in MODELO_DATOS §7.
pub const SESSIONS_COLLECTION: &str = "sessions";

/// A freshly created session plus the **only** copy of its plaintext token.
///
/// The token is what goes into the `crm_refresh` cookie; it is never stored and
/// cannot be recovered from the database afterwards.
pub struct IssuedSession {
    pub session: Session,
    pub token: String,
}

/// Result of a rotation: the revoked predecessor and the new session.
pub struct RotatedSession {
    /// `_id` of the session that was just revoked. Useful to log the rotation
    /// and to link it to the new one.
    pub previous_id: String,
    pub session: Session,
    pub token: String,
}

/// Thin, explicit wrapper. One instance per database is enough; it is `Clone`
/// because the driver's [`Collection`] is a handle, not a connection.
#[derive(Clone)]
pub struct SessionRepo {
    sessions: Collection<Session>,
}

impl SessionRepo {
    /// Binds the repository to the `sessions` collection of `db`.
    pub fn new(db: &Database) -> Self {
        Self {
            sessions: db.collection(SESSIONS_COLLECTION),
        }
    }

    /// Creates a session for `user_id` that lives [`super::SESSION_TTL_DAYS`]
    /// days from now.
    pub async fn create(
        &self,
        user_id: &str,
        user_agent: Option<&str>,
        ip: Option<&str>,
    ) -> Result<IssuedSession, AppError> {
        self.create_at(
            user_id,
            user_agent,
            ip,
            Utc::now(),
            chrono::Duration::days(super::SESSION_TTL_DAYS),
        )
        .await
    }

    /// [`SessionRepo::create`] with an injected clock and lifetime.
    pub async fn create_at(
        &self,
        user_id: &str,
        user_agent: Option<&str>,
        ip: Option<&str>,
        now: DateTime<Utc>,
        ttl: chrono::Duration,
    ) -> Result<IssuedSession, AppError> {
        let token = generate_refresh_token();
        let now_bson = to_bson(now);

        let session = Session {
            id: Uuid::now_v7().to_string(),
            user_id: user_id.to_owned(),
            refresh_hash: hash_refresh_token(&token),
            user_agent: user_agent.map(str::to_owned),
            ip: ip.map(str::to_owned),
            expires_at: to_bson(now + ttl),
            revoked_at: None,
            created_at: now_bson,
        };

        self.sessions
            .insert_one(&session)
            .await
            .map_err(|err| storage_error("crear la sesión", &err))?;

        Ok(IssuedSession { session, token })
    }

    /// Looks a session up by the plaintext refresh token (hashed for the query).
    ///
    /// Returns revoked and expired rows too: the caller decides with
    /// [`Session::is_active`], because distinguishing "revoked" from "expired"
    /// matters for reuse detection.
    pub async fn find_by_refresh(&self, token: &str) -> Result<Option<Session>, AppError> {
        self.sessions
            .find_one(doc! { "refresh_hash": hash_refresh_token(token) })
            .await
            .map_err(|err| storage_error("buscar la sesión", &err))
    }

    /// Rotates the session behind `token`: revokes it and creates a new one.
    ///
    /// A token that was already rotated (or revoked) is reported as
    /// [`SessionError::Reused`] **and** revokes every session of that user: if
    /// two clients hold the same token, at least one of them is not the owner.
    pub async fn rotate(
        &self,
        token: &str,
        user_agent: Option<&str>,
        ip: Option<&str>,
    ) -> Result<RotatedSession, SessionError> {
        self.rotate_at(token, user_agent, ip, Utc::now()).await
    }

    /// [`SessionRepo::rotate`] with an injected clock.
    pub async fn rotate_at(
        &self,
        token: &str,
        user_agent: Option<&str>,
        ip: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<RotatedSession, SessionError> {
        let hash = hash_refresh_token(token);

        let current = self
            .sessions
            .find_one(doc! { "refresh_hash": hash.as_str() })
            .await
            .map_err(|err| SessionError::Storage(storage_error("buscar la sesión", &err)))?
            .ok_or(SessionError::NotFound)?;

        if current.is_revoked() {
            self.revoke_all_for_user_at(&current.user_id, now)
                .await
                .map_err(SessionError::Storage)?;
            return Err(SessionError::Reused);
        }

        if current.is_expired(now) {
            return Err(SessionError::Expired);
        }

        // Single atomic claim: the filter only matches while the session is
        // live, so two concurrent rotations cannot both succeed.
        let claim = self
            .sessions
            .update_one(
                doc! { "_id": current.id.as_str(), "revoked_at": Bson::Null },
                doc! { "$set": { "revoked_at": to_bson(now) } },
            )
            .await
            .map_err(|err| SessionError::Storage(storage_error("rotar la sesión", &err)))?;

        if claim.matched_count == 0 {
            // Lost the race against another rotation: same treatment as reuse.
            self.revoke_all_for_user_at(&current.user_id, now)
                .await
                .map_err(SessionError::Storage)?;
            return Err(SessionError::Reused);
        }

        let issued = self
            .create_at(
                &current.user_id,
                user_agent,
                ip,
                now,
                chrono::Duration::days(super::SESSION_TTL_DAYS),
            )
            .await?;

        Ok(RotatedSession {
            previous_id: current.id,
            session: issued.session,
            token: issued.token,
        })
    }

    /// Revokes one session (logout). `false` when it was already revoked or
    /// does not exist: logging out twice is not an error.
    pub async fn revoke(&self, session_id: &str) -> Result<bool, AppError> {
        self.revoke_at(session_id, Utc::now()).await
    }

    /// [`SessionRepo::revoke`] with an injected clock.
    pub async fn revoke_at(&self, session_id: &str, now: DateTime<Utc>) -> Result<bool, AppError> {
        let result = self
            .sessions
            .update_one(
                doc! { "_id": session_id, "revoked_at": Bson::Null },
                doc! { "$set": { "revoked_at": to_bson(now) } },
            )
            .await
            .map_err(|err| storage_error("revocar la sesión", &err))?;

        Ok(result.matched_count == 1)
    }

    /// Revokes every live session of `user_id` and returns how many it revoked.
    ///
    /// Used on reuse detection, on password change and on user deactivation.
    /// Access tokens already issued stay valid until they expire (≤ 15 min);
    /// bumping `users.token_version` is what closes that window for the API.
    pub async fn revoke_all_for_user(&self, user_id: &str) -> Result<u64, AppError> {
        self.revoke_all_for_user_at(user_id, Utc::now()).await
    }

    /// [`SessionRepo::revoke_all_for_user`] with an injected clock.
    pub async fn revoke_all_for_user_at(
        &self,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        let result = self
            .sessions
            .update_many(
                doc! { "user_id": user_id, "revoked_at": Bson::Null },
                doc! { "$set": { "revoked_at": to_bson(now) } },
            )
            .await
            .map_err(|err| storage_error("revocar las sesiones del usuario", &err))?;

        Ok(result.modified_count)
    }

    /// Deletes every session whose `expires_at` has passed.
    ///
    /// The TTL index does this on its own (Mongo runs it about once a minute);
    /// this explicit pass exists for tests and for an operator that wants the
    /// rows gone now.
    pub async fn purge_expired(&self) -> Result<u64, AppError> {
        self.purge_expired_at(Utc::now()).await
    }

    /// [`SessionRepo::purge_expired`] with an injected clock.
    pub async fn purge_expired_at(&self, now: DateTime<Utc>) -> Result<u64, AppError> {
        let result = self
            .sessions
            .delete_many(doc! { "expires_at": { "$lte": to_bson(now) } })
            .await
            .map_err(|err| storage_error("limpiar las sesiones caducadas", &err))?;

        Ok(result.deleted_count)
    }
}

/// Logs the driver error and returns a generic 500: the Mongo message can carry
/// the connection string, and `AppError::internal` is serialized to the client.
fn storage_error(action: &'static str, err: &mongodb::error::Error) -> AppError {
    tracing::error!(action, error = %err, "fallo de MongoDB en sesiones");
    AppError::internal(format!("no se pudo {action}"))
}
