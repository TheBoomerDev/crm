//! Servicio de `users`: las reglas de negocio encima del repositorio.
//!
//! Todo lo que un usuario puede o no puede tener pasa por aquí, y las rutas
//! (`docs/API.md` §Usuarios) son una capa fina: si una regla vive solo en la
//! ruta, la CLI de administración o el bootstrap pueden saltársela.
//!
//! Las reglas, una por una:
//!
//! 1. **Email único y normalizado.** Un duplicado —también contra un usuario
//!    desactivado, porque el índice es total— es `409 conflict` con el `_id` que
//!    ya lo tiene.
//! 2. **Alta sin contraseña** genera una temporal de 20 caracteres, la marca
//!    `must_change_password=true` y la devuelve una sola vez.
//! 3. **Reset de contraseña** hace lo mismo pero además sube `token_version` y
//!    revoca las sesiones: alguien con un access token vivo deja de tenerlo.
//! 4. **El último admin no se degrada ni se desactiva** (`422 rule_violation`):
//!    un CRM sin administradores no tiene recuperación por API.
//! 5. **Desactivar** sube `token_version` y revoca sesiones; el histórico
//!    (`created_by`, `updated_by`) se conserva porque no hay borrado físico.
//!
//! `password_hash` y `token_version` no salen nunca de aquí hacia el cliente:
//! las respuestas se construyen siempre con [`AdminUser`].

use mongodb::Database;
use mongodb::bson::{DateTime, Document};
use rand::RngCore;
use uuid::Uuid;

use crate::auth::password::{self, PasswordError};
use crate::auth::{Role, SessionRepo};
use crate::error::AppError;

use super::dto::{CreateUser, ListUsers, UpdateUser, UserFilters};
use super::model::{AdminUser, DEFAULT_LOCALE, User};
use super::normalize;
use super::repo::{Page, UserRepo};
use super::{bad_request, email_conflict, not_found, rule_violation};

/// Longitud de una contraseña temporal generada por el servidor.
///
/// Muy por encima del mínimo de [`crate::auth::MIN_PASSWORD_CHARS`] porque es
/// una contraseña que alguien dicta o copia y que vive poco.
pub const TEMPORARY_PASSWORD_CHARS: usize = 20;

/// Alfabeto de las temporales: sin caracteres que se confunden al dictarlos
/// (`0/O`, `1/l/I`), sin símbolos que un cliente recorte o escape.
const TEMPORARY_ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Contraseña temporal criptográficamente aleatoria.
pub fn generate_temporary_password() -> String {
    let mut bytes = [0_u8; TEMPORARY_PASSWORD_CHARS];
    rand::rng().fill_bytes(&mut bytes);

    bytes
        .iter()
        .map(|byte| TEMPORARY_ALPHABET[usize::from(*byte) % TEMPORARY_ALPHABET.len()] as char)
        .collect()
}

/// Servicio del agregado `users`.
#[derive(Clone)]
pub struct UserService {
    repo: UserRepo,
    sessions: SessionRepo,
    /// Solo `from_db` la rellena; sirve para revocar las API keys de un agente
    /// al desactivarlo (una key viva sobreviviría al `active=false`).
    db: Option<Database>,
}

/// `Debug` sin el almacén de sesiones (que no lo implementa y no aporta nada
/// aquí): el repositorio sí es útil en un log.
impl std::fmt::Debug for UserService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserService")
            .field("repo", &self.repo)
            .finish_non_exhaustive()
    }
}

impl UserService {
    /// Servicio sobre un repositorio y un almacén de sesiones ya construidos.
    pub fn new(repo: UserRepo, sessions: SessionRepo) -> Self {
        Self {
            repo,
            sessions,
            db: None,
        }
    }

    /// Servicio sobre una base de datos (atajo para rutas, CLI y bootstrap).
    pub fn from_db(db: &Database) -> Self {
        let mut service = Self::new(UserRepo::new(db), SessionRepo::new(db));
        service.db = Some(db.clone());
        service
    }

    /// Repositorio subyacente, para consultas puntuales de otros agregados
    /// (el login de F2-04B busca aquí el usuario).
    pub fn repo(&self) -> &UserRepo {
        &self.repo
    }

