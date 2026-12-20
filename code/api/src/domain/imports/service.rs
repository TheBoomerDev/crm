//! Servicio del importador: matcheo, política de conflicto y job durable.
//!
//! Flujo de `run` (docs/IMPORTACION.md §2):
//!
//! 1. valida configuración y cuerpo (la ruta ya validó el cuerpo),
//! 2. rechaza una segunda ejecución simultánea de la misma fuente,
//! 3. inserta el `import_job` como `running`,
//! 4. **lee toda la fuente antes de escribir** (un fallo de autenticación o de
//!    esquema no deja medio import hecho),
//! 5. procesa empresas y después contactos, con la política pedida,
//! 6. cierra el job como `completed` o `failed` con contadores e issues.
//!
//! `preview` comparte exactamente el mismo recorrido con `dry_run = true`: no
//! escribe ni registros ni job. Lo único que cambia es que no llama a
//! `create`/`update`.
//!
//! `deals` solo se procesa cuando el cuerpo trae un mapeo explícito de línea de
//! negocio (`deal_business_lines` y/o `deal_business_line_default`): sin él se
//! mantiene el bloqueo global de [`super::mapping::DEAL_BLOCK_MESSAGE`]. La
//! empresa se resuelve por `external_ids.twenty`, la línea por slug activo y la
//! etapa con la tabla cerrada de [`super::mapping::deal_stage`].
//!
//! `tasks`, `notes` y `timeline` se escriben como **actividades** a través de
//! [`ActivityService`](crate::domain::activities::service::ActivityService), que
//! es quien aplica las invariantes (`task` con `due_at`, `interaction` con
//! `occurred_at` y `status=done`) y la puerta `do_not_contact` de las tareas.
//! El importador solo traduce la fila y resuelve empresa/contactos desde
//! `taskTargets`, `noteTargets` y los `target*` del propio evento.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures_util::TryStreamExt;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document, doc};

use crate::domain::activities::ActorKind;
use crate::domain::activities::dto::CreateActivity;
use crate::domain::activities::model::Activity;
use crate::domain::activities::service::ActivityService;
use crate::domain::business_lines::normalize as line_norm;
use crate::domain::business_lines::repo::BusinessLineRepo;
use crate::domain::companies::normalize as company_norm;
use crate::domain::companies::service::CompanyService;
use crate::domain::contacts::service::ContactService;
use crate::domain::deals::service::DealService;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{
    Entity, ImportReport, JobSummary, StatusResponse, ValidatedRequest, blocked_for,
    blocked_issues, entity_statuses,
};
use super::mapping::{
    self, DEAL_BLOCK_CODE, DEAL_BUSINESS_LINE_UNKNOWN_CODE, DEAL_COMPANY_UNRESOLVED_CODE, Mapped,
    NOTE_COMPANY_UNRESOLVED_CODE, RowIssue, SOURCE, TASK_COMPANY_UNRESOLVED_CODE,
    TIMELINE_TARGET_UNRESOLVED_CODE,
};
use super::model::{ImportIssue, ImportJob, ImportStats, JobStatus, Policy};
use super::repo::JobRepo;
use super::twenty::{
    TwentyClient, TwentyCompany, TwentyNote, TwentyNoteTarget, TwentyOpportunity, TwentyPerson,
    TwentyTask, TwentyTaskTarget, TwentyTimelineActivity,
};

/// Un `running` más viejo que esto se considera huérfano y no bloquea.
const STALE_RUNNING: Duration = Duration::from_secs(30 * 60);

/// Resultado interno de una pasada (dry run o real).
#[derive(Debug, Default)]
struct Execution {
    stats: ImportStats,
    issues: Vec<ImportIssue>,
    created_ids: Vec<String>,
}

impl Execution {
    fn issue(&mut self, entity: &str, external_id: Option<&str>, issue: RowIssue) {
        self.issues.push(ImportIssue {
            entity: entity.to_owned(),
            external_id: external_id.map(str::to_owned),
            code: issue.code,
            message: issue.message,
        });
    }

    fn failed(&mut self, entity: &str, external_id: Option<&str>, error: &AppError) {
        self.stats.failed += 1;
        self.issue(
            entity,
            external_id,
            RowIssue::new(&error.code, error.message.clone()),
        );
    }
}

/// Vínculo de una tarea/nota/evento de timeline con los registros de Twenty.
///
/// Todo son ids **de Twenty**: la traducción a `_id` del CRM la hace
/// [`Targets`]. Las tres relaciones son opcionales y se combinan: una tarea
/// puede apuntar a empresa y persona a la vez.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TargetRef {
    company: Option<String>,
    person: Option<String>,
    opportunity: Option<String>,
    note: Option<String>,
    task: Option<String>,
}

impl TargetRef {
    fn from_task_target(row: &TwentyTaskTarget) -> Self {
        Self {
            company: row.target_company_id.clone(),
            person: row.target_person_id.clone(),
            opportunity: row.target_opportunity_id.clone(),
            ..Self::default()
        }
    }

    fn from_note_target(row: &TwentyNoteTarget) -> Self {
        Self {
            company: row.target_company_id.clone(),
            person: row.target_person_id.clone(),
            opportunity: row.target_opportunity_id.clone(),
            ..Self::default()
        }
    }

    fn from_timeline(row: &TwentyTimelineActivity) -> Self {
        Self {
            company: row.target_company_id.clone(),
            person: row.target_person_id.clone(),
            opportunity: row.target_opportunity_id.clone(),
            note: row.target_note_id.clone(),
            task: row.target_task_id.clone(),
        }
    }

    /// Rellena solo los huecos: varias filas de `taskTargets`/`noteTargets`
    /// para el mismo registro se fusionan sin pisar lo ya resuelto.
    fn merge(&mut self, other: &Self) {
        merge_slot(&mut self.company, &other.company);
        merge_slot(&mut self.person, &other.person);
        merge_slot(&mut self.opportunity, &other.opportunity);
        merge_slot(&mut self.note, &other.note);
        merge_slot(&mut self.task, &other.task);
    }

    fn is_empty(&self) -> bool {
        self.company.is_none()
            && self.person.is_none()
            && self.opportunity.is_none()
            && self.note.is_none()
            && self.task.is_none()
    }
}

