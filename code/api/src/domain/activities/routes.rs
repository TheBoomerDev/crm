//! Rutas HTTP del agregado `activities` (docs/API.md §Actividades).
//!
//! Esta capa **solo traduce**: convierte la query, el cuerpo y el `:id` en los
//! DTOs de [`super::dto`], llama a [`ActivityService`] y serializa la respuesta.
//! Ninguna regla de negocio vive aquí: las invariantes de MODELO_DATOS §5, la
//! puerta `403 do_not_contact` y la auditoría en `events` están en el servicio,
//! porque los mismos caminos los usan el MCP y la importación.
//!
//! Cuatro decisiones que no son obvias:
//!
//! 1. **Nunca se serializa [`Activity`]**. Su `_id` es `id` y sus fechas son
//!    `bson::DateTime`, que en JSON sale como Extended JSON (`{"$date":…}`).
//!    La lista responde [`ActivitySummary`] y la ficha añade solo los campos que
//!    no viajan en la lista (`links`, `remind_at`, `completion_outcome`,
//!    `cancellation_reason`, …), siempre con ISO-8601.
//! 2. **Los rechazos de extractores también son [`AppError`]**. `Query<T>`,
//!    `Json<T>` y `Path<T>` fallan *antes* del handler y con un cuerpo de texto
//!    plano; se extraen como `Result<…, Rejection>` y se traducen al sobre
//!    uniforme (`{"code","status","message"}`) con `400 validation_failed`. Un
//!    `?sortt=` (typo) o un JSON roto nunca devuelven un 400 que el cliente no
//!    sepa interpretar.
//! 3. **El detalle resuelve referencias y resume la auditoría**. `GET
//!    /api/activities/:id` devuelve la empresa (`CompanySummary`), los contactos
//!    (`ContactSummary`) y los **últimos 20** eventos de la actividad, del más
//!    reciente al más antiguo: el panel de la actividad se pinta con un solo
//!    request. `EventRepo` los entrega ascendentes, así que se invierten aquí;
//!    el recorte no pagina porque la ficha muestra el historial reciente y el
//!    archivo completo se consultará por su propio endpoint.
//! 4. **`POST /:id/complete` devuelve `{activity, next}`**. El servicio crea la
//!    tarea encadenada y deja un evento `chained` cuyo `to` es el `_id` del
//!    hijo; esta capa lee ese evento para devolver la nueva tarea ya resumida,
//!    sin que el cliente tenga que volver a listar. Si no hubo `next_action`,
//!    `next` es `null`.
//!
//! El cuerpo de `POST /:id/cancel` exige `reason` (un `{}` es `400
//! validation_failed` porque falta el campo); un `reason` en blanco lo rechaza
//! el servicio con el `422 rule_violation` que fija MODELO_DATOS §5, igual que
//! un `status=cancelled` sin motivo.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderName, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};

use crate::auth::extractors::AuthUser;
use crate::domain::companies::repo::CompanyRepo;
use crate::domain::companies::{Company, CompanySummary};
use crate::domain::contacts::repo::ContactRepo;
use crate::domain::contacts::{Contact, ContactSummary};
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{
    ActivityFilters, ActivitySummary, CompleteActivity, CreateActivity, RescheduleActivity,
    UpdateActivity,
};
use super::model::{Activity, ActorKind, ENTITY_TYPE, Event, Link, actions};
use super::repo::{EventRepo, Page};
use super::service::ActivityService;

/// Cuántos eventos viajan en la ficha de una actividad (los más recientes).
pub const MAX_DETAIL_EVENTS: usize = 20;

/// Monta el subrouter de actividades. `F4-08` lo cuelga de `/api/activities`.
///
/// Dentro del subrouter las rutas van **sin** el prefijo (`/`, `/{id}`,
/// `/{id}/complete`, …): el prefijo lo pone `Router::nest`, y un
/// `nest("/api/activities", …)` sirve `GET /api/activities` con la ruta `/`.
pub fn activities_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_activities).post(create_activity))
        .route(
            "/{id}",
            get(get_activity)
                .patch(patch_activity)
                .delete(delete_activity),
        )
        .route("/{id}/complete", post(complete_activity))
        .route("/{id}/reschedule", post(reschedule_activity))
        .route("/{id}/cancel", post(cancel_activity))
        .route("/{id}/restore", post(restore_activity))
}

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

