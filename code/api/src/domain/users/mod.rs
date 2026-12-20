//! Dominio `users`: modelo, DTOs, repositorio, servicio y rutas de
//! administración.
//!
//! El agregado es pequeño pero concentra las decisiones de seguridad del
//! producto: quién puede entrar, con qué rol, y cómo se corta el acceso cuando
//! alguien se va. Por eso el módulo separa las piezas como el resto de dominios
//! (`companies` es la referencia):
//!
//! - [`model`] — el documento de MODELO_DATOS §6 y su forma pública
//!   [`AdminUser`], sin hash ni versión de token.
//! - [`dto`] — lo que entra por HTTP y lo que sale, con `deny_unknown_fields`.
//! - [`repo`] — Mongo: búsqueda por email/`_id`, alta, edición, activación,
//!   incremento de `token_version` y listado keyset.
//! - [`service`] — las reglas: email único, temporales, último admin, invalidar
//!   sesiones al resetear o desactivar.
//! - [`routes`] — `GET/POST /api/users`, `PATCH /api/users/:id`,
//!   `POST /api/users/:id/reset-password`, todas bajo [`RequireAdmin`].
//!
//! Nada de esto conoce cookies ni JWT: la autenticación es de
//! [`crate::auth`], y estas rutas solo exigen que el llamante sea admin.

pub mod dto;
pub mod model;
pub mod normalize;
pub mod repo;
pub mod routes;
pub mod service;

pub use dto::{
    CreateUser, CreatedUser, DEFAULT_LIST_LIMIT, ListUsers, MAX_LIST_LIMIT, ResetPassword,
    ResetPasswordResult, UpdateUser, UserFilters, UserList,
};
pub use model::{AdminUser, COLLECTION, Role, User, UserKind};
pub use repo::{ListFilter, Page, UserCursor, UserRepo};
pub use service::UserService;

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de un usuario que no existe.
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("usuario no encontrado: {id}"))
}

/// Error 409 cuando el email ya pertenece a otro usuario (activo o no).
///
/// Incluye el `_id` existente: el administrador puede ir a esa ficha y
/// reactivarla en vez de crear un duplicado.
pub fn email_conflict(email: &str, existing_id: &str) -> AppError {
    AppError::conflict(format!(
        "ya existe un usuario con el email «{email}» (id {existing_id}); reactívalo o usa otro \
         email"
    ))
}

/// Error 422 para una regla de negocio violada (API.md: `rule_violation`).
pub fn rule_violation(message: impl Into<String>) -> AppError {
    AppError::new("rule_violation", StatusCode::UNPROCESSABLE_ENTITY, message)
}
