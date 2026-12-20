//! Servicio de `deals`: invariantes, cierre y auditoría.
//!
//! Todas las reglas de MODELO_DATOS §4 se comprueban **aquí**, sobre el
//! documento resultante: `won`/`lost` fijan `closed_at`, reabrir lo limpia,
//! `lost` exige motivo y la probabilidad siempre está en 0–100. Las rutas y el
//! futuro MCP llaman a este servicio, así que ninguno puede saltarse una regla.
//!
//! Cada transición escribe un `event` append-only en `events`
//! (MODELO_DATOS §9) con `entity_type="deal"`: `created`, `updated` y
//! `stage_changed` con `from`/`to`. Igual que en `activities`, no hay
//! transacción entre el documento y su evento (Mongo standalone en desarrollo):
//! primero se valida todo, después se escribe el documento y por último el
//! evento, de modo que nunca existe un evento de algo que no pasó.

use std::collections::HashMap;

use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Decimal128, Document, doc};

use crate::domain::activities::{
    ActivityFilters, ActivityService, ActivitySummary, ActorKind, Event, EventRepo,
};
use crate::domain::business_lines::BusinessLineRepo;
use crate::domain::companies::CompanyRepo;
use crate::domain::contacts::ContactRepo;
use crate::error::AppError;

use super::dto::{CloseDeal, CreateDeal, DealFilters, ListDeals, UpdateDeal};
use super::model::{Deal, ENTITY_TYPE, Stage, actions, new_id};
use super::repo::{DealRepo, Page};
use super::{bad_request, not_found, rule_violation};

/// Servicio del agregado `deals`.
#[derive(Debug, Clone)]
pub struct DealService {
    db: Database,
    repo: DealRepo,
    events: EventRepo,
    companies: CompanyRepo,
    lines: BusinessLineRepo,
    contacts: ContactRepo,
}

impl DealService {
    /// Servicio sobre los repositorios ya construidos.
    ///
    /// La base de datos se guarda porque el listado de actividades del detalle
    /// vive en otro agregado y se resuelve con su propio servicio.
    pub fn new(
        db: &Database,
        repo: DealRepo,
        events: EventRepo,
        companies: CompanyRepo,
        lines: BusinessLineRepo,
        contacts: ContactRepo,
    ) -> Self {
        Self {
            db: db.clone(),
            repo,
            events,
            companies,
            lines,
            contacts,
        }
    }

    /// Servicio sobre una base de datos (atajo para rutas, CLI y MCP).
    pub fn from_db(db: &Database) -> Self {
        Self::new(
            db,
            DealRepo::new(db),
            EventRepo::new(db),
            CompanyRepo::new(db),
            BusinessLineRepo::new(db),
            ContactRepo::new(db),
        )
    }

    /// Repositorio de oportunidades, para consultas puntuales.
    pub fn repo(&self) -> &DealRepo {
        &self.repo
    }

    /// Repositorio de eventos (append-only).
    pub fn events(&self) -> &EventRepo {
        &self.events
    }

    // -----------------------------------------------------------------------
    // Lectura
    // -----------------------------------------------------------------------

    /// Oportunidad viva por `_id`; `404` si no existe o está archivada.
    pub async fn get(&self, id: &str) -> Result<Deal, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Listado con filtros, orden y cursor. Devuelve documentos: la capa HTTP
    /// los enriquece con empresa, línea y próxima acción antes de serializar.
    pub async fn list(&self, query: &ListDeals) -> Result<Page<Deal>, AppError> {
        self.repo
            .list(
                &query.filter,
                query.sort,
                query.cursor.as_ref(),
                query.limit,
            )
            .await
    }

    /// Atajo para las rutas: valida los filtros de la query y lista.
    pub async fn list_with_filters(&self, filters: DealFilters) -> Result<Page<Deal>, AppError> {
        self.list(&filters.into_query()?).await
    }

