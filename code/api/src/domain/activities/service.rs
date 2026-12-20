//! Servicio de `activities`: invariantes, transiciones y auditoría.
//!
//! Todas las reglas de MODELO_DATOS §5 se comprueban **aquí**, sobre el
//! documento resultante y no sobre el parche: un `PATCH` que deje una tarea sin
//! `due_at` o una interacción con `due_at` devuelve `422 rule_violation` y no
//! escribe nada. Las rutas (F4-02) y el MCP llaman a este servicio, así que
//! ninguno de los dos puede saltarse una invariante.
//!
//! Cada transición escribe un `event` append-only en la colección `events`
//! (MODELO_DATOS §9): `created`, `updated`, `completed`, `cancelled`,
//! `rescheduled` y `chained`. No existe transacción entre el documento y su
//! evento (Mongo standalone en desarrollo, sin replica set): primero se valida
//! todo, después se escribe el documento y por último el evento. Si el insert
//! del evento fallara, la respuesta sería un `500` y el hecho quedaría sin
//! rastro de auditoría, nunca al revés (un evento de algo que no pasó).

use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document, doc};

use crate::domain::companies::repo::CompanyRepo;
use crate::domain::contacts::repo::ContactRepo;
use crate::domain::contacts::routes::ensure_contactable;
use crate::error::AppError;

use super::dto::{
    ActivityFilters, ActivitySummary, CompleteActivity, CreateActivity, LinkInput, ListActivities,
    RescheduleActivity, UpdateActivity, action_for_status,
};
use super::model::{
    Activity, ActivityStatus, ActorKind, ENTITY_TYPE, Event, Kind, Link, actions, new_id,
};
use super::repo::{ActivityRepo, EventRepo, Page};
use super::{bad_request, not_found, rule_violation};

/// Servicio del agregado `activities`.
#[derive(Debug, Clone)]
pub struct ActivityService {
    repo: ActivityRepo,
    events: EventRepo,
    contacts: ContactRepo,
    companies: CompanyRepo,
}

impl ActivityService {
    /// Servicio sobre los repositorios ya construidos.
    pub fn new(
        repo: ActivityRepo,
        events: EventRepo,
        contacts: ContactRepo,
        companies: CompanyRepo,
    ) -> Self {
        Self {
            repo,
            events,
            contacts,
            companies,
        }
    }

    /// Servicio sobre una base de datos (atajo para rutas, CLI y MCP).
    pub fn from_db(db: &Database) -> Self {
        Self::new(
            ActivityRepo::new(db),
            EventRepo::new(db),
            ContactRepo::new(db),
            CompanyRepo::new(db),
        )
    }

    /// Repositorio de actividades, para consultas puntuales de otros agregados.
    pub fn repo(&self) -> &ActivityRepo {
        &self.repo
    }

    /// Repositorio de eventos (append-only).
    pub fn events(&self) -> &EventRepo {
        &self.events
    }

    // -----------------------------------------------------------------------
    // Lectura
    // -----------------------------------------------------------------------