/// Listado paginado de API.md §Convenciones (`items` / `next_cursor` / `total`).
///
/// [`Page`] es el tipo del repositorio y no es serializable por diseño (no
/// conoce JSON); esta es su forma de transporte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivityListResponse {
    pub items: Vec<ActivitySummary>,
    /// `null` cuando no quedan más filas.
    pub next_cursor: Option<String>,
    /// Total que cumple los filtros, ignorando el cursor.
    pub total: u64,
}

impl From<Page<ActivitySummary>> for ActivityListResponse {
    fn from(page: Page<ActivitySummary>) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        }
    }
}

/// Evento en su forma JSON: `at` como ISO-8601 y `meta` como objeto plano.
///
/// [`Event`] guarda `at` como `bson::DateTime` y `meta` como [`bson::Document`];
/// serializarlo tal cual arrastraría el formato de BSON a la API.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventView {
    pub id: String,
    /// Acción canónica: `created`, `updated`, `completed`, `cancelled`,
    /// `rescheduled`, `chained`.
    pub action: String,
    /// Estado anterior (o `null` si no aplica).
    pub from: Option<String>,
    /// Estado nuevo (o `null` si no aplica).
    pub to: Option<String>,
    /// Quién lo provocó; `null` en jobs de sistema.
    pub actor_id: Option<String>,
    /// `user` o `agent`.
    pub actor_kind: String,
    /// Datos adicionales (campos cambiados, motivo, título encadenado...).
    pub meta: Option<serde_json::Value>,
    /// Cuándo ocurrió, ISO-8601 UTC.
    pub at: String,
}

impl EventView {
    /// Proyecta el evento al JSON público.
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

/// Ficha de `GET /api/activities/:id`: el resumen de la lista (aplanado, mismo
/// nombre de campo) más lo que solo tiene sentido en el detalle, la empresa y
/// los contactos resumidos y el historial reciente.
///
/// `company` es `null` cuando la actividad no tiene empresa o cuando la suya
/// está archivada; `contacts` omite los contactos archivados. La ficha no
/// resucita referencias borradas.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActivityDetail {
    #[serde(flatten)]
    pub activity: ActivitySummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_line_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_min: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// ISO-8601 UTC o `null`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<String>,
    /// ISO-8601 UTC o `null`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_due_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancellation_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub external_ids: std::collections::HashMap<String, String>,
    pub company: Option<CompanySummary>,
    #[serde(default)]
    pub contacts: Vec<ContactSummary>,
    /// Los [`MAX_DETAIL_EVENTS`] eventos más recientes, del más nuevo al más
    /// antiguo.
    pub events: Vec<EventView>,
}

impl ActivityDetail {
    /// Proyecta el documento, sus referencias vivas y su historial.
    ///
    /// `events` llega en orden ascendente (como lo entrega `EventRepo`) y aquí
    /// se recorta e invierte: la ficha enseña lo último primero.
    pub fn build(
        activity: &Activity,
        company: Option<&Company>,
        contacts: &[Contact],
        events: &[Event],
    ) -> Self {
        Self {
            activity: ActivitySummary::from_activity(activity),
            business_line_id: activity.business_line_id.clone(),
            duration_min: activity.duration_min,
            links: activity.links.clone(),
            remind_at: activity.remind_at.map(iso),
            previous_due_at: activity.previous_due_at.map(iso),
            completion_outcome: activity.completion_outcome.clone(),
            cancellation_reason: activity.cancellation_reason.clone(),
            created_by: activity.created_by.clone(),
            updated_by: activity.updated_by.clone(),
            external_ids: activity.external_ids.clone(),
            company: company.map(CompanySummary::from_company),
            contacts: contacts.iter().map(ContactSummary::from_contact).collect(),
            events: events
                .iter()
                .rev()
                .take(MAX_DETAIL_EVENTS)
                .map(EventView::from_event)
                .collect(),
        }
    }
}

