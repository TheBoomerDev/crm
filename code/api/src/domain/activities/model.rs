//! Documento `activities` y `events` de MODELO_DATOS §5 y §9.
//!
//! Una colección, dos naturalezas: `kind=interaction` es algo que ya ocurrió
//! (tiene `occurred_at`, nace `done`) y `kind=task` es una acción pendiente
//! (tiene `due_at`, estado `open`). Los nombres de campo son los de Mongo y los
//! de la API (`_id`, `snake_case`), y las fechas son `bson::DateTime` (UTC); los
//! DTOs de [`super::dto`] son los que las convierten a ISO-8601 en el JSON
//! público.
//!
//! `events` es append-only: [`Event`] no tiene `updated_at` ni `deleted_at`
//! porque no existe un evento «editado» (MODELO_DATOS §9). Su repositorio
//! ([`super::repo::EventRepo`]) solo expone `append` y lecturas: no hay forma de
//! reescribir la auditoría desde el dominio.

use std::collections::HashMap;

use mongodb::bson::{DateTime, Document};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;

/// Colección que guarda las actividades.
pub const COLLECTION: &str = "activities";

/// Colección append-only de auditoría (MODELO_DATOS §9).
pub const EVENTS: &str = "events";

/// Tipo de `entity_type` con el que las actividades firman sus eventos.
pub const ENTITY_TYPE: &str = "activity";

/// Naturaleza de la actividad (MODELO_DATOS §5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Ya ocurrió: llamada, reunión, email enviado...
    #[default]
    Interaction,
    /// Acción pendiente con fecha límite.
    Task,
}

impl Kind {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §5.
    pub const ALL: [Self; 2] = [Self::Interaction, Self::Task];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interaction => "interaction",
            Self::Task => "task",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un filtro o de un import.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "kind inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canal o forma de la actividad (MODELO_DATOS §5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityType {
    Call,
    Email,
    Meeting,
    Visit,
    Whatsapp,
    Note,
    /// Ninguna de las anteriores.
    #[default]
    Other,
}

impl ActivityType {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §5.
    pub const ALL: [Self; 7] = [
        Self::Call,
        Self::Email,
        Self::Meeting,
        Self::Visit,
        Self::Whatsapp,
        Self::Note,
        Self::Other,
    ];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Call => "call",
            Self::Email => "email",
            Self::Meeting => "meeting",
            Self::Visit => "visit",
            Self::Whatsapp => "whatsapp",
            Self::Note => "note",
            Self::Other => "other",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un filtro o de un import.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "type inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for ActivityType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Estado de la actividad (MODELO_DATOS §5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    /// Pendiente de hacer (solo tareas).
    #[default]
    Open,
    /// Hecha: interacciones siempre, tareas al completarse.
    Done,
    /// Descartada; exige `cancellation_reason`.
    Cancelled,
}

impl ActivityStatus {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §5.
    pub const ALL: [Self; 3] = [Self::Open, Self::Done, Self::Cancelled];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un filtro o de un import.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "status inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for ActivityStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Prioridad de una acción (MODELO_DATOS §5).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

impl Priority {
    /// Todos los valores válidos, de menor a mayor.
    pub const ALL: [Self; 3] = [Self::Low, Self::Normal, Self::High];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un filtro o de un import.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "priority inválida: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Resultado de una interacción ya ocurrida (MODELO_DATOS §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionOutcome {
    Positive,
    Neutral,
    Negative,
    NoAnswer,
}

impl InteractionOutcome {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §5.
    pub const ALL: [Self; 4] = [
        Self::Positive,
        Self::Neutral,
        Self::Negative,
        Self::NoAnswer,
    ];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Positive => "positive",
            Self::Neutral => "neutral",
            Self::Negative => "negative",
            Self::NoAnswer => "no_answer",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un filtro o de un import.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "outcome inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for InteractionOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Quién firma una escritura, tal y como se guarda en `events.actor_kind`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// Persona con sesión en la web.
    #[default]
    User,
    /// Agente con API key y `user_id` de servicio.
    Agent,
    /// Escritura firmada por una credencial: el actor es el `key_id`.
    ///
    /// Lo usa el transporte MCP (docs/MCP.md §7): una tool de escritura deja
    /// `actor_kind: "api_key"` y `actor_id` = id de la credencial, para que la
    /// auditoría diga **qué llave** escribió y no solo qué agente.
    ApiKey,
}

impl ActorKind {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §9.
    pub const ALL: [Self; 3] = [Self::User, Self::Agent, Self::ApiKey];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
            Self::ApiKey => "api_key",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        join(&Self::ALL.map(Self::as_str))
    }

