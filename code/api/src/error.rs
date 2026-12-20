//! Uniform error type for HTTP handlers and startup.
//!
//! Every error serializes to the same JSON shape:
//! `{ "code": "...", "status": 400, "message": "..." }`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// Error with a stable machine code, an HTTP status and a human message.
#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    /// Stable, machine readable identifier (`invalid_config`, `not_found`, ...).
    pub code: String,
    /// HTTP status code that the response uses.
    pub status: u16,
    /// Human readable explanation, safe to return to the client.
    pub message: String,
    /// Structured, machine readable payload for the client (ids, fields...).
    ///
    /// Optional and boxed on purpose: most errors carry no extra data, and a
    /// boxed value keeps `AppError` small enough to pass `result_large_err`
    /// without boxing the error itself at every call site. When present it
    /// travels as `"details": { ... }` next to `code`/`status`/`message`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<serde_json::Value>>,
}

impl AppError {
    pub fn new(code: impl Into<String>, status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            status: status.as_u16(),
            message: message.into(),
            details: None,
        }
    }

    /// Attaches a structured payload; chainable.
    ///
    /// `builder` keeps the constructors above unchanged, so adding details to
    /// one error does not touch the other forty.
    #[must_use]
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }

    /// Invalid or missing configuration. Startup only, never an HTTP response.
    pub fn config(message: impl Into<String>) -> Self {
        Self::new("invalid_config", StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("bad_request", StatusCode::BAD_REQUEST, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new("unauthorized", StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new("forbidden", StatusCode::FORBIDDEN, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", StatusCode::NOT_FOUND, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new("conflict", StatusCode::CONFLICT, message)
    }

    /// A model invariant is violated (`422 rule_violation` en API.md).
    ///
    /// Es distinto de `bad_request`: el cuerpo está bien formado y los enums son
    /// válidos, pero el documento resultante rompería una regla de
    /// MODELO_DATOS (una interacción sin `occurred_at`, una tarea con
    /// `occurred_at`, una cancelación sin motivo...). Las rutas no lo construyen
    /// a mano: lo hace el servicio antes de escribir.
    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self::new("rule_violation", StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal_error", StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    /// A dependency (MongoDB) is unreachable after retrying. Startup and
    /// `/health` only; a handler that hits it mid-flight returns 503.
    pub fn service(message: impl Into<String>) -> Self {
        Self::new(
            "service_unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
            message,
        )
    }

    /// Status as an `axum` value, clamped if the stored code is not a valid one.
    pub fn status_code(&self) -> StatusCode {
        StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        (status, Json(self)).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_to_uniform_json() {
        let body = serde_json::to_value(AppError::not_found("empresa no existe"))
            .expect("AppError debe serializar");
        assert_eq!(body["code"], "not_found");
        assert_eq!(body["status"], 404);
        assert_eq!(body["message"], "empresa no existe");
    }

    #[test]
    fn unprocessable_uses_the_code_documented_for_422() {
        let error = AppError::unprocessable("una interacción exige occurred_at");
        assert_eq!(error.code, "rule_violation");
        assert_eq!(error.status, 422);
        assert_eq!(error.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}
