//! Password hashing: Argon2id with the crate defaults and the length policy
//! that the rest of the system must agree on.
//!
//! Two rules live here and nowhere else:
//!
//! 1. [`MIN_PASSWORD_CHARS`] is the minimum accepted password length, counted
//!    in characters (`char`, not bytes, so an accented letter costs one).
//! 2. The stored representation is a PHC string (`$argon2id$v=19$...`), which
//!    carries its own parameters. Verification therefore keeps working after a
//!    future change of the defaults: the parameters are read from the stored
//!    hash, not from the code.
//!
//! Passwords and full hashes never enter a log line: the error type carries a
//! length (for the policy message) and nothing else, and it is `Debug`-safe.

use std::fmt;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use thiserror::Error;

/// Minimum accepted length, in characters, for a new password (docs/ARQUITECTURA §6).
pub const MIN_PASSWORD_CHARS: usize = 12;

/// The length policy, as a typed error so callers can tell "too short" from
/// "the hashing library failed".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordPolicy {
    /// The candidate is shorter than [`MIN_PASSWORD_CHARS`].
    TooShort { length: usize },
}

impl fmt::Display for PasswordPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { length } => write!(
                f,
                "la contraseña debe tener al menos {MIN_PASSWORD_CHARS} caracteres; tiene {length}"
            ),
        }
    }
}

impl std::error::Error for PasswordPolicy {}

/// Failure of a hashing or verification operation.
///
/// `Policy` is the caller's fault and safe to show; the other two mean the
/// server could not do its job (or the stored hash is corrupt) and translate to
/// a generic 500, never to a hint about the password itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PasswordError {
    /// The candidate violates [`PasswordPolicy`].
    #[error(transparent)]
    Policy(#[from] PasswordPolicy),
    /// Argon2 could not compute the hash. Never contains the password.
    #[error("no se pudo calcular el hash de la contraseña")]
    Hashing,
    /// The stored value is not a valid Argon2 PHC string.
    #[error("el hash almacenado no es una cadena PHC de Argon2 válida")]
    StoredHash,
}

/// Checks the length policy without touching the password.
///
/// The single place where "long enough" is decided: user creation, password
/// reset and change-password all go through it (directly or through
/// [`hash_password`]).
pub fn validate_password(password: &str) -> Result<(), PasswordPolicy> {
    let length = password.chars().count();
    if length < MIN_PASSWORD_CHARS {
        return Err(PasswordPolicy::TooShort { length });
    }
    Ok(())
}

/// Hashes a password with Argon2id (crate defaults: m=19456 KiB, t=2, p=1) and
/// a fresh random salt, returning the PHC string to store.
pub fn hash_password(password: &str) -> Result<String, PasswordError> {
    validate_password(password)?;

    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|_| PasswordError::Hashing)?;

    Ok(hash.to_string())
}

/// Verifies a password against a stored PHC string.
///
/// Returns `Ok(false)` for a wrong password and `Err` only when the stored hash
/// is unusable, so callers can keep the two cases apart without treating a
/// corrupt row as a failed login. Argon2 compares the derived key and the
/// stored one in constant time.
///
/// The policy is deliberately **not** applied here: an existing password may be
/// shorter than today's minimum (imported data, an old policy) and still has to
/// be verifiable. The only moment the minimum matters is when a new password is
/// chosen.
pub fn verify_password(password: &str, stored_phc: &str) -> Result<bool, PasswordError> {
    let parsed = PasswordHash::new(stored_phc).map_err(|_| PasswordError::StoredHash)?;

    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "correcto-caballo-2026";

    #[test]
    fn hashes_and_verifies_the_right_password() {
        let hash = hash_password(GOOD).expect("una contraseña válida debe hashearse");

        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "Argon2id con los parámetros por defecto, no {hash}"
        );
        assert!(verify_password(GOOD, &hash).expect("el hash debe ser válido"));
    }

    #[test]
    fn rejects_a_wrong_password() {
        let hash = hash_password(GOOD).expect("hash");

        assert!(!verify_password("correcto-caballo-2025", &hash).expect("hash válido"));
        assert!(!verify_password("", &hash).expect("hash válido"));
    }

    #[test]
    fn two_hashes_of_the_same_password_differ() {
        let first = hash_password(GOOD).expect("hash");
        let second = hash_password(GOOD).expect("hash");

        assert_ne!(first, second, "cada hash lleva su propia sal");
        assert!(verify_password(GOOD, &first).expect("hash válido"));
        assert!(verify_password(GOOD, &second).expect("hash válido"));
    }

    #[test]
    fn rejects_a_short_password_with_the_policy_error() {
        let short = "once-chars!"; // 11 caracteres
        assert_eq!(short.chars().count(), 11);

        assert_eq!(
            hash_password(short),
            Err(PasswordError::Policy(PasswordPolicy::TooShort {
                length: 11
            }))
        );
        assert_eq!(
            validate_password(short),
            Err(PasswordPolicy::TooShort { length: 11 })
        );
    }

    #[test]
    fn accepts_exactly_the_minimum_length() {
        let exact: String = "a".repeat(MIN_PASSWORD_CHARS);
        let hash = hash_password(&exact).expect("12 caracteres es el mínimo aceptado");

        assert!(verify_password(&exact, &hash).expect("hash válido"));
        assert!(validate_password(&exact).is_ok());
    }

    #[test]
    fn counts_characters_not_bytes() {
        // 12 caracteres, 15 bytes: la política se cumple por caracteres.
        let accented = "contraseñaññ";
        assert_eq!(accented.chars().count(), 12);
        assert_eq!(accented.len(), 15);
        assert!(validate_password(accented).is_ok());
        assert!(hash_password(accented).is_ok());
    }

    #[test]
    fn a_corrupt_stored_hash_is_an_error_not_a_failed_login() {
        assert_eq!(
            verify_password(GOOD, "no-es-un-phc"),
            Err(PasswordError::StoredHash)
        );
    }
}