/// Respuesta de `POST /api/activities/:id/complete` (API.md §Actividades).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompletedActivity {
    /// La tarea completada, ya con `status=done` y `completed_at`.
    pub activity: ActivitySummary,
    /// Tarea creada por `next_action`; `null` si no se encadenó nada.
    pub next: Option<ActivitySummary>,
}

/// Cuerpo de `POST /api/activities/:id/cancel`.
///
/// `reason` es obligatorio: un cuerpo sin él es `400 validation_failed` (el
/// error de forma), y un motivo en blanco lo rechaza el servicio con `422
/// rule_violation` (la invariante de MODELO_DATOS §5).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelActivity {
    pub reason: String,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/activities` — filtros `kind, status, type, company_id, contact_id,
/// deal_id, owner_id, from, to, include_archived, limit, cursor, sort`.
async fn list_activities(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<ActivityFilters>, QueryRejection>,
) -> Result<Json<ActivityListResponse>, AppError> {
    let filters = query_or_validation(params)?;
    let page = service(&state).list_with_filters(filters).await?;
    Ok(Json(page.into()))
}

/// `POST /api/activities` — `201`, `Location` y la actividad creada.
///
/// Se responde el resumen (no la ficha vacía de eventos) porque el cliente ya
/// tiene todo lo que necesita para pintar la fila y el `Location` le dice dónde
/// pedir el detalle.
async fn create_activity(
    State(state): State<AppState>,
    user: AuthUser,
    payload: Result<Json<CreateActivity>, JsonRejection>,
) -> Result<(StatusCode, [(HeaderName, String); 1], Json<ActivitySummary>), AppError> {
    let input = body_or_validation(payload)?;
    let activity = service(&state)
        .create(input, &user.id, ActorKind::User)
        .await?;

    let summary = ActivitySummary::from_activity(&activity);
    let location = format!("/api/activities/{}", activity.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(summary),
    ))
}

/// `GET /api/activities/:id` — ficha con empresa, contactos y los últimos 20
/// eventos (más recientes primero).
async fn get_activity(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ActivityDetail>, AppError> {
    let id = path_id(id)?;
    let activity = service(&state).get(&id).await?;
    Ok(Json(detail_for(&state, &activity).await?))
}

/// `PATCH /api/activities/:id` — parcial; un campo desconocido es `400` (nunca
/// se ignora en silencio) y un cuerpo sin campos también.
async fn patch_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdateActivity>, JsonRejection>,
) -> Result<Json<ActivitySummary>, AppError> {
    let id = path_id(id)?;
    let patch = body_or_validation(payload)?;
    let activity = service(&state)
        .update(&id, patch, &user.id, ActorKind::User)
        .await?;
    Ok(Json(ActivitySummary::from_activity(&activity)))
}

/// `POST /api/activities/:id/complete` — `{outcome?, next_action?}`.
///
/// Devuelve `{activity, next}`: `next` es la tarea encadenada y resumida, o
/// `null` si el cuerpo no traía `next_action`.
async fn complete_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<CompleteActivity>, JsonRejection>,
) -> Result<Json<CompletedActivity>, AppError> {
    let id = path_id(id)?;
    let input = body_or_validation(payload)?;
    let service = service(&state);
    let activity = service
        .complete(&id, input, &user.id, ActorKind::User)
        .await?;
    let next = chained_after(&service, &activity.id).await?;

    Ok(Json(CompletedActivity {
        activity: ActivitySummary::from_activity(&activity),
        next,
    }))
}

