//! Dominio `business_lines`: catálogo editable de líneas de negocio.
//!
//! MODELO_DATOS §3. Nada de este módulo conoce HTTP salvo [`routes`]: el modelo,
//! los DTOs, el repositorio y el servicio se comparten con la CLI, la semilla de
//! demostración y el futuro MCP.
//!
//! Reglas que el agregado garantiza:
//!
//! - `slug` único entre líneas vivas (índice parcial) y derivado del nombre
//!   cuando el cliente no lo envía, plegando acentos (`Consultoría TI` →
//!   `consultoria-ti`).
//! - `color` siempre `#rrggbb`.
//! - `position` ordena el catálogo; las altas sin posición se anexan al final.
//! - Borrar una línea en uso por alguna empresa es `422 rule_violation` con
//!   `details.in_use`: las referencias de las empresas **no se reescriben**.

pub mod dto;
pub mod model;
pub mod normalize;
pub mod repo;
pub mod routes;
pub mod service;

pub use dto::{BusinessLineFilters, BusinessLineView, CreateBusinessLine, UpdateBusinessLine};
pub use model::{BusinessLine, COLLECTION, POSITION_STEP};
pub use repo::BusinessLineRepo;
pub use routes::{BusinessLineList, business_lines_routes};
pub use service::{BusinessLineService, CompanyReference, DEFAULT_COLOR};

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de una línea que no existe (o ya está
/// archivada, según el caso).
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("línea de negocio no encontrada: {id}"))
}

/// Error 409 cuando el slug ya pertenece a otra línea viva.
///
/// Incluye el `_id` existente: el cliente puede abrir esa línea sin una segunda
/// consulta y la semilla puede decidir si reutiliza la fila.
pub fn slug_conflict(slug: &str, existing_id: &str) -> AppError {
    AppError::conflict(format!(
        "ya existe una línea de negocio con el slug «{slug}» (id {existing_id})"
    ))
}

/// Error 409 cuando el nombre visible ya está tomado (sin distinguir
/// mayúsculas), que es lo que pide MODELO_DATOS §3.
pub fn name_conflict(name: &str, existing_id: &str) -> AppError {
    AppError::conflict(format!(
        "ya existe una línea de negocio con el nombre «{name}» (id {existing_id})"
    ))
}