    /// Actividad viva por `_id`; `404` si no existe o está archivada.
    pub async fn get(&self, id: &str) -> Result<Activity, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Actividad por `_id` aunque esté archivada (auditoría y restore).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Activity, AppError> {
        self.repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Eventos de una actividad, del más antiguo al más reciente.
    pub async fn events_for(&self, id: &str) -> Result<Vec<Event>, AppError> {
        self.events.list_for(ENTITY_TYPE, id).await
    }

    /// Listado con filtros, orden y cursor; devuelve filas de lista.
    pub async fn list(&self, query: &ListActivities) -> Result<Page<ActivitySummary>, AppError> {
        let page = self
            .repo
            .list(
                &query.filter,
                query.sort,
                query.cursor.as_ref(),
                query.limit,
            )
            .await?;

        Ok(Page {
            items: page
                .items
                .iter()
                .map(ActivitySummary::from_activity)
                .collect(),
            next_cursor: page.next_cursor,
            total: page.total,
        })
    }

    /// Atajo para las rutas: valida los filtros de la query y lista.
    pub async fn list_with_filters(
        &self,
        filters: ActivityFilters,
    ) -> Result<Page<ActivitySummary>, AppError> {
        self.list(&filters.into_query()?).await
    }

    // -----------------------------------------------------------------------
    // Escritura
    // -----------------------------------------------------------------------

    /// Crea una interacción o una tarea.
    ///
    /// El estado lo decide la naturaleza (`done` / `open`) salvo que el cliente
    /// pida `cancelled`, que sigue exigiendo motivo. Validar antes de insertar
    /// es lo que garantiza que un intento inválido no deje documento ni evento.
    pub async fn create(
        &self,
        input: CreateActivity,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let now = DateTime::now();
        let status = input.status.unwrap_or_else(|| default_status(input.kind));

        let activity = Activity {
            id: new_id(),
            kind: input.kind,
            activity_type: input.activity_type,
            title: required_text("title", &input.title)?,
            summary: input.summary.as_deref().and_then(text),
            outcome: input.outcome,
            occurred_at: parse_optional_iso("occurred_at", input.occurred_at.as_deref())?,
            due_at: parse_optional_iso("due_at", input.due_at.as_deref())?,
            status,
            priority: input.priority.unwrap_or_default(),
            company_id: input.company_id.as_deref().and_then(text),
            contact_ids: normalize_ids(input.contact_ids.unwrap_or_default())?,
            deal_id: input.deal_id.as_deref().and_then(text),
            business_line_id: input.business_line_id.as_deref().and_then(text),
            owner_id: input.owner_id.as_deref().and_then(text),
            duration_min: input.duration_min,
            links: normalize_links(input.links.unwrap_or_default())?,
            remind_at: parse_optional_iso("remind_at", input.remind_at.as_deref())?,
            rescheduled_count: 0,
            previous_due_at: None,
            completed_at: None,
            completion_outcome: input.completion_outcome.as_deref().and_then(text),
            cancellation_reason: input.cancellation_reason.as_deref().and_then(text),
            external_ids: normalize_external_ids(input.external_ids.unwrap_or_default()),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        self.validate(&activity)?;
        // `do_not_contact` bloquea **iniciar** una acción nueva (`kind=task`),
        // que es lo que dice PRD P3. No bloquea registrar una interacción ya
        // ocurrida: negarse a guardar una llamada que ya se hizo no protege a
        // nadie y deja el histórico mintiendo.
        let gate = activity.kind == Kind::Task;
        self.ensure_references(activity.company_id.as_deref(), &activity.contact_ids, gate)
            .await?;

        self.repo.insert(&activity).await?;

        self.record(
            &activity.id,
            Transition {
                action: actions::CREATED,
                from: None,
                to: Some(activity.status.as_str().to_owned()),
                meta: Some(doc! { "kind": activity.kind.as_str() }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(activity)
    }

    /// Aplica un `PATCH` parcial y revalida el documento **resultante**.
    ///
    /// Un parche puede ser inocente (`title`) o romper una invariante
    /// (`due_at: null` en una tarea abierta); por eso se construye el documento
    /// completo, se valida y solo entonces se escribe.
    pub async fn update(
        &self,
        id: &str,
        patch: UpdateActivity,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.get(id).await?;
        let now = DateTime::now();
        let mut next = apply_patch(&current, &patch)?;
        settle_status(&current, &mut next, now);

        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());

        self.validate(&next)?;
        // Solo se revalidan las referencias que el parche toca: archivar una
        // empresa no debe impedir corregir el título de una actividad histórica.
        if patch.company_id.is_some() || patch.contact_ids.is_some() {
            self.ensure_references(next.company_id.as_deref(), &next.contact_ids, false)
                .await?;
        }

        let changed = changed_fields(&current, &next);
        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        let (action, from, to) = if current.status == updated.status {
            (actions::UPDATED, None, None)
        } else {
            (
                action_for_status(current.status, updated.status),
                Some(current.status.as_str().to_owned()),
                Some(updated.status.as_str().to_owned()),
            )
        };
        let meta = doc! {
            "fields": Bson::Array(
                changed
                    .iter()
                    .map(|field| Bson::String((*field).to_owned()))
                    .collect(),
            ),
        };

        self.record(
            id,
            Transition {
                action,
                from,
                to,
                meta: Some(meta),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(updated)
    }

    /// Completa una tarea abierta: fija `completed_at` y `completion_outcome`.
    ///
    /// Si el cuerpo trae `next_action`, la nueva tarea se crea **antes** de
    /// tocar la actual: así un `next_action` inválido (o un contacto en
    /// `do_not_contact`) devuelve error sin dejar la tarea original completada.
    pub async fn complete(
        &self,
        id: &str,
        input: CompleteActivity,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let current = self.get(id).await?;
        if !current.is_task() {
            return Err(rule_violation(
                "solo una tarea puede completarse: una interacción ya ocurrió y nace done",
            ));
        }
        if current.status != ActivityStatus::Open {
            return Err(rule_violation(format!(
                "solo una acción abierta puede completarse (status={})",
                current.status
            )));
        }

        let now = DateTime::now();
        let mut next = current.clone();
        next.status = ActivityStatus::Done;
        next.completed_at = Some(now);
        next.completion_outcome = input.outcome.as_deref().and_then(text);
        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());
        self.validate(&next)?;

        let chained = match input.next_action {
            Some(next_action) => Some(
                self.create(chained_input(&current, next_action), actor, actor_kind)
                    .await?,
            ),
            None => None,
        };

        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        self.record(
            id,
            Transition {
                action: actions::COMPLETED,
                from: Some(ActivityStatus::Open.as_str().to_owned()),
                to: Some(ActivityStatus::Done.as_str().to_owned()),
                meta: Some(doc! { "outcome": optional_bson(updated.completion_outcome.clone()) }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        if let Some(chained) = chained {
            self.record(
                id,
                Transition {
                    action: actions::CHAINED,
                    from: Some(updated.id.clone()),
                    to: Some(chained.id.clone()),
                    meta: Some(doc! { "title": chained.title }),
                },
                actor,
                actor_kind,
                now,
            )
            .await?;
        }

        Ok(updated)
    }

    /// Mueve `due_at` de una tarea abierta.
    ///
    /// Guarda la fecha anterior en `previous_due_at` (una entrada, no histórico)
    /// y suma uno a `rescheduled_count`. Una tarea que no está abierta no se
    /// reprograma: si ya se hizo o se canceló, el cambio sería una mentira.
    pub async fn reschedule(
        &self,
        id: &str,
        input: RescheduleActivity,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let current = self.get(id).await?;
        if !current.is_task() {
            return Err(rule_violation(
                "solo una tarea puede reprogramarse: una interacción ya ocurrió",
            ));
        }
        if current.status != ActivityStatus::Open {
            return Err(rule_violation(format!(
                "solo una acción abierta puede reprogramarse (status={})",
                current.status
            )));
        }

        let due_at = parse_iso("due_at", &input.due_at)?;
        let now = DateTime::now();
        let previous = current.due_at;

        let mut next = current.clone();
        next.previous_due_at = previous;
        next.due_at = Some(due_at);
        next.rescheduled_count = current.rescheduled_count.saturating_add(1);
        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());
        self.validate(&next)?;

        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        self.record(
            id,
            Transition {
                action: actions::RESCHEDULED,
                from: previous.map(iso),
                to: Some(iso(due_at)),
                meta: Some(doc! { "reason": optional_bson(text_of(&input.reason)) }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(updated)
    }

    /// Cancela una actividad con motivo obligatorio.
    pub async fn cancel(
        &self,
        id: &str,
        reason: &str,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let current = self.get(id).await?;
        if current.status == ActivityStatus::Cancelled {
            return Err(rule_violation("la actividad ya está cancelada"));
        }
        let reason = required_text("cancellation_reason", reason)
            .map_err(|_| rule_violation("status=cancelled exige cancellation_reason no vacío"))?;

        let now = DateTime::now();
        let mut next = current.clone();
        next.status = ActivityStatus::Cancelled;
        next.cancellation_reason = Some(reason.clone());
        next.completed_at = None;
        next.completion_outcome = None;
        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());
        self.validate(&next)?;

        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        self.record(
            id,
            Transition {
                action: actions::CANCELLED,
                from: Some(current.status.as_str().to_owned()),
                to: Some(ActivityStatus::Cancelled.as_str().to_owned()),
                meta: Some(doc! { "reason": reason }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(updated)
    }

    /// Archiva (soft delete). Nunca borra físicamente.
    pub async fn delete(
        &self,
        id: &str,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let now = DateTime::now();
        let archived = self
            .repo
            .soft_delete(id, actor_id(actor).as_deref(), now)
            .await?
            .ok_or_else(|| not_found(id))?;

        self.record(
            id,
            Transition {
                action: actions::UPDATED,
                from: None,
                to: None,
                meta: Some(doc! { "deleted": true }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(archived)
    }

    /// Restaura una actividad archivada.
    pub async fn restore(
        &self,
        id: &str,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Activity, AppError> {
        let archived = self
            .repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))?;
        if archived.deleted_at.is_none() {
            return Err(not_found(id));
        }

        let now = DateTime::now();
        let restored = self
            .repo
            .restore(id, actor_id(actor).as_deref(), now)
            .await?
            .ok_or_else(|| not_found(id))?;

        self.record(
            id,
            Transition {
                action: actions::UPDATED,
                from: None,
                to: None,
                meta: Some(doc! { "restored": true }),
            },
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(restored)
    }

    // -----------------------------------------------------------------------
    // Invariantes y referencias
    // -----------------------------------------------------------------------

    /// Invariantes de MODELO_DATOS §5 sobre el documento completo.
    ///
    /// Es síncrona a propósito: no depende de Mongo, así que se puede aplicar
    /// antes de cualquier escritura (y también a un documento leído de la BD
    /// para detectar residuos de una importación).
    pub fn validate(&self, activity: &Activity) -> Result<(), AppError> {
        if text(&activity.title).is_none() {
            return Err(bad_request(
                "validation_failed",
                "title no puede estar vacío",
            ));
        }

        match activity.kind {
            Kind::Interaction => {
                if activity.occurred_at.is_none() {
                    return Err(rule_violation(
                        "kind=interaction exige occurred_at: una interacción ya ocurrió",
                    ));
                }
                if activity.due_at.is_some() {
                    return Err(rule_violation(
                        "kind=interaction no admite due_at: no es una acción pendiente",
                    ));
                }
                if activity.status != ActivityStatus::Done {
                    return Err(rule_violation(format!(
                        "kind=interaction nace y permanece en status=done (llegó {})",
                        activity.status
                    )));
                }
            }
            Kind::Task => {
                if activity.due_at.is_none() {
                    return Err(rule_violation(
                        "kind=task exige due_at: una acción pendiente necesita fecha límite",
                    ));
                }
                if activity.occurred_at.is_some() {
                    return Err(rule_violation(
                        "kind=task no admite occurred_at: todavía no ha ocurrido",
                    ));
                }
            }
        }

        if activity.status == ActivityStatus::Cancelled
            && activity
                .cancellation_reason
                .as_deref()
                .and_then(text)
                .is_none()
        {
            return Err(rule_violation(
                "status=cancelled exige cancellation_reason no vacío",
            ));
        }

        if let Some(duration) = activity.duration_min
            && duration < 0
        {
            return Err(bad_request(
                "validation_failed",
                "duration_min no puede ser negativo",
            ));
        }

        for link in &activity.links {
            if text(&link.label).is_none() || text(&link.url).is_none() {
                return Err(bad_request(
                    "validation_failed",
                    "cada link necesita label y url no vacíos",
                ));
            }
        }

        Ok(())
    }

    /// Comprueba que la empresa y los contactos citados existen y no están
    /// borrados.
    ///
    /// Se devuelve `422 rule_violation` (no `404`): desde el punto de vista del
    /// cliente el recurso pedido es la actividad, y lo que falla es una
    /// referencia del documento que intenta guardar. Con `gate` se aplica además
    /// la puerta `403 do_not_contact` del dominio de contactos, solo al crear.
    async fn ensure_references(
        &self,
        company_id: Option<&str>,
        contact_ids: &[String],
        gate: bool,
    ) -> Result<(), AppError> {
        if let Some(id) = company_id
            && self.companies.get(id).await?.is_none()
        {
            return Err(rule_violation(format!(
                "company_id inexistente o archivado: {id}"
            )));
        }

        for id in contact_ids {
            let Some(contact) = self.contacts.get(id).await? else {
                return Err(rule_violation(format!(
                    "contact_ids incluye un contacto inexistente o archivado: {id}"
                )));
            };
            if gate {
                ensure_contactable(&contact)?;
            }
        }

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Auditoría
    // -----------------------------------------------------------------------

    /// Escribe un evento append-only de esta actividad.
    async fn record(
        &self,
        entity_id: &str,
        transition: Transition<'_>,
        actor: &str,
        actor_kind: ActorKind,
        at: DateTime,
    ) -> Result<(), AppError> {
        let mut event = Event::new(
            ENTITY_TYPE,
            entity_id,
            transition.action,
            actor_id(actor),
            actor_kind,
            at,
        )
        .with_transition(transition.from, transition.to);
        if let Some(meta) = transition.meta {
            event = event.with_meta(meta);
        }
        self.events.append(&event).await
    }
}

/// Una transición tal y como se escribe en `events`.
struct Transition<'a> {
    action: &'a str,
    from: Option<String>,
    to: Option<String>,
    meta: Option<Document>,
}

// ---------------------------------------------------------------------------
// Construcción del documento
// ---------------------------------------------------------------------------

/// Estado con el que nace una actividad de cada naturaleza.
fn default_status(kind: Kind) -> ActivityStatus {
    match kind {
        Kind::Interaction => ActivityStatus::Done,
        Kind::Task => ActivityStatus::Open,
    }
}

/// Aplica el parche sobre una copia del documento, normalizando cada campo.
fn apply_patch(current: &Activity, patch: &UpdateActivity) -> Result<Activity, AppError> {
    let mut next = current.clone();

    if let Some(activity_type) = patch.activity_type {
        next.activity_type = activity_type;
    }
    if let Some(title) = &patch.title {
        next.title = title.trim().to_owned();
    }
    if let Some(value) = &patch.summary {
        next.summary = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.outcome {
        next.outcome = *value;
    }
    apply_date(&mut next.occurred_at, &patch.occurred_at, "occurred_at")?;
    apply_date(&mut next.due_at, &patch.due_at, "due_at")?;
    if let Some(status) = patch.status {
        next.status = status;
    }
    if let Some(priority) = patch.priority {
        next.priority = priority;
    }
    if let Some(value) = &patch.company_id {
        next.company_id = value.as_deref().and_then(text);
    }
    if let Some(ids) = &patch.contact_ids {
        next.contact_ids = normalize_ids(ids.clone())?;
    }
    if let Some(value) = &patch.deal_id {
        next.deal_id = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.business_line_id {
        next.business_line_id = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.owner_id {
        next.owner_id = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.duration_min {
        next.duration_min = *value;
    }
    if let Some(links) = &patch.links {
        next.links = normalize_links(links.clone())?;
    }
    apply_date(&mut next.remind_at, &patch.remind_at, "remind_at")?;
    if let Some(value) = &patch.completion_outcome {
        next.completion_outcome = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.cancellation_reason {
        next.cancellation_reason = value.as_deref().and_then(text);
    }
    if let Some(map) = &patch.external_ids {
        next.external_ids = normalize_external_ids(map.clone());
    }

    Ok(next)
}

/// Mantiene coherentes los campos derivados del estado (`completed_at`,
/// `completion_outcome`, `cancellation_reason`) cuando el parche lo cambia.
fn settle_status(current: &Activity, next: &mut Activity, now: DateTime) {
    match next.status {
        ActivityStatus::Open => {
            next.completed_at = None;
            next.completion_outcome = None;
            next.cancellation_reason = None;
        }
        ActivityStatus::Done => {
            next.cancellation_reason = None;
            if current.status != ActivityStatus::Done && next.completed_at.is_none() {
                next.completed_at = Some(now);
            }
        }
        ActivityStatus::Cancelled => {
            next.completed_at = None;
            next.completion_outcome = None;
        }
    }
}

/// Campos editables que el `$set` reescribe.
///
/// Se escribe el documento entero (no solo las claves del parche) porque el
/// servicio ya tiene el resultado validado en memoria: así el `$set` y lo
/// validado no pueden divergir.
fn mutable_fields(activity: &Activity) -> Document {
    doc! {
        "type": activity.activity_type.as_str(),
        "title": &activity.title,
        "summary": optional_bson(activity.summary.clone()),
        "outcome": activity
            .outcome
            .map(|outcome| Bson::String(outcome.as_str().to_owned()))
            .unwrap_or(Bson::Null),
        "occurred_at": optional_date(activity.occurred_at),
        "due_at": optional_date(activity.due_at),
        "status": activity.status.as_str(),
        "priority": activity.priority.as_str(),
        "company_id": optional_bson(activity.company_id.clone()),
        "contact_ids": Bson::Array(
            activity
                .contact_ids
                .iter()
                .map(|id| Bson::String(id.clone()))
                .collect(),
        ),
        "deal_id": optional_bson(activity.deal_id.clone()),
        "business_line_id": optional_bson(activity.business_line_id.clone()),
        "owner_id": optional_bson(activity.owner_id.clone()),
        "duration_min": activity.duration_min.map(Bson::Int32).unwrap_or(Bson::Null),
        "links": Bson::Array(
            activity
                .links
                .iter()
                .map(|link| Bson::Document(doc! { "label": &link.label, "url": &link.url }))
                .collect(),
        ),
        "remind_at": optional_date(activity.remind_at),
        "rescheduled_count": i64::from(activity.rescheduled_count),
        "previous_due_at": optional_date(activity.previous_due_at),
        "completed_at": optional_date(activity.completed_at),
        "completion_outcome": optional_bson(activity.completion_outcome.clone()),
        "cancellation_reason": optional_bson(activity.cancellation_reason.clone()),
        "external_ids": Bson::Document(
            activity
                .external_ids
                .iter()
                .fold(Document::new(), |mut document, (key, value)| {
                    document.insert(key, value);
                    document
                }),
        ),
        "updated_at": Bson::DateTime(activity.updated_at),
        "updated_by": optional_bson(activity.updated_by.clone()),
    }
}

/// Lista de campos que el parche cambió de verdad, para el `meta` del evento.
fn changed_fields(before: &Activity, after: &Activity) -> Vec<&'static str> {
    let mut fields = Vec::new();
    macro_rules! diff {
        ($field:ident, $name:literal) => {
            if before.$field != after.$field {
                fields.push($name);
            }
        };
    }
    diff!(activity_type, "type");
    diff!(title, "title");
    diff!(summary, "summary");
    diff!(outcome, "outcome");
    diff!(occurred_at, "occurred_at");
    diff!(due_at, "due_at");
    diff!(status, "status");
    diff!(priority, "priority");
    diff!(company_id, "company_id");
    diff!(contact_ids, "contact_ids");
    diff!(deal_id, "deal_id");
    diff!(business_line_id, "business_line_id");
    diff!(owner_id, "owner_id");
    diff!(duration_min, "duration_min");
    diff!(links, "links");
    diff!(remind_at, "remind_at");
    diff!(completion_outcome, "completion_outcome");
    diff!(cancellation_reason, "cancellation_reason");
    diff!(external_ids, "external_ids");
    fields
}

/// Cuerpo de creación de la tarea encadenada, heredando el contexto de la padre.
fn chained_input(parent: &Activity, next: super::dto::NextAction) -> CreateActivity {
    CreateActivity {
        kind: Kind::Task,
        activity_type: next.activity_type,
        title: next.title,
        summary: next.summary,
        due_at: Some(next.due_at),
        priority: next.priority,
        company_id: parent.company_id.clone(),
        contact_ids: Some(parent.contact_ids.clone()),
        deal_id: parent.deal_id.clone(),
        business_line_id: parent.business_line_id.clone(),
        owner_id: next.owner_id.or_else(|| parent.owner_id.clone()),
        remind_at: next.remind_at,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Normalización y ayudantes
// ---------------------------------------------------------------------------

/// Texto recortado y con espacios colapsados; `None` si queda vacío.
fn text(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

/// Campo obligatorio que además no puede quedar vacío.
fn required_text(field: &str, raw: &str) -> Result<String, AppError> {
    text(raw)
        .ok_or_else(|| bad_request("validation_failed", format!("{field} no puede estar vacío")))
}

fn parse_iso(field: &str, raw: &str) -> Result<DateTime, AppError> {
    DateTime::parse_rfc3339_str(raw.trim()).map_err(|err| {
        bad_request(
            "validation_failed",
            format!("{field} inválido: «{raw}» ({err}); se espera ISO-8601 UTC"),
        )
    })
}

fn parse_optional_iso(field: &str, raw: Option<&str>) -> Result<Option<DateTime>, AppError> {
    match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        Some(raw) => parse_iso(field, raw).map(Some),
        None => Ok(None),
    }
}

fn apply_date(
    target: &mut Option<DateTime>,
    patch: &Option<Option<String>>,
    field: &str,
) -> Result<(), AppError> {
    if let Some(value) = patch {
        *target = parse_optional_iso(field, value.as_deref())?;
    }
    Ok(())
}

/// Ids de contacto: sin vacíos y sin duplicados, conservando el orden.
fn normalize_ids(raw: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut ids: Vec<String> = Vec::new();
    for id in raw {
        let id = id.trim();
        if id.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "contact_ids no admite ids vacíos",
            ));
        }
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

fn normalize_links(raw: Vec<LinkInput>) -> Result<Vec<Link>, AppError> {
    raw.into_iter()
        .map(|link| {
            Ok(Link {
                label: required_text("links[].label", &link.label)?,
                url: required_text("links[].url", &link.url)?,
            })
        })
        .collect()
}

fn normalize_external_ids(
    raw: std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    raw.into_iter()
        .filter_map(|(key, value)| {
            let key = key.trim().to_owned();
            if key.is_empty() {
                None
            } else {
                Some((key, value.trim().to_owned()))
            }
        })
        .collect()
}

/// Autoría: `None` cuando no hay usuario (jobs de sistema sin actor).
fn actor_id(actor: &str) -> Option<String> {
    let actor = actor.trim();
    if actor.is_empty() {
        None
    } else {
        Some(actor.to_owned())
    }
}

fn text_of(value: &Option<String>) -> Option<String> {
    value.as_deref().and_then(text)
}

fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

fn optional_bson(value: Option<String>) -> Bson {
    value.map(Bson::String).unwrap_or(Bson::Null)
}

fn optional_date(value: Option<DateTime>) -> Bson {
    value.map(Bson::DateTime).unwrap_or(Bson::Null)
}
