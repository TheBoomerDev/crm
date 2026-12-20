//! Dominio `deals`: modelo, DTOs, repositorio, servicio y pipeline.
//!
//! Oportunidades del embudo (MODELO_DATOS §4). Nada de este módulo conoce HTTP
//! salvo [`routes`] y [`pipeline`]: el modelo, los DTOs, el repositorio y el
//! servicio se comparten con la CLI, la semilla de demostración y el futuro MCP,
//! así que las invariantes y la auditoría son las mismas para todos.
//!
//! Reglas que el agregado garantiza:
//!
//! - `stage` ∈ `new · contacted · qualified · proposal · won · lost`, con
//!   probabilidad sugerida por etapa (20/40/60/80/100/0).
//! - `value` se guarda como `Decimal128` y se expone como string decimal.
//! - `lost` exige `lost_reason`; `won`/`lost` fijan `closed_at`, y reabrir lo
//!   limpia (junto con `lost_reason`).
//! - Cada transición escribe un evento append-only con `entity_type="deal"`;
//!   los cambios de etapa son `stage_changed` con `from`/`to`.
//! - `/api/pipeline` devuelve las seis columnas con `count`, `value_by_currency`
//!   y los items enriquecidos con empresa, línea y próxima acción.

pub mod dto;
pub mod model;
pub mod pipeline;
pub mod repo;
pub mod routes;
pub mod service;

pub use dto::{
    BusinessLineRef, CloseDeal, CloseResult, CompanyRef, CreateDeal, DEFAULT_LIST_LIMIT,
    DealFilters, DealRow, DealSummary, ListDeals, MAX_LIST_LIMIT, NextActionRef, UpdateDeal,
};
pub use model::{COLLECTION, DEFAULT_CURRENCY, Deal, ENTITY_TYPE, Stage, actions};
pub use pipeline::{
    PipelineColumn, PipelineFilters, PipelineResponse, PipelineService, enrich, pipeline_routes,
    row_for,
};
pub use repo::{Cursor, DealRepo, EventRepo, ListFilter, Page, Sort, SortField};
pub use routes::{DealDetail, DealListResponse, StageEvent, deals_routes};
pub use service::{DealService, validate_deal};

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de una oportunidad que no existe (o ya
/// está archivada, según el caso).
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("oportunidad no encontrada: {id}"))
}

/// Error 422 `rule_violation` cuando el documento rompería una invariante de
/// MODELO_DATOS §4 (API.md §Convenciones).
pub fn rule_violation(message: impl Into<String>) -> AppError {
    AppError::unprocessable(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invariant_errors_are_422_rule_violation() {
        let error = rule_violation("stage=lost exige lost_reason");
        assert_eq!(error.code, "rule_violation");
        assert_eq!(error.status, 422);
    }

    #[test]
    fn not_found_names_the_deal() {
        let error = not_found("0193");
        assert_eq!(error.code, "not_found");
        assert_eq!(error.status, 404);
        assert!(error.message.contains("0193"));
    }
}