fn merge_slot(slot: &mut Option<String>, incoming: &Option<String>) {
    if slot.is_none() {
        *slot = incoming.clone();
    }
}

/// Contacto del CRM resuelto por `external_ids.twenty` de la persona.
#[derive(Debug, Clone)]
struct ContactRef {
    id: String,
    company_id: Option<String>,
}

/// Traducciones necesarias para convertir una fila en una actividad.
///
/// Se cargan **antes** de escribir y en lote: ni una consulta por fila ni una
/// empresa inventada. Los ids de persona/oportunidad que no estén en el CRM se
/// completan con las entidades de Twenty (personas y oportunidades), que sí
/// traen su `companyId`.
#[derive(Debug, Default)]
struct Targets {
    /// Id de empresa de Twenty → `_id` de empresa del CRM.
    companies: HashMap<String, String>,
    /// Id de persona de Twenty → contacto del CRM (y su empresa).
    contacts: HashMap<String, ContactRef>,
    /// Id de persona de Twenty → id de empresa de Twenty.
    person_company: HashMap<String, String>,
    /// Id de oportunidad de Twenty → `_id` de empresa del CRM (deal importado).
    deal_company: HashMap<String, String>,
    /// Id de oportunidad de Twenty → id de empresa de Twenty.
    opp_company: HashMap<String, String>,
    notes: HashMap<String, TargetRef>,
    tasks: HashMap<String, TargetRef>,
}

impl Targets {
    /// Carga vínculos y empresas para las filas pedidas.
    ///
    /// `taskTargets`/`noteTargets` son tablas de relación aparte; sin ellas no
    /// se puede resolver la empresa sin adivinar. Las personas y oportunidades
    /// solo se leen cuando alguna fila las referencia.
    async fn load(
        db: &Database,
        client: &TwentyClient,
        tasks: &[TwentyTask],
        notes: &[TwentyNote],
        timeline: &[TwentyTimelineActivity],
    ) -> Result<Self, AppError> {
        let mut targets = Self::default();

        if !tasks.is_empty() || !timeline.is_empty() {
            for row in client.task_targets().await? {
                if let Some(task_id) = row.task_id.clone() {
                    targets
                        .tasks
                        .entry(task_id)
                        .or_default()
                        .merge(&TargetRef::from_task_target(&row));
                }
            }
        }

        if !notes.is_empty() || !timeline.is_empty() {
            for row in client.note_targets().await? {
                if let Some(note_id) = row.note_id.clone() {
                    targets
                        .notes
                        .entry(note_id)
                        .or_default()
                        .merge(&TargetRef::from_note_target(&row));
                }
            }
        }

        let mut company_ids: HashSet<String> = HashSet::new();
        let mut person_ids: HashSet<String> = HashSet::new();
        let mut opportunity_ids: HashSet<String> = HashSet::new();

        for row in tasks {
            if let Some(reference) = targets.tasks.get(&row.id) {
                targets.collect_ids(
                    reference,
                    &mut company_ids,
                    &mut person_ids,
                    &mut opportunity_ids,
                );
            }
        }
        for row in notes {
            if let Some(reference) = targets.notes.get(&row.id) {
                targets.collect_ids(
                    reference,
                    &mut company_ids,
                    &mut person_ids,
                    &mut opportunity_ids,
                );
            }
        }
        for row in timeline {
            targets.collect_ids(
                &TargetRef::from_timeline(row),
                &mut company_ids,
                &mut person_ids,
                &mut opportunity_ids,
            );
        }

        targets.companies = preload_external_map(
            db,
            "companies",
            &company_ids.into_iter().collect::<Vec<_>>(),
        )
        .await?;
        targets.contacts =
            preload_contact_refs(db, &person_ids.iter().cloned().collect::<Vec<_>>()).await?;
        targets.deal_company =
            preload_deal_companies(db, &opportunity_ids.iter().cloned().collect::<Vec<_>>())
                .await?;

        // Solo se leen las entidades completas cuando hay ids que resolver por
        // esa vía: son tablas pequeñas (personas 2.155, oportunidades 59).
        if !person_ids.is_empty() {
            for person in client.people(None).await? {
                if let Some(company_id) = person.company_id {
                    targets.person_company.insert(person.id, company_id);
                }
            }
        }
        if !opportunity_ids.is_empty() {
            for opportunity in client.opportunities(None).await? {
                if let Some(company_id) = opportunity.company_id {
                    targets.opp_company.insert(opportunity.id, company_id);
                }
            }
        }

        Ok(targets)
    }

    /// Añade los ids de un vínculo expandido a los conjuntos de precarga.
    fn collect_ids(
        &self,
        reference: &TargetRef,
        companies: &mut HashSet<String>,
        persons: &mut HashSet<String>,
        opportunities: &mut HashSet<String>,
    ) {
        let expanded = self.expand(reference);
        if let Some(company) = expanded.company {
            companies.insert(company);
        }
        if let Some(person) = expanded.person {
            persons.insert(person);
        }
        if let Some(opportunity) = expanded.opportunity {
            opportunities.insert(opportunity);
        }
    }

    /// Añade el destino de la nota/tarea enlazada, una sola vez.
    fn expand(&self, reference: &TargetRef) -> TargetRef {
        let mut expanded = reference.clone();
        if let Some(note) = reference.note.as_deref()
            && let Some(target) = self.notes.get(note)
        {
            expanded.merge(target);
        }
        if let Some(task) = reference.task.as_deref()
            && let Some(target) = self.tasks.get(task)
        {
            expanded.merge(target);
        }
        expanded
    }

    /// `_id` de empresa del CRM para el vínculo, si se puede resolver.
    fn company_for(
        &self,
        reference: &TargetRef,
        extra_companies: &HashMap<String, String>,
        planned: &HashSet<String>,
    ) -> Option<String> {
        let expanded = self.expand(reference);

        if let Some(company) = expanded.company.as_deref()
            && let Some(id) = self.company_id(company, extra_companies, planned)
        {
            return Some(id);
        }

        if let Some(person) = expanded.person.as_deref() {
            if let Some(contact) = self.contacts.get(person)
                && let Some(company_id) = contact.company_id.clone()
            {
                return Some(company_id);
            }
            if let Some(company) = self.person_company.get(person)
                && let Some(id) = self.company_id(company, extra_companies, planned)
            {
                return Some(id);
            }
        }

        if let Some(opportunity) = expanded.opportunity.as_deref() {
            if let Some(company_id) = self.deal_company.get(opportunity) {
                return Some(company_id.clone());
            }
            if let Some(company) = self.opp_company.get(opportunity)
                && let Some(id) = self.company_id(company, extra_companies, planned)
            {
                return Some(id);
            }
        }

        None
    }

