//! Dominio `contacts`: modelo, DTOs, repositorio y servicio.
//!
//! Nada de este módulo conoce HTTP. Las rutas (F3B-02) traducen su request a los
//! DTOs de [`dto`], llaman a [`ContactService`] y serializan la respuesta; así
//! las reglas de normalización de email, deduplicación, validación de empresa y
//! borrado lógico viven en un solo sitio y las comparten la API, la importación
//! y las herramientas MCP.

pub mod dto;
pub mod model;
pub mod normalize;
pub mod repo;
pub mod routes;
pub mod service;

pub use dto::{
    ConsentInput, ContactFilters, ContactSummary, CreateContact, DEFAULT_LIST_LIMIT, ListContacts,
    MAX_LIST_LIMIT, UpdateContact,
};
pub use model::{COLLECTION, Consent, Contact, ContactStatus, RoleInCompany};
pub use repo::{ContactRepo, Cursor, CursorKey, ListFilter, Page, Sort, SortField};
pub use routes::contacts_routes;
pub use service::ContactService;

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
///
/// Mismos códigos que en `companies`: `validation_failed` (cuerpo o filtros
/// inválidos), `invalid_sort` e `invalid_cursor`.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de un contacto que no existe (o ya está
/// archivado, según el caso).
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("contacto no encontrado: {id}"))
}

/// Error 409 cuando el email ya pertenece a otro contacto activo.
///
/// El `details` lleva el `_id` del que ya lo tiene (y su empresa): el cliente
/// puede navegar a la ficha sin una segunda consulta y la UI puede enlazar en
/// lugar de solo decir «duplicado». La importación usa lo mismo para decidir si
/// actualiza o descarta.
pub fn email_conflict(
    email: &str,
    existing_id: &str,
    company_id: Option<&str>,
    company_name: Option<&str>,
) -> AppError {
    AppError::conflict(format!(
        "ya existe un contacto con el email «{email}» (id {existing_id})"
    ))
    .with_details(serde_json::json!({
        "duplicate": {
            "kind": "contact",
            "id": existing_id,
            "email": email,
            "company_id": company_id,
            "company_name": company_name,
        }
    }))
}
