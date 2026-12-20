//! DTOs de `users`: lo que entra por la API y lo que sale.
//!
//! [`User`](super::model::User) es el documento; estos tipos son la frontera con
//! el cliente. Todos los cuerpos prohíben campos desconocidos
//! (`deny_unknown_fields`): un `password_hash` o un `token_version` colado en el
//! JSON es un `400`, no un campo que se ignora o, peor, se escribe.
//!
//! El contrato de API es el de docs/API.md §Usuarios. `role`, `locale` y `active`
//! los decide siempre el servidor a partir de estos DTOs validados; el cliente
//! nunca manda el hash ni la versión de token.

use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{AdminUser, Role, UserKind};
use super::repo::{ListFilter, Page, UserCursor};

/// `limit` por defecto (API.md §Convenciones).
pub const DEFAULT_LIST_LIMIT: u32 = 50;

/// `limit` máximo; por encima se recorta (API.md §Convenciones).
pub const MAX_LIST_LIMIT: u32 = 200;

/// Cuerpo de `POST /api/users`.
///
/// `password` es opcional: si falta o viene vacío se genera una temporal y la
/// respuesta la devuelve **una vez** junto a `must_change_password=true`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    /// Email; se normaliza (minúsculas, sin espacios) antes de comprobar
    /// unicidad.
    pub email: String,
    pub name: String,
    /// Por defecto `member`: crear un admin es una decisión explícita.
    #[serde(default)]
    pub role: Option<Role>,
    /// Por defecto `human`. `agent` crea una cuenta sin contraseña que solo se
    /// autentica con API key; con `agent`, `password` no se admite.
    #[serde(default)]
    pub kind: Option<UserKind>,
    /// Por defecto `es`.
    #[serde(default)]
    pub locale: Option<String>,
    /// Contraseña inicial; el servidor la hashea y nunca la devuelve.
    #[serde(default)]
    pub password: Option<String>,
}

/// Cuerpo de `PATCH /api/users/:id`: parcial y con `deny_unknown_fields`.
///
/// No se puede cambiar el email de un usuario: es su identidad y su clave de
/// sesión. Tampoco la contraseña: para eso está `reset-password`, que además
/// invalida las sesiones.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateUser {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub locale: Option<String>,
    /// `false` desactiva (soft delete). No hay borrado físico.
    #[serde(default)]
    pub active: Option<bool>,
}

impl UpdateUser {
    /// `true` si el cuerpo no incluye ningún campo (un `PATCH {}` es un error).
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.role.is_none() && self.locale.is_none() && self.active.is_none()
    }
}

/// Cuerpo opcional de `POST /api/users/:id/reset-password`.
///
/// La contraseña la genera el servidor, así que el cuerpo no lleva campos: se
/// acepta ausente o `{}`. La estructura existe para que un `{\"password\": …}`
/// (un cliente intentando elegir la temporal) sea un `400` en vez de ignorarse.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetPassword {}

/// Respuesta de `POST /api/users` (`201`).
///
/// `temporary_password` solo viaja cuando el alta no traía contraseña: es la
/// única vez que la API devuelve una contraseña en claro.
#[derive(Debug, Clone, Serialize)]
pub struct CreatedUser {
    pub user: AdminUser,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporary_password: Option<String>,
}

/// Respuesta de `POST /api/users/:id/reset-password`.
#[derive(Debug, Clone, Serialize)]
pub struct ResetPasswordResult {
    pub user: AdminUser,
    /// Contraseña temporal en claro. Única entrega: no se puede recuperar.
    pub temporary_password: String,
}

/// Filtros y paginación de `GET /api/users` (`?q=&active=&cursor=&limit=`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserFilters {
    /// Prefijo de email o nombre, sin distinguir mayúsculas.
    pub q: Option<String>,
    /// `true` solo activos, `false` solo desactivados, ausente: todos.
    pub active: Option<bool>,
    /// Cursor opaco devuelto en `next_cursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Consulta de listado ya validada: lo que consume el servicio.
#[derive(Debug, Clone)]
pub struct ListUsers {
    pub filter: ListFilter,
    pub cursor: Option<UserCursor>,
    pub limit: u32,
}