    /// Convierte el valor de un actor recibido por la API o el MCP.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "actor_kind inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for ActorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Enlace adjunto a una actividad (`links` de MODELO_DATOS §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Texto visible (`Propuesta v3`).
    pub label: String,
    /// URL absoluta o path interno.
    pub url: String,
}

/// Actividad tal y como vive en `activities` (MODELO_DATOS §5).
///
/// `#[serde(default)]` en los opcionales y en las colecciones permite leer
/// documentos antiguos o importados a los que les falta un campo sin fallar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Naturaleza: interacción ocurrida o tarea pendiente.
    pub kind: Kind,
    /// Canal (`call`, `email`, ...).
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    /// Título corto; es lo que se ve en el calendario y en la timeline.
    pub title: String,
    /// Detalle libre (qué se habló, qué incluye la propuesta...).
    #[serde(default)]
    pub summary: Option<String>,
    /// Resultado de una interacción; `None` en tareas.
    #[serde(default)]
    pub outcome: Option<InteractionOutcome>,
    /// Cuándo ocurrió la interacción (obligatorio en `kind=interaction`).
    #[serde(default)]
    pub occurred_at: Option<DateTime>,
    /// Cuándo vence la tarea (obligatorio en `kind=task`).
    #[serde(default)]
    pub due_at: Option<DateTime>,
    /// Estado; un documento antiguo sin el campo es `open`.
    #[serde(default)]
    pub status: ActivityStatus,
    /// Prioridad; por defecto `normal`.
    #[serde(default)]
    pub priority: Priority,
    /// Empresa a la que sirve la actividad; `None` en actividades personales.
    #[serde(default)]
    pub company_id: Option<String>,
    /// Personas implicadas (validadas contra `contacts` por el servicio).
    #[serde(default)]
    pub contact_ids: Vec<String>,
    /// Oportunidad a la que sirve la acción.
    #[serde(default)]
    pub deal_id: Option<String>,
    /// Línea de negocio, para filtrar el calendario.
    #[serde(default)]
    pub business_line_id: Option<String>,
    /// Responsable de la acción (índice `owner_id, kind, status, due_at`).
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Duración en minutos de una interacción.
    #[serde(default)]
    pub duration_min: Option<i32>,
    /// Enlaces adjuntos (propuesta, acta...).
    #[serde(default)]
    pub links: Vec<Link>,
    /// Aviso opcional en la UI (MODELO_DATOS §5, PRD A7).
    #[serde(default)]
    pub remind_at: Option<DateTime>,
    /// Cuántas veces se ha movido la fecha de una tarea (contador, no histórico).
    #[serde(default)]
    pub rescheduled_count: u32,
    /// Última `due_at` anterior a la actual (una entrada, no histórico).
    #[serde(default)]
    pub previous_due_at: Option<DateTime>,
    /// Cuándo se completó una tarea.
    #[serde(default)]
    pub completed_at: Option<DateTime>,
    /// Texto libre con el resultado de la tarea al completarla.
    #[serde(default)]
    pub completion_outcome: Option<String>,
    /// Motivo obligatorio cuando `status=cancelled`.
    #[serde(default)]
    pub cancellation_reason: Option<String>,
    /// Identificadores en sistemas externos (clave de dedupe de §12).
    #[serde(default)]
    pub external_ids: HashMap<String, String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// `None` mientras la actividad está viva; fecha cuando se archiva.
    #[serde(default)]
    pub deleted_at: Option<DateTime>,
    /// Autoría: quién la creó.
    #[serde(default)]
    pub created_by: Option<String>,
    /// Autoría: quién hizo el último cambio (incluye completar, archivar...).
    #[serde(default)]
    pub updated_by: Option<String>,
}

impl Activity {
    /// `true` si ya ocurrió (no es una acción pendiente).
    pub fn is_interaction(&self) -> bool {
        self.kind == Kind::Interaction
    }

    /// `true` si es una acción pendiente.
    pub fn is_task(&self) -> bool {
        self.kind == Kind::Task
    }

    /// `true` si está archivada (soft delete).
    pub fn is_archived(&self) -> bool {
        self.deleted_at.is_some()
    }
}

/// Nombres canónicos de `events.action` que escribe este dominio (§9 y F4-01).
pub mod actions {
    /// Alta de la actividad.
    pub const CREATED: &str = "created";
    /// Cambio de campos sin transición de estado.
    pub const UPDATED: &str = "updated";
    /// `open → done` (con `completed_at` y `completion_outcome`).
    pub const COMPLETED: &str = "completed";
    /// Paso a `cancelled` con motivo.
    pub const CANCELLED: &str = "cancelled";
    /// Movimiento de `due_at` con `previous_due_at`.
    pub const RESCHEDULED: &str = "rescheduled";
    /// Una tarea completada generó la siguiente.
    pub const CHAINED: &str = "chained";
}

