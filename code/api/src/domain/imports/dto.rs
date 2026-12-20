//! DTOs HTTP de la importación desde Twenty.
//!
//! El cuerpo que pide la UI es el mismo para `preview` y `run`:
//!
//! ```json
//! {"entities":["companies","contacts","deals"],"policy":"skip","limit_per_entity":100}
//! ```
//!
//! `policy` es opcional (`skip` por defecto) y `limit_per_entity` también
//! (`null` = todas). Las entidades se validan **antes** de tocar la red: una
//! entidad desconocida es un `400 validation_failed`, no un import parcial.
//!
//! La respuesta es un informe con la misma forma que el documento de
//! `import_jobs`, pero con fechas ISO-8601: nunca se serializa
//! [`ImportJob`](super::model::ImportJob) directamente porque su
//! `bson::DateTime` viajaría como Extended JSON.

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::mapping::{DEAL_BLOCK_CODE, DEAL_BLOCK_MESSAGE};
use super::model::{ImportIssue, ImportJob, ImportStats, JobStatus, Policy};

/// Cuerpo de `POST /api/imports/twenty/{preview,run}`.
///
/// `deal_business_lines` y `deal_business_line_default` son la única forma de
/// importar `deals`: sin ninguno de los dos la entidad sigue bloqueada (ver
/// [`DEAL_BLOCK_MESSAGE`]), porque Twenty no aporta una línea de negocio y
/// elegirla por el usuario sería inventar la relación comercial.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    /// `companies`, `contacts`, `deals`, `tasks`, `notes` y/o `timeline`;
    /// obligatorio y sin duplicados.
    pub entities: Vec<String>,
    /// Política ante un registro que ya existe; por defecto `skip`.
    #[serde(default)]
    pub policy: Option<Policy>,
    /// Tope de filas leídas **por entidad**; `null`/ausente = todas.
    #[serde(default)]
    pub limit_per_entity: Option<u32>,
    /// Mapa opcional `id de la oportunidad en Twenty -> slug de línea de
    /// negocio`. Solo se usa cuando `entities` incluye `deals`.
    #[serde(default)]
    pub deal_business_lines: Option<HashMap<String, String>>,
    /// Slug de línea por defecto para las oportunidades que no estén en el
    /// mapa. Sin mapa ni default, `deals` sigue bloqueada.
    #[serde(default)]
    pub deal_business_line_default: Option<String>,
}

/// Entidades que el importador entiende.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entity {
    Companies,
    Contacts,
    Deals,
    /// Tareas de Twenty → actividades `kind=task`.
    Tasks,
    /// Notas de Twenty → actividades `kind=interaction, type=note`.
    Notes,
    /// Histórico de timeline → actividades `kind=interaction`.
    Timeline,
}

impl Entity {
    pub const ALL: [Self; 6] = [
        Self::Companies,
        Self::Contacts,
        Self::Deals,
        Self::Tasks,
        Self::Notes,
        Self::Timeline,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Companies => "companies",
            Self::Contacts => "contacts",
            Self::Deals => "deals",
            Self::Tasks => "tasks",
            Self::Notes => "notes",
            Self::Timeline => "timeline",
        }
    }

    pub fn allowed() -> String {
        Self::ALL.map(Self::as_str).join(", ")
    }

    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|entity| entity.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(format!(
                    "entidad desconocida: «{raw}». Valores admitidos: {}",
                    Self::allowed()
                ))
            })
    }

    /// `false` mientras no exista un mapeo seguro desde la fuente.
    ///
    /// `deals` solo es soportada cuando el cuerpo aporta un mapeo explícito de
    /// línea de negocio ([`Self::supported_with`]).
    pub const fn supported(self) -> bool {
        self.supported_with(false)
    }

    /// `true` si la entidad se procesa con el mapeo indicado.
    pub const fn supported_with(self, deal_mapping: bool) -> bool {
        match self {
            Self::Deals => deal_mapping,
            Self::Companies | Self::Contacts | Self::Tasks | Self::Notes | Self::Timeline => true,
        }
    }
}

/// Cuerpo validado y listo para el servicio (sin strings sueltos).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRequest {
    pub entities: Vec<Entity>,
    pub policy: Policy,
    pub limit_per_entity: Option<u32>,
    /// `oportunidad -> slug`; `None` si el cliente no mandó mapa.
    pub deal_business_lines: Option<HashMap<String, String>>,
    /// Slug por defecto; `None` si el cliente no lo mandó.
    pub deal_business_line_default: Option<String>,
}

impl ValidatedRequest {
    /// `true` si hay mapa, default o ambos: `deals` deja de estar bloqueada.
    pub fn deals_enabled(&self) -> bool {
        self.deal_business_lines.is_some() || self.deal_business_line_default.is_some()
    }

