//! DTOs de `activities`: lo que entra por la API y el resumen que sale en listas.
//!
//! [`Activity`](super::model::Activity) es el documento; estos tipos son la
//! frontera con el cliente. `CreateActivity` y `UpdateActivity` prohíben campos
//! desconocidos (`deny_unknown_fields`): un typo en el nombre de un campo es un
//! `400`, no un cambio que se pierde en silencio.
//!
//! Aquí **no** se validan las invariantes del modelo (interacción con
//! `occurred_at` y sin `due_at`, tarea al revés, cancelación con motivo): el DTO
//! solo comprueba tipos y enums. Las invariantes las aplica
//! [`ActivityService`](super::service::ActivityService) sobre el documento
//! resultante, también en `PATCH`, para que ningún camino pueda guardar un
//! documento inválido.

use std::collections::HashMap;

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{
    Activity, ActivityStatus, ActivityType, InteractionOutcome, Kind, Priority, actions,
};
use super::repo::{Cursor, ListFilter, Sort};

/// `limit` que se aplica cuando el cliente no lo envía (API.md §Convenciones).
pub const DEFAULT_LIST_LIMIT: u32 = 50;

/// `limit` máximo admitido; por encima se recorta a este valor.
pub const MAX_LIST_LIMIT: u32 = 200;

/// Cuerpo de `POST /api/activities`.
///
/// `kind`, `type` y `title` son obligatorios porque una actividad sin ellos no
/// se puede pintar en el calendario. `status`, `occurred_at` y `due_at` los
/// termina de fijar el servicio según las invariantes: una interacción nace
/// `done` y una tarea `open`, y el cliente no puede elegir otra cosa.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateActivity {
    /// `interaction` (ya ocurrió) o `task` (acción pendiente).
    pub kind: Kind,
    /// Canal: `call`, `email`, `meeting`, `visit`, `whatsapp`, `note`, `other`.
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    /// Título corto; obligatorio y no vacío.
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    /// Solo tiene sentido en interacciones.
    #[serde(default)]
    pub outcome: Option<InteractionOutcome>,
    /// ISO-8601 (`2026-11-25T10:30:00Z`); obligatorio en interacciones.
    #[serde(default)]
    pub occurred_at: Option<String>,
    /// ISO-8601; obligatorio en tareas y prohibido en interacciones.
    #[serde(default)]
    pub due_at: Option<String>,
    /// El servicio lo corrige a `done` (interacción) u `open` (tarea).
    #[serde(default)]
    pub status: Option<ActivityStatus>,
    /// Por defecto `normal`.
    #[serde(default)]
    pub priority: Option<Priority>,
    #[serde(default)]
    pub company_id: Option<String>,
    #[serde(default)]
    pub contact_ids: Option<Vec<String>>,
    #[serde(default)]
    pub deal_id: Option<String>,
    #[serde(default)]
    pub business_line_id: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Minutos que duró una interacción.
    #[serde(default)]
    pub duration_min: Option<i32>,
    #[serde(default)]
    pub links: Option<Vec<LinkInput>>,
    /// ISO-8601; aviso opcional en la UI.
    #[serde(default)]
    pub remind_at: Option<String>,
    /// Resultado de la tarea al completarla (solo si nace completada).
    #[serde(default)]
    pub completion_outcome: Option<String>,
    /// Motivo; obligatorio si nace `cancelled`.
    #[serde(default)]
    pub cancellation_reason: Option<String>,
    #[serde(default)]
    pub external_ids: Option<HashMap<String, String>>,
}

/// Enlace tal y como llega por la API.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkInput {
    pub label: String,
    pub url: String,
}

/// Cuerpo de `PATCH /api/activities/:id`: parcial y con `deny_unknown_fields`.
///
/// Los campos anulables son `Option<Option<T>>` para distinguir tres casos:
/// ausente (no se toca), `null` (se limpia) y valor (se normaliza y se guarda).
/// `kind` no se edita: cambiar la naturaleza de una actividad ya registrada
/// dejaría sus eventos y su `status` sin sentido; se cancela y se crea otra.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateActivity {
    #[serde(rename = "type")]
    pub activity_type: Option<ActivityType>,
    pub title: Option<String>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub summary: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub outcome: Option<Option<InteractionOutcome>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub occurred_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub due_at: Option<Option<String>>,
    pub status: Option<ActivityStatus>,
    pub priority: Option<Priority>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub company_id: Option<Option<String>>,
    pub contact_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub deal_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub business_line_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub owner_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub duration_min: Option<Option<i32>>,
    pub links: Option<Vec<LinkInput>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub remind_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub completion_outcome: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub cancellation_reason: Option<Option<String>>,
    pub external_ids: Option<HashMap<String, String>>,
}

