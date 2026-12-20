//! Dominio `companies`: modelo, DTOs, repositorio y servicio.
//!
//! Nada de este módulo conoce HTTP. Las rutas (F3-02) traducen su request a los
//! DTOs de [`dto`], llaman a [`CompanyService`] y serializan la respuesta; así
//! las reglas de normalización, deduplicación y borrado lógico viven en un solo
//! sitio y las comparten la API, la importación y las herramientas MCP.

pub mod dto;
pub mod merge;
pub mod model;
pub mod normalize;
pub mod repo;
pub mod routes;
pub mod service;
pub mod timeline;

pub use dto::{
    CompanyCounts, CompanyDetail, CompanyFilters, CompanySummary, CreateCompany,
    DEFAULT_LIST_LIMIT, ListCompanies, MAX_LIST_LIMIT, UpdateCompany, iso8601,
};
pub use merge::{MergeCompanies, MergeMoved, MergeReport, merge_companies};
pub use model::{COLLECTION, Company, Relationship};
pub use repo::{CompanyRepo, Cursor, CursorKey, ListFilter, Page, Sort, SortField};
pub use routes::companies_routes;
pub use service::CompanyService;
pub use timeline::{Scope, TimelineFilters, TimelineItem, TimelineResponse};

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
///
/// Los códigos previstos son `validation_failed` (cuerpo o filtros inválidos),
/// `invalid_sort` y `invalid_cursor`.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de una empresa que no existe (o ya está
/// archivada, según el caso).
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("empresa no encontrada: {id}"))
}

/// Error 409 cuando el dominio ya pertenece a otra empresa activa.
///
/// Incluye el `_id` existente: el cliente puede navegar a la ficha sin una
/// segunda consulta y la importación puede decidir si actualiza o descarta.
pub fn domain_conflict(domain: &str, existing_id: &str) -> AppError {
    AppError::conflict(format!(
        "ya existe una empresa con el dominio «{domain}» (id {existing_id})"
    ))
}