/// `POST /api/activities/:id/reschedule` — `{due_at, reason?}`; suma uno a
/// `rescheduled_count` y guarda la fecha anterior en `previous_due_at`.
async fn reschedule_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<RescheduleActivity>, JsonRejection>,
) -> Result<Json<ActivitySummary>, AppError> {
    let id = path_id(id)?;
    let input = body_or_validation(payload)?;
    let activity = service(&state)
        .reschedule(&id, input, &user.id, ActorKind::User)
        .await?;
    Ok(Json(ActivitySummary::from_activity(&activity)))
}

/// `POST /api/activities/:id/cancel` — `{reason}` obligatorio.
async fn cancel_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<CancelActivity>, JsonRejection>,
) -> Result<Json<ActivitySummary>, AppError> {
    let id = path_id(id)?;
    let input = body_or_validation(payload)?;
    let activity = service(&state)
        .cancel(&id, &input.reason, &user.id, ActorKind::User)
        .await?;
    Ok(Json(ActivitySummary::from_activity(&activity)))
}

/// `DELETE /api/activities/:id` — soft delete sin cuerpo (`204`).
async fn delete_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, AppError> {
    let id = path_id(id)?;
    service(&state)
        .delete(&id, &user.id, ActorKind::User)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/activities/:id/restore` — restaura un archivado; `404` si ya
/// estaba activo.
async fn restore_activity(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ActivitySummary>, AppError> {
    let id = path_id(id)?;
    let activity = service(&state)
        .restore(&id, &user.id, ActorKind::User)
        .await?;
    Ok(Json(ActivitySummary::from_activity(&activity)))
}

// ---------------------------------------------------------------------------
// Traducción de errores y ayudantes
// ---------------------------------------------------------------------------

/// Servicio sobre la base del estado (los repositorios son *handles*, no
/// conexiones: construirlos por request es gratis).
fn service(state: &AppState) -> ActivityService {
    ActivityService::from_db(&state.db)
}

/// Ficha completa: empresa viva, contactos vivos y los eventos de la actividad.
async fn detail_for(state: &AppState, activity: &Activity) -> Result<ActivityDetail, AppError> {
    let company = match activity.company_id.as_deref() {
        Some(id) => CompanyRepo::new(&state.db).get(id).await?,
        None => None,
    };
    let contacts = contacts_for(state, &activity.contact_ids).await?;
    let events = EventRepo::new(&state.db)
        .list_for(ENTITY_TYPE, &activity.id)
        .await?;

    Ok(ActivityDetail::build(
        activity,
        company.as_ref(),
        &contacts,
        &events,
    ))
}

/// Contactos resumidos, en el orden de `contact_ids`; los archivados se omiten
/// en vez de aparecer como ids huérfanos.
async fn contacts_for(state: &AppState, ids: &[String]) -> Result<Vec<Contact>, AppError> {
    let repo = ContactRepo::new(&state.db);
    let mut contacts = Vec::with_capacity(ids.len());

    for id in ids {
        if let Some(contact) = repo.get(id).await? {
            contacts.push(contact);
        }
    }

    Ok(contacts)
}

/// Tarea encadenada por el último `complete`, si la hubo.
///
/// El servicio escribe un evento `chained` con `from` = actividad completada y
/// `to` = `_id` del hijo; se busca el último para no depender de que el cliente
/// repita el listado.
async fn chained_after(
    service: &ActivityService,
    parent_id: &str,
) -> Result<Option<ActivitySummary>, AppError> {
    let events = service.events_for(parent_id).await?;
    let Some(child_id) = events
        .iter()
        .rev()
        .find(|event| event.action == actions::CHAINED && event.from.as_deref() == Some(parent_id))
        .and_then(|event| event.to.clone())
    else {
        return Ok(None);
    };

    let child = service.get(&child_id).await?;
    Ok(Some(ActivitySummary::from_activity(&child)))
}

/// `Query<T>` rechazado (typo en un filtro, `limit=abc`, …) → `400` con el
/// sobre uniforme. Sin esto, axum responde `400 text/plain` y el cliente no
/// puede leer `code`.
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

/// `Path<String>` → `400 validation_failed` (un `:id` con bytes no UTF-8 puede
/// rechazarse antes del handler; el 400 va con el mismo sobre).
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
    use super::super::model::{ActivityStatus, ActivityType, InteractionOutcome, Kind, Priority};
    use super::*;

    /// Fecha del fixture, escrita como ISO para que la expectativa se lea sola.
    fn iso_date(raw: &str) -> DateTime {
        DateTime::parse_rfc3339_str(raw).expect("fecha ISO-8601 del fixture")
    }

    fn task() -> Activity {
        Activity {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            kind: Kind::Task,
            activity_type: ActivityType::Email,
            title: "Enviar propuesta".to_owned(),
            summary: Some("La revisó Marta".to_owned()),
            outcome: None,
            occurred_at: None,
            due_at: Some(DateTime::from_millis(1_700_000_000_000)),
            status: ActivityStatus::Open,
            priority: Priority::High,
            company_id: None,
            contact_ids: Vec::new(),
            deal_id: None,
            business_line_id: None,
            owner_id: None,
            duration_min: Some(15),
            links: vec![Link {
                label: "Propuesta v3".to_owned(),
                url: "https://acme.es/propuesta.pdf".to_owned(),
            }],
            remind_at: Some(iso_date("2026-11-20T09:00:00Z")),
            rescheduled_count: 2,
            previous_due_at: Some(iso_date("2026-11-18T09:00:00Z")),
            completed_at: None,
            completion_outcome: None,
            cancellation_reason: None,
            external_ids: std::collections::HashMap::new(),
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        }
    }

    fn event(index: usize, action: &str) -> Event {
        Event {
            id: format!("event-{index}"),
            entity_type: ENTITY_TYPE.to_owned(),
            entity_id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            action: action.to_owned(),
            from: None,
            to: None,
            actor_id: Some("user-1".to_owned()),
            actor_kind: "user".to_owned(),
            meta: None,
            // Un milisegundo por evento: el orden de `at` es el de la lista.
            at: DateTime::from_millis(1_700_000_000_000 + index as i64),
        }
    }

    #[test]
    fn detail_flattens_the_summary_and_shows_the_newest_twenty_events() {
        let activity = task();
        let events: Vec<Event> = (0..25)
            .map(|index| event(index, actions::RESCHEDULED))
            .collect();

        let detail = ActivityDetail::build(&activity, None, &[], &events);
        assert_eq!(detail.events.len(), MAX_DETAIL_EVENTS);
        assert_eq!(
            detail.events[0].id, "event-24",
            "el más reciente va primero"
        );
        assert_eq!(detail.events[19].id, "event-5");

        let json = serde_json::to_value(&detail).expect("la ficha debe serializar");
        // Campos del resumen, aplanados al mismo nivel.
        assert_eq!(json["id"], "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10");
        assert_eq!(json["kind"], "task");
        assert_eq!(json["type"], "email");
        assert_eq!(json["status"], "open");
        assert_eq!(json["due_at"], "2023-11-14T22:13:20Z");
        assert_eq!(json["rescheduled_count"], 2);
        assert_eq!(json["updated_at"], "2023-11-14T22:13:20Z");
        // Campos propios del detalle.
        assert_eq!(json["duration_min"], 15);
        assert_eq!(json["links"][0]["label"], "Propuesta v3");
        assert_eq!(json["remind_at"], "2026-11-20T09:00:00Z");
        assert_eq!(json["previous_due_at"], "2026-11-18T09:00:00Z");
        assert_eq!(json["created_by"], "user-1");
        // Referencias ausentes: `company` es null y `contacts` vacío.
        assert!(json["company"].is_null());
        assert_eq!(json["contacts"], serde_json::json!([]));
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn event_view_carries_iso_dates_and_plain_meta() {
        let mut cancelled = event(0, actions::CANCELLED);
        cancelled.from = Some("open".to_owned());
        cancelled.to = Some("cancelled".to_owned());
        cancelled.meta = Some(mongodb::bson::doc! { "reason": "Ya no lo necesitan" });

        let view = EventView::from_event(&cancelled);
        assert_eq!(view.at, "2023-11-14T22:13:20Z");

        let json = serde_json::to_value(&view).expect("el evento debe serializar");
        assert_eq!(json["action"], "cancelled");
        assert_eq!(json["from"], "open");
        assert_eq!(json["to"], "cancelled");
        assert_eq!(json["meta"]["reason"], "Ya no lo necesitan");
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn list_response_keeps_the_documented_envelope() {
        let page = Page {
            items: vec![ActivitySummary::from_activity(&task())],
            next_cursor: Some("cursor".to_owned()),
            total: 7,
        };

        let json = serde_json::to_value(ActivityListResponse::from(page)).expect("listado");
        assert_eq!(json["total"], 7);
        assert_eq!(json["next_cursor"], "cursor");
        assert_eq!(json["items"][0]["title"], "Enviar propuesta");
    }

    #[test]
    fn complete_response_carries_activity_and_optional_next() {
        let mut completed = task();
        completed.status = ActivityStatus::Done;
        completed.completed_at = Some(DateTime::from_millis(1_700_000_000_000));
        completed.completion_outcome = Some("Enviada".to_owned());

        let json = serde_json::to_value(CompletedActivity {
            activity: ActivitySummary::from_activity(&completed),
            next: Some(ActivitySummary::from_activity(&task())),
        })
        .expect("respuesta de complete");
        assert_eq!(json["activity"]["status"], "done");
        assert_eq!(json["activity"]["completed_at"], "2023-11-14T22:13:20Z");
        assert_eq!(json["next"]["title"], "Enviar propuesta");

        let no_chain = serde_json::to_value(CompletedActivity {
            activity: ActivitySummary::from_activity(&completed),
            next: None,
        })
        .expect("sin encadenar");
        assert!(no_chain["next"].is_null());
    }

    #[test]
    fn cancellation_outcome_is_visible_only_in_the_detail() {
        let mut cancelled = task();
        cancelled.status = ActivityStatus::Cancelled;
        cancelled.cancellation_reason = Some("Ya no lo necesitan".to_owned());

        let json = serde_json::to_value(ActivityDetail::build(&cancelled, None, &[], &[]))
            .expect("ficha cancelada");
        assert_eq!(json["status"], "cancelled");
        assert_eq!(json["cancellation_reason"], "Ya no lo necesitan");
        assert_eq!(json["events"], serde_json::json!([]));
    }

    #[test]
    fn cancel_body_requires_the_reason_field() {
        let body: CancelActivity =
            serde_json::from_str(r#"{"reason":"Ya no lo necesitan"}"#).expect("cuerpo mínimo");
        assert_eq!(body.reason, "Ya no lo necesitan");

        assert!(
            serde_json::from_str::<CancelActivity>("{}").is_err(),
            "sin reason es un 400 de forma"
        );
        assert!(
            serde_json::from_str::<CancelActivity>(r#"{"motivo":"x"}"#).is_err(),
            "un campo desconocido no se ignora"
        );
    }

    #[test]
    fn task_summary_serializes_the_interaction_fields_it_has() {
        let mut interaction = task();
        interaction.kind = Kind::Interaction;
        interaction.activity_type = ActivityType::Call;
        interaction.due_at = None;
        interaction.occurred_at = Some(DateTime::from_millis(1_700_000_000_000));
        interaction.status = ActivityStatus::Done;
        interaction.outcome = Some(InteractionOutcome::Positive);

        let json = serde_json::to_value(ActivityDetail::build(&interaction, None, &[], &[]))
            .expect("ficha de interacción");
        assert_eq!(json["kind"], "interaction");
        assert_eq!(json["outcome"], "positive");
        assert_eq!(json["occurred_at"], "2023-11-14T22:13:20Z");
        assert!(json["due_at"].is_null());
    }
}
