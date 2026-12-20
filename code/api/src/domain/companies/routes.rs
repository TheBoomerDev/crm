//! Rutas HTTP de `companies` (F3-02): docs/API.md §Empresas.
//!
//! [`companies_routes`] devuelve el subrouter que F3-06 monta con
//! `nest("/api/companies", companies_routes())`; los tests montan exactamente el
//! mismo subrouter, así que lo que se prueba es lo que se sirve.
//!
//! Reglas que se aplican aquí y en ningún otro sitio:
//!
//! - **Nunca se serializa `Company`.** El documento guarda `bson::DateTime` y
//!   serializarlo daría Extended JSON (`{"$date": …}`); las respuestas usan
//!   [`CompanySummary`] en listas y [`CompanyDetail`] en la ficha, ambos con
//!   fechas ISO-8601.
//! - Toda ruta pide [`AuthUser`]: un `member` autenticado puede escribir.
//! - Los rechazos de `Query`/`Json` se traducen al sobre uniforme de
//!   [`AppError`] (`400 validation_failed`), no al cuerpo de texto de `axum`.
//! - Los errores de negocio llegan ya codificados desde
//!   [`CompanyService`]/[`merge`]: `validation_failed`, `invalid_sort`,
//!   `invalid_cursor`, `not_found`, `conflict` (con el `_id` existente).
//!
//! La timeline la resuelve [`super::timeline`]: solo actividades (interacciones
//! y acciones), ordenadas por fecha efectiva descendente y paginadas con el
//! cursor de `activities`. No queda ningún hueco declarado con `pending`.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::Database;
use mongodb::bson::{Document, doc};
use serde::Serialize;

use crate::auth::extractors::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{
    CompanyCounts, CompanyDetail, CompanyFilters, CompanySummary, CreateCompany, UpdateCompany,
};
use super::merge::{self, ACTIVITIES, MergeCompanies, MergeMoved, MergeReport};
use super::repo::Page;
use super::service::CompanyService;
use super::timeline::{self, Scope, TimelineFilters, TimelineResponse};

/// Subrouter de `/api/companies` (API.md §Empresas).
///
/// `/merge` se declara antes que `/{id}`; `axum` resuelve primero los segmentos
/// literales, pero declararlo primero deja la intención explícita.
pub fn companies_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/merge", post(merge_companies))
        .route("/{id}", get(detail).patch(update).delete(archive))
        .route("/{id}/restore", post(restore))
        .route("/{id}/timeline", get(timeline))
}

// ---------------------------------------------------------------------------
// Listado y creación
// ---------------------------------------------------------------------------

/// `GET /api/companies` — filtros, orden y paginación keyset.
///
/// `CompanyFilters` prohíbe campos desconocidos: `?limt=5` es un `400`, no una
/// lista sin paginar.
async fn list(
    State(state): State<AppState>,
    _user: AuthUser,
    query: Result<Query<CompanyFilters>, QueryRejection>,
) -> Result<Json<ListResponse>, AppError> {
    let filters = query_or_validation(query)?;
    let page = CompanyService::from_db(&state.db)
        .list_with_filters(filters)
        .await?;

    Ok(Json(ListResponse::from_page(page)))
}

/// `POST /api/companies` — `201` con la ficha creada.
async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    body: Result<Json<CreateCompany>, JsonRejection>,
) -> Result<(StatusCode, Json<CompanyDetail>), AppError> {
    let input = body_or_validation(body)?;
    let company = CompanyService::from_db(&state.db)
        .create(input, &user.id)
        .await?;
    let detail = detail_of(&state.db, &company).await?;

    Ok((StatusCode::CREATED, Json(detail)))
}

// ---------------------------------------------------------------------------
// Ficha, actualización y borrado lógico
// ---------------------------------------------------------------------------

/// `GET /api/companies/:id` — ficha con `counts` y `next_action`.
async fn detail(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<CompanyDetail>, AppError> {
    let id = path_id(id)?;
    let company = CompanyService::from_db(&state.db).get(&id).await?;

    Ok(Json(detail_of(&state.db, &company).await?))
}

/// `PATCH /api/companies/:id` — parcial; `domain` se renormaliza en el servicio.
async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    body: Result<Json<UpdateCompany>, JsonRejection>,
) -> Result<Json<CompanyDetail>, AppError> {
    let id = path_id(id)?;
    let patch = body_or_validation(body)?;
    let company = CompanyService::from_db(&state.db)
        .update(&id, patch, &user.id)
        .await?;

    Ok(Json(detail_of(&state.db, &company).await?))
}