impl UpdateActivity {
    /// `true` si el cuerpo no incluye ningún campo (un `PATCH {}` es un error).
    pub fn is_empty(&self) -> bool {
        self.activity_type.is_none()
            && self.title.is_none()
            && self.summary.is_none()
            && self.outcome.is_none()
            && self.occurred_at.is_none()
            && self.due_at.is_none()
            && self.status.is_none()
            && self.priority.is_none()
            && self.company_id.is_none()
            && self.contact_ids.is_none()
            && self.deal_id.is_none()
            && self.business_line_id.is_none()
            && self.owner_id.is_none()
            && self.duration_min.is_none()
            && self.links.is_none()
            && self.remind_at.is_none()
            && self.completion_outcome.is_none()
            && self.cancellation_reason.is_none()
            && self.external_ids.is_none()
    }
}

/// Deserializa `null` como `Some(None)` en vez de `None`.
///
/// Sin esto, `{"summary": null}` (limpia) y `{}` (no toca) serían indistinguibles.
fn explicit_null<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Cuerpo de `POST /api/activities/:id/complete`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompleteActivity {
    /// Texto libre con lo que salió de la acción.
    #[serde(default)]
    pub outcome: Option<String>,
    /// Siguiente acción encadenada; se crea como tarea con el mismo contexto.
    #[serde(default)]
    pub next_action: Option<NextAction>,
}

/// Siguiente acción que genera `complete` (PRD A3, API.md §Actividades).
///
/// Hereda empresa, contactos, oportunidad y línea de negocio de la tarea
/// completada: lo que cambia es la fecha, el título y —si se quiere— el tipo.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextAction {
    /// Título de la nueva tarea; obligatorio.
    pub title: String,
    /// Canal de la nueva tarea.
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    /// ISO-8601; obligatorio (es una tarea).
    pub due_at: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub priority: Option<Priority>,
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub remind_at: Option<String>,
}

/// Cuerpo de `POST /api/activities/:id/reschedule`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RescheduleActivity {
    /// Nueva fecha límite, ISO-8601.
    pub due_at: String,
    /// Motivo opcional; se guarda en el `meta` del evento, no en el documento.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Filtros y paginación de `GET /api/activities`, tal y como llegan en la query.
///
/// Los valores se validan en [`ActivityFilters::into_query`], que es donde se
/// convierte cada error en el código que documenta API.md (`invalid_sort`,
/// `invalid_cursor`, `validation_failed`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActivityFilters {
    pub kind: Option<String>,
    pub status: Option<String>,
    /// `type` en la query; renombrado para no chocar con la palabra reservada.
    #[serde(rename = "type")]
    pub activity_type: Option<String>,
    pub company_id: Option<String>,
    pub contact_id: Option<String>,
    pub deal_id: Option<String>,
    pub owner_id: Option<String>,
    /// Extremo inferior del rango, ISO-8601, inclusive.
    pub from: Option<String>,
    /// Extremo superior del rango, ISO-8601, inclusive.
    pub to: Option<String>,
    /// Incluye actividades archivadas (`deleted_at` no nulo).
    pub include_archived: Option<bool>,
    /// `-updated_at` (por defecto), `due_at`, `-occurred_at`, ...
    pub sort: Option<String>,
    /// Cursor opaco devuelto en `next_cursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Consulta de listado ya validada: lo que consume el repositorio.
#[derive(Debug, Clone)]
pub struct ListActivities {
    pub filter: ListFilter,
    pub sort: Sort,
    pub cursor: Option<Cursor>,
    pub limit: u32,
}