    fn company_id(
        &self,
        external: &str,
        extra_companies: &HashMap<String, String>,
        planned: &HashSet<String>,
    ) -> Option<String> {
        self.companies
            .get(external)
            .or_else(|| extra_companies.get(external))
            .cloned()
            .or_else(|| {
                // En `dry_run` la empresa aún no existe: se cuenta como
                // resoluble si está planificada en esta misma pasada.
                planned
                    .contains(external)
                    .then(|| format!("planned:{external}"))
            })
    }

    /// Contactos del CRM implicados (solo personas ya importadas).
    fn contacts_for(&self, reference: &TargetRef) -> Vec<String> {
        let expanded = self.expand(reference);
        expanded
            .person
            .as_deref()
            .and_then(|person| self.contacts.get(person))
            .map(|contact| vec![contact.id.clone()])
            .unwrap_or_default()
    }
}

/// Servicio de importación sobre una base y una configuración dadas.
#[derive(Clone)]
pub struct ImportService {
    db: Database,
    base_url: Option<String>,
    api_key: Option<String>,
}

impl ImportService {
    /// Construye el servicio con los valores ya validados de la configuración.
    pub fn new(db: Database, base_url: Option<String>, api_key: Option<String>) -> Self {
        Self {
            db,
            base_url,
            api_key,
        }
    }

    /// Atajo desde el estado de la aplicación (no clona secretos a logs).
    pub fn from_state(state: &AppState) -> Self {
        Self::new(
            state.db.clone(),
            state.config.twenty_base_url.clone(),
            state.config.twenty_api_key().map(str::to_owned),
        )
    }

    pub fn configured(&self) -> bool {
        self.base_url.is_some() && self.api_key.is_some()
    }

    fn client(&self) -> Result<TwentyClient, AppError> {
        let (Some(base_url), Some(token)) = (self.base_url.as_deref(), self.api_key.as_deref())
        else {
            return Err(AppError::new(
                "source_not_configured",
                axum::http::StatusCode::BAD_REQUEST,
                "Twenty no está configurado: define CRM_TWENTY_BASE_URL y CRM_TWENTY_API_KEY",
            ));
        };
        TwentyClient::new(base_url, token)
    }

    /// `GET /api/imports/twenty/status` — configuración, conectividad y último job.
    pub async fn status(&self) -> StatusResponse {
        let connected;
        let error;
        match self.client() {
            Ok(client) => match client.probe().await {
                Ok(()) => {
                    connected = true;
                    error = None;
                }
                Err(err) => {
                    connected = false;
                    error = Some(err.message);
                }
            },
            Err(err) => {
                connected = false;
                error = Some(err.message);
            }
        }

        let last_job = JobRepo::new(&self.db)
            .latest(SOURCE)
            .await
            .ok()
            .flatten()
            .map(|job| JobSummary::from_job(&job));

        StatusResponse {
            source: SOURCE.to_owned(),
            configured: self.configured(),
            base_url: self.base_url.as_deref().map(TwentyClient::host_of),
            connected,
            error,
            entities: entity_statuses(),
            last_job,
        }
    }

    /// Job por id, para `GET /api/imports/jobs/:id`.
    pub async fn job(&self, id: &str) -> Result<ImportReport, AppError> {
        let job = JobRepo::new(&self.db).get(id).await?.ok_or_else(|| {
            AppError::not_found(format!("job de importación no encontrado: {id}"))
        })?;
        let blocked = blocked_for(&entity_names(&job.entities), job.deal_business_line_mapped);
        Ok(ImportReport::from_job(&job, blocked))
    }

    /// Recorre y matchea sin escribir nada.
    pub async fn preview(
        &self,
        request: &ValidatedRequest,
        actor: &str,
    ) -> Result<ImportReport, AppError> {
        let client = self.client()?;
        let started_at = DateTime::now();
        let execution = self.execute(&client, request, true, actor).await?;
        let mut issues = execution.issues;
        issues.extend(blocked_issues(&request.entities, request.deals_enabled()));

        Ok(ImportReport {
            id: "preview".to_owned(),
            source: SOURCE.to_owned(),
            status: JobStatus::Completed,
            dry_run: true,
            entities: request
                .entities
                .iter()
                .map(|e| e.as_str().to_owned())
                .collect(),
            policy: request.policy,
            stats: execution.stats,
            issues,
            created_ids: Vec::new(),
            base_url: client.host(),
            limit_per_entity: request.limit_per_entity,
            started_at: super::dto::iso8601(started_at),
            finished_at: Some(super::dto::iso8601(DateTime::now())),
            created_by: actor.to_owned(),
            blocked: blocked_for(&request.entities, request.deals_enabled()),
            error: None,
        })
    }