/// Evento de auditoría append-only (MODELO_DATOS §9).
///
/// No tiene `updated_at` ni `deleted_at` a propósito: un evento no se edita ni
/// se borra, y el tipo no ofrece dónde guardar esa intención.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Agregado afectado (`activity`, `company`, `deal`, ...).
    pub entity_type: String,
    /// `_id` del agregado afectado.
    pub entity_id: String,
    /// Acción canónica ([`actions`]).
    pub action: String,
    /// Estado anterior (o `null` si no aplica).
    #[serde(default)]
    pub from: Option<String>,
    /// Estado nuevo (o `null` si no aplica).
    #[serde(default)]
    pub to: Option<String>,
    /// Quién lo provocó; `None` en jobs de sistema.
    #[serde(default)]
    pub actor_id: Option<String>,
    /// `user` o `agent` ([`ActorKind`]).
    pub actor_kind: String,
    /// Datos adicionales de la acción (campos cambiados, motivo...).
    #[serde(default)]
    pub meta: Option<Document>,
    /// Cuándo ocurrió; se ordena por este campo.
    pub at: DateTime,
}

impl Event {
    /// Evento listo para insertar. `at` lo fija el servicio, no el cliente.
    pub fn new(
        entity_type: &str,
        entity_id: &str,
        action: &str,
        actor_id: Option<String>,
        actor_kind: ActorKind,
        at: DateTime,
    ) -> Self {
        Self {
            id: new_id(),
            entity_type: entity_type.to_owned(),
            entity_id: entity_id.to_owned(),
            action: action.to_owned(),
            from: None,
            to: None,
            actor_id,
            actor_kind: actor_kind.as_str().to_owned(),
            meta: None,
            at,
        }
    }

    /// Añade el estado anterior y el nuevo; encadenable.
    #[must_use]
    pub fn with_transition(mut self, from: Option<String>, to: Option<String>) -> Self {
        self.from = from;
        self.to = to;
        self
    }

    /// Añade datos de la acción; encadenable.
    #[must_use]
    pub fn with_meta(mut self, meta: Document) -> Self {
        self.meta = Some(meta);
        self
    }
}

