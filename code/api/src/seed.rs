//! Bootstrap del administrador inicial (F2-06, docs/PLAN_FASES.md §F2).
//!
//! Reglas, en este orden y sin excepciones:
//!
//! 1. **La colección manda.** Si `users` tiene al menos un documento, el seed no
//!    crea ni resetea nada: ni siquiera lee `CRM_ADMIN_*`. Un reinicio del
//!    contenedor no puede pisar la contraseña que alguien ya cambió.
//! 2. **Cero usuarios exige configuración completa.** Sin
//!    `CRM_ADMIN_EMAIL` y `CRM_ADMIN_PASSWORD` válidos el proceso no arranca: un
//!    CRM sin administrador no tiene recuperación, y arrancar «a medias» deja un
//!    servidor que nadie puede usar.
//! 3. **Nunca se registra la contraseña ni el hash.** El resultado nombra email e
//!    `_id`; nada más.
//!
//! El alta reutiliza [`UserService::create`], así que el hash es Argon2id, el
//! email se normaliza con la misma regla que el login y el rol es el enum de
//! autenticación. No hay una segunda vía de crear usuarios.

use mongodb::bson::{Document, doc};
use mongodb::{Collection, Database};

use crate::auth::Role;
use crate::auth::password;
use crate::config::Config;
use crate::domain::users::normalize;
use crate::domain::users::{COLLECTION, CreateUser, UserService};
use crate::error::AppError;

/// Name used when `CRM_ADMIN_NAME` is not set.
pub const DEFAULT_ADMIN_NAME: &str = "Admin";

/// What the seed did, for the startup log and the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeedOutcome {
    /// `users` was empty and the administrator was created.
    Created { email: String, id: String },
    /// `users` already had rows; nothing was written.
    Skipped { users: u64 },
}

/// Creates the bootstrap administrator when (and only when) it is needed.
///
/// Returns `Err` when the collection is empty and the configuration cannot
/// produce a valid administrator. In that case nothing is written.
pub async fn seed_admin(db: &Database, config: &Config) -> Result<SeedOutcome, AppError> {
    let users = count_users(db).await?;

    if users > 0 {
        tracing::info!(
            users,
            "seed: la colección users ya tiene usuarios; no se crea ni se resetea nada"
        );
        return Ok(SeedOutcome::Skipped { users });
    }

    let (email, password) = admin_credentials(config)?;
    let name = config
        .admin_name
        .clone()
        .unwrap_or_else(|| DEFAULT_ADMIN_NAME.to_owned());

    let service = UserService::from_db(db);
    let input = CreateUser {
        email: email.clone(),
        name,
        role: Some(Role::Admin),
        kind: None,
        locale: None,
        password: Some(password),
    };

    // `create` hashes with Argon2id, normalizes the email again and enforces the
    // unique index; a failure here is a configuration problem worth naming.
    let (user, _) = service.create(input, "bootstrap").await.map_err(|err| {
        AppError::config(format!(
            "no se pudo crear el administrador inicial con CRM_ADMIN_EMAIL={email}: {}",
            err.message
        ))
    })?;

    tracing::info!(
        email = %user.email,
        id = %user.id,
        role = %user.role.as_str(),
        "seed: administrador inicial creado"
    );

    Ok(SeedOutcome::Created {
        email: user.email,
        id: user.id,
    })
}

/// Number of documents in `users`, including deactivated ones.
async fn count_users(db: &Database) -> Result<u64, AppError> {
    let collection: Collection<Document> = db.collection(COLLECTION);
    collection.count_documents(doc! {}).await.map_err(|err| {
        AppError::internal(format!("mongo: no se pudo contar «{COLLECTION}»: {err}"))
    })
}