    /// Importa y deja el job en `import_jobs`.
    pub async fn run(
        &self,
        request: &ValidatedRequest,
        actor: &str,
    ) -> Result<ImportReport, AppError> {
        let client = self.client()?;
        let repo = JobRepo::new(&self.db);

        let since = DateTime::from_millis(
            DateTime::now().timestamp_millis() - STALE_RUNNING.as_millis() as i64,
        );
        if let Some(running) = repo.running_since(SOURCE, since).await? {
            return Err(AppError::new(
                "import_in_progress",
                axum::http::StatusCode::CONFLICT,
                format!("ya hay una importación de Twenty en curso (job {running})"),
            )
            .with_details(serde_json::json!({ "job_id": running })));
        }

        let started_at = DateTime::now();
        let mut job = ImportJob {
            id: uuid::Uuid::now_v7().to_string(),
            source: SOURCE.to_owned(),
            status: JobStatus::Running,
            dry_run: false,
            entities: request
                .entities
                .iter()
                .map(|e| e.as_str().to_owned())
                .collect(),
            policy: request.policy,
            stats: ImportStats::default(),
            issues: Vec::new(),
            created_ids: Vec::new(),
            base_url: client.host(),
            limit_per_entity: request.limit_per_entity,
            deal_business_line_mapped: request.deals_enabled(),
            started_at,
            finished_at: None,
            created_by: actor.to_owned(),
            error: None,
        };
        repo.insert(&job).await?;

        match self.execute(&client, request, false, actor).await {
            Ok(execution) => {
                job.status = JobStatus::Completed;
                job.stats = execution.stats;
                job.issues = execution.issues;
                job.issues
                    .extend(blocked_issues(&request.entities, request.deals_enabled()));
                job.created_ids = execution.created_ids;
                job.finished_at = Some(DateTime::now());
                repo.finish(&job).await?;
                Ok(ImportReport::from_job(
                    &job,
                    blocked_for(&request.entities, request.deals_enabled()),
                ))
            }
            Err(err) => {
                // Un error fatal (credencial, esquema, red) cierra el job para
                // que la UI no lo deje «running» para siempre.
                job.status = JobStatus::Failed;
                job.error = Some(err.message.clone());
                job.finished_at = Some(DateTime::now());
                let _ = repo.finish(&job).await;
                Err(err.with_details(serde_json::json!({ "job_id": job.id })))
            }
        }
    }

    /// Recorrido compartido por `preview` y `run`.
    async fn execute(
        &self,
        client: &TwentyClient,
        request: &ValidatedRequest,
        dry_run: bool,
        actor: &str,
    ) -> Result<Execution, AppError> {
        // Leer **todo** antes de escribir: un fallo de la fuente no deja un
        // import a medias.
        let company_rows = if request.entities.contains(&Entity::Companies) {
            client.companies(request.limit_per_entity).await?
        } else {
            Vec::new()
        };
        let person_rows = if request.entities.contains(&Entity::Contacts) {
            client.people(request.limit_per_entity).await?
        } else {
            Vec::new()
        };
        let deal_rows = if request.entities.contains(&Entity::Deals) && request.deals_enabled() {
            client.opportunities(request.limit_per_entity).await?
        } else {
            Vec::new()
        };
        let task_rows = if request.entities.contains(&Entity::Tasks) {
            client.tasks(request.limit_per_entity).await?
        } else {
            Vec::new()
        };
        let note_rows = if request.entities.contains(&Entity::Notes) {
            client.notes(request.limit_per_entity).await?
        } else {
            Vec::new()
        };
        let timeline_rows = if request.entities.contains(&Entity::Timeline) {
            client.timeline_activities(request.limit_per_entity).await?
        } else {
            Vec::new()
        };

        // Vínculos y traducciones de las actividades, también antes de escribir.
        let mut targets =
            if task_rows.is_empty() && note_rows.is_empty() && timeline_rows.is_empty() {
                Targets::default()
            } else {
                Targets::load(&self.db, client, &task_rows, &note_rows, &timeline_rows).await?
            };

        let companies = CompanyService::from_db(&self.db);
        let contacts = ContactService::from_db(&self.db);
        let mut execution = Execution::default();

        let mut company_by_external = preload_external_map(
            &self.db,
            "companies",
            &external_ids_of_companies(&company_rows),
        )
        .await?;
        let mut planned_domains: HashSet<String> = HashSet::new();
        let mut planned_companies: HashSet<String> = HashSet::new();

        for row in &company_rows {
            import_company(
                &companies,
                row,
                request,
                dry_run,
                actor,
                &mut execution,
                &mut company_by_external,
                &mut planned_domains,
                &mut planned_companies,
            )
            .await?;
        }

        if !person_rows.is_empty() {
            import_contacts(
                &contacts,
                &self.db,
                &person_rows,
                request,
                dry_run,
                actor,
                &mut execution,
                &company_by_external,
                &planned_companies,
                &mut targets,
            )
            .await?;
        }

        if !deal_rows.is_empty() {
            import_deals(
                &DealService::from_db(&self.db),
                &self.db,
                &deal_rows,
                request,
                dry_run,
                actor,
                &mut execution,
                &company_by_external,
                &planned_companies,
            )
            .await?;
        }

        let activities = ActivityService::from_db(&self.db);

        if !task_rows.is_empty() {
            let rows = prepare_tasks(
                &task_rows,
                &targets,
                &company_by_external,
                &planned_companies,
            );
            write_activities(
                &activities,
                &self.db,
                "task",
                rows,
                request,
                dry_run,
                actor,
                &mut execution,
            )
            .await?;
        }

        if !note_rows.is_empty() {
            let rows = prepare_notes(
                &note_rows,
                &targets,
                &company_by_external,
                &planned_companies,
            );
            write_activities(
                &activities,
                &self.db,
                "note",
                rows,
                request,
                dry_run,
                actor,
                &mut execution,
            )
            .await?;
        }

        if !timeline_rows.is_empty() {
            let rows = prepare_timeline(
                &timeline_rows,
                &targets,
                &company_by_external,
                &planned_companies,
            );
            write_activities(
                &activities,
                &self.db,
                "timeline",
                rows,
                request,
                dry_run,
                actor,
                &mut execution,
            )
            .await?;
        }

        Ok(execution)
    }
}

/// Una fila preparada: su id externo y el resultado de mapearla.
type PreparedRow = (String, Result<Mapped<CreateActivity>, RowIssue>);

/// Tareas de Twenty → `CreateActivity` con empresa y contactos resueltos.
///
/// Sin empresa no se escribe: una tarea sin a quién servir es una fila que el
/// CRM no puede colocar en ninguna ficha. El código es el equivalente de
/// [`DEAL_COMPANY_UNRESOLVED_CODE`] para tareas.
fn prepare_tasks(
    rows: &[TwentyTask],
    targets: &Targets,
    extra_companies: &HashMap<String, String>,
    planned: &HashSet<String>,
) -> Vec<PreparedRow> {
    rows.iter()
        .map(|row| {
            let reference = targets.tasks.get(&row.id).cloned().unwrap_or_default();
            let mapped = match targets.company_for(&reference, extra_companies, planned) {
                Some(company_id) => {
                    mapping::task_from(row, company_id, targets.contacts_for(&reference))
                }
                None => Err(RowIssue::new(
                    TASK_COMPANY_UNRESOLVED_CODE,
                    task_company_message(&row.id, &reference),
                )),
            };
            (row.id.clone(), mapped)
        })
        .collect()
}

