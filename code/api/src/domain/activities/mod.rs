//! Dominio `activities`: modelo, DTOs, repositorio y servicio.
//!
//! Una colección, dos naturalezas (MODELO_DATOS §5): `kind=interaction` es algo
//! que ya ocurrió y `kind=task` es una acción pendiente. Nada de este módulo
//! conoce HTTP: las rutas (F4-02) traducen su request a los DTOs de [`dto`],
//! llaman a [`ActivityService`] y serializan la respuesta, así que las
//! invariantes y la auditoría son las mismas para la API, el MCP y la
//! importación.
//!
//! `events` (MODELO_DATOS §9) se escribe desde aquí: cada transición deja un
//! evento append-only con `entity_type="activity"`.

pub mod calendar;
pub mod dto;
pub mod model;
pub mod repo;
pub mod routes;
pub mod service;

pub use calendar::{
    Bucket, CalendarCounters, CalendarItem, CalendarResponse, CalendarService, NextActionItem,
    calendar_routes,
};
pub use dto::{
    ActivityFilters, ActivitySummary, CompleteActivity, CreateActivity, DEFAULT_LIST_LIMIT,
    ListActivities, MAX_LIST_LIMIT, NextAction, RescheduleActivity, UpdateActivity,
};
pub use model::{
    Activity, ActivityStatus, ActivityType, ActorKind, COLLECTION, ENTITY_TYPE, EVENTS, Event,
    InteractionOutcome, Kind, Link, Priority, actions,
};
pub use repo::{ActivityRepo, Cursor, EventRepo, ListFilter, Page, Sort, SortField};
pub use service::ActivityService;

use axum::http::StatusCode;

use crate::error::AppError;

/// Error 400 con el código máquina que fija API.md §Convenciones.
///
/// Mismos códigos que en `companies` y `contacts`: `validation_failed` (cuerpo o
/// filtros inválidos), `invalid_sort` e `invalid_cursor`.
pub fn bad_request(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::new(code, StatusCode::BAD_REQUEST, message)
}

/// Error 404 con el mensaje uniforme de una actividad que no existe (o ya está
/// archivada, según el caso).
pub fn not_found(id: &str) -> AppError {
    AppError::not_found(format!("actividad no encontrada: {id}"))
}

/// Error 422 `rule_violation` cuando el documento rompería una invariante de
/// MODELO_DATOS §5 (API.md §Convenciones).
pub fn rule_violation(message: impl Into<String>) -> AppError {
    AppError::unprocessable(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invariant_errors_are_422_rule_violation() {
        let error = rule_violation("kind=task exige due_at");
        assert_eq!(error.code, "rule_violation");
        assert_eq!(error.status, 422);
    }

    #[test]
    fn not_found_names_the_activity() {
        let error = not_found("0193");
        assert_eq!(error.code, "not_found");
        assert_eq!(error.status, 404);
        assert!(error.message.contains("0193"));
    }
}