impl ActivityFilters {
    /// Valida los filtros y aplica los valores por defecto de paginación.
    pub fn into_query(self) -> Result<ListActivities, AppError> {
        let limit = match self.limit {
            Some(0) => {
                return Err(bad_request(
                    "validation_failed",
                    "limit debe ser mayor que 0",
                ));
            }
            Some(value) => value.min(MAX_LIST_LIMIT),
            None => DEFAULT_LIST_LIMIT,
        };

        let sort = match self.sort.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Sort::parse(raw)?,
            _ => Sort::default(),
        };

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Cursor::decode(raw, sort)?),
            _ => None,
        };

        let kind = match self.kind.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Kind::parse(raw)?),
            _ => None,
        };
        let status = match self.status.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(ActivityStatus::parse(raw)?),
            _ => None,
        };
        let activity_type = match self.activity_type.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(ActivityType::parse(raw)?),
            _ => None,
        };

        let filter = ListFilter {
            kind,
            status,
            activity_type,
            company_id: self.company_id.as_deref().and_then(trimmed),
            contact_id: self.contact_id.as_deref().and_then(trimmed),
            deal_id: self.deal_id.as_deref().and_then(trimmed),
            owner_id: self.owner_id.as_deref().and_then(trimmed),
            from: parse_bound("from", self.from.as_deref())?,
            to: parse_bound("to", self.to.as_deref())?,
            include_archived: self.include_archived.unwrap_or(false),
        };

        if let (Some(from), Some(to)) = (filter.from, filter.to)
            && from > to
        {
            return Err(bad_request(
                "validation_failed",
                "from no puede ser posterior a to",
            ));
        }

        Ok(ListActivities {
            filter,
            sort,
            cursor,
            limit,
        })
    }
}

fn trimmed(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn parse_bound(field: &str, raw: Option<&str>) -> Result<Option<DateTime>, AppError> {
    match raw.map(str::trim) {
        Some(raw) if !raw.is_empty() => DateTime::parse_rfc3339_str(raw).map(Some).map_err(|err| {
            bad_request(
                "validation_failed",
                format!("{field} inválido: «{raw}» ({err}); se espera ISO-8601 UTC"),
            )
        }),
        _ => Ok(None),
    }
}

/// Fila de `GET /api/activities`.
///
/// Fechas ISO-8601 en vez de `bson::DateTime` (que serializa como Extended JSON)
/// y sin los campos que solo interesan en el detalle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySummary {
    pub id: String,
    pub kind: Kind,
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub status: ActivityStatus,
    pub priority: Priority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<InteractionOutcome>,
    /// ISO-8601 UTC o `null`.
    pub occurred_at: Option<String>,
    /// ISO-8601 UTC o `null`.
    pub due_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<String>,
    #[serde(default)]
    pub contact_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    pub rescheduled_count: u32,
    /// ISO-8601 UTC o `null`.
    pub completed_at: Option<String>,
    pub updated_at: String,
    pub created_at: String,
    /// `null` mientras la actividad está viva.
    pub deleted_at: Option<String>,
}

impl ActivitySummary {
    /// Proyecta el documento a la fila de lista.
    pub fn from_activity(activity: &Activity) -> Self {
        Self {
            id: activity.id.clone(),
            kind: activity.kind,
            activity_type: activity.activity_type,
            title: activity.title.clone(),
            summary: activity.summary.clone(),
            status: activity.status,
            priority: activity.priority,
            outcome: activity.outcome,
            occurred_at: activity.occurred_at.map(iso),
            due_at: activity.due_at.map(iso),
            company_id: activity.company_id.clone(),
            contact_ids: activity.contact_ids.clone(),
            deal_id: activity.deal_id.clone(),
            owner_id: activity.owner_id.clone(),
            rescheduled_count: activity.rescheduled_count,
            completed_at: activity.completed_at.map(iso),
            updated_at: iso(activity.updated_at),
            created_at: iso(activity.created_at),
            deleted_at: activity.deleted_at.map(iso),
        }
    }
}

impl From<&Activity> for ActivitySummary {
    fn from(activity: &Activity) -> Self {
        Self::from_activity(activity)
    }
}

/// `bson::DateTime` → ISO-8601 UTC. El fallback solo cubre fechas fuera del
/// rango representable en RFC 3339, que no pueden venir de un reloj real.
fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