fn task_company_message(external_id: &str, reference: &TargetRef) -> String {
    if reference.is_empty() {
        format!(
            "la tarea de Twenty {external_id} no apunta a ninguna empresa (taskTargets) y \
             activities exige empresa para una tarea"
        )
    } else {
        format!(
            "la empresa de la tarea de Twenty {external_id} no está importada: incluye companies \
             en la misma ejecución o impórtala antes"
        )
    }
}

/// Notas de Twenty → `CreateActivity` (`type=note`).
///
/// La nota es contexto: si apunta a una empresa que no está importada se
/// registra igualmente sin empresa, con la incidencia
/// [`NOTE_COMPANY_UNRESOLVED_CODE`] para que el hueco quede a la vista en vez
/// de perderse.
fn prepare_notes(
    rows: &[TwentyNote],
    targets: &Targets,
    extra_companies: &HashMap<String, String>,
    planned: &HashSet<String>,
) -> Vec<PreparedRow> {
    rows.iter()
        .map(|row| {
            let reference = targets.notes.get(&row.id).cloned().unwrap_or_default();
            let company_id = targets.company_for(&reference, extra_companies, planned);
            let warning = (company_id.is_none() && !reference.is_empty()).then(|| {
                RowIssue::new(
                    NOTE_COMPANY_UNRESOLVED_CODE,
                    format!(
                        "la nota de Twenty {} apunta a una empresa o persona que no está \
                         importada: entra como contexto sin empresa",
                        row.id
                    ),
                )
            });
            let mapped =
                mapping::note_from(row, company_id, targets.contacts_for(&reference), warning);
            (row.id.clone(), mapped)
        })
        .collect()
}

/// Timeline de Twenty → interacciones históricas, sin generar pendientes.
fn prepare_timeline(
    rows: &[TwentyTimelineActivity],
    targets: &Targets,
    extra_companies: &HashMap<String, String>,
    planned: &HashSet<String>,
) -> Vec<PreparedRow> {
    rows.iter()
        .map(|row| {
            let reference = TargetRef::from_timeline(row);
            let company_id = targets.company_for(&reference, extra_companies, planned);
            let contact_ids = targets.contacts_for(&reference);
            // Un evento sin destino importable NO se tira: el histórico es lo que
            // explica en qué punto está una empresa, y perderlo por no poder
            // colgarlo de una ficha es peor que dejarlo huérfano con una marca.
            // Antes se descartaba con `timeline_target_unresolved`; ahora entra
            // como interacción sin empresa/contacto y el aviso queda en el job.
            let mapped = mapping::timeline_from(row, company_id, contact_ids).map(|mut mapped| {
                if mapped.value.company_id.is_none() {
                    mapped.warnings.push(RowIssue::new(
                        TIMELINE_TARGET_UNRESOLVED_CODE,
                        format!(
                            "la actividad de timeline {} no apunta a ninguna empresa o contacto \
                             importado: entra como interacción huérfana para no perder el histórico",
                            row.id
                        ),
                    ));
                }
                mapped
            });
            (row.id.clone(), mapped)
        })
        .collect()
}