/// `DELETE /api/companies/:id` — soft delete; responde la ficha archivada.
async fn archive(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<CompanyDetail>, AppError> {
    let id = path_id(id)?;
    let company = CompanyService::from_db(&state.db)
        .archive(&id, &user.id)
        .await?;

    Ok(Json(detail_of(&state.db, &company).await?))
}

/// `POST /api/companies/:id/restore` — deshace el soft delete.
async fn restore(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<CompanyDetail>, AppError> {
    let id = path_id(id)?;
    let company = CompanyService::from_db(&state.db)
        .restore(&id, &user.id)
        .await?;

    Ok(Json(detail_of(&state.db, &company).await?))
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

/// `POST /api/companies/merge` — mueve hijos, archiva el perdedor, es idempotente.
async fn merge_companies(
    State(state): State<AppState>,
    user: AuthUser,
    body: Result<Json<MergeCompanies>, JsonRejection>,
) -> Result<Json<MergeResponse>, AppError> {
    let input = body_or_validation(body)?;
    let report = merge::merge_companies(&state.db, &input, Some(&user.id)).await?;
    let winner = detail_of(&state.db, &report.winner).await?;

    Ok(Json(MergeResponse::from_report(report, winner)))
}

/// Respuesta de `POST /api/companies/merge`.
#[derive(Debug, Clone, Serialize)]
pub struct MergeResponse {
    pub winner_id: String,
    pub loser_id: String,
    /// Documentos reasignados en esta llamada (`0` si ya estaba fusionado).
    pub moved: MergeMoved,
    /// `true` si el merge ya estaba hecho y esta llamada no cambió nada.
    pub already_merged: bool,
    /// Ficha del ganador ya actualizada.
    pub winner: CompanyDetail,
}

impl MergeResponse {
    fn from_report(report: MergeReport, winner: CompanyDetail) -> Self {
        Self {
            winner_id: report.winner.id,
            loser_id: report.loser.id,
            moved: report.moved,
            already_merged: report.already_merged,
            winner,
        }
    }
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

/// `GET /api/companies/:id/timeline` — actividades de la empresa, descendente.
///
/// La empresa se comprueba antes de paginar (404 si no existe o está
/// archivada). El resto lo resuelve [`timeline::response`]: interacciones y
/// acciones ordenadas por fecha efectiva, paginadas con el cursor de
/// `activities` y con el `total` real. La consulta filtra por
/// `activities.company_id`, así que una actividad con varios contactos aparece
/// **una** vez, no una por contacto.
async fn timeline(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    query: Result<Query<TimelineFilters>, QueryRejection>,
) -> Result<Json<TimelineResponse>, AppError> {
    let id = path_id(id)?;
    let (limit, cursor) = query_or_validation(query)?.into_query()?;

    // 404 antes de paginar: una timeline de una empresa inexistente es un error,
    // no una lista vacía que el cliente interpretaría como "sin actividad".
    CompanyService::from_db(&state.db).get(&id).await?;

    let response =
        timeline::response(&state.db, &Scope::Company(id), limit, cursor.as_ref()).await?;

    Ok(Json(response))
}

// ---------------------------------------------------------------------------
// Proyección y contadores
// ---------------------------------------------------------------------------

/// Respuesta de `GET /api/companies` (API.md §Convenciones).
#[derive(Debug, Clone, Serialize)]
pub struct ListResponse {
    pub items: Vec<CompanySummary>,
    pub next_cursor: Option<String>,
    pub total: u64,
}

impl ListResponse {
    fn from_page(page: Page<CompanySummary>) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        }
    }
}

/// Ficha con sus contadores derivados.
async fn detail_of(
    db: &Database,
    company: &super::model::Company,
) -> Result<CompanyDetail, AppError> {
    let counts = counts(db, &company.id).await?;
    Ok(CompanyDetail::from_company(company, counts))
}

/// Contadores de MODELO_DATOS §13 para una empresa.
///
/// Un `count` sobre una colección inexistente devuelve `0` (no es un error), así
/// que sirve tal cual para `activities` mientras F4 no la puebla.
async fn counts(db: &Database, company_id: &str) -> Result<CompanyCounts, AppError> {
    let live = doc! { "company_id": company_id, "deleted_at": mongodb::bson::Bson::Null };

    let contacts = count(db, merge::CONTACTS, live.clone()).await?;
    let deals = count(db, merge::DEALS, live.clone()).await?;
    let open_deals = count(
        db,
        merge::DEALS,
        doc! { "company_id": company_id, "deleted_at": mongodb::bson::Bson::Null, "stage": { "$nin": ["won", "lost"] } },
    )
    .await?;
    let open_tasks = count(
        db,
        ACTIVITIES,
        doc! { "company_id": company_id, "kind": "task", "status": "open", "deleted_at": mongodb::bson::Bson::Null },
    )
    .await?;

    Ok(CompanyCounts {
        contacts,
        deals,
        open_deals,
        open_tasks,
    })
}

async fn count(db: &Database, collection: &str, filter: Document) -> Result<u64, AppError> {
    db.collection::<Document>(collection)
        .count_documents(filter)
        .await
        .map_err(|err| {
            AppError::internal(format!(
                "mongo: no se pudo contar `{collection}` de la empresa: {err}"
            ))
        })
}

// ---------------------------------------------------------------------------
// Rechazos uniformes
// ---------------------------------------------------------------------------

/// `Query<T>` → `400 validation_failed` con el sobre de [`AppError`].
pub(crate) fn query_or_validation<T>(
    query: Result<Query<T>, QueryRejection>,
) -> Result<T, AppError> {
    query.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })
}

/// `Json<T>` → `400 validation_failed`; un cuerpo mal formado nunca es un 500.
pub(crate) fn body_or_validation<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("cuerpo de la petición inválido: {rejection}"),
        )
    })
}

/// `Path<String>` → `400 validation_failed` (un `:id` vacío no llega, pero un
/// path con bytes no UTF-8 sí puede rechazarse).
pub(crate) fn path_id(id: Result<Path<String>, PathRejection>) -> Result<String, AppError> {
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

    #[test]
    fn list_response_keeps_the_documented_envelope() {
        let page = Page {
            items: Vec::new(),
            next_cursor: Some("c".to_owned()),
            total: 7,
        };
        let json = serde_json::to_value(ListResponse::from_page(page)).expect("serializa");

        assert_eq!(json["total"], 7);
        assert_eq!(json["next_cursor"], "c");
        assert!(json["items"].is_array());
    }
}
