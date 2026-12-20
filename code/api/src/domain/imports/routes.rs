//! Rutas HTTP de importación (docs/IMPORTACION.md §4).
//!
//! Superficie:
//!
//! | método | ruta                              | efecto |
//! |--------|-----------------------------------|--------|
//! | GET    | `/api/imports/twenty/status`      | configuración, conectividad y último job |
//! | POST   | `/api/imports/twenty/preview`     | recorre y matchea; **no escribe** |
//! | POST   | `/api/imports/twenty/run`         | importa y deja un `import_job` |
//! | GET    | `/api/imports/jobs/{id}`          | informe durable del job |
//!
//! **Todas exigen [`RequireAdmin`]**: importar escribe en bloque y mueve
//! relaciones, así que un `member` no puede lanzarlo. La comprobación vive en
//! el extractor, no en el handler, para que no se pueda olvidar al añadir una
//! ruta nueva.
//!
//! Los rechazos de `Json`/`Path` se traducen al sobre uniforme de la API
//! (`400 validation_failed`), no al texto plano de `axum`.

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::auth::extractors::RequireAdmin;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{ImportReport, ImportRequest, StatusResponse};
use super::service::ImportService;

/// Subrouter de `/api/imports`, montado con `nest` en [`crate::router`].
pub fn imports_routes() -> Router<AppState> {
    Router::new()
        .route("/twenty/status", get(status))
        .route("/twenty/preview", post(preview))
        .route("/twenty/run", post(run))
        .route("/jobs/{id}", get(job))
}

/// `GET /api/imports/twenty/status` (solo admin).
async fn status(State(state): State<AppState>, _admin: RequireAdmin) -> Json<StatusResponse> {
    Json(ImportService::from_state(&state).status().await)
}

/// `POST /api/imports/twenty/preview` (solo admin, sin efectos).
async fn preview(
    State(state): State<AppState>,
    RequireAdmin(admin): RequireAdmin,
    body: Result<Json<ImportRequest>, JsonRejection>,
) -> Result<Json<ImportReport>, AppError> {
    let request = body_or_validation(body)?.validate()?;
    let report = ImportService::from_state(&state)
        .preview(&request, &admin.id)
        .await?;
    Ok(Json(report))
}

/// `POST /api/imports/twenty/run` (solo admin, escribe y deja job).
async fn run(
    State(state): State<AppState>,
    RequireAdmin(admin): RequireAdmin,
    body: Result<Json<ImportRequest>, JsonRejection>,
) -> Result<Json<ImportReport>, AppError> {
    let request = body_or_validation(body)?.validate()?;
    let report = ImportService::from_state(&state)
        .run(&request, &admin.id)
        .await?;
    Ok(Json(report))
}

/// `GET /api/imports/jobs/{id}` (solo admin).
async fn job(
    State(state): State<AppState>,
    _admin: RequireAdmin,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ImportReport>, AppError> {
    let id = path_id(id)?;
    let report = ImportService::from_state(&state).job(&id).await?;
    Ok(Json(report))
}

fn body_or_validation<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        AppError::bad_request(format!("cuerpo de la petición inválido: {rejection}"))
            .with_details(serde_json::json!({ "reason": "invalid_body" }))
    })
}

fn path_id(id: Result<Path<String>, PathRejection>) -> Result<String, AppError> {
    id.map(|Path(value)| value)
        .map_err(|rejection| AppError::bad_request(format!("identificador inválido: {rejection}")))
}