/// Escribe (o refresca) las actividades de un lote respetando la política.
///
/// Idempotencia: se precargan las actividades ya importadas por
/// `external_ids.twenty` y se saltan; una segunda pasada cuenta `skipped` sin
/// duplicar. Si el servicio de actividades rechaza una fila (por ejemplo
/// `do_not_contact` en una tarea), se anota y se sigue con el resto.
#[allow(clippy::too_many_arguments)]
async fn write_activities(
    activities: &ActivityService,
    db: &Database,
    entity: &str,
    rows: Vec<PreparedRow>,
    request: &ValidatedRequest,
    dry_run: bool,
    actor: &str,
    execution: &mut Execution,
) -> Result<(), AppError> {
    let external_ids: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
    let existing = preload_activities(db, &external_ids).await?;
    let mut planned: HashSet<String> = HashSet::new();

    for (external_id, mapped) in rows {
        let Mapped {
            value: input,
            warnings,
        } = match mapped {
            Ok(mapped) => mapped,
            Err(issue) => {
                execution.stats.failed += 1;
                execution.issue(entity, Some(&external_id), issue);
                continue;
            }
        };
        for warning in warnings {
            execution.issue(entity, Some(&external_id), warning);
        }

        if planned.contains(&external_id) {
            execution.stats.skipped += 1;
            continue;
        }

        if let Some(activity) = existing.get(&external_id) {
            if request.policy == Policy::Skip {
                execution.stats.skipped += 1;
                continue;
            }
            match mapping::activity_patch(activity, &input, request.policy) {
                None => execution.stats.skipped += 1,
                Some(patch) => {
                    if dry_run {
                        execution.stats.updated += 1;
                    } else {
                        match activities
                            .update(&activity.id, patch, actor, ActorKind::User)
                            .await
                        {
                            Ok(_) => execution.stats.updated += 1,
                            Err(err) => execution.failed(entity, Some(&external_id), &err),
                        }
                    }
                }
            }
            continue;
        }

        if dry_run {
            execution.stats.created += 1;
            planned.insert(external_id);
            continue;
        }

        match activities.create(input, actor, ActorKind::User).await {
            Ok(activity) => {
                execution.stats.created += 1;
                execution.created_ids.push(activity.id.clone());
                planned.insert(external_id);
            }
            Err(err) => execution.failed(entity, Some(&external_id), &err),
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn import_company(
    service: &CompanyService,
    row: &TwentyCompany,
    request: &ValidatedRequest,
    dry_run: bool,
    actor: &str,
    execution: &mut Execution,
    company_by_external: &mut HashMap<String, String>,
    planned_domains: &mut HashSet<String>,
    planned_companies: &mut HashSet<String>,
) -> Result<(), AppError> {
    let Mapped {
        value: input,
        warnings,
    } = match mapping::company_from(row) {
        Ok(mapped) => mapped,
        Err(issue) => {
            execution.stats.failed += 1;
            execution.issue("company", Some(&row.id), issue);
            return Ok(());
        }
    };
    for warning in warnings {
        execution.issue("company", Some(&row.id), warning);
    }

    let domain = match input.domain.as_deref() {
        Some(raw) => match company_norm::domain(raw) {
            Ok(domain) => domain,
            Err(err) => {
                execution.failed("company", Some(&row.id), &err);
                return Ok(());
            }
        },
        None => None,
    };

    // Duplicado dentro de la misma página/lote: se trata como ya existente.
    if planned_companies.contains(&row.id)
        || domain
            .as_deref()
            .is_some_and(|domain| planned_domains.contains(domain))
    {
        execution.stats.skipped += 1;
        return Ok(());
    }

    let existing = match company_by_external.get(&row.id) {
        Some(id) => match service.get(id).await {
            Ok(company) => Some(company),
            Err(err) if err.code == "not_found" => None,
            Err(err) => return Err(err),
        },
        None => match domain.as_deref() {
            Some(domain) => service.repo().find_by_domain(domain).await?,
            None => None,
        },
    };

    if let Some(existing) = existing {
        if request.policy == super::model::Policy::Skip {
            execution.stats.skipped += 1;
            return Ok(());
        }

        let external_ids = merge_external(&existing.external_ids, &row.id);
        match mapping::company_patch(&existing, &input, request.policy, external_ids) {
            None => execution.stats.skipped += 1,
            Some(patch) => {
                if dry_run {
                    execution.stats.updated += 1;
                } else {
                    match service.update(&existing.id, patch, actor).await {
                        Ok(_) => execution.stats.updated += 1,
                        Err(err) if err.code == "conflict" => {
                            execution.stats.skipped += 1;
                            execution.issue(
                                "company",
                                Some(&row.id),
                                RowIssue::new("conflict", err.message),
                            );
                        }
                        Err(err) => execution.failed("company", Some(&row.id), &err),
                    }
                }
            }
        }
        return Ok(());
    }

    if dry_run {
        execution.stats.created += 1;
        planned_companies.insert(row.id.clone());
        if let Some(domain) = domain {
            planned_domains.insert(domain);
        }
        return Ok(());
    }

    match service.create(input, actor).await {
        Ok(company) => {
            execution.stats.created += 1;
            execution.created_ids.push(company.id.clone());
            company_by_external.insert(row.id.clone(), company.id.clone());
            planned_companies.insert(row.id.clone());
            if let Some(domain) = company.domain {
                planned_domains.insert(domain);
            }
        }
        Err(err) if err.code == "conflict" => {
            execution.stats.skipped += 1;
            execution.issue(
                "company",
                Some(&row.id),
                RowIssue::new("conflict", err.message),
            );
        }
        Err(err) => execution.failed("company", Some(&row.id), &err),
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn import_contacts(
    contacts: &ContactService,
    db: &Database,
    rows: &[TwentyPerson],
    request: &ValidatedRequest,
    dry_run: bool,
    actor: &str,
    execution: &mut Execution,
    company_by_external: &HashMap<String, String>,
    planned_companies: &HashSet<String>,
    targets: &mut Targets,
) -> Result<(), AppError> {
    let contact_by_external =
        preload_external_map(db, "contacts", &external_ids_of_people(rows)).await?;
    let company_lookup =
        preload_external_map(db, "companies", &company_ids_of_people(rows)).await?;
    let mut planned_emails: HashSet<String> = HashSet::new();
    let mut planned_contacts: HashSet<String> = HashSet::new();

    for row in rows {
        let Mapped {
            value: mut input,
            warnings,
        } = match mapping::contact_from(row) {
            Ok(mapped) => mapped,
            Err(issue) => {
                execution.stats.failed += 1;
                execution.issue("contact", Some(&row.id), issue);
                continue;
            }
        };
        for warning in warnings {
            execution.issue("contact", Some(&row.id), warning);
        }

        let company_ext = row.company_id.clone();
        let company_id = company_ext
            .as_deref()
            .and_then(|external| company_lookup.get(external))
            .cloned()
            .or_else(|| {
                company_ext
                    .as_deref()
                    .and_then(|external| company_by_external.get(external))
                    .cloned()
            });

        if let Some(external) = company_ext.as_deref()
            && company_id.is_none()
            && !planned_companies.contains(external)
        {
            execution.issue(
                "contact",
                Some(&row.id),
                RowIssue::new(
                    "company_unresolved",
                    format!(
                        "la empresa de Twenty {external} no está importada: el contacto entra \
                         huérfano y se puede enlazar después"
                    ),
                ),
            );
        }

        input.company_id = company_id;

        if planned_contacts.contains(&row.id)
            || input
                .email
                .as_deref()
                .is_some_and(|email| planned_emails.contains(email))
        {
            execution.stats.skipped += 1;
            continue;
        }

        let existing = match contact_by_external.get(&row.id) {
            Some(id) => match contacts.get(id).await {
                Ok(contact) => Some(contact),
                Err(err) if err.code == "not_found" => None,
                Err(err) => return Err(err),
            },
            None => match input.email.as_deref() {
                Some(email) => contacts.find_by_email(email).await?,
                None => None,
            },
        };

        if let Some(existing) = existing {
            if request.policy == super::model::Policy::Skip {
                execution.stats.skipped += 1;
                continue;
            }

            let external_ids = merge_external(&existing.external_ids, &row.id);
            match mapping::contact_patch(
                &existing,
                &input,
                request.policy,
                input.company_id.clone(),
                external_ids,
            ) {
                None => execution.stats.skipped += 1,
                Some(patch) => {
                    if dry_run {
                        execution.stats.updated += 1;
                    } else {
                        match contacts.update(&existing.id, patch, actor).await {
                            Ok(contact) => {
                                execution.stats.updated += 1;
                                targets.contacts.insert(
                                    row.id.clone(),
                                    ContactRef {
                                        id: contact.id,
                                        company_id: contact.company_id,
                                    },
                                );
                            }
                            Err(err) if err.code == "conflict" => {
                                execution.stats.skipped += 1;
                                execution.issue(
                                    "contact",
                                    Some(&row.id),
                                    RowIssue::new("conflict", err.message),
                                );
                            }
                            Err(err) => execution.failed("contact", Some(&row.id), &err),
                        }
                    }
                }
            }
            continue;
        }

        if dry_run {
            execution.stats.created += 1;
            planned_contacts.insert(row.id.clone());
            if let Some(email) = input.email.clone() {
                planned_emails.insert(email);
            }
            continue;
        }

        match contacts.create(input, actor).await {
            Ok(contact) => {
                execution.stats.created += 1;
                execution.created_ids.push(contact.id.clone());
                planned_contacts.insert(row.id.clone());
                targets.contacts.insert(
                    row.id.clone(),
                    ContactRef {
                        id: contact.id.clone(),
                        company_id: contact.company_id.clone(),
                    },
                );
                if let Some(email) = contact.email {
                    planned_emails.insert(email);
                }
            }
            Err(err) if err.code == "conflict" => {
                execution.stats.skipped += 1;
                execution.issue(
                    "contact",
                    Some(&row.id),
                    RowIssue::new("conflict", err.message),
                );
            }
            Err(err) => execution.failed("contact", Some(&row.id), &err),
        }
    }

    Ok(())
}

/// Oportunidades → `deals`, con empresa y línea resueltas.
///
/// Idempotencia: se matchea por `external_ids.twenty` antes de escribir, así
/// que una segunda pasada cuenta `skipped` y no duplica. Una fila que no puede
/// entrar (línea inexistente, empresa no importada, etapa desconocida) deja una
/// [`RowIssue`] con código estable y **no** escribe nada; el resto del lote
/// sigue.
#[allow(clippy::too_many_arguments)]
async fn import_deals(
    deals: &DealService,
    db: &Database,
    rows: &[TwentyOpportunity],
    request: &ValidatedRequest,
    dry_run: bool,
    actor: &str,
    execution: &mut Execution,
    company_by_external: &HashMap<String, String>,
    planned_companies: &HashSet<String>,
) -> Result<(), AppError> {
    let lines = resolve_business_lines(db, rows, request).await?;
    let deal_by_external =
        preload_external_map(db, "deals", &external_ids_of_opportunities(rows)).await?;

    // Empresas ya importadas + las creadas en esta misma ejecución (que aún no
    // están en Mongo cuando `dry_run` es true, por eso se mira `planned`).
    let mut company_lookup =
        preload_external_map(db, "companies", &company_ids_of_opportunities(rows)).await?;
    company_lookup.extend(
        company_by_external
            .iter()
            .map(|(external, id)| (external.clone(), id.clone())),
    );

    let mut planned_deals: HashSet<String> = HashSet::new();

    for row in rows {
        if planned_deals.contains(&row.id) || deal_by_external.contains_key(&row.id) {
            execution.stats.skipped += 1;
            continue;
        }

        let Some(slug) = request.deal_slug_for(&row.id) else {
            execution.stats.failed += 1;
            execution.issue(
                "deal",
                Some(&row.id),
                RowIssue::new(
                    DEAL_BLOCK_CODE,
                    "la oportunidad no tiene línea de negocio asignada: añádela a \
                     deal_business_lines o define deal_business_line_default",
                ),
            );
            continue;
        };

        let Some(line_id) = line_norm::slug(slug)
            .as_deref()
            .and_then(|key| lines.get(key))
            .and_then(Clone::clone)
        else {
            execution.stats.failed += 1;
            execution.issue(
                "deal",
                Some(&row.id),
                RowIssue::new(
                    DEAL_BUSINESS_LINE_UNKNOWN_CODE,
                    format!(
                        "la línea de negocio «{slug}» no existe o está desactivada: crea la línea \
                         (o actívala) antes de importar oportunidades"
                    ),
                ),
            );
            continue;
        };

        let Some(company_external) = row.company_id.as_deref() else {
            execution.stats.failed += 1;
            execution.issue(
                "deal",
                Some(&row.id),
                RowIssue::new(
                    DEAL_COMPANY_UNRESOLVED_CODE,
                    "la oportunidad de Twenty no trae empresa (companyId) y deals.company_id es \
                     obligatorio",
                ),
            );
            continue;
        };

        let company_id = company_lookup.get(company_external).cloned();
        if company_id.is_none() && !(dry_run && planned_companies.contains(company_external)) {
            execution.stats.failed += 1;
            execution.issue(
                "deal",
                Some(&row.id),
                RowIssue::new(
                    DEAL_COMPANY_UNRESOLVED_CODE,
                    format!(
                        "la empresa de Twenty {company_external} no está importada: incluye \
                         companies en la misma ejecución o impórtala antes"
                    ),
                ),
            );
            continue;
        }

        let Mapped {
            value: input,
            warnings,
        } = match mapping::deal_from(row, company_id.clone().unwrap_or_default(), line_id) {
            Ok(mapped) => mapped,
            Err(issue) => {
                execution.stats.failed += 1;
                execution.issue("deal", Some(&row.id), issue);
                continue;
            }
        };
        for warning in warnings {
            execution.issue("deal", Some(&row.id), warning);
        }

        if dry_run {
            execution.stats.created += 1;
            planned_deals.insert(row.id.clone());
            continue;
        }

        let external_ids = HashMap::from([(SOURCE.to_owned(), row.id.clone())]);
        match deals
            .create_with_external_ids(input, external_ids, actor, ActorKind::User)
            .await
        {
            Ok(deal) => {
                execution.stats.created += 1;
                execution.created_ids.push(deal.id.clone());
                planned_deals.insert(row.id.clone());
            }
            Err(err) if err.code == "conflict" => {
                execution.stats.skipped += 1;
                execution.issue(
                    "deal",
                    Some(&row.id),
                    RowIssue::new("conflict", err.message),
                );
            }
            Err(err) => execution.failed("deal", Some(&row.id), &err),
        }
    }

    Ok(())
}

/// Slug normalizado → `_id` de la línea viva y activa (`None` si no vale).
///
/// Una sola consulta por slug distinto; el catálogo tiene decenas de filas, no
/// millones. Se memoriza el fallo para no repetir la búsqueda.
async fn resolve_business_lines(
    db: &Database,
    rows: &[TwentyOpportunity],
    request: &ValidatedRequest,
) -> Result<HashMap<String, Option<String>>, AppError> {
    let repo = BusinessLineRepo::new(db);
    let mut resolved: HashMap<String, Option<String>> = HashMap::new();

    for row in rows {
        let Some(slug) = request.deal_slug_for(&row.id) else {
            continue;
        };
        let Some(key) = line_norm::slug(slug) else {
            continue;
        };
        if resolved.contains_key(&key) {
            continue;
        }
        let id = match repo.find_by_slug(&key).await? {
            Some(line) if line.active => Some(line.id),
            _ => None,
        };
        resolved.insert(key, id);
    }

    Ok(resolved)
}

fn external_ids_of_opportunities(rows: &[TwentyOpportunity]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

/// Empresas referenciadas por las oportunidades, sin repetir.
fn company_ids_of_opportunities(rows: &[TwentyOpportunity]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| row.company_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect()
}

/// Empresas activas ya importadas con esos `external_ids.twenty`, en una
/// sola consulta (el índice de empresas no cubre todavía `external_ids`).
fn external_ids_of_companies(rows: &[TwentyCompany]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

fn external_ids_of_people(rows: &[TwentyPerson]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

/// Empresas referenciadas por los contactos (`people.companyId`), sin repetir.
fn company_ids_of_people(rows: &[TwentyPerson]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| row.company_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect()
}

/// `external_ids.twenty` → `_id` de los documentos activos de una colección.
///
/// Una sola consulta por colección y lote: no se hace un `find` por fila.
async fn preload_external_map(
    db: &Database,
    collection: &str,
    ids: &[String],
) -> Result<HashMap<String, String>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut cursor = db
        .collection::<Document>(collection)
        .find(doc! {
            "deleted_at": Bson::Null,
            "external_ids.twenty": { "$in": ids },
        })
        .await
        .map_err(|err| {
            AppError::internal(format!("MongoDB: leer {collection} importadas: {err}"))
        })?;

    let mut map = HashMap::new();
    while let Some(document) = cursor.try_next().await.map_err(|err| {
        AppError::internal(format!("MongoDB: leer {collection} importadas: {err}"))
    })? {
        let Some(id) = document.get_str("_id").ok() else {
            continue;
        };
        let Some(external) = document
            .get_document("external_ids")
            .ok()
            .and_then(|external| external.get_str("twenty").ok())
        else {
            continue;
        };
        map.insert(external.to_owned(), id.to_owned());
    }

    Ok(map)
}

/// `external_ids.twenty` → documento vivo de `activities`.
///
/// Se precarga completo (no solo el id) para poder decidir la política sin una
/// consulta por fila: con 11k eventos de timeline eso sería inaceptable.
async fn preload_activities(
    db: &Database,
    ids: &[String],
) -> Result<HashMap<String, Activity>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut cursor = db
        .collection::<Activity>("activities")
        .find(doc! {
            "deleted_at": Bson::Null,
            "external_ids.twenty": { "$in": ids },
        })
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer activities importadas: {err}")))?;

    let mut map = HashMap::new();
    while let Some(activity) = cursor
        .try_next()
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer activities importadas: {err}")))?
    {
        if let Some(external) = activity.external_ids.get(SOURCE) {
            map.insert(external.clone(), activity);
        }
    }
    Ok(map)
}

/// `external_ids.twenty` de la persona → contacto del CRM y su empresa.
async fn preload_contact_refs(
    db: &Database,
    ids: &[String],
) -> Result<HashMap<String, ContactRef>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut cursor = db
        .collection::<Document>("contacts")
        .find(doc! {
            "deleted_at": Bson::Null,
            "external_ids.twenty": { "$in": ids },
        })
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer contactos importados: {err}")))?;

    let mut map = HashMap::new();
    while let Some(document) = cursor
        .try_next()
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer contactos importados: {err}")))?
    {
        let (Ok(id), Some(external)) = (
            document.get_str("_id"),
            document
                .get_document("external_ids")
                .ok()
                .and_then(|external| external.get_str("twenty").ok()),
        ) else {
            continue;
        };
        map.insert(
            external.to_owned(),
            ContactRef {
                id: id.to_owned(),
                company_id: document.get_str("company_id").ok().map(str::to_owned),
            },
        );
    }
    Ok(map)
}

/// `external_ids.twenty` de la oportunidad → `_id` de empresa de su deal.
async fn preload_deal_companies(
    db: &Database,
    ids: &[String],
) -> Result<HashMap<String, String>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut cursor = db
        .collection::<Document>("deals")
        .find(doc! {
            "deleted_at": Bson::Null,
            "external_ids.twenty": { "$in": ids },
        })
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer deals importados: {err}")))?;

    let mut map = HashMap::new();
    while let Some(document) = cursor
        .try_next()
        .await
        .map_err(|err| AppError::internal(format!("MongoDB: leer deals importados: {err}")))?
    {
        let (Some(external), Ok(company_id)) = (
            document
                .get_document("external_ids")
                .ok()
                .and_then(|external| external.get_str("twenty").ok()),
            document.get_str("company_id"),
        ) else {
            continue;
        };
        map.insert(external.to_owned(), company_id.to_owned());
    }
    Ok(map)
}

/// Fusiona los ids externos existentes con el de Twenty.
fn merge_external(existing: &HashMap<String, String>, twenty_id: &str) -> HashMap<String, String> {
    let mut merged = existing.clone();
    merged.insert(SOURCE.to_owned(), twenty_id.to_owned());
    merged
}

/// Nombres de entidad de un job; una entidad desconocida se ignora.
fn entity_names(names: &[String]) -> Vec<Entity> {
    names
        .iter()
        .filter_map(|name| Entity::parse(name).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_external_keeps_other_sources() {
        let existing = HashMap::from([("hubspot".to_owned(), "h1".to_owned())]);
        let merged = merge_external(&existing, "t1");
        assert_eq!(merged.get("hubspot").map(String::as_str), Some("h1"));
        assert_eq!(merged.get("twenty").map(String::as_str), Some("t1"));
    }

    #[test]
    fn unknown_entity_names_are_ignored_by_the_job_reader() {
        let names = vec!["companies".to_owned(), "invoices".to_owned()];
        assert_eq!(entity_names(&names), vec![Entity::Companies]);
    }
}