    /// Slug de línea para una oportunidad: mapa primero, default después.
    pub fn deal_slug_for(&self, opportunity_id: &str) -> Option<&str> {
        self.deal_business_lines
            .as_ref()
            .and_then(|lines| lines.get(opportunity_id))
            .map(String::as_str)
            .or(self.deal_business_line_default.as_deref())
    }
}

impl ImportRequest {
    /// Valida el cuerpo y devuelve la forma tipada.
    ///
    /// Se rechazan: lista vacía, entidad desconocida y `limit_per_entity: 0`.
    /// Las entidades repetidas se colapsan conservando el orden pedido.
    pub fn validate(self) -> Result<ValidatedRequest, AppError> {
        if self.entities.is_empty() {
            return Err(bad_request(
                "entities no puede estar vacío: indica al menos una entidad".to_owned(),
            ));
        }

        let mut seen: HashSet<Entity> = HashSet::new();
        let mut entities = Vec::with_capacity(self.entities.len());
        for raw in &self.entities {
            let entity = Entity::parse(raw)?;
            if seen.insert(entity) {
                entities.push(entity);
            }
        }

        if self.limit_per_entity == Some(0) {
            return Err(bad_request(
                "limit_per_entity debe ser mayor que 0 (omítelo para importar todo)".to_owned(),
            ));
        }

        // Un slug vacío no asigna nada: se descarta en silencio en vez de
        // bloquear la importación entera. Un mapa que queda vacío es «sin mapa».
        let deal_business_lines = self
            .deal_business_lines
            .map(|lines| {
                lines
                    .into_iter()
                    .filter_map(|(opportunity, slug)| {
                        let opportunity = opportunity.trim();
                        let slug = slug.trim();
                        (!opportunity.is_empty() && !slug.is_empty())
                            .then(|| (opportunity.to_owned(), slug.to_owned()))
                    })
                    .collect::<HashMap<_, _>>()
            })
            .filter(|lines| !lines.is_empty());

        let deal_business_line_default = self
            .deal_business_line_default
            .map(|slug| slug.trim().to_owned())
            .filter(|slug| !slug.is_empty());

        Ok(ValidatedRequest {
            entities,
            policy: self.policy.unwrap_or_default(),
            limit_per_entity: self.limit_per_entity,
            deal_business_lines,
            deal_business_line_default,
        })
    }
}

/// Entidad que el importador se niega a tocar, con el motivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedEntity {
    pub entity: String,
    /// Código estable para la UI (`deal_business_line_unmapped`).
    pub code: String,
    pub message: String,
}

/// Estado de una entidad en `GET /api/imports/twenty/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntityStatus {
    pub entity: String,
    pub supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
}

/// Informe de una importación (dry run o real).
#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    /// `_id` del job; en una previsualización es `preview` (no se persiste).
    pub id: String,
    pub source: String,
    pub status: JobStatus,
    pub dry_run: bool,
    pub entities: Vec<String>,
    pub policy: Policy,
    pub stats: ImportStats,
    pub issues: Vec<ImportIssue>,
    pub created_ids: Vec<String>,
    /// Host del origen; nunca el token.
    pub base_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_per_entity: Option<u32>,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// `_id` del usuario que lanzó (o previsualizó) la importación.
    pub created_by: String,
    /// Entidades pedidas que no se procesan, con el motivo.
    pub blocked: Vec<BlockedEntity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ImportReport {
    /// Construye el informe desde el documento persistido.
    pub fn from_job(job: &ImportJob, blocked: Vec<BlockedEntity>) -> Self {
        Self {
            id: job.id.clone(),
            source: job.source.clone(),
            status: job.status,
            dry_run: job.dry_run,
            entities: job.entities.clone(),
            policy: job.policy,
            stats: job.stats,
            issues: job.issues.clone(),
            created_ids: job.created_ids.clone(),
            base_url: job.base_url.clone(),
            limit_per_entity: job.limit_per_entity,
            started_at: iso8601(job.started_at),
            finished_at: job.finished_at.map(iso8601),
            created_by: job.created_by.clone(),
            blocked,
            error: job.error.clone(),
        }
    }
}

