//! Rutas HTTP de `deals` (docs/API.md §Oportunidades y pipeline).
//!
//! Esta capa **solo traduce**: query, cuerpo e `:id` se convierten en DTOs, se
//! llama a [`DealService`] y se serializa la respuesta. Las invariantes, el
//! cierre y la auditoría viven en el servicio porque el futuro MCP y la
//! importación usan los mismos caminos.
//!
//! Decisiones que no son obvias:
//!
//! 1. **Nunca se serializa [`Deal`]**: su `value` es `Decimal128` y sus fechas
//!    `bson::DateTime`, que en JSON saldrían como Extended JSON. Todo pasa por
//!    [`DealSummary`] (string decimal + ISO-8601).
//! 2. **Los rechazos de extractores también son [`AppError`]**: `Query`, `Json`
//!    y `Path` se extraen como `Result<…, Rejection>` para devolver el sobre
//!    uniforme `{"code","status","message"}` en vez del `400 text/plain` de
//!    axum.
//! 3. **`GET /:id` compone la ficha** con `{deal, activities, stage_history}`:
//!    las actividades ligadas por `deal_id` y los eventos `stage_changed` del
//!    deal, para pintar la ficha con un solo request.
//! 4. **`POST /:id/close` es un `POST` aparte** (no un `PATCH` de etapa) porque
//!    el cierre es una decisión humana explícita (PRD D8) y necesita su propio
//!    cuerpo `{result, lost_reason?}`.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderName, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::bson::DateTime;
use serde::Serialize;

use crate::auth::extractors::AuthUser;
use crate::domain::activities::{ActivitySummary, ActorKind, Event};
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{CloseDeal, CreateDeal, DealFilters, DealRow, UpdateDeal};
use super::pipeline::{enrich, row_for};
use super::service::DealService;

/// Monta el subrouter de oportunidades. El prefijo `/api/deals` lo pone
/// `Router::nest`, así que aquí las rutas van sin él.
pub fn deals_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_deals).post(create_deal))
        .route("/{id}", get(get_deal).patch(patch_deal))
        .route("/{id}/close", post(close_deal))
}

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

/// Listado paginado de API.md §Convenciones (`items` / `next_cursor` / `total`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DealListResponse {
    pub items: Vec<DealRow>,
    /// `null` cuando no quedan más filas.
    pub next_cursor: Option<String>,
    /// Total que cumple los filtros, ignorando el cursor.
    pub total: u64,
}

/// Evento de etapa en su forma JSON: `at` ISO-8601 y `meta` como objeto plano.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StageEvent {
    pub id: String,
    pub action: String,
    /// Etapa anterior.
    pub from: Option<String>,
    /// Etapa nueva.
    pub to: Option<String>,
    pub actor_id: Option<String>,
    pub actor_kind: String,
    pub meta: Option<serde_json::Value>,
    /// ISO-8601 UTC.
    pub at: String,
}

impl StageEvent {
    /// Proyecta el evento de auditoría al JSON público.
    fn from_event(event: &Event) -> Self {
        Self {
            id: event.id.clone(),
            action: event.action.clone(),
            from: event.from.clone(),
            to: event.to.clone(),
            actor_id: event.actor_id.clone(),
            actor_kind: event.actor_kind.clone(),
            // `bson::Document` serializa sus `DateTime` como ISO-8601 cuando el
            // destino es JSON legible, así que no hay `$date` que limpiar.
            meta: event
                .meta
                .as_ref()
                .and_then(|meta| serde_json::to_value(meta).ok()),
            at: iso(event.at),
        }
    }
}