/// UUIDv7 generado en la aplicación (ordenable por tiempo).
pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn join(values: &[&'static str]) -> String {
    values.join(", ")
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc};

    use super::*;

    fn activity(kind: Kind) -> Activity {
        Activity {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            kind,
            activity_type: ActivityType::Call,
            title: "Llamada con Marta".to_owned(),
            summary: Some("Pide descuento del 5 %".to_owned()),
            outcome: Some(InteractionOutcome::Positive),
            occurred_at: Some(DateTime::from_millis(1_700_000_000_000)),
            due_at: None,
            status: ActivityStatus::Done,
            priority: Priority::Normal,
            company_id: Some("0193".to_owned()),
            contact_ids: vec!["0194".to_owned()],
            deal_id: None,
            business_line_id: None,
            owner_id: None,
            duration_min: Some(18),
            links: Vec::new(),
            remind_at: None,
            rescheduled_count: 0,
            previous_due_at: None,
            completed_at: None,
            completion_outcome: None,
            cancellation_reason: None,
            external_ids: HashMap::new(),
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        }
    }

    #[test]
    fn every_enum_round_trips_through_serde() {
        for value in Kind::ALL {
            let json = serde_json::to_value(value).expect("Kind debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<Kind>(json).expect("valor canónico"),
                value
            );
        }
        for value in ActivityType::ALL {
            let json = serde_json::to_value(value).expect("ActivityType debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<ActivityType>(json).expect("valor canónico"),
                value
            );
        }
        for value in ActivityStatus::ALL {
            let json = serde_json::to_value(value).expect("ActivityStatus debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<ActivityStatus>(json).expect("valor canónico"),
                value
            );
        }
        for value in Priority::ALL {
            let json = serde_json::to_value(value).expect("Priority debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<Priority>(json).expect("valor canónico"),
                value
            );
        }
        for value in InteractionOutcome::ALL {
            let json = serde_json::to_value(value).expect("InteractionOutcome debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<InteractionOutcome>(json).expect("valor canónico"),
                value
            );
        }
        for value in ActorKind::ALL {
            let json = serde_json::to_value(value).expect("ActorKind debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            assert_eq!(
                serde_json::from_value::<ActorKind>(json).expect("valor canónico"),
                value
            );
        }
    }

    #[test]
    fn parse_tolerates_case_and_spaces_and_lists_valid_values() {
        assert_eq!(
            Kind::parse("  TASK ").expect("válido"),
            Kind::Task,
            "kind se normaliza"
        );
        assert_eq!(
            ActivityStatus::parse(" Cancelled ").expect("válido"),
            ActivityStatus::Cancelled
        );
        assert_eq!(
            InteractionOutcome::parse("NO_ANSWER").expect("válido"),
            InteractionOutcome::NoAnswer
        );

        let error = Kind::parse("call").expect_err("call no es una naturaleza");
        assert_eq!(error.code, "validation_failed");
        assert_eq!(error.status, 400);
        assert!(error.message.contains("interaction, task"));
    }

    #[test]
    fn parse_messages_carry_the_allowed_values() {
        for (error, expected) in [
            (
                ActivityType::parse("calling").expect_err("tipo"),
                "call, email, meeting, visit, whatsapp, note, other",
            ),
            (
                ActivityStatus::parse("pending").expect_err("estado"),
                "open, done, cancelled",
            ),
            (
                Priority::parse("urgent").expect_err("prioridad"),
                "low, normal, high",
            ),
            (
                InteractionOutcome::parse("bad").expect_err("resultado"),
                "positive, neutral, negative, no_answer",
            ),
            (ActorKind::parse("robot").expect_err("actor"), "user, agent"),
        ] {
            assert!(error.message.contains(expected), "{}", error.message);
        }
    }

    #[test]
    fn serde_rejects_capitalized_values() {
        assert!(serde_json::from_str::<Kind>("\"Task\"").is_err());
        assert!(serde_json::from_str::<ActivityStatus>("\"Open\"").is_err());
        assert!(serde_json::from_str::<Priority>("\"High\"").is_err());
    }

    #[test]
    fn deserializes_a_document_missing_the_optional_fields() {
        let document = doc! {
            "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
            "kind": "task",
            "type": "email",
            "title": "Enviar propuesta",
            "created_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
            "updated_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
        };

        let activity: Activity =
            mongodb::bson::from_document(document).expect("documento mínimo válido");
        assert!(activity.is_task());
        assert_eq!(activity.status, ActivityStatus::Open);
        assert_eq!(activity.priority, Priority::Normal);
        assert_eq!(activity.rescheduled_count, 0);
        assert!(activity.contact_ids.is_empty());
        assert!(activity.links.is_empty());
        assert!(activity.due_at.is_none());
        assert!(activity.occurred_at.is_none());
        assert!(activity.cancellation_reason.is_none());
        assert!(!activity.is_archived());
    }

    #[test]
    fn serializes_dates_as_bson_datetimes_and_enums_as_their_canonical_string() {
        let document =
            mongodb::bson::to_document(&activity(Kind::Interaction)).expect("BSON válido");

        assert!(matches!(
            document.get("occurred_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("due_at"), Some(&Bson::Null));
        assert_eq!(
            document.get("kind").and_then(Bson::as_str),
            Some("interaction")
        );
        assert_eq!(document.get("type").and_then(Bson::as_str), Some("call"));
        assert_eq!(document.get("status").and_then(Bson::as_str), Some("done"));
        assert_eq!(
            document.get("priority").and_then(Bson::as_str),
            Some("normal")
        );
        assert_eq!(
            document.get("outcome").and_then(Bson::as_str),
            Some("positive")
        );
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
    }

    #[test]
    fn event_document_has_no_mutable_fields() {
        let event = Event::new(
            ENTITY_TYPE,
            "0193",
            actions::CREATED,
            Some("user-1".to_owned()),
            ActorKind::User,
            DateTime::from_millis(1_700_000_000_000),
        )
        .with_transition(None, Some("open".to_owned()))
        .with_meta(doc! { "field": "title" });

        let document = mongodb::bson::to_document(&event).expect("BSON válido");
        assert!(
            !document.contains_key("updated_at"),
            "un evento no se actualiza: no existe updated_at"
        );
        assert!(
            !document.contains_key("deleted_at"),
            "un evento no se borra: no existe deleted_at"
        );
        assert_eq!(
            document.get("entity_type").and_then(Bson::as_str),
            Some("activity")
        );
        assert_eq!(
            document.get("action").and_then(Bson::as_str),
            Some("created")
        );
        assert_eq!(
            document.get("actor_kind").and_then(Bson::as_str),
            Some("user")
        );
        assert_eq!(document.get("from"), Some(&Bson::Null));
        assert_eq!(document.get("to").and_then(Bson::as_str), Some("open"));
        assert!(matches!(document.get("at"), Some(Bson::DateTime(_))));
    }
}