    /// Actividades ligadas a la oportunidad (`deal_id`), de la más reciente a
    /// la más antigua. Las archivadas no se resucitan.
    pub async fn activities_for(&self, id: &str) -> Result<Vec<ActivitySummary>, AppError> {
        let page = ActivityService::from_db(&self.db)
            .list_with_filters(ActivityFilters {
                deal_id: Some(id.to_owned()),
                ..Default::default()
            })
            .await?;
        Ok(page.items)
    }

    /// Historial de etapas: solo los eventos `stage_changed`, del más antiguo
    /// al más reciente.
    pub async fn stage_history(&self, id: &str) -> Result<Vec<Event>, AppError> {
        let events = self.events.list_for(ENTITY_TYPE, id).await?;
        Ok(events
            .into_iter()
            .filter(|event| event.action == actions::STAGE_CHANGED)
            .collect())
    }

    // -----------------------------------------------------------------------
    // Escritura
    // -----------------------------------------------------------------------

    /// Crea una oportunidad.
    ///
    /// La etapa inicial y la probabilidad tienen valores por defecto; una
    /// oportunidad que nace `lost` exige motivo y nace cerrada.
    pub async fn create(
        &self,
        input: CreateDeal,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Deal, AppError> {
        self.create_with_external_ids(input, HashMap::new(), actor, actor_kind)
            .await
    }

    /// Crea una oportunidad firmando su procedencia externa.
    ///
    /// Es la misma alta que [`Self::create`] (mismas invariantes y mismo
    /// evento), pero guarda `external_ids` para que el importador pueda
    /// deduplicar por `external_ids.twenty`. Un alta manual nunca lo usa.
    pub async fn create_with_external_ids(
        &self,
        input: CreateDeal,
        external_ids: HashMap<String, String>,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Deal, AppError> {
        let now = DateTime::now();
        let stage = input.stage.unwrap_or_default();
        let probability = input.probability.unwrap_or_else(|| stage.probability());

        let deal = Deal {
            id: new_id(),
            title: required_text("title", &input.title)?,
            company_id: required_text("company_id", &input.company_id)?,
            business_line_id: required_text("business_line_id", &input.business_line_id)?,
            stage,
            value: optional_amount(input.value.as_deref())?,
            currency: normalize_currency(input.currency.as_deref())?,
            probability,
            expected_close_date: optional_date_text(input.expected_close_date.as_deref())?,
            owner_id: input.owner_id.as_deref().and_then(text),
            primary_contact_id: input.primary_contact_id.as_deref().and_then(text),
            source: input.source.as_deref().and_then(text),
            external_ids,
            lost_reason: input.lost_reason.as_deref().and_then(text),
            closed_at: stage.is_closed().then_some(now),
            notes: input.notes.as_deref().and_then(text),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        self.validate(&deal)?;
        self.ensure_company(&deal.company_id).await?;
        self.ensure_line(&deal.business_line_id).await?;
        if let Some(contact_id) = deal.primary_contact_id.as_deref() {
            self.ensure_contact(contact_id, &deal.company_id).await?;
        }

        self.repo.insert(&deal).await?;

        self.record(
            &deal.id,
            actions::CREATED,
            None,
            Some(deal.stage.as_str().to_owned()),
            Some(doc! { "title": &deal.title }),
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(deal)
    }

    /// Aplica un `PATCH` parcial y revalida el documento **resultante**.
    ///
    /// Mover la etapa escribe `stage_changed` con `from`/`to`; el resto de
    /// cambios escriben `updated` con la lista de campos. `closed_at`,
    /// `lost_reason` y `probability` se ajustan según la etapa.
    pub async fn update(
        &self,
        id: &str,
        patch: UpdateDeal,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Deal, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.get(id).await?;
        let now = DateTime::now();
        let mut next = apply_patch(&current, &patch)?;
        settle_stage(&current, &mut next, now, patch.probability);

        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());

        self.validate(&next)?;
        self.ensure_patch_references(&current, &next).await?;

        let changed = changed_fields(&current, &next);
        let stage_changed = current.stage != next.stage;
        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        let (action, from, to) = if stage_changed {
            (
                actions::STAGE_CHANGED,
                Some(current.stage.as_str().to_owned()),
                Some(next.stage.as_str().to_owned()),
            )
        } else {
            (actions::UPDATED, None, None)
        };

        let mut meta = doc! {
            "fields": Bson::Array(
                changed
                    .iter()
                    .map(|field| Bson::String((*field).to_owned()))
                    .collect(),
            ),
        };
        if let Some(note) = patch.note.as_deref().and_then(text) {
            meta.insert("note", note);
        }

        self.record(id, action, from, to, Some(meta), actor, actor_kind, now)
            .await?;

        Ok(updated)
    }

    /// Cierra la oportunidad como `won` o `lost`.
    ///
    /// `lost` exige motivo (en el cuerpo o el que ya tuviera) y una
    /// oportunidad ya cerrada no se vuelve a cerrar: se reabre con un `PATCH`
    /// de etapa, que limpia `closed_at`.
    pub async fn close(
        &self,
        id: &str,
        input: CloseDeal,
        actor: &str,
        actor_kind: ActorKind,
    ) -> Result<Deal, AppError> {
        let current = self.get(id).await?;
        if current.is_closed() {
            return Err(rule_violation(format!(
                "la oportunidad ya está cerrada (stage={}); reábrela con un PATCH de etapa",
                current.stage
            )));
        }

        let target = input.result.stage();
        let reason = input
            .lost_reason
            .as_deref()
            .and_then(text)
            .or_else(|| current.lost_reason.clone());

        let now = DateTime::now();
        let mut next = current.clone();
        next.stage = target;
        next.closed_at = Some(now);
        next.probability = target.probability();
        next.lost_reason = if target == Stage::Lost { reason } else { None };
        next.updated_at = now;
        next.updated_by = actor_id(actor).or_else(|| current.updated_by.clone());

        self.validate(&next)?;

        let updated = self
            .repo
            .update(id, doc! { "$set": mutable_fields(&next) })
            .await?
            .ok_or_else(|| not_found(id))?;

        let mut meta = doc! { "result": target.as_str() };
        if let Some(reason) = next.lost_reason.as_deref() {
            meta.insert("lost_reason", reason);
        }

        self.record(
            id,
            actions::STAGE_CHANGED,
            Some(current.stage.as_str().to_owned()),
            Some(target.as_str().to_owned()),
            Some(meta),
            actor,
            actor_kind,
            now,
        )
        .await?;

        Ok(updated)
    }

    // -----------------------------------------------------------------------
    // Invariantes y referencias
    // -----------------------------------------------------------------------

    /// Invariantes de MODELO_DATOS §4 sobre el documento completo.
    ///
    /// Delega en [`validate_deal`], que no depende de Mongo y por eso se puede
    /// probar sin contenedor.
    pub fn validate(&self, deal: &Deal) -> Result<(), AppError> {
        validate_deal(deal)
    }
}

/// Invariantes de MODELO_DATOS §4 sobre el documento completo.
///
/// Es una función libre para poder ejercitarla sin Mongo: el servicio la
/// aplica antes de cualquier escritura y los tests la prueban directamente.
pub fn validate_deal(deal: &Deal) -> Result<(), AppError> {
    if text(&deal.title).is_none() {
        return Err(bad_request(
            "validation_failed",
            "title no puede estar vacío",
        ));
    }
    if text(&deal.company_id).is_none() {
        return Err(bad_request(
            "validation_failed",
            "company_id no puede estar vacío",
        ));
    }
    if text(&deal.business_line_id).is_none() {
        return Err(bad_request(
            "validation_failed",
            "business_line_id no puede estar vacío",
        ));
    }
    if !(0..=100).contains(&deal.probability) {
        return Err(bad_request(
            "validation_failed",
            "probability debe estar entre 0 y 100",
        ));
    }
    if !is_currency(&deal.currency) {
        return Err(bad_request(
            "validation_failed",
            format!(
                "currency inválida: «{}»; se espera un código ISO-4217 de tres letras",
                deal.currency
            ),
        ));
    }
    if let Some(date) = &deal.expected_close_date
        && !is_date(date)
    {
        return Err(bad_request(
            "validation_failed",
            format!("expected_close_date inválida: «{date}»; se espera YYYY-MM-DD"),
        ));
    }

    if deal.stage == Stage::Lost && deal.lost_reason.as_deref().and_then(text).is_none() {
        return Err(rule_violation(
            "stage=lost exige lost_reason: una oportunidad perdida necesita motivo",
        ));
    }

    match (deal.stage.is_closed(), deal.closed_at) {
        (true, None) => {
            return Err(rule_violation(
                "stage=won/lost exige closed_at: el cierre lo fija el servidor",
            ));
        }
        (false, Some(_)) => {
            return Err(rule_violation(
                "una oportunidad abierta no puede tener closed_at: reabrir la limpia",
            ));
        }
        _ => {}
    }

    Ok(())
}

impl DealService {
    /// La empresa debe existir y no estar archivada.
    async fn ensure_company(&self, id: &str) -> Result<(), AppError> {
        if self.companies.get(id).await?.is_none() {
            return Err(rule_violation(format!(
                "company_id inexistente o archivado: {id}"
            )));
        }
        Ok(())
    }

    /// La línea de negocio debe existir, no estar archivada y seguir activa:
    /// una línea desactivada no recibe oportunidades nuevas (PRD D1).
    async fn ensure_line(&self, id: &str) -> Result<(), AppError> {
        let Some(line) = self.lines.get(id).await? else {
            return Err(rule_violation(format!(
                "business_line_id inexistente o archivado: {id}"
            )));
        };
        if !line.active {
            return Err(rule_violation(format!(
                "la línea de negocio «{}» está desactivada: no admite oportunidades nuevas",
                line.name
            )));
        }
        Ok(())
    }

    /// El contacto principal debe existir y, si declara empresa, ser la misma
    /// que la de la oportunidad: un `primary_contact_id` de otra cuenta es un
    /// error de datos, no una decisión comercial.
    async fn ensure_contact(&self, contact_id: &str, company_id: &str) -> Result<(), AppError> {
        let Some(contact) = self.contacts.get(contact_id).await? else {
            return Err(rule_violation(format!(
                "primary_contact_id inexistente o archivado: {contact_id}"
            )));
        };
        if let Some(contact_company) = contact.company_id.as_deref()
            && contact_company != company_id
        {
            return Err(rule_violation(format!(
                "primary_contact_id {contact_id} pertenece a otra empresa ({contact_company})"
            )));
        }
        Ok(())
    }

    /// Revalida solo las referencias que el parche toca: archivar una empresa
    /// no debe impedir corregir las notas de una oportunidad histórica.
    async fn ensure_patch_references(&self, current: &Deal, next: &Deal) -> Result<(), AppError> {
        if current.company_id != next.company_id {
            self.ensure_company(&next.company_id).await?;
        }
        if current.business_line_id != next.business_line_id {
            self.ensure_line(&next.business_line_id).await?;
        }
        if current.primary_contact_id != next.primary_contact_id
            && let Some(contact_id) = next.primary_contact_id.as_deref()
        {
            self.ensure_contact(contact_id, &next.company_id).await?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Auditoría
    // -----------------------------------------------------------------------

    /// Escribe un evento append-only de esta oportunidad.
    #[allow(clippy::too_many_arguments)]
    async fn record(
        &self,
        entity_id: &str,
        action: &str,
        from: Option<String>,
        to: Option<String>,
        meta: Option<Document>,
        actor: &str,
        actor_kind: ActorKind,
        at: DateTime,
    ) -> Result<(), AppError> {
        let mut event = Event::new(
            ENTITY_TYPE,
            entity_id,
            action,
            actor_id(actor),
            actor_kind,
            at,
        )
        .with_transition(from, to);
        if let Some(meta) = meta {
            event = event.with_meta(meta);
        }
        self.events.append(&event).await
    }
}

// ---------------------------------------------------------------------------
// Construcción del documento
// ---------------------------------------------------------------------------

/// Aplica el parche sobre una copia del documento, normalizando cada campo.
fn apply_patch(current: &Deal, patch: &UpdateDeal) -> Result<Deal, AppError> {
    let mut next = current.clone();

    if let Some(title) = &patch.title {
        next.title = required_text("title", title)?;
    }
    if let Some(company_id) = &patch.company_id {
        next.company_id = required_text("company_id", company_id)?;
    }
    if let Some(business_line_id) = &patch.business_line_id {
        next.business_line_id = required_text("business_line_id", business_line_id)?;
    }
    if let Some(stage) = patch.stage {
        next.stage = stage;
    }
    if let Some(currency) = &patch.currency {
        next.currency = normalize_currency(Some(currency))?;
    }
    if let Some(probability) = patch.probability {
        next.probability = probability;
    }
    if let Some(value) = &patch.value {
        next.value = optional_amount(value.as_deref())?;
    }
    if let Some(date) = &patch.expected_close_date {
        next.expected_close_date = optional_date_text(date.as_deref())?;
    }
    if let Some(value) = &patch.owner_id {
        next.owner_id = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.primary_contact_id {
        next.primary_contact_id = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.source {
        next.source = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.lost_reason {
        next.lost_reason = value.as_deref().and_then(text);
    }
    if let Some(value) = &patch.notes {
        next.notes = value.as_deref().and_then(text);
    }

    Ok(next)
}

/// Mantiene coherentes `closed_at`, `lost_reason` y `probability` cuando la
/// etapa cambia.
///
/// - entrar en `won`/`lost` fija `closed_at` (si no estaba ya);
/// - reabrir (`won`/`lost` → etapa abierta) limpia `closed_at`;
/// - salir de `lost` limpia `lost_reason`;
/// - la probabilidad adopta la sugerencia de la etapa nueva **solo** si el
///   cuerpo no trae una explícita: el arrastre del tablero no debe dejar un
///   `won` al 40 %.
fn settle_stage(current: &Deal, next: &mut Deal, now: DateTime, probability: Option<i32>) {
    if current.stage == next.stage {
        return;
    }

    if next.stage.is_closed() {
        if next.closed_at.is_none() {
            next.closed_at = Some(now);
        }
    } else {
        next.closed_at = None;
    }

    if next.stage != Stage::Lost {
        next.lost_reason = None;
    }

    if probability.is_none() {
        next.probability = next.stage.probability();
    }
}

/// Campos editables que el `$set` reescribe.
fn mutable_fields(deal: &Deal) -> Document {
    doc! {
        "title": &deal.title,
        "company_id": &deal.company_id,
        "business_line_id": &deal.business_line_id,
        "stage": deal.stage.as_str(),
        "value": optional_decimal(deal.value),
        "currency": &deal.currency,
        "probability": i64::from(deal.probability),
        "expected_close_date": optional_bson(deal.expected_close_date.clone()),
        "owner_id": optional_bson(deal.owner_id.clone()),
        "primary_contact_id": optional_bson(deal.primary_contact_id.clone()),
        "source": optional_bson(deal.source.clone()),
        "lost_reason": optional_bson(deal.lost_reason.clone()),
        "closed_at": optional_date(deal.closed_at),
        "notes": optional_bson(deal.notes.clone()),
        "updated_at": Bson::DateTime(deal.updated_at),
        "updated_by": optional_bson(deal.updated_by.clone()),
    }
}

/// Lista de campos que el parche cambió de verdad, para el `meta` del evento.
fn changed_fields(before: &Deal, after: &Deal) -> Vec<&'static str> {
    let mut fields = Vec::new();
    macro_rules! diff {
        ($field:ident, $name:literal) => {
            if before.$field != after.$field {
                fields.push($name);
            }
        };
    }
    diff!(title, "title");
    diff!(company_id, "company_id");
    diff!(business_line_id, "business_line_id");
    diff!(stage, "stage");
    diff!(value, "value");
    diff!(currency, "currency");
    diff!(probability, "probability");
    diff!(expected_close_date, "expected_close_date");
    diff!(owner_id, "owner_id");
    diff!(primary_contact_id, "primary_contact_id");
    diff!(source, "source");
    diff!(lost_reason, "lost_reason");
    diff!(closed_at, "closed_at");
    diff!(notes, "notes");
    fields
}

// ---------------------------------------------------------------------------
// Normalización y ayudantes
// ---------------------------------------------------------------------------

/// Texto recortado con espacios colapsados; `None` si queda vacío.
fn text(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

fn required_text(field: &str, raw: &str) -> Result<String, AppError> {
    text(raw)
        .ok_or_else(|| bad_request("validation_failed", format!("{field} no puede estar vacío")))
}

/// Importe opcional: string decimal → `Decimal128`. Negativo o mal formado es
/// `400`; el valor cero sí es válido (una oportunidad aún sin cifra cerrada).
fn optional_amount(raw: Option<&str>) -> Result<Option<Decimal128>, AppError> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };

    if raw.starts_with('-') {
        return Err(bad_request(
            "validation_failed",
            "value no puede ser negativo",
        ));
    }

    let body = raw.strip_prefix('+').unwrap_or(raw);
    let shape_ok = !body.is_empty()
        && body.chars().all(|c| c.is_ascii_digit() || c == '.')
        && body.matches('.').count() <= 1
        && body.chars().any(|c| c.is_ascii_digit());

    if !shape_ok {
        return Err(bad_request(
            "validation_failed",
            format!("value inválido: «{raw}»; se espera un decimal como «14500.00»"),
        ));
    }

    raw.parse::<Decimal128>().map(Some).map_err(|err| {
        bad_request(
            "validation_failed",
            format!("value inválido: «{raw}» ({err})"),
        )
    })
}

/// Código ISO-4217: tres letras, normalizado a mayúsculas (`eur` → `EUR`).
fn normalize_currency(raw: Option<&str>) -> Result<String, AppError> {
    let currency = match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        Some(raw) => raw.to_ascii_uppercase(),
        None => super::model::DEFAULT_CURRENCY.to_owned(),
    };

    if !is_currency(&currency) {
        return Err(bad_request(
            "validation_failed",
            format!("currency inválida: «{currency}»; se espera un código ISO-4217 de tres letras"),
        ));
    }

    Ok(currency)
}

fn is_currency(value: &str) -> bool {
    value.len() == 3 && value.chars().all(|c| c.is_ascii_uppercase())
}

/// `YYYY-MM-DD` real (rechaza `2026-02-30` y `2026-1-1`).
fn is_date(value: &str) -> bool {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string() == value)
        .unwrap_or(false)
}

/// Fecha opcional normalizada a `YYYY-MM-DD`.
fn optional_date_text(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };

    if !is_date(raw) {
        return Err(bad_request(
            "validation_failed",
            format!("expected_close_date inválida: «{raw}»; se espera YYYY-MM-DD"),
        ));
    }

    Ok(Some(raw.to_owned()))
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

fn optional_bson(value: Option<String>) -> Bson {
    value.map(Bson::String).unwrap_or(Bson::Null)
}

fn optional_decimal(value: Option<Decimal128>) -> Bson {
    value.map(Bson::Decimal128).unwrap_or(Bson::Null)
}

fn optional_date(value: Option<DateTime>) -> Bson {
    value.map(Bson::DateTime).unwrap_or(Bson::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deal(stage: Stage, probability: i32) -> Deal {
        let now = DateTime::from_millis(1_700_000_000_000);
        Deal {
            id: "0193".to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "0193-company".to_owned(),
            business_line_id: "0193-line".to_owned(),
            stage,
            value: None,
            currency: "EUR".to_owned(),
            probability,
            expected_close_date: None,
            owner_id: None,
            primary_contact_id: None,
            source: None,
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: stage.is_closed().then_some(now),
            notes: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn amounts_are_parsed_as_decimal_and_negatives_are_rejected() {
        let value = optional_amount(Some(" 14500.00 ")).expect("válido");
        assert_eq!(
            value.map(|value| value.to_string()),
            Some("14500.00".to_owned())
        );
        assert_eq!(optional_amount(None).expect("sin valor"), None);
        assert_eq!(optional_amount(Some("  ")).expect("vacío"), None);

        for raw in ["abc", "14,50", "1.2.3", "-10", "."] {
            let error = optional_amount(Some(raw)).expect_err("inválido");
            assert_eq!(error.code, "validation_failed", "raw={raw}");
        }
    }

    #[test]
    fn currency_is_normalized_to_three_uppercase_letters() {
        assert_eq!(normalize_currency(None).expect("defecto"), "EUR");
        assert_eq!(normalize_currency(Some(" usd ")).expect("normaliza"), "USD");
        for raw in ["EU", "EURO", "E1R", ""] {
            if raw.is_empty() {
                assert_eq!(
                    normalize_currency(Some(raw)).expect("vacío = defecto"),
                    "EUR"
                );
            } else {
                assert_eq!(
                    normalize_currency(Some(raw)).expect_err("inválida").code,
                    "validation_failed"
                );
            }
        }
    }

    #[test]
    fn dates_are_validated_as_real_iso_days() {
        assert_eq!(
            optional_date_text(Some("2026-12-20")).expect("válida"),
            Some("2026-12-20".to_owned())
        );
        for raw in ["2026-02-30", "2026-1-1", "20/12/2026"] {
            assert_eq!(
                optional_date_text(Some(raw)).expect_err("inválida").code,
                "validation_failed"
            );
        }
    }

    #[test]
    fn settle_stage_closes_clears_and_adopts_the_suggested_probability() {
        let current = deal(Stage::Qualified, 55);
        let now = DateTime::from_millis(1_700_000_100_000);

        let mut won = current.clone();
        won.stage = Stage::Won;
        settle_stage(&current, &mut won, now, None);
        assert_eq!(won.closed_at, Some(now));
        assert_eq!(won.probability, 100);

        let mut explicit = current.clone();
        explicit.stage = Stage::Won;
        settle_stage(&current, &mut explicit, now, Some(55));
        assert_eq!(explicit.probability, 55, "una probabilidad explícita manda");

        let closed = deal(Stage::Lost, 0);
        let mut reopened = closed.clone();
        reopened.stage = Stage::Contacted;
        settle_stage(&closed, &mut reopened, now, None);
        assert_eq!(reopened.closed_at, None);
        assert_eq!(reopened.lost_reason, None);
        assert_eq!(reopened.probability, 40);
    }

    #[test]
    fn validate_enforces_lost_reason_and_closed_at_consistency() {
        // `validate_deal` no toca Mongo: se puede ejercitar sin contenedor.
        assert!(validate_deal(&deal(Stage::New, 20)).is_ok());

        let mut lost_without_reason = deal(Stage::Lost, 0);
        lost_without_reason.lost_reason = None;
        assert_eq!(
            validate_deal(&lost_without_reason)
                .expect_err("lost sin motivo")
                .code,
            "rule_violation"
        );

        let mut open_with_closed_at = deal(Stage::Qualified, 60);
        open_with_closed_at.closed_at = Some(DateTime::now());
        assert_eq!(
            validate_deal(&open_with_closed_at)
                .expect_err("abierta con closed_at")
                .code,
            "rule_violation"
        );

        assert_eq!(
            validate_deal(&deal(Stage::Proposal, 101))
                .expect_err("probabilidad fuera de rango")
                .code,
            "validation_failed"
        );
    }
}