/// Ficha de `GET /api/deals/:id`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DealDetail {
    /// La oportunidad con empresa, línea y próxima acción resueltas.
    pub deal: DealRow,
    /// Actividades ligadas por `deal_id`, de la más reciente a la más antigua.
    pub activities: Vec<ActivitySummary>,
    /// Solo los eventos `stage_changed`, del más antiguo al más reciente.
    pub stage_history: Vec<StageEvent>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/deals` — `?stage=&business_line_id=&company_id=&owner_id=&q=&sort=&limit=&cursor=`.
async fn list_deals(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<DealFilters>, QueryRejection>,
) -> Result<Json<DealListResponse>, AppError> {
    let filters = query_or_validation(params)?;
    let page = service(&state).list_with_filters(filters).await?;

    // Tres consultas para toda la página, no una por fila: la lista devuelve la
    // misma fila enriquecida que el tablero (empresa, línea y próxima acción).
    let rows = enrich(&state.db, &page.items).await?;
    let items = page
        .items
        .iter()
        .filter_map(|deal| rows.get(&deal.id).cloned())
        .collect();

    Ok(Json(DealListResponse {
        items,
        next_cursor: page.next_cursor,
        total: page.total,
    }))
}

/// `POST /api/deals` — `201`, `Location` y la oportunidad creada.
async fn create_deal(
    State(state): State<AppState>,
    user: AuthUser,
    payload: Result<Json<CreateDeal>, JsonRejection>,
) -> Result<(StatusCode, [(HeaderName, String); 1], Json<DealRow>), AppError> {
    let input = body_or_validation(payload)?;
    let deal = service(&state)
        .create(input, &user.id, ActorKind::User)
        .await?;

    let row = row_for(&state.db, &deal).await?;
    let location = format!("/api/deals/{}", deal.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(row),
    ))
}

/// `GET /api/deals/:id` — `{deal, activities, stage_history}`.
async fn get_deal(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<DealDetail>, AppError> {
    let id = path_id(id)?;
    let service = service(&state);
    let deal = service.get(&id).await?;
    let activities = service.activities_for(&id).await?;
    let stage_history = service
        .stage_history(&id)
        .await?
        .iter()
        .map(StageEvent::from_event)
        .collect();

    Ok(Json(DealDetail {
        deal: row_for(&state.db, &deal).await?,
        activities,
        stage_history,
    }))
}

/// `PATCH /api/deals/:id` — parcial; un campo desconocido es `400`.
async fn patch_deal(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdateDeal>, JsonRejection>,
) -> Result<Json<DealRow>, AppError> {
    let id = path_id(id)?;
    let patch = body_or_validation(payload)?;
    let deal = service(&state)
        .update(&id, patch, &user.id, ActorKind::User)
        .await?;
    Ok(Json(row_for(&state.db, &deal).await?))
}

/// `POST /api/deals/:id/close` — `{result:"won"|"lost", lost_reason?}`.
async fn close_deal(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<CloseDeal>, JsonRejection>,
) -> Result<Json<DealRow>, AppError> {
    let id = path_id(id)?;
    let input = body_or_validation(payload)?;
    let deal = service(&state)
        .close(&id, input, &user.id, ActorKind::User)
        .await?;
    Ok(Json(row_for(&state.db, &deal).await?))
}

// ---------------------------------------------------------------------------
// Traducción de errores y ayudantes
// ---------------------------------------------------------------------------

/// Servicio sobre la base del estado (los repositorios son *handles*).
fn service(state: &AppState) -> DealService {
    DealService::from_db(&state.db)
}

/// `Query<T>` rechazado → `400 validation_failed` con el sobre uniforme.
fn query_or_validation<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, AppError> {
    query.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })
}

/// Cuerpo JSON inválido o con campos desconocidos → `400 validation_failed`.
fn body_or_validation<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("cuerpo de la petición inválido: {rejection}"),
        )
    })
}

/// `Path<String>` → `400 validation_failed`.
fn path_id(id: Result<Path<String>, PathRejection>) -> Result<String, AppError> {
    id.map(|Path(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("identificador inválido: {rejection}"),
        )
    })
}

/// `bson::DateTime` → ISO-8601 UTC, igual que en [`super::dto`].
fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::activities::ActorKind;
    use crate::domain::deals::dto::DealSummary;
    use crate::domain::deals::model::actions;
    use crate::domain::deals::model::{Deal, Stage};
    use crate::domain::deals::repo::Page;
    use std::collections::HashMap;

    fn event(index: usize, from: &str, to: &str) -> Event {
        Event {
            id: format!("event-{index}"),
            entity_type: "deal".to_owned(),
            entity_id: "0193".to_owned(),
            action: actions::STAGE_CHANGED.to_owned(),
            from: Some(from.to_owned()),
            to: Some(to.to_owned()),
            actor_id: Some("user-1".to_owned()),
            actor_kind: ActorKind::User.as_str().to_owned(),
            meta: Some(mongodb::bson::doc! { "note": "Propuesta enviada" }),
            at: DateTime::from_millis(1_700_000_000_000 + index as i64),
        }
    }

    #[test]
    fn stage_history_serializes_as_plain_json() {
        let view = StageEvent::from_event(&event(0, "qualified", "proposal"));
        assert_eq!(view.at, "2023-11-14T22:13:20Z");

        let json = serde_json::to_value(&view).expect("serializa");
        assert_eq!(json["action"], "stage_changed");
        assert_eq!(json["from"], "qualified");
        assert_eq!(json["to"], "proposal");
        assert_eq!(json["actor_kind"], "user");
        assert_eq!(json["meta"]["note"], "Propuesta enviada");
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn list_response_keeps_the_documented_envelope() {
        let page: Page<DealRow> = Page {
            items: Vec::new(),
            next_cursor: Some("cursor".to_owned()),
            total: 7,
        };

        let json = serde_json::to_value(DealListResponse {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        })
        .expect("listado");
        assert_eq!(json["total"], 7);
        assert_eq!(json["next_cursor"], "cursor");
        assert_eq!(json["items"], serde_json::json!([]));
    }

    #[test]
    fn a_detail_carries_the_three_documented_keys() {
        let now = DateTime::from_millis(1_700_000_000_000);
        let deal = Deal {
            id: "0193".to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "company-1".to_owned(),
            business_line_id: "line-1".to_owned(),
            stage: Stage::Proposal,
            value: None,
            currency: "EUR".to_owned(),
            probability: 80,
            expected_close_date: None,
            owner_id: None,
            primary_contact_id: None,
            source: None,
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: None,
            notes: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let json = serde_json::to_value(DealDetail {
            deal: DealRow {
                deal: DealSummary::from_deal(&deal),
                company: Some(super::super::dto::CompanyRef {
                    id: "company-1".to_owned(),
                    name: "Acme".to_owned(),
                }),
                business_line: Some(super::super::dto::BusinessLineRef {
                    id: "line-1".to_owned(),
                    name: "Rutas".to_owned(),
                    color: "#0ea5e9".to_owned(),
                }),
                next_action: None,
            },
            activities: Vec::new(),
            stage_history: vec![StageEvent::from_event(&event(0, "new", "qualified"))],
        })
        .expect("ficha");

        assert_eq!(json["deal"]["title"], "Implantación rutas");
        assert_eq!(json["deal"]["company"]["name"], "Acme");
        assert_eq!(json["deal"]["business_line"]["color"], "#0ea5e9");
        assert!(json["deal"]["next_action"].is_null());
        assert_eq!(json["activities"], serde_json::json!([]));
        assert_eq!(json["stage_history"][0]["to"], "qualified");
    }
}
