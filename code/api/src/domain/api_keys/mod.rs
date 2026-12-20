//! Dominio `api_keys`: modelo, DTOs, repositorio, servicio y rutas.
//!
//! Las credenciales de los agentes. La colección (`MODELO_DATOS` §8) la
//! comparten dos mitades que se reparten por responsabilidad:
//!
//! - [`crate::auth`] **lee**: `ApiKeyAuth` busca por prefijo, compara el
//!   SHA-256 en tiempo constante, rechaza las revocadas y registra
//!   `last_used_at` (como máximo una vez por minuto) cuando la key vale.
//! - este módulo **escribe**: creación, listado y revocación, más las reglas de
//!   generación del secreto.
//!
//! Piezas, como en `users` (el dominio de referencia):
//!
//! - [`model`] — el documento y su forma pública [`ApiKeySummary`], sin hash.
//! - [`dto`] — lo que entra por HTTP y lo que sale, con `deny_unknown_fields`.
//! - [`repo`] — Mongo: alta, lecturas por `_id`/`prefix`, listados y revocación.
//! - [`service`] — generación (`crm_<env>_<prefix>_<secret>`), scopes y reglas.
//! - [`routes`] — `GET/POST /api/api-keys` y `DELETE /api/api-keys/:id`, todas
//!   bajo [`crate::auth::AuthUser`].
//!
//! Ningún endpoint de este módulo acepta una API key como credencial: para
//! gestionarlas hace falta una sesión (cookie o bearer JWT). Si no, una key
//! comprometida podría acuñar más keys y sobrevivir a su propia revocación.

pub mod dto;
pub mod model;
pub mod repo;
pub mod routes;
pub mod service;

pub use dto::{ApiKeyList, CreateApiKey, CreatedApiKey};
pub use model::{ApiKey, ApiKeySummary, COLLECTION, MAX_NAME_CHARS, Scope};
pub use repo::{ApiKeyRepo, InsertOutcome};
pub use service::{ApiKeyService, GeneratedKey, SECRET_BYTES, generate_key};

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 403 (`forbidden`): autenticado, pero sin permiso sobre esta key.
pub fn forbidden(message: impl Into<String>) -> AppError {
    AppError::new("forbidden", StatusCode::FORBIDDEN, message)
}

/// Error 404 con el mensaje uniforme de una API key que no existe.
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("API key no encontrada: {id}"))
}