/// Resumen del último job, para el aviso de «ya importaste en las últimas 24 h».
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobSummary {
    pub id: String,
    pub status: JobStatus,
    pub dry_run: bool,
    pub stats: ImportStats,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

impl JobSummary {
    pub fn from_job(job: &ImportJob) -> Self {
        Self {
            id: job.id.clone(),
            status: job.status,
            dry_run: job.dry_run,
            stats: job.stats,
            started_at: iso8601(job.started_at),
            finished_at: job.finished_at.map(iso8601),
        }
    }
}

/// `GET /api/imports/twenty/status`.
#[derive(Debug, Clone, Serialize)]
pub struct StatusResponse {
    pub source: String,
    /// `true` solo si la URL base y la API key están configuradas.
    pub configured: bool,
    /// Host del origen (sin credenciales); `None` si no hay URL base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Resultado de una lectura real de una fila contra Twenty.
    pub connected: bool,
    /// Motivo saneado cuando `connected` es `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Soporte por entidad (incluye `deals` bloqueada).
    pub entities: Vec<EntityStatus>,
    /// Último job (incluida una previsualización no persistida).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_job: Option<JobSummary>,
}

/// Estado por entidad: `deals` viaja bloqueada salvo que el cuerpo aporte un
/// mapeo explícito de línea de negocio. El estado no conoce la petición, así
/// que publica el caso por defecto (bloqueada) con el motivo completo.
pub fn entity_statuses() -> Vec<EntityStatus> {
    Entity::ALL
        .into_iter()
        .map(|entity| {
            if entity.supported() {
                EntityStatus {
                    entity: entity.as_str().to_owned(),
                    supported: true,
                    code: None,
                    message: match entity {
                        Entity::Companies => {
                            "nombre, dominio, ciudad, país, dirección y código postal; dedupe por external_ids.twenty y dominio".to_owned()
                        }
                        Entity::Contacts => {
                            "nombre, email, teléfono, puesto, LinkedIn y empresa resuelta por external_ids.twenty de la empresa".to_owned()
                        }
                        Entity::Tasks => {
                            "título, fecha límite (dueAt) y estado TODO/DONE como actividades kind=task; empresa resuelta por taskTargets y external_ids.twenty".to_owned()
                        }
                        Entity::Notes => {
                            "título, markdown y fecha de creación como actividades kind=interaction, type=note; empresa y contactos resueltos por noteTargets".to_owned()
                        }
                        Entity::Timeline => {
                            "histórico de timelineActivities como interacciones con occurred_at=happensAt; nunca genera tareas abiertas".to_owned()
                        }
                        Entity::Deals => unreachable!("deals sin mapeo no está soportada"),
                    },
                }
            } else {
                EntityStatus {
                    entity: entity.as_str().to_owned(),
                    supported: false,
                    code: Some(DEAL_BLOCK_CODE.to_owned()),
                    message: DEAL_BLOCK_MESSAGE.to_owned(),
                }
            }
        })
        .collect()
}

/// Bloqueos derivados de las entidades pedidas.
///
/// `deal_mapping` es `true` cuando el cuerpo trae mapa o slug por defecto: en
/// ese caso `deals` se procesa y no viaja como bloqueada.
pub fn blocked_for(entities: &[Entity], deal_mapping: bool) -> Vec<BlockedEntity> {
    entities
        .iter()
        .filter(|entity| !entity.supported_with(deal_mapping))
        .map(|entity| BlockedEntity {
            entity: entity.as_str().to_owned(),
            code: DEAL_BLOCK_CODE.to_owned(),
            message: DEAL_BLOCK_MESSAGE.to_owned(),
        })
        .collect()
}

/// Los bloqueos también viajan en `issues` para que el informe los muestre
/// aunque el cliente no conozca el campo `blocked`.
pub fn blocked_issues(entities: &[Entity], deal_mapping: bool) -> Vec<ImportIssue> {
    blocked_for(entities, deal_mapping)
        .into_iter()
        .map(|blocked| ImportIssue {
            entity: blocked.entity,
            external_id: None,
            code: blocked.code,
            message: blocked.message,
        })
        .collect()
}

pub(crate) fn bad_request(message: String) -> AppError {
    AppError::new("validation_failed", StatusCode::BAD_REQUEST, message)
}

/// ISO-8601 con la misma forma que el resto de la API.
pub(crate) fn iso8601(value: mongodb::bson::DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(entities: &[&str], policy: Option<Policy>, limit: Option<u32>) -> ImportRequest {
        ImportRequest {
            entities: entities.iter().map(|value| (*value).to_owned()).collect(),
            policy,
            limit_per_entity: limit,
            ..ImportRequest::default()
        }
    }

    #[test]
    fn defaults_to_skip_and_all_rows() {
        let validated = request(&["companies"], None, None)
            .validate()
            .expect("cuerpo válido");
        assert_eq!(validated.policy, Policy::Skip);
        assert_eq!(validated.limit_per_entity, None);
        assert_eq!(validated.entities, vec![Entity::Companies]);
    }

    #[test]
    fn rejects_empty_unknown_and_zero_limit() {
        assert_eq!(
            request(&[], None, None).validate().unwrap_err().code,
            "validation_failed"
        );
        assert_eq!(
            request(&["companies", "invoices"], None, None)
                .validate()
                .unwrap_err()
                .code,
            "validation_failed"
        );
        assert_eq!(
            request(&["companies"], None, Some(0))
                .validate()
                .unwrap_err()
                .code,
            "validation_failed"
        );
    }

    #[test]
    fn collapses_duplicates_preserving_order() {
        let validated = request(&["contacts", "companies", "contacts"], None, Some(5))
            .validate()
            .expect("cuerpo válido");
        assert_eq!(
            validated.entities,
            vec![Entity::Contacts, Entity::Companies]
        );
    }

    #[test]
    fn deals_are_blocked_with_an_explicit_reason() {
        let validated = request(&["companies", "deals"], Some(Policy::Overwrite), None)
            .validate()
            .expect("cuerpo válido");
        let blocked = blocked_for(&validated.entities, validated.deals_enabled());
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].entity, "deals");
        assert_eq!(blocked[0].code, DEAL_BLOCK_CODE);
        assert!(blocked[0].message.contains("business_line_id"));
        assert!(!Entity::Deals.supported());
    }

    #[test]
    fn an_explicit_line_mapping_unblocks_deals() {
        let validated = ImportRequest {
            entities: vec!["companies".to_owned(), "deals".to_owned()],
            policy: None,
            limit_per_entity: None,
            deal_business_lines: Some(HashMap::from([(
                "t-o-1".to_owned(),
                "  rutas  ".to_owned(),
            )])),
            deal_business_line_default: Some("   ".to_owned()),
        }
        .validate()
        .expect("cuerpo válido");

        assert!(validated.deals_enabled());
        assert_eq!(validated.deal_slug_for("t-o-1"), Some("rutas"));
        assert_eq!(
            validated.deal_slug_for("t-o-2"),
            None,
            "sin default no se inventa una línea para el resto"
        );
        assert!(blocked_for(&validated.entities, validated.deals_enabled()).is_empty());
        assert!(
            has_no_blocked_issues(&validated),
            "un mapeo explícito no deja incidencias de bloqueo"
        );
    }

    fn has_no_blocked_issues(validated: &ValidatedRequest) -> bool {
        blocked_issues(&validated.entities, validated.deals_enabled()).is_empty()
    }

    #[test]
    fn a_default_slug_covers_opportunities_missing_from_the_map() {
        let validated = ImportRequest {
            entities: vec!["deals".to_owned()],
            policy: None,
            limit_per_entity: None,
            deal_business_lines: Some(HashMap::new()),
            deal_business_line_default: Some("software".to_owned()),
        }
        .validate()
        .expect("cuerpo válido");

        assert!(validated.deals_enabled());
        assert_eq!(
            validated.deal_business_lines, None,
            "un mapa vacío equivale a no mandar mapa"
        );
        assert_eq!(validated.deal_slug_for("cualquiera"), Some("software"));
    }

    #[test]
    fn an_empty_map_is_not_a_mapping() {
        let validated = ImportRequest {
            entities: vec!["deals".to_owned()],
            policy: None,
            limit_per_entity: None,
            deal_business_lines: Some(HashMap::from([(String::new(), String::new())])),
            deal_business_line_default: None,
        }
        .validate()
        .expect("cuerpo válido");

        assert!(!validated.deals_enabled());
        assert_eq!(validated.deal_slug_for("x"), None);
        assert_eq!(
            blocked_for(&validated.entities, validated.deals_enabled()).len(),
            1,
            "sin mapeo real sigue bloqueada"
        );
    }

    #[test]
    fn tasks_notes_and_timeline_are_supported_entities() {
        let validated = request(
            &["tasks", "notes", "timeline", "companies"],
            Some(Policy::Skip),
            Some(10),
        )
        .validate()
        .expect("cuerpo válido");

        assert_eq!(
            validated.entities,
            vec![
                Entity::Tasks,
                Entity::Notes,
                Entity::Timeline,
                Entity::Companies
            ]
        );
        for entity in [Entity::Tasks, Entity::Notes, Entity::Timeline] {
            assert!(
                entity.supported(),
                "{} no requiere bloqueo",
                entity.as_str()
            );
        }
        assert!(
            blocked_for(&validated.entities, false).is_empty(),
            "las actividades no se bloquean"
        );
        assert_eq!(
            Entity::parse("TIMELINE").expect("se normaliza").as_str(),
            "timeline"
        );
        assert!(Entity::allowed().contains("tasks"));
    }
}