/// Acción de evento que corresponde a un cambio de estado (usada por el
/// servicio y por el resumen de la timeline).
pub fn action_for_status(from: ActivityStatus, to: ActivityStatus) -> &'static str {
    match (from, to) {
        (_, ActivityStatus::Done) => actions::COMPLETED,
        (_, ActivityStatus::Cancelled) => actions::CANCELLED,
        _ => actions::UPDATED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::activities::repo::SortField;

    #[test]
    fn create_requires_kind_type_and_title_and_rejects_unknown_fields() {
        let input: CreateActivity = serde_json::from_str(
            r#"{"kind":"interaction","type":"call","title":"Llamada con Marta","occurred_at":"2026-11-25T10:30:00Z"}"#,
        )
        .expect("cuerpo mínimo válido");
        assert_eq!(input.kind, Kind::Interaction);
        assert_eq!(input.activity_type, ActivityType::Call);
        assert_eq!(input.title, "Llamada con Marta");

        let error = serde_json::from_str::<CreateActivity>(r#"{"kind":"task","type":"email"}"#)
            .expect_err("title es obligatorio");
        assert!(error.to_string().contains("title"));

        let error = serde_json::from_str::<CreateActivity>(
            r#"{"kind":"task","type":"email","title":"x","occurred_att":"2026-11-25T10:30:00Z"}"#,
        )
        .expect_err("un typo no se ignora");
        assert!(error.to_string().contains("unknown field"));

        assert!(
            serde_json::from_str::<CreateActivity>(r#"{"kind":"Task","type":"email","title":"x"}"#)
                .is_err(),
            "los enums no se aceptan capitalizados"
        );
    }

    #[test]
    fn update_distinguishes_absent_from_null() {
        let empty: UpdateActivity = serde_json::from_str("{}").expect("cuerpo vacío válido");
        assert!(empty.is_empty());

        let cleared: UpdateActivity =
            serde_json::from_str(r#"{"due_at":null,"summary":null}"#).expect("null válido");
        assert_eq!(cleared.due_at, Some(None));
        assert_eq!(cleared.summary, Some(None));
        assert!(!cleared.is_empty());

        let set: UpdateActivity = serde_json::from_str(
            r#"{"title":"Enviar propuesta","status":"done","priority":"high","type":"email"}"#,
        )
        .expect("valores válidos");
        assert_eq!(set.title.as_deref(), Some("Enviar propuesta"));
        assert_eq!(set.status, Some(ActivityStatus::Done));
        assert_eq!(set.priority, Some(Priority::High));
        assert_eq!(set.activity_type, Some(ActivityType::Email));
    }

    #[test]
    fn update_rejects_unknown_fields_and_kind_changes() {
        let error = serde_json::from_str::<UpdateActivity>(r#"{"deleted_at":"2026-01-01"}"#)
            .expect_err("deleted_at no se edita por PATCH");
        assert!(error.to_string().contains("unknown field"));

        let error = serde_json::from_str::<UpdateActivity>(r#"{"kind":"task"}"#)
            .expect_err("kind no se puede cambiar");
        assert!(error.to_string().contains("unknown field"));

        assert!(serde_json::from_str::<UpdateActivity>(r#"{"status":"Open"}"#).is_err());
    }

    #[test]
    fn complete_parses_the_optional_chained_action() {
        let input: CompleteActivity = serde_json::from_str(
            r#"{"outcome":"Enviada","next_action":{"title":"Llamar el lunes","type":"call","due_at":"2026-11-30T09:00:00Z","priority":"high"}}"#,
        )
        .expect("cuerpo válido");
        assert_eq!(input.outcome.as_deref(), Some("Enviada"));
        let next = input.next_action.expect("next_action presente");
        assert_eq!(next.title, "Llamar el lunes");
        assert_eq!(next.activity_type, ActivityType::Call);
        assert_eq!(next.priority, Some(Priority::High));

        assert!(
            serde_json::from_str::<CompleteActivity>(r#"{"everything":true}"#).is_err(),
            "un campo desconocido es un 400"
        );
    }

    #[test]
    fn filters_default_to_fifty_items_and_updated_at_desc() {
        let query = ActivityFilters::default()
            .into_query()
            .expect("filtros vacíos válidos");
        assert_eq!(query.limit, DEFAULT_LIST_LIMIT);
        assert_eq!(query.sort.field, SortField::UpdatedAt);
        assert!(query.sort.descending);
        assert!(query.filter.kind.is_none());
        assert!(query.filter.from.is_none());
        assert!(!query.filter.include_archived);
    }

    #[test]
    fn filters_cap_limit_at_two_hundred_and_reject_zero() {
        let query = ActivityFilters {
            limit: Some(500),
            ..Default::default()
        }
        .into_query()
        .expect("limit alto se recorta");
        assert_eq!(query.limit, MAX_LIST_LIMIT);

        let error = ActivityFilters {
            limit: Some(0),
            ..Default::default()
        }
        .into_query()
        .expect_err("limit 0 no tiene sentido");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_parse_every_enum_and_reject_unknown_values() {
        let query = ActivityFilters {
            kind: Some(" Task ".to_owned()),
            status: Some("OPEN".to_owned()),
            activity_type: Some("Whatsapp".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("filtros válidos");
        assert_eq!(query.filter.kind, Some(Kind::Task));
        assert_eq!(query.filter.status, Some(ActivityStatus::Open));
        assert_eq!(query.filter.activity_type, Some(ActivityType::Whatsapp));

        for filters in [
            ActivityFilters {
                kind: Some("event".to_owned()),
                ..Default::default()
            },
            ActivityFilters {
                status: Some("pending".to_owned()),
                ..Default::default()
            },
            ActivityFilters {
                activity_type: Some("calling".to_owned()),
                ..Default::default()
            },
        ] {
            assert_eq!(
                filters.into_query().expect_err("enum inválido").code,
                "validation_failed"
            );
        }
    }

    #[test]
    fn filters_parse_the_date_range_and_reject_an_inverted_one() {
        let query = ActivityFilters {
            from: Some("2026-11-01T00:00:00Z".to_owned()),
            to: Some("2026-11-30T23:59:59Z".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("rango válido");
        assert!(query.filter.from.is_some());
        assert!(query.filter.to.is_some());

        let error = ActivityFilters {
            from: Some("2026-12-01T00:00:00Z".to_owned()),
            to: Some("2026-11-01T00:00:00Z".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("rango invertido");
        assert_eq!(error.code, "validation_failed");

        let error = ActivityFilters {
            from: Some("ayer".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("fecha inválida");
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("from"));
    }

    #[test]
    fn filters_reject_invalid_sort_and_cursor() {
        let error = ActivityFilters {
            sort: Some("title".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("sort no permitido");
        assert_eq!(error.code, "invalid_sort");

        let error = ActivityFilters {
            cursor: Some("no-es-un-cursor".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("cursor corrupto");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn summary_exposes_iso_dates_and_hides_empty_fields() {
        let activity = Activity {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            kind: Kind::Task,
            activity_type: ActivityType::Email,
            title: "Enviar propuesta".to_owned(),
            summary: None,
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
            duration_min: None,
            links: Vec::new(),
            remind_at: None,
            rescheduled_count: 1,
            previous_due_at: Some(DateTime::from_millis(1_699_000_000_000)),
            completed_at: None,
            completion_outcome: None,
            cancellation_reason: None,
            external_ids: Default::default(),
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let summary = ActivitySummary::from_activity(&activity);
        assert_eq!(summary.updated_at, "2023-11-14T22:13:20Z");
        assert_eq!(summary.due_at.as_deref(), Some("2023-11-14T22:13:20Z"));
        assert_eq!(summary.occurred_at, None);
        assert_eq!(summary.deleted_at, None);

        let json = serde_json::to_value(&summary).expect("el resumen debe serializar");
        assert_eq!(json["kind"], "task");
        assert_eq!(json["type"], "email");
        assert_eq!(json["status"], "open");
        assert_eq!(json["priority"], "high");
        assert!(json.get("company_id").is_none(), "los vacíos no viajan");
        assert!(json.get("outcome").is_none());
    }

    #[test]
    fn a_status_transition_maps_to_the_event_action() {
        assert_eq!(
            action_for_status(ActivityStatus::Open, ActivityStatus::Done),
            actions::COMPLETED
        );
        assert_eq!(
            action_for_status(ActivityStatus::Open, ActivityStatus::Cancelled),
            actions::CANCELLED
        );
        assert_eq!(
            action_for_status(ActivityStatus::Done, ActivityStatus::Open),
            actions::UPDATED
        );
    }
}