impl UserFilters {
    /// Valida los filtros y aplica los valores por defecto de paginación.
    pub fn into_query(self) -> Result<ListUsers, AppError> {
        let limit = match self.limit {
            Some(0) => {
                return Err(bad_request(
                    "validation_failed",
                    "limit debe ser mayor que 0",
                ));
            }
            Some(value) => value.min(MAX_LIST_LIMIT),
            None => DEFAULT_LIST_LIMIT,
        };

        let filter = ListFilter {
            q: self
                .q
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(str::to_owned),
            active: self.active,
        };

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(UserCursor::decode(raw)?),
            _ => None,
        };

        Ok(ListUsers {
            filter,
            cursor,
            limit,
        })
    }
}

/// Página de `GET /api/users` (misma forma que el resto de listas).
pub type UserList = Page<AdminUser>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_requires_email_and_name_and_rejects_unknown_fields() {
        let input: CreateUser =
            serde_json::from_str(r#"{"email":"a@b.es","name":"A"}"#).expect("mínimo válido");
        assert!(input.role.is_none());
        assert!(input.password.is_none());
        assert!(input.locale.is_none());

        for body in [
            r#"{"email":"a@b.es"}"#,
            r#"{"name":"A"}"#,
            r#"{"email":"a@b.es","name":"A","password_hash":"x"}"#,
            r#"{"email":"a@b.es","name":"A","token_version":9}"#,
        ] {
            assert!(
                serde_json::from_str::<CreateUser>(body).is_err(),
                "{body} debe rechazarse"
            );
        }
    }

    #[test]
    fn create_parses_the_documented_role_values() {
        let input: CreateUser =
            serde_json::from_str(r#"{"email":"a@b.es","name":"A","role":"admin"}"#)
                .expect("rol documentado");
        assert_eq!(input.role, Some(Role::Admin));

        assert!(
            serde_json::from_str::<CreateUser>(
                r#"{"email":"a@b.es","name":"A","role":"superadmin"}"#
            )
            .is_err(),
            "un rol desconocido no puede caer a member en silencio"
        );
    }

    #[test]
    fn update_distinguishes_an_empty_patch_and_rejects_unknown_fields() {
        let empty: UpdateUser = serde_json::from_str("{}").expect("cuerpo vacío");
        assert!(empty.is_empty());

        let patch: UpdateUser =
            serde_json::from_str(r#"{"active":false,"role":"member","locale":"en"}"#)
                .expect("parcial válido");
        assert!(!patch.is_empty());
        assert_eq!(patch.active, Some(false));
        assert_eq!(patch.role, Some(Role::Member));

        for body in [
            r#"{"email":"otro@b.es"}"#,
            r#"{"password":"x"}"#,
            r#"{"password_hash":"x"}"#,
            r#"{"token_version":2}"#,
        ] {
            assert!(
                serde_json::from_str::<UpdateUser>(body).is_err(),
                "{body} no se edita por PATCH"
            );
        }
    }

    #[test]
    fn reset_password_body_is_empty_and_rejects_fields() {
        assert!(serde_json::from_str::<ResetPassword>("{}").is_ok());
        assert!(serde_json::from_str::<ResetPassword>(r#"{"password":"x"}"#).is_err());
    }

    #[test]
    fn filters_default_to_fifty_and_no_cursor() {
        let query = UserFilters::default().into_query().expect("válido");
        assert_eq!(query.limit, DEFAULT_LIST_LIMIT);
        assert!(query.filter.q.is_none());
        assert!(query.filter.active.is_none());
        assert!(query.cursor.is_none());
    }

    #[test]
    fn filters_cap_the_limit_and_reject_zero() {
        let query = UserFilters {
            limit: Some(10_000),
            ..Default::default()
        }
        .into_query()
        .expect("se recorta");
        assert_eq!(query.limit, MAX_LIST_LIMIT);

        let error = UserFilters {
            limit: Some(0),
            ..Default::default()
        }
        .into_query()
        .expect_err("limit 0");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_trim_the_needle_and_parse_active() {
        let query = UserFilters {
            q: Some("  Marta  ".to_owned()),
            active: Some(false),
            ..Default::default()
        }
        .into_query()
        .expect("válido");
        assert_eq!(query.filter.q.as_deref(), Some("Marta"));
        assert_eq!(query.filter.active, Some(false));
    }

    #[test]
    fn filters_reject_a_corrupt_cursor() {
        let error = UserFilters {
            cursor: Some("no-es-un-cursor".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("cursor corrupto");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn filters_reject_unknown_query_fields() {
        assert!(serde_json::from_str::<UserFilters>(r#"{"role":"admin"}"#).is_err());
    }
}