    /// Crea un usuario y, si no traía contraseña, devuelve la temporal generada
    /// junto al documento (`Some`) para que la ruta la entregue una sola vez.
    pub async fn create(
        &self,
        input: CreateUser,
        actor: &str,
    ) -> Result<(User, Option<String>), AppError> {
        let email = normalize::email(&input.email)?;
        let name = normalize::name(&input.name)?;
        let role = input.role.unwrap_or(Role::Member);
        let kind = input.kind.unwrap_or_default();
        let locale = normalize::locale(input.locale.as_deref().unwrap_or(DEFAULT_LOCALE))?;

        // Un agente no inicia sesión: su credencial es la API key. Darle
        // contraseña o rol de administrador abriría una puerta que el producto
        // no usa y que una key filtrada podría aprovechar.
        if kind.is_agent() && role.is_admin() {
            return Err(bad_request(
                "validation_failed",
                "una cuenta de agente no puede ser administradora: usa el rol `member`",
            ));
        }

        // `None`, `""` y solo-espacios significan "no hay contraseña": generar
        // una temporal es más seguro que aceptar una vacía.
        let requested = input
            .password
            .filter(|password| !password.trim().is_empty());

        if kind.is_agent() && requested.is_some() {
            return Err(bad_request(
                "validation_failed",
                "una cuenta de agente no lleva contraseña: se autentica con su API key",
            ));
        }

        let (password_hash, temporary_password, must_change_password) = if kind.is_agent() {
            (String::new(), None, false)
        } else {
            match requested {
                Some(password) => (hash_new_password(&password)?, None, false),
                None => {
                    let temporary = generate_temporary_password();
                    (hash_new_password(&temporary)?, Some(temporary), true)
                }
            }
        };

        if let Some(existing) = self.repo.find_by_email(&email).await? {
            return Err(email_conflict(&email, &existing.id));
        }

        let now = DateTime::now();
        let user = User {
            id: Uuid::now_v7().to_string(),
            email,
            name,
            password_hash,
            role,
            kind,
            locale,
            theme: crate::domain::users::model::DEFAULT_THEME.to_owned(),
            active: true,
            must_change_password,
            last_login_at: None,
            token_version: 0,
            created_at: now,
            updated_at: now,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        match self.repo.insert(&user).await {
            Ok(()) => Ok((user, temporary_password)),
            // Carrera con otra alta: el índice único decide y el mensaje debe
            // seguir llevando el id que ya lo tiene.
            Err(error) if error.code == "conflict" => {
                match self.repo.find_by_email(&user.email).await? {
                    Some(existing) => Err(email_conflict(&user.email, &existing.id)),
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Aplica un PATCH parcial: normaliza lo que llega, conserva lo que no.
    ///
    /// Degradar o desactivar al último administrador activo es
    /// `422 rule_violation`. Desactivar sube `token_version` y revoca sesiones
    /// en la misma operación lógica.
    pub async fn update(&self, id: &str, patch: UpdateUser, actor: &str) -> Result<User, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.get(id).await?;
        let next_role = patch.role.unwrap_or(current.role);
        let next_active = patch.active.unwrap_or(current.active);

        // Un agente no puede escalar a administrador por `PATCH`: la única vía
        // legítima es una cuenta humana.
        if current.kind.is_agent() && next_role.is_admin() {
            return Err(rule_violation(
                "una cuenta de agente no puede ser administradora",
            ));
        }

        let active_admins = self.repo.count_active_admins().await?;
        ensure_not_last_admin(&current, next_role, next_active, active_admins)?;

        let mut set = Document::new();

        if let Some(raw) = &patch.name {
            set.insert("name", normalize::name(raw)?);
        }
        if let Some(raw) = &patch.locale {
            set.insert("locale", normalize::locale(raw)?);
        }
        if next_role != current.role {
            set.insert("role", next_role.as_str());
        }
        if next_active != current.active {
            set.insert("active", next_active);
        }

        set.insert("updated_at", DateTime::now());
        if let Some(actor) = actor_id(actor) {
            set.insert("updated_by", actor);
        }

        // Desactivar cierra las sesiones vivas: `active=false` ya bloquea el
        // extractor, y subir `token_version` invalida además los access token
        // que aún no han caducado.
        let deactivating = current.active && !next_active;
        let updated = self
            .repo
            .update(id, set, deactivating)
            .await?
            .ok_or_else(|| not_found(id))?;

        if deactivating {
            self.sessions.revoke_all_for_user(id).await?;

            // Un agente solo tiene API keys: si la desactivación no las revoca,
            // la credencial seguiría abriendo la API (el extractor mira la key,
            // no el `active` del dueño).
            if current.kind.is_agent() {
                let db = self.db.as_ref().ok_or_else(|| {
                    rule_violation("desactivar un agente requiere el servicio con base de datos")
                })?;
                crate::domain::api_keys::ApiKeyRepo::new(db)
                    .revoke_all_for_user(id, DateTime::now())
                    .await?;
            }
        }

        Ok(updated)
    }

    /// Genera una contraseña temporal nueva, la guarda marcada para cambio y
    /// sube `token_version`; devuelve la contraseña **una sola vez**.
    pub async fn reset_password(&self, id: &str, actor: &str) -> Result<(User, String), AppError> {
        // 404 antes de gastar un Argon2 ni tocar sesiones.
        let current = self.get(id).await?;

        // Un agente nunca tuvo contraseña: emitir una temporal no le sirve y,
        // además, dejaría abierta una vía de login que el producto no admite.
        if current.kind.is_agent() {
            return Err(rule_violation(
                "una cuenta de agente no usa contraseña: revoca su API key o emite otra",
            ));
        }

        let temporary = generate_temporary_password();
        let password_hash = hash_new_password(&temporary)?;

        let updated = self
            .repo
            .set_credentials(
                id,
                &password_hash,
                true,
                actor_id(actor).as_deref(),
                DateTime::now(),
            )
            .await?
            .ok_or_else(|| not_found(id))?;

        // `token_version` ya subió en la escritura; revocar las sesiones impide
        // además que el refresh token siga rotando.
        self.sessions.revoke_all_for_user(id).await?;

        Ok((updated, temporary))
    }

    /// Usuario por `_id`; `404` si no existe (esté activo o no).
    pub async fn get(&self, id: &str) -> Result<User, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Busca por email normalizando la entrada: el login puede pasar el texto
    /// tal y como lo escribió la persona.
    pub async fn find_by_email(&self, raw_email: &str) -> Result<Option<User>, AppError> {
        self.repo.find_by_email(&normalize::email(raw_email)?).await
    }

    /// Listado con filtros, cursor y paginación; devuelve filas públicas.
    pub async fn list(&self, query: &ListUsers) -> Result<Page<AdminUser>, AppError> {
        let page = self
            .repo
            .list(&query.filter, query.cursor.as_ref(), query.limit)
            .await?;

        Ok(Page {
            items: page.items.iter().map(AdminUser::from_user).collect(),
            next_cursor: page.next_cursor,
            total: page.total,
        })
    }

    /// Atajo para las rutas: valida los filtros de la query y lista.
    pub async fn list_with_filters(
        &self,
        filters: UserFilters,
    ) -> Result<Page<AdminUser>, AppError> {
        self.list(&filters.into_query()?).await
    }
}

/// Regla del último administrador.
///
/// Solo se dispara cuando el objetivo **es** un admin activo y el cambio le
/// quita esa condición (degradarlo o desactivarlo) sin que quede otro. Un admin
/// ya desactivado no cuenta: lo que se protege es que el sistema siga teniendo
/// quien administre.
fn ensure_not_last_admin(
    current: &User,
    next_role: Role,
    next_active: bool,
    active_admins: u64,
) -> Result<(), AppError> {
    if !current.active || !current.is_admin() || (next_active && next_role.is_admin()) {
        return Ok(());
    }
    if active_admins > 1 {
        return Ok(());
    }

    let action = if next_active {
        "degradar"
    } else {
        "desactivar"
    };
    Err(rule_violation(format!(
        "no se puede {action} al último administrador activo; crea o activa otro administrador \
         antes de cambiar a este"
    )))
}

/// Hashea una contraseña nueva traduciendo la política a `400`.
///
/// Un fallo de Argon2 es un `500` genérico: el mensaje del error de hashing no
/// debe llegar al cliente nunca.
fn hash_new_password(password: &str) -> Result<String, AppError> {
    password::hash_password(password).map_err(|error| match error {
        PasswordError::Policy(policy) => bad_request("validation_failed", policy.to_string()),
        PasswordError::Hashing | PasswordError::StoredHash => {
            AppError::internal("no se pudo proteger la contraseña")
        }
    })
}

/// Autoría: `None` cuando no hay actor (bootstrap o job de sistema).
fn actor_id(actor: &str) -> Option<String> {
    let actor = actor.trim();
    if actor.is_empty() {
        None
    } else {
        Some(actor.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::MIN_PASSWORD_CHARS;
    use crate::domain::users::UserKind;

    fn user(role: Role, active: bool) -> User {
        User {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            email: "admin@example.com".to_owned(),
            name: "Admin".to_owned(),
            password_hash: String::new(),
            role,
            kind: UserKind::Human,
            locale: "es".to_owned(),
            theme: "system".to_owned(),
            active,
            must_change_password: false,
            last_login_at: None,
            token_version: 0,
            created_at: DateTime::from_millis(0),
            updated_at: DateTime::from_millis(0),
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn the_last_active_admin_cannot_be_demoted() {
        let error = ensure_not_last_admin(&user(Role::Admin, true), Role::Member, true, 1)
            .expect_err("último admin");
        assert_eq!(error.status, 422);
        assert_eq!(error.code, "rule_violation");
        assert!(error.message.contains("degradar"));
        assert!(error.message.contains("último administrador"));
    }

    #[test]
    fn the_last_active_admin_cannot_be_deactivated() {
        let error = ensure_not_last_admin(&user(Role::Admin, true), Role::Admin, false, 1)
            .expect_err("último admin");
        assert_eq!(error.status, 422);
        assert!(error.message.contains("desactivar"));
    }

    #[test]
    fn other_admins_or_other_targets_are_allowed() {
        // Hay otro admin: degradar a este es legítimo.
        assert!(ensure_not_last_admin(&user(Role::Admin, true), Role::Member, true, 2).is_ok());
        // Un member no es la última línea de defensa.
        assert!(ensure_not_last_admin(&user(Role::Member, true), Role::Member, false, 1).is_ok());
        // Un admin ya desactivado no cuenta como admin activo.
        assert!(ensure_not_last_admin(&user(Role::Admin, false), Role::Member, false, 0).is_ok());
        // Subir de rol o dejar todo igual nunca choca.
        assert!(ensure_not_last_admin(&user(Role::Admin, true), Role::Admin, true, 1).is_ok());
    }

    #[test]
    fn temporary_passwords_are_long_random_and_from_the_safe_alphabet() {
        let first = generate_temporary_password();
        let second = generate_temporary_password();

        assert_eq!(first.chars().count(), TEMPORARY_PASSWORD_CHARS);
        assert!(first.chars().count() >= MIN_PASSWORD_CHARS);
        assert_ne!(first, second, "dos temporales no pueden coincidir");
        assert!(
            first
                .chars()
                .all(|character| character.is_ascii_alphanumeric()),
            "solo alfanuméricos: {first}"
        );
        assert!(!first.contains(['0', 'O', '1', 'l', 'I']), "{first}");
    }

    #[test]
    fn a_temporary_password_hashes_and_verifies() {
        let temporary = generate_temporary_password();
        let hash = hash_new_password(&temporary).expect("hash");

        assert!(hash.starts_with("$argon2id$"));
        assert!(password::verify_password(&temporary, &hash).expect("hash válido"));
        assert!(!password::verify_password("otra-cosa-distinta", &hash).expect("hash válido"));
    }

    #[test]
    fn a_short_password_is_a_validation_error_not_a_500() {
        let error = hash_new_password("corta").expect_err("demasiado corta");
        assert_eq!(error.status, 400);
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("al menos"));
    }
}