/// Validates the pair from the environment, naming exactly what is missing.
///
/// The password is only checked against the length policy; neither it nor any
/// prefix of it appears in a message or a log line.
fn admin_credentials(config: &Config) -> Result<(String, String), AppError> {
    let email = config.admin_email.as_deref();
    let password = config.admin_password.as_deref();

    let email = match email {
        Some(value) => value,
        None => {
            return Err(missing_config(if password.is_some() {
                "falta CRM_ADMIN_EMAIL"
            } else {
                "faltan CRM_ADMIN_EMAIL y CRM_ADMIN_PASSWORD"
            }));
        }
    };

    let password = match password {
        Some(value) => value,
        None => return Err(missing_config("falta CRM_ADMIN_PASSWORD")),
    };

    let email = normalize::email(email).map_err(|err| {
        AppError::config(format!(
            "CRM_ADMIN_EMAIL no es un email válido: {}",
            err.message
        ))
    })?;

    password::validate_password(password).map_err(|policy| {
        AppError::config(format!(
            "CRM_ADMIN_PASSWORD no cumple la política: {policy}"
        ))
    })?;

    Ok((email, password.to_owned()))
}

fn missing_config(what: &str) -> AppError {
    AppError::config(format!(
        "la colección users está vacía y {what}. Define ambas variables en .env \
         (CRM_ADMIN_EMAIL y CRM_ADMIN_PASSWORD, mínimo {} caracteres) antes del \
         primer arranque; el servidor no arranca sin un administrador.",
        password::MIN_PASSWORD_CHARS
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigInput;

    const SECRET: &str = "seed-test-secret-0123456789abcdef";

    fn config(email: Option<&str>, password: Option<&str>) -> Config {
        Config::from_input(ConfigInput {
            mongodb_uri: Some("mongodb://127.0.0.1:27027".to_owned()),
            mongodb_db: Some("crm".to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_admin_email: email.map(str::to_owned),
            crm_admin_password: password.map(str::to_owned),
            ..ConfigInput::default()
        })
        .expect("configuración válida")
    }

    #[test]
    fn a_complete_configuration_is_normalized_and_accepted() {
        let (email, password) = admin_credentials(&config(
            Some("  Admin@Example.COM "),
            Some("clave-larga-2026"),
        ))
        .expect("credenciales válidas");

        assert_eq!(email, "admin@example.com");
        assert_eq!(password, "clave-larga-2026");
    }

    #[test]
    fn missing_variables_are_named_in_the_error() {
        let error = admin_credentials(&config(None, None)).expect_err("sin configuración");
        assert_eq!(error.code, "invalid_config");
        assert!(
            error.message.contains("CRM_ADMIN_EMAIL"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("CRM_ADMIN_PASSWORD"),
            "{}",
            error.message
        );

        let error =
            admin_credentials(&config(None, Some("clave-larga-2026"))).expect_err("sin email");
        assert!(
            error.message.contains("CRM_ADMIN_EMAIL"),
            "{}",
            error.message
        );
        assert!(
            !error
                .message
                .contains("faltan CRM_ADMIN_EMAIL y CRM_ADMIN_PASSWORD"),
            "solo falta una: {}",
            error.message
        );

        let error =
            admin_credentials(&config(Some("admin@example.com"), None)).expect_err("sin clave");
        assert!(
            error.message.contains("CRM_ADMIN_PASSWORD"),
            "{}",
            error.message
        );
    }

    #[test]
    fn invalid_email_or_short_password_names_the_variable_and_never_echoes_it() {
        let error = admin_credentials(&config(Some("no-es-email"), Some("clave-larga-2026")))
            .expect_err("email inválido");
        assert!(
            error.message.contains("CRM_ADMIN_EMAIL"),
            "{}",
            error.message
        );

        let short = "corta";
        let error = admin_credentials(&config(Some("admin@example.com"), Some(short)))
            .expect_err("contraseña corta");
        assert!(
            error.message.contains("CRM_ADMIN_PASSWORD"),
            "{}",
            error.message
        );
        assert!(!error.message.contains(short), "{}", error.message);
    }
}
