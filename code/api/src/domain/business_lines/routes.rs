//! Rutas HTTP de `business_lines`: docs/API.md §Líneas de negocio.
//!
//! [`business_lines_routes`] devuelve el subrouter que `router::build` monta con
//! `nest("/business-lines", …)`; los tests montan exactamente el mismo subrouter,
//! así que lo que se prueba es lo que se sirve.
//!
//! Reglas que se aplican aquí y en ningún otro sitio:
//!
//! - **Nunca se serializa [`BusinessLine`].** El documento guarda
//!   `bson::DateTime`; las respuestas usan [`BusinessLineView`], con ISO-8601.
//! - Toda ruta pide [`AuthUser`]: un `member` autenticado gestiona el catálogo.
//! - Los rechazos de `Query`/`Json`/`Path` se traducen al sobre uniforme de
//!   [`AppError`] (`400 validation_failed`), no al cuerpo de texto de `axum`.
//! - Borrar una línea en uso es `422 rule_violation` con `details.in_use`; esas
//!   empresas no se tocan.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use crate::auth::extractors::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{BusinessLineFilters, BusinessLineView, CreateBusinessLine, UpdateBusinessLine};
use super::model::BusinessLine;
use super::service::BusinessLineService;

/// Subrouter de `/api/business-lines` (API.md §Líneas de negocio).
pub fn business_lines_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", get(detail).patch(update).delete(archive))
        .route("/{id}/restore", post(restore))
}

// ---------------------------------------------------------------------------
// Catálogo
// ---------------------------------------------------------------------------

/// `GET /api/business-lines` — catálogo ordenado por `position` y `name`.
async fn list(
    State(state): State<AppState>,
    _user: AuthUser,
    query: Result<Query<BusinessLineFilters>, QueryRejection>,
) -> Result<Json<BusinessLineList>, AppError> {
    let filters = query_or_validation(query)?;
    let items = BusinessLineService::from_db(&state.db)
        .list(filters.include_archived())
        .await?;

    Ok(Json(BusinessLineList::from_items(items)))
}

/// `POST /api/business-lines` — `201` con la línea creada.
///
/// El slug se deriva del nombre si no viene; un slug o un nombre ya usados son
/// `409 conflict` con el `_id` de la línea que los tiene.
async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    body: Result<Json<CreateBusinessLine>, JsonRejection>,
) -> Result<(StatusCode, Json<BusinessLineView>), AppError> {
    let input = body_or_validation(body)?;
    let line = BusinessLineService::from_db(&state.db)
        .create(input, &user.id)
        .await?;

    Ok((StatusCode::CREATED, Json(view(&line))))
}

/// `GET /api/business-lines/:id` — una línea viva.
async fn detail(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<BusinessLineView>, AppError> {
    let id = path_id(id)?;
    let line = BusinessLineService::from_db(&state.db).get(&id).await?;

    Ok(Json(view(&line)))
}

/// `PATCH /api/business-lines/:id` — parcial; `deny_unknown_fields`.
async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    body: Result<Json<UpdateBusinessLine>, JsonRejection>,
) -> Result<Json<BusinessLineView>, AppError> {
    let id = path_id(id)?;
    let patch = body_or_validation(body)?;
    let line = BusinessLineService::from_db(&state.db)
        .update(&id, patch, &user.id)
        .await?;

    Ok(Json(view(&line)))
}

/// `DELETE /api/business-lines/:id` — soft delete; `204` cuando la línea estaba
/// libre.
///
/// Si alguna empresa la usa, el servicio responde `422 rule_violation` con
/// `details.in_use` y aquí no se llega a escribir nada.
async fn archive(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, AppError> {
    let id = path_id(id)?;
    BusinessLineService::from_db(&state.db)
        .archive(&id, &user.id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/business-lines/:id/restore` — deshace el soft delete.
async fn restore(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<BusinessLineView>, AppError> {
    let id = path_id(id)?;
    let line = BusinessLineService::from_db(&state.db)
        .restore(&id, &user.id)
        .await?;

    Ok(Json(view(&line)))
}

// ---------------------------------------------------------------------------
// Proyección y rechazos uniformes
// ---------------------------------------------------------------------------

/// Respuesta de `GET /api/business-lines`.
///
/// El catálogo se sirve entero —decenas de filas, no millones—, así que no hay
/// cursor ni `limit`: el orden estable `(position, name)` es el contrato.
#[derive(Debug, Clone, Serialize)]
pub struct BusinessLineList {
    pub items: Vec<BusinessLineView>,
    pub total: u64,
}

impl BusinessLineList {
    fn from_items(items: Vec<BusinessLineView>) -> Self {
        Self {
            total: items.len() as u64,
            items,
        }
    }
}

fn view(line: &BusinessLine) -> BusinessLineView {
    BusinessLineView::from_line(line)
}

/// `Query<T>` → `400 validation_failed` con el sobre de [`AppError`].
fn query_or_validation<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, AppError> {
    query.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })
}

/// `Json<T>` → `400 validation_failed`; un cuerpo mal formado nunca es un 500.
fn body_or_validation<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("cuerpo de la petición inválido: {rejection}"),
        )
    })
}

/// `Path<String>` → `400 validation_failed` (un path no UTF-8 no llega a mano).
fn path_id(id: Result<Path<String>, PathRejection>) -> Result<String, AppError> {
    id.map(|Path(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("identificador inválido: {rejection}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::DateTime;

    fn view_of(id: &str, deleted: bool) -> BusinessLineView {
        let mut line = BusinessLine {
            id: id.to_owned(),
            name: "Software".to_owned(),
            slug: "software".to_owned(),
            color: "#64748b".to_owned(),
            position: 10,
            description: None,
            active: true,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };
        if deleted {
            line.deleted_at = Some(DateTime::from_millis(1_700_000_000_000));
        }
        BusinessLineView::from_line(&line)
    }

    #[test]
    fn list_response_carries_items_and_total() {
        let response = BusinessLineList::from_items(vec![view_of("a", false), view_of("b", true)]);
        let json = serde_json::to_value(&response).expect("serializa");

        assert_eq!(json["total"], 2);
        assert_eq!(json["items"][0]["id"], "a");
        assert_eq!(json["items"][1]["deleted_at"], "2023-11-14T22:13:20Z");
        assert!(json.get("next_cursor").is_none());
    }
}
