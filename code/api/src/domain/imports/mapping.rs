//! Traducción de filas de Twenty a los DTOs de escritura del CRM.
//!
//! Es la parte **pura** del importador: no toca Mongo ni HTTP, así que se puede
//! probar con el JSON exacto que devuelve Twenty. El servicio
//! ([`super::service`]) es quien busca duplicados y llama a los servicios de
//! `companies`/`contacts`/`deals`.
//!
//! Decisiones de mapeo (verificadas contra Twenty v2.38.1; docs/IMPORTACION.md
//! §4 está desactualizado en `employees`/`industry`, que no existen):
//!
//! - `addressCountry` solo se acepta si ya es ISO-3166-1 alfa-2. Traducir
//!   «Spain» → `ES` desde una tabla casera sería adivinar; sin código se deja
//!   vacío.
//! - `companies` no tiene `employees` ni `industry`: `size`/`industry` se dejan
//!   ausentes, nunca se rellenan con una suposición.
//! - Los importes llegan en micros: [`super::twenty::Money::amount`] los divide
//!   una sola vez.
//! - **`deals` exige mapeo explícito de línea de negocio**: `deals.
//!   business_line_id` es obligatorio y Twenty no tiene un campo equivalente.
//!   El cuerpo de la importación trae `deal_business_lines`/`deal_business_line
//!   _default`; sin él, la entidad sigue bloqueada (nunca se elige una línea
//!   por el usuario). La etapa sí se traduce con una tabla cerrada (Twenty no
//!   tiene `LOST`); una etapa desconocida es una incidencia de esa fila, no un
//!   bloqueo global.

use std::collections::HashMap;

use mongodb::bson::DateTime;

use crate::domain::activities::dto::{CreateActivity, UpdateActivity};
use crate::domain::activities::model::{Activity, ActivityStatus, ActivityType, Kind, Priority};
use crate::domain::companies::dto::{CreateCompany, UpdateCompany};
use crate::domain::companies::model::Company;
use crate::domain::contacts::dto::{CreateContact, UpdateContact};
use crate::domain::contacts::model::Contact;
use crate::domain::contacts::normalize as contact_norm;
use crate::domain::deals::dto::CreateDeal;
use crate::domain::deals::model::Stage;
use crate::domain::imports::model::Policy;

use super::twenty::{
    Money, TwentyCompany, TwentyNote, TwentyOpportunity, TwentyPerson, TwentyTask,
    TwentyTimelineActivity,
};

/// Valor de `source` y clave de `external_ids` que firma lo importado.
pub const SOURCE: &str = "twenty";

/// Código estable del bloqueo de oportunidades.
pub const DEAL_BLOCK_CODE: &str = "deal_business_line_unmapped";

/// Motivo del bloqueo de `deals`, tal y como lo lee la UI.
pub const DEAL_BLOCK_MESSAGE: &str = "La entidad deals queda bloqueada: deals.business_line_id \
     es obligatorio y Twenty no aporta una línea de negocio equivalente. Para importar \
     oportunidades hay que asignar la línea explícitamente en el cuerpo (`deal_business_lines` con \
     «oportunidad → slug» o `deal_business_line_default`); sin ese mapeo, elegir una línea por \
     defecto inventaría la relación comercial.";

/// Código por fila: la etapa de Twenty no tiene equivalente en el CRM.
pub const DEAL_STAGE_UNMAPPED_CODE: &str = "deal_stage_unmapped";

/// Código por fila: el slug pedido no corresponde a una línea activa.
pub const DEAL_BUSINESS_LINE_UNKNOWN_CODE: &str = "deal_business_line_unknown";

/// Código por fila: la empresa de la oportunidad no está importada.
pub const DEAL_COMPANY_UNRESOLVED_CODE: &str = "deal_company_unresolved";

/// Código por fila: la tarea no tiene empresa resuelta (equivalente a
/// [`DEAL_COMPANY_UNRESOLVED_CODE`] para tareas).
pub const TASK_COMPANY_UNRESOLVED_CODE: &str = "task_company_unresolved";

/// Código por fila: la tarea de Twenty no trae `dueAt`.
pub const TASK_DUE_AT_MISSING_CODE: &str = "task_due_at_missing";

/// Código por fila: `dueAt` ilegible.
pub const TASK_DUE_AT_INVALID_CODE: &str = "task_due_at_invalid";

/// Código por fila: estado de tarea de Twenty sin equivalente.
pub const TASK_STATUS_UNMAPPED_CODE: &str = "task_status_unmapped";

/// Código por fila: la nota apunta a una empresa que no está importada.
/// Es un aviso, no un fallo: la nota entra como contexto sin empresa.
pub const NOTE_COMPANY_UNRESOLVED_CODE: &str = "note_company_unresolved";

/// Código por fila: la actividad de timeline no apunta a nada importable.
pub const TIMELINE_TARGET_UNRESOLVED_CODE: &str = "timeline_target_unresolved";

/// Código por fila: el evento de timeline no trae tipo/nombre.
pub const TIMELINE_EVENT_MISSING_CODE: &str = "timeline_event_missing";

/// Un problema de una fila que no impide seguir con el resto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowIssue {
    pub code: String,
    pub message: String,
}

impl RowIssue {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

/// Fila traducida más los avisos no fatales.
#[derive(Debug, Clone)]
pub struct Mapped<T> {
    pub value: T,
    pub warnings: Vec<RowIssue>,
}

/// Empresa de Twenty → alta de empresa.
///
/// El dominio se pasa tal cual (`https://www.acme.es/x`): el servicio de
/// `companies` lo normaliza a host con las mismas reglas que la API. `name` es
/// el único campo obligatorio; una fila sin nombre no entra y se reporta.
pub fn company_from(row: &TwentyCompany) -> Result<Mapped<CreateCompany>, RowIssue> {
    let name = clean(row.name.as_deref())
        .ok_or_else(|| RowIssue::new("missing_name", "la empresa de Twenty no trae nombre"))?;

    let address = row.address.clone().unwrap_or_default();
    let domain = row
        .domain_name
        .as_ref()
        .and_then(|link| clean(link.primary_link_url.as_deref()));

    Ok(Mapped {
        value: CreateCompany {
            name,
            domain,
            country: clean(address.address_country.as_deref()).and_then(|value| iso2(&value)),
            city: clean(address.address_city.as_deref()),
            address: clean(address.address_street1.as_deref()),
            postal_code: clean(address.address_postcode.as_deref()),
            source: Some(SOURCE.to_owned()),
            external_ids: Some(HashMap::from([(SOURCE.to_owned(), row.id.clone())])),
            ..CreateCompany::default()
        },
        warnings: Vec::new(),
    })
}

/// Persona de Twenty → alta de contacto.
///
/// `company_id` **no** se resuelve aquí: depende de las empresas creadas o ya
/// importadas y lo hace el servicio.
///
/// **Nombres**: el modelo exige `first_name` y `last_name`, y en el origen hay
/// 1.178 personas sin nombre (todas con email y empresa). Antes se descartaban;
/// ahora se deriva el nombre del email —parte local partida por `.`/`_`/`-`— y,
/// si el buzón es genérico (`info@acme.com`), el segundo nivel del dominio hace
/// de apellido (`info acme`). Se emite la advertencia `name_derived` para que
/// quede rastro de que el nombre no venía en el origen: no se inventa nada, se
/// deduce de datos que sí están.
pub fn contact_from(row: &TwentyPerson) -> Result<Mapped<CreateContact>, RowIssue> {
    let mut warnings = Vec::new();
    let emails = row.emails.clone().unwrap_or_default();
    let email = match contact_norm::email(emails.primary_email.as_deref().unwrap_or_default()) {
        Ok(Some(parsed)) => Some(parsed.normalized),
        Ok(None) => None,
        Err(err) => {
            warnings.push(RowIssue::new("invalid_email", err.message));
            None
        }
    };

    let name = row.name.clone().unwrap_or_default();
    let (first_name, last_name) = match (
        clean(name.first_name.as_deref()),
        clean(name.last_name.as_deref()),
    ) {
        (Some(first), Some(last)) => (first, last),
        _ => {
            let derived = derive_name(email.as_deref()).ok_or_else(|| {
                RowIssue::new(
                    "missing_name",
                    "la persona de Twenty no trae nombre ni email utilizable",
                )
            })?;
            warnings.push(RowIssue::new(
                "name_derived",
                "nombre deducido del email: la persona no traia nombre en Twenty",
            ));
            derived
        }
    };

    let mut secondary = Vec::new();
    for raw in &emails.additional_emails {
        match contact_norm::email(raw) {
            Ok(Some(parsed)) => secondary.push(parsed.normalized),
            Ok(None) => {}
            Err(err) => warnings.push(RowIssue::new("invalid_email", err.message)),
        }
    }

    let phone = match row.phones.as_ref().and_then(phone_value) {
        Some(raw) => match contact_norm::phone(&raw) {
            Ok(value) => value,
            Err(err) => {
                warnings.push(RowIssue::new("invalid_phone", err.message));
                None
            }
        },
        None => None,
    };

    Ok(Mapped {
        value: CreateContact {
            first_name,
            last_name,
            email,
            emails_secondary: (!secondary.is_empty()).then_some(secondary),
            phone,
            job_title: clean(row.job_title.as_deref()),
            linkedin: row
                .linkedin_link
                .as_ref()
                .and_then(|link| clean(link.primary_link_url.as_deref())),
            source: Some(SOURCE.to_owned()),
            external_ids: Some(HashMap::from([(SOURCE.to_owned(), row.id.clone())])),
            ..CreateContact::default()
        },
        warnings,
    })
}

/// Nombre deducido de un email cuando el origen no trae nombre.
///
/// `juan.perez@acme.com` → `("juan", "perez")`; un buzón genérico como
/// `info@acme.com` → `("info", "acme")`, usando el segundo nivel del dominio.
/// Devuelve `None` si no hay email o no tiene forma utilizable: en ese caso la
/// fila se reporta y no se escribe, en vez de inventar un nombre.
fn derive_name(email: Option<&str>) -> Option<(String, String)> {
    let (local, domain) = email?.split_once('@')?;
    let tokens: Vec<&str> = local
        .split(['.', '_', '-'])
        .filter(|token| !token.is_empty())
        .collect();
    let first = *tokens.first()?;
    let last = if tokens.len() > 1 {
        tokens[1..].join(" ")
    } else {
        domain.split('.').next().unwrap_or(domain).to_owned()
    };
    Some((first.to_owned(), last))
}

/// Etapa de Twenty → etapa del CRM.
///
/// Tabla cerrada y verificada contra Twenty v2.38.1: `NEW`, `SCREENING`,
/// `MEETING`, `PROPOSAL` y `CUSTOMER` (no existe `LOST`). Cualquier otro valor
/// (`NEGOTIATION`, una etapa personalizada) se reporta por fila: adivinar el
/// avance comercial de una oportunidad es peor que dejarla fuera.
///
/// `SCREENING` y `MEETING` van a `qualified`, no a `contacted`: cuando el
/// negocio marcó esos estados ya había llamada, referido, piloto o reunión
/// técnica (CSD, ControlT, Gimotrans, Limpresur). Bajarlos a `contacted` aplana
/// el pipeline y dispara un segundo primer toque. `contacted` se reserva para
/// quien solo consta como contactado, que se corrige a mano tras importar.
pub fn deal_stage(raw: &str) -> Option<Stage> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "NEW" => Some(Stage::New),
        "SCREENING" | "MEETING" => Some(Stage::Qualified),
        "PROPOSAL" => Some(Stage::Proposal),
        "CUSTOMER" => Some(Stage::Won),
        _ => None,
    }
}

/// Oportunidad de Twenty → alta de deal.
///
/// La empresa y la línea llegan ya resueltas por el servicio: aquí solo se
/// traducen los campos de la fila. La etapa es obligatoria en Twenty pero se
/// valida aquí igualmente; una etapa sin equivalente o una oportunidad sin
/// nombre se reportan como [`RowIssue`] y la fila no entra.
pub fn deal_from(
    row: &TwentyOpportunity,
    company_id: String,
    business_line_id: String,
) -> Result<Mapped<CreateDeal>, RowIssue> {
    let title = clean(row.name.as_deref())
        .ok_or_else(|| RowIssue::new("missing_name", "la oportunidad de Twenty no trae nombre"))?;

    let raw_stage = row.stage.as_deref().map(str::trim).unwrap_or_default();
    let stage = if raw_stage.is_empty() {
        return Err(RowIssue::new(
            DEAL_STAGE_UNMAPPED_CODE,
            "la oportunidad de Twenty no trae etapa",
        ));
    } else {
        deal_stage(raw_stage).ok_or_else(|| {
            RowIssue::new(
                DEAL_STAGE_UNMAPPED_CODE,
                format!(
                    "la etapa de Twenty «{raw_stage}» no tiene equivalente en el CRM; se admite \
                     NEW, SCREENING, MEETING, PROPOSAL o CUSTOMER"
                ),
            )
        })?
    };

    let mut warnings = Vec::new();
    let expected_close_date = match clean(row.close_date.as_deref()) {
        Some(raw) => match date_only(&raw) {
            Some(date) => Some(date),
            None => {
                warnings.push(RowIssue::new(
                    "invalid_close_date",
                    format!(
                        "closeDate de Twenty ilegible: «{raw}»; la oportunidad entra sin fecha \
                         objetivo"
                    ),
                ));
                None
            }
        },
        None => None,
    };

    let amount = row.amount.as_ref();

    Ok(Mapped {
        value: CreateDeal {
            title,
            company_id,
            business_line_id,
            stage: Some(stage),
            value: amount.and_then(Money::amount),
            currency: amount.and_then(Money::currency),
            expected_close_date,
            source: Some(SOURCE.to_owned()),
            ..CreateDeal::default()
        },
        warnings,
    })
}

/// Tarea de Twenty → alta de actividad `kind=task`.
///
/// `dueAt` es obligatorio en el modelo (`kind=task` exige `due_at`): una tarea
/// sin fecha límite no se escribe, se reporta. El estado usa la tabla cerrada
/// de Twenty v2.38.1 (`TODO` → `open`, `DONE` → `done`); un estado
/// personalizado no se adivina.
pub fn task_from(
    row: &TwentyTask,
    company_id: String,
    contact_ids: Vec<String>,
) -> Result<Mapped<CreateActivity>, RowIssue> {
    let title = clean(row.title.as_deref())
        .ok_or_else(|| RowIssue::new("missing_title", "la tarea de Twenty no trae título"))?;

    let raw_due = clean(row.due_at.as_deref()).ok_or_else(|| {
        RowIssue::new(
            TASK_DUE_AT_MISSING_CODE,
            "la tarea de Twenty no trae dueAt y una tarea del CRM exige fecha límite",
        )
    })?;
    let due_at = activity_time(&raw_due).ok_or_else(|| {
        RowIssue::new(
            TASK_DUE_AT_INVALID_CODE,
            format!("dueAt de Twenty ilegible: «{raw_due}»; se espera ISO-8601"),
        )
    })?;

    let status = task_status(row.status.as_deref()).ok_or_else(|| {
        RowIssue::new(
            TASK_STATUS_UNMAPPED_CODE,
            format!(
                "el estado de tarea de Twenty «{}» no tiene equivalente en el CRM; se admite TODO \
                 o DONE",
                row.status.as_deref().unwrap_or_default()
            ),
        )
    })?;

    Ok(Mapped {
        value: CreateActivity {
            kind: Kind::Task,
            activity_type: ActivityType::Other,
            title,
            summary: body_summary(row.body_v2.as_ref()),
            status: Some(status),
            priority: Some(Priority::Normal),
            company_id: Some(company_id),
            contact_ids: (!contact_ids.is_empty()).then_some(contact_ids),
            due_at: Some(due_at),
            external_ids: Some(external_ids(&row.id)),
            ..CreateActivity::default()
        },
        warnings: Vec::new(),
    })
}

/// Nota de Twenty → actividad `kind=interaction, type=note`.
///
/// `ActivityType::Note` **existe** en el modelo, así que una nota se puede
/// registrar como interacción de tipo `note` conservando su fecha de creación
/// como `occurred_at`; no se inventa ningún tipo nuevo. Si el enum no
/// admitiera `note`, la decisión sería dejar la nota fuera con la incidencia
/// `note_type_unsupported` en vez de falsear una llamada o una reunión.
///
/// Una nota es **contexto** (a quién se llamó, qué se pactó), no una
/// interacción comercial ocurrida: por eso no lleva `outcome` ni contactos que
/// no se puedan resolver.
pub fn note_from(
    row: &TwentyNote,
    company_id: Option<String>,
    contact_ids: Vec<String>,
    warning: Option<RowIssue>,
) -> Result<Mapped<CreateActivity>, RowIssue> {
    let title = clean(row.title.as_deref())
        .ok_or_else(|| RowIssue::new("missing_title", "la nota de Twenty no trae título"))?;

    let raw_created = clean(row.created_at.as_deref()).ok_or_else(|| {
        RowIssue::new(
            "missing_occurred_at",
            "la nota de Twenty no trae createdAt y una interacción exige occurred_at",
        )
    })?;
    let occurred_at = activity_time(&raw_created).ok_or_else(|| {
        RowIssue::new(
            "invalid_occurred_at",
            format!("createdAt de Twenty ilegible: «{raw_created}»; se espera ISO-8601"),
        )
    })?;

    Ok(Mapped {
        value: CreateActivity {
            kind: Kind::Interaction,
            activity_type: ActivityType::Note,
            title,
            summary: body_summary(row.body_v2.as_ref()),
            occurred_at: Some(occurred_at),
            status: Some(ActivityStatus::Done),
            priority: Some(Priority::Normal),
            company_id,
            contact_ids: (!contact_ids.is_empty()).then_some(contact_ids),
            external_ids: Some(external_ids(&row.id)),
            ..CreateActivity::default()
        },
        warnings: warning.into_iter().collect(),
    })
}

/// Evento de timeline de Twenty → interacción histórica.
///
/// Se usa `happensAt` (la fecha del evento) y, si faltara, `createdAt`; nunca
/// `DateTime::now()`: esto es histórico y no debe caer en la agenda de hoy.
/// El título es la etiqueta del evento y el resumen conserva su nombre técnico
/// (`recordCreated`, `noteLinked`…) para que no se pierda el original.
pub fn timeline_from(
    row: &TwentyTimelineActivity,
    company_id: Option<String>,
    contact_ids: Vec<String>,
) -> Result<Mapped<CreateActivity>, RowIssue> {
    let snapshot = row
        .timeline_activity_type_snapshot
        .clone()
        .unwrap_or_default();
    let name = clean(snapshot.name.as_deref())
        .or_else(|| clean(snapshot.label.as_deref()))
        .ok_or_else(|| {
            RowIssue::new(
                TIMELINE_EVENT_MISSING_CODE,
                "la actividad de timeline no trae nombre de evento en timelineActivityTypeSnapshot",
            )
        })?;
    let label = clean(snapshot.label.as_deref()).unwrap_or_else(|| name.clone());

    let raw_time = clean(row.happens_at.as_deref())
        .or_else(|| clean(row.created_at.as_deref()))
        .ok_or_else(|| {
            RowIssue::new(
                "missing_occurred_at",
                "la actividad de timeline no trae happensAt ni createdAt",
            )
        })?;
    let occurred_at = activity_time(&raw_time).ok_or_else(|| {
        RowIssue::new(
            "invalid_occurred_at",
            format!("happensAt de Twenty ilegible: «{raw_time}»; se espera ISO-8601"),
        )
    })?;

    let summary = match clean(row.linked_record_cached_name.as_deref()) {
        Some(linked) => format!("{name} · {linked}"),
        None => name,
    };

    Ok(Mapped {
        value: CreateActivity {
            kind: Kind::Interaction,
            activity_type: ActivityType::Other,
            title: label,
            summary: Some(summary),
            occurred_at: Some(occurred_at),
            status: Some(ActivityStatus::Done),
            priority: Some(Priority::Normal),
            company_id,
            contact_ids: (!contact_ids.is_empty()).then_some(contact_ids),
            external_ids: Some(external_ids(&row.id)),
            ..CreateActivity::default()
        },
        warnings: Vec::new(),
    })
}

/// `TODO`/`DONE` → `open`/`done`; cualquier otro valor, `None`.
pub fn task_status(raw: Option<&str>) -> Option<ActivityStatus> {
    match raw?.trim().to_ascii_uppercase().as_str() {
        "TODO" => Some(ActivityStatus::Open),
        "DONE" => Some(ActivityStatus::Done),
        _ => None,
    }
}

fn external_ids(twenty_id: &str) -> HashMap<String, String> {
    HashMap::from([(SOURCE.to_owned(), twenty_id.to_owned())])
}

fn body_summary(body: Option<&super::twenty::BodyV2>) -> Option<String> {
    clean(body.and_then(|body| body.markdown.as_deref()))
}

/// ISO-8601 canónico o `None`: no se acepta una fecha «casi» válida.
fn activity_time(raw: &str) -> Option<String> {
    DateTime::parse_rfc3339_str(raw.trim())
        .ok()?
        .try_to_rfc3339_string()
        .ok()
}

/// PATCH mínimo para una actividad ya importada.
///
/// Las actividades importadas son histórico: `skip` no las toca, y
/// `update_empty`/`overwrite` solo refrescan los campos descriptivos
/// (`title`, `summary`, `company_id`, `contact_ids`). No se mueven fechas ni
/// estados: una interacción del pasado no se convierte en pendiente y una
/// tarea completada en Twenty no se reabre por una reimportación.
pub fn activity_patch(
    existing: &Activity,
    imported: &CreateActivity,
    policy: Policy,
) -> Option<UpdateActivity> {
    if policy == Policy::Skip {
        return None;
    }

    let mut patch = UpdateActivity::default();
    let mut changed = false;

    let overwrite = policy == Policy::Overwrite;
    if (overwrite && existing.title != imported.title) || existing.title.trim().is_empty() {
        patch.title = Some(imported.title.clone());
        changed = true;
    }

    let incoming_summary = imported.summary.as_deref().and_then(|raw| {
        let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        (!collapsed.is_empty()).then_some(collapsed)
    });
    if let Some(summary) = incoming_summary {
        let should = match policy {
            Policy::Skip => false,
            Policy::UpdateEmpty => existing.summary.is_none(),
            Policy::Overwrite => existing.summary.as_deref() != Some(summary.as_str()),
        };
        if should {
            patch.summary = Some(Some(summary));
            changed = true;
        }
    }

    if let Some(company_id) = imported.company_id.clone() {
        let should = match policy {
            Policy::Skip => false,
            Policy::UpdateEmpty => existing.company_id.is_none(),
            Policy::Overwrite => existing.company_id.as_deref() != Some(company_id.as_str()),
        };
        if should {
            patch.company_id = Some(Some(company_id));
            changed = true;
        }
    }

    if let Some(contact_ids) = imported.contact_ids.clone()
        && !contact_ids.is_empty()
        && (existing.contact_ids.is_empty() || overwrite)
        && existing.contact_ids != contact_ids
    {
        patch.contact_ids = Some(contact_ids);
        changed = true;
    }

    changed.then_some(patch)
}

/// `2026-12-20`, `2026-12-20T00:00:00.000Z` → `2026-12-20`; cualquier otra
/// forma devuelve `None` en vez de inventar el día.
fn date_only(raw: &str) -> Option<String> {
    let candidate = raw.get(..10)?;
    chrono::NaiveDate::parse_from_str(candidate, "%Y-%m-%d")
        .ok()
        .filter(|date| date.format("%Y-%m-%d").to_string() == candidate)
        .map(|_| candidate.to_owned())
}

/// País ISO-3166-1 alfa-2, solo si la fuente ya lo da así.
fn iso2(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    (code.len() == 2 && code.chars().all(|ch| ch.is_ascii_uppercase())).then_some(code)
}

fn clean(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Teléfono de Twenty conservando el `+` internacional.
///
/// `primaryPhoneNumber` suele venir completo; si no empieza por `+` y hay
/// calling code, se antepone (`+34` + `600...`). No se inventan prefijos.
fn phone_value(phones: &super::twenty::Phones) -> Option<String> {
    let number = clean(phones.primary_phone_number.as_deref())?;
    if number.starts_with('+') {
        return Some(number);
    }
    match clean(phones.primary_phone_calling_code.as_deref()) {
        Some(code) => {
            let code = code.trim_start_matches('+');
            Some(format!("+{code}{number}"))
        }
        None => Some(number),
    }
}

/// PATCH mínimo para una empresa que ya existe.
///
/// `update_empty` solo rellena campos vacíos; `overwrite` sustituye los campos
/// importados. En ambos casos se respetan `notes`, `created_by`, `business_line_ids`
/// y `owner_id` (locales), y se fusiona `external_ids.twenty` para que la
/// próxima ejecución matchee aunque cambie el dominio.
///
/// Devuelve `None` cuando no hay nada que cambiar: el servicio lo cuenta como
/// `skipped`, no como `updated`.
pub fn company_patch(
    existing: &Company,
    imported: &CreateCompany,
    policy: Policy,
    external_ids: HashMap<String, String>,
) -> Option<UpdateCompany> {
    let mut patch = UpdateCompany::default();
    let mut changed = false;

    if policy == Policy::Overwrite && existing.name != imported.name {
        patch.name = Some(imported.name.clone());
        changed = true;
    }

    fill(
        &mut patch.domain,
        &existing.domain,
        &imported.domain,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.country,
        &existing.country,
        &imported.country,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.city,
        &existing.city,
        &imported.city,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.address,
        &existing.address,
        &imported.address,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.postal_code,
        &existing.postal_code,
        &imported.postal_code,
        policy,
        &mut changed,
    );

    // `source` solo se rellena cuando está vacío: es procedencia, no contenido.
    if existing.source.is_none() {
        patch.source = Some(Some(SOURCE.to_owned()));
        changed = true;
    }

    if existing.external_ids != external_ids {
        patch.external_ids = Some(external_ids);
        changed = true;
    }

    changed.then_some(patch)
}

/// PATCH mínimo para un contacto que ya existe.
pub fn contact_patch(
    existing: &Contact,
    imported: &CreateContact,
    policy: Policy,
    company_id: Option<String>,
    external_ids: HashMap<String, String>,
) -> Option<UpdateContact> {
    let mut patch = UpdateContact::default();
    let mut changed = false;

    if policy == Policy::Overwrite {
        if existing.first_name != imported.first_name {
            patch.first_name = Some(imported.first_name.clone());
            changed = true;
        }
        if existing.last_name != imported.last_name {
            patch.last_name = Some(imported.last_name.clone());
            changed = true;
        }
    }

    fill(
        &mut patch.email,
        &existing.email,
        &imported.email,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.phone,
        &existing.phone,
        &imported.phone,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.job_title,
        &existing.job_title,
        &imported.job_title,
        policy,
        &mut changed,
    );
    fill(
        &mut patch.linkedin,
        &existing.linkedin,
        &imported.linkedin,
        policy,
        &mut changed,
    );

    // La empresa se completa si falta: un contacto huérfano importado antes
    // puede enlazarse ahora que su empresa existe.
    if existing.company_id.is_none()
        && let Some(company_id) = company_id.clone()
    {
        patch.company_id = Some(Some(company_id));
        changed = true;
    } else if policy == Policy::Overwrite
        && let Some(company_id) = company_id
        && existing.company_id.as_deref() != Some(company_id.as_str())
    {
        patch.company_id = Some(Some(company_id));
        changed = true;
    }

    let incoming_secondary = imported.emails_secondary.clone().unwrap_or_default();
    if !incoming_secondary.is_empty()
        && (existing.emails_secondary.is_empty() || policy == Policy::Overwrite)
        && existing.emails_secondary != incoming_secondary
    {
        patch.emails_secondary = Some(incoming_secondary);
        changed = true;
    }

    if existing.external_ids != external_ids {
        patch.external_ids = Some(external_ids);
        changed = true;
    }

    // `source` solo se rellena cuando falta: no pisa la procedencia local.
    if existing.source.is_none() {
        patch.source = Some(Some(SOURCE.to_owned()));
        changed = true;
    }

    changed.then_some(patch)
}
fn fill(
    slot: &mut Option<Option<String>>,
    existing: &Option<String>,
    imported: &Option<String>,
    policy: Policy,
    changed: &mut bool,
) {
    let Some(incoming) = imported.as_deref() else {
        return;
    };
    let should = match policy {
        Policy::Skip => false,
        Policy::UpdateEmpty => existing.is_none(),
        Policy::Overwrite => existing.as_deref() != Some(incoming),
    };
    if should {
        *slot = Some(Some(incoming.to_owned()));
        *changed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(raw: &str) -> TwentyCompany {
        serde_json::from_str(raw).expect("fila de Twenty válida")
    }

    #[test]
    fn maps_company_fields_without_inventing() {
        let row = company(
            r#"{
                "id": "c1",
                "name": "  Acme Iberia SL ",
                "domainName": {"primaryLinkUrl": "https://www.acme.es/contacto"},
                "address": {"addressCity": "Valencia", "addressCountry": "es",
                            "addressStreet1": "Calle Mayor 1", "addressPostcode": "46001"}
            }"#,
        );

        let mapped = company_from(&row).expect("la empresa mapea").value;
        assert_eq!(mapped.name, "Acme Iberia SL");
        assert_eq!(
            mapped.domain.as_deref(),
            Some("https://www.acme.es/contacto")
        );
        assert_eq!(
            mapped.size, None,
            "Twenty no tiene employees: no se inventa el tramo"
        );
        assert_eq!(
            mapped.industry, None,
            "Twenty no tiene industry: no se inventa el sector"
        );
        assert_eq!(mapped.country.as_deref(), Some("ES"));
        assert_eq!(mapped.city.as_deref(), Some("Valencia"));
        assert_eq!(mapped.postal_code.as_deref(), Some("46001"));
        assert_eq!(mapped.source.as_deref(), Some("twenty"));
        assert_eq!(
            mapped
                .external_ids
                .as_ref()
                .and_then(|ids| ids.get("twenty")),
            Some(&"c1".to_owned())
        );
        assert_eq!(mapped.notes, None);
    }

    #[test]
    fn a_company_without_a_name_is_reported_not_invented() {
        let issue = company_from(&company(r#"{"id":"c1","name":"   "}"#)).unwrap_err();
        assert_eq!(issue.code, "missing_name");
    }

    #[test]
    fn country_names_are_not_guessed() {
        let row = company(r#"{"id":"c1","name":"Acme","address":{"addressCountry":"Spain"}}"#);
        assert!(company_from(&row).unwrap().value.country.is_none());
    }

    fn person(raw: &str) -> TwentyPerson {
        serde_json::from_str(raw).expect("persona de Twenty válida")
    }

    #[test]
    fn maps_person_with_normalized_email_and_phone() {
        let mapped = contact_from(&person(
            r#"{
                "id":"p1",
                "name":{"firstName":" Marta ","lastName":"Ruiz"},
                "emails":{"primaryEmail":" Marta.Ruiz@Acme.ES ","additionalEmails":["m@acme.es",""]},
                "phones":{"primaryPhoneNumber":"600111222","primaryPhoneCallingCode":"+34"},
                "jobTitle":"COO",
                "companyId":"c1",
                "linkedinLink":{"primaryLinkUrl":"https://linkedin.com/in/marta-ruiz"}
            }"#,
        ))
        .expect("la persona mapea");

        assert_eq!(mapped.value.first_name, "Marta");
        assert_eq!(mapped.value.last_name, "Ruiz");
        assert_eq!(mapped.value.email.as_deref(), Some("marta.ruiz@acme.es"));
        assert_eq!(mapped.value.phone.as_deref(), Some("+34600111222"));
        assert_eq!(
            mapped.value.linkedin.as_deref(),
            Some("https://linkedin.com/in/marta-ruiz")
        );
        assert_eq!(mapped.value.company_id, None, "se resuelve en el servicio");
        assert_eq!(mapped.value.external_ids.as_ref().unwrap()["twenty"], "p1");
        assert!(mapped.warnings.is_empty());
    }

    #[test]
    fn a_person_without_name_derives_it_from_the_email() {
        let row =
            person(r#"{"id":"p1","name":{},"emails":{"primaryEmail":"maria.lopez@acme.com"}}"#);
        let mapped = contact_from(&row).expect("se deriva del email");
        assert_eq!(mapped.value.first_name, "maria");
        assert_eq!(mapped.value.last_name, "lopez");
        assert!(
            mapped.warnings.iter().any(|w| w.code == "name_derived"),
            "debe avisar de que el nombre se dedujo: {:?}",
            mapped.warnings
        );
    }

    #[test]
    fn a_generic_mailbox_uses_the_domain_as_last_name() {
        let row =
            person(r#"{"id":"p2","name":{},"emails":{"primaryEmail":"info@aderonline.com"}}"#);
        let mapped = contact_from(&row).expect("se deriva del email");
        assert_eq!(mapped.value.first_name, "info");
        assert_eq!(mapped.value.last_name, "aderonline");
    }

    #[test]
    fn a_person_without_name_nor_email_is_reported() {
        let issue = contact_from(&person(
            r#"{"id":"p3","name":{"firstName":"Marta"},"emails":{}}"#,
        ))
        .expect_err("sin apellidos y sin email");
        assert_eq!(issue.code, "missing_name");
    }

    #[test]
    fn a_bad_primary_email_is_a_warning_not_a_failed_row() {
        let mapped = contact_from(&person(
            r#"{"id":"p1","name":{"firstName":"Marta","lastName":"Ruiz"},
                "emails":{"primaryEmail":"no-es-un-email"}}"#,
        ))
        .expect("la persona entra sin email");
        assert!(mapped.value.email.is_none());
        assert_eq!(mapped.warnings[0].code, "invalid_email");
    }

    #[test]
    fn phone_without_plus_uses_the_calling_code() {
        let phones = super::super::twenty::Phones {
            primary_phone_number: Some("600111222".to_owned()),
            primary_phone_calling_code: Some("34".to_owned()),
            primary_phone_country_code: None,
        };
        assert_eq!(phone_value(&phones).as_deref(), Some("+34600111222"));
    }

    fn opportunity(raw: &str) -> TwentyOpportunity {
        serde_json::from_str(raw).expect("oportunidad de Twenty válida")
    }

    #[test]
    fn twenty_stages_map_to_the_closed_table() {
        assert_eq!(deal_stage("NEW"), Some(Stage::New));
        assert_eq!(deal_stage(" screening "), Some(Stage::Qualified));
        assert_eq!(deal_stage("MEETING"), Some(Stage::Qualified));
        assert_eq!(deal_stage("PROPOSAL"), Some(Stage::Proposal));
        assert_eq!(deal_stage("CUSTOMER"), Some(Stage::Won));
        assert_eq!(
            deal_stage("NEGOTIATION"),
            None,
            "una etapa desconocida no se adivina"
        );
        assert_eq!(deal_stage(""), None);
    }

    #[test]
    fn a_deal_carries_amount_stage_company_and_line() {
        let row = opportunity(
            r#"{
                "id": "o1",
                "name": "  Implantación de rutas ",
                "stage": "PROPOSAL",
                "amount": {"amountMicros": 14500000000, "currencyCode": "eur"},
                "closeDate": "2026-12-20T00:00:00.000Z",
                "companyId": "c1"
            }"#,
        );

        let mapped = deal_from(&row, "company-1".to_owned(), "line-1".to_owned())
            .expect("la oportunidad mapea");
        let deal = mapped.value;
        assert_eq!(deal.title, "Implantación de rutas");
        assert_eq!(deal.company_id, "company-1");
        assert_eq!(deal.business_line_id, "line-1");
        assert_eq!(deal.stage, Some(Stage::Proposal));
        assert_eq!(
            deal.value.as_deref(),
            Some("14500.00"),
            "micros ÷ 1 000 000"
        );
        assert_eq!(deal.currency.as_deref(), Some("eur"));
        assert_eq!(deal.expected_close_date.as_deref(), Some("2026-12-20"));
        assert_eq!(deal.source.as_deref(), Some("twenty"));
        assert!(mapped.warnings.is_empty());
    }

    #[test]
    fn an_unknown_stage_is_a_row_issue_not_a_silent_new_deal() {
        let row =
            opportunity(r#"{"id":"o1","name":"Alta","stage":"NEGOTIATION","companyId":"c1"}"#);
        let issue = deal_from(&row, "company-1".to_owned(), "line-1".to_owned())
            .expect_err("etapa desconocida");
        assert_eq!(issue.code, DEAL_STAGE_UNMAPPED_CODE);
        assert!(issue.message.contains("NEGOTIATION"));
        assert!(issue.message.contains("PROPOSAL"));
    }

    #[test]
    fn a_deal_without_a_name_is_reported() {
        let issue = deal_from(
            &opportunity(r#"{"id":"o1","name":"  ","stage":"NEW"}"#),
            "company-1".to_owned(),
            "line-1".to_owned(),
        )
        .expect_err("sin nombre");
        assert_eq!(issue.code, "missing_name");
    }

    #[test]
    fn close_dates_are_reduced_to_the_day_and_bad_ones_are_a_warning() {
        assert_eq!(
            date_only("2026-12-20T00:00:00.000Z").as_deref(),
            Some("2026-12-20")
        );
        assert_eq!(date_only("2026-02-30").as_deref(), None, "fecha imposible");

        let mapped = deal_from(
            &opportunity(r#"{"id":"o1","name":"Alta","stage":"NEW","closeDate":"next month"}"#),
            "company-1".to_owned(),
            "line-1".to_owned(),
        )
        .expect("la oportunidad entra sin fecha");
        assert!(mapped.value.expected_close_date.is_none());
        assert_eq!(mapped.warnings[0].code, "invalid_close_date");
    }

    fn task(raw: &str) -> TwentyTask {
        serde_json::from_str(raw).expect("tarea de Twenty válida")
    }

    #[test]
    fn a_task_becomes_an_open_activity_with_its_due_date() {
        let row = task(
            r#"{
                "id": "ta1",
                "title": "  Llamar a Marta ",
                "status": "TODO",
                "dueAt": "2026-12-01T09:00:00.000Z",
                "bodyV2": {"markdown": "Pedir el AS400"}
            }"#,
        );
        let mapped = task_from(&row, "company-1".to_owned(), vec!["contact-1".to_owned()])
            .expect("la tarea mapea");
        let activity = mapped.value;
        assert_eq!(activity.kind, Kind::Task);
        assert_eq!(activity.activity_type, ActivityType::Other);
        assert_eq!(activity.title, "Llamar a Marta");
        assert_eq!(activity.status, Some(ActivityStatus::Open));
        assert_eq!(
            activity.due_at.as_deref(),
            Some("2026-12-01T09:00:00Z"),
            "la fecha se normaliza a ISO-8601 UTC"
        );
        assert!(activity.occurred_at.is_none(), "una tarea no ha ocurrido");
        assert_eq!(activity.company_id.as_deref(), Some("company-1"));
        assert_eq!(
            activity.contact_ids.as_deref(),
            Some(&["contact-1".to_owned()][..])
        );
        assert_eq!(activity.summary.as_deref(), Some("Pedir el AS400"));
        assert_eq!(activity.external_ids.unwrap()["twenty"], "ta1");
    }

    #[test]
    fn a_done_task_is_imported_done_and_an_unknown_status_is_reported() {
        let done = task(
            r#"{"id":"ta1","title":"Hecha","status":"DONE","dueAt":"2026-09-16T06:00:00.000Z"}"#,
        );
        let mapped = task_from(&done, "company-1".to_owned(), Vec::new()).expect("mapea");
        assert_eq!(mapped.value.status, Some(ActivityStatus::Done));

        let unknown = task(
            r#"{"id":"ta2","title":"Rara","status":"IN_PROGRESS","dueAt":"2026-09-16T06:00:00.000Z"}"#,
        );
        let issue = task_from(&unknown, "company-1".to_owned(), Vec::new())
            .expect_err("un estado desconocido no se adivina");
        assert_eq!(issue.code, TASK_STATUS_UNMAPPED_CODE);
        assert!(issue.message.contains("IN_PROGRESS"));
    }

    #[test]
    fn a_task_without_due_at_is_reported_instead_of_written() {
        let issue = task_from(
            &task(r#"{"id":"ta1","title":"Sin fecha","status":"TODO"}"#),
            "company-1".to_owned(),
            Vec::new(),
        )
        .expect_err("sin dueAt no hay tarea válida");
        assert_eq!(issue.code, TASK_DUE_AT_MISSING_CODE);

        let issue = task_from(
            &task(r#"{"id":"ta1","title":"Mala fecha","status":"TODO","dueAt":"mañana"}"#),
            "company-1".to_owned(),
            Vec::new(),
        )
        .expect_err("dueAt ilegible");
        assert_eq!(issue.code, TASK_DUE_AT_INVALID_CODE);
    }

    fn note(raw: &str) -> TwentyNote {
        serde_json::from_str(raw).expect("nota de Twenty válida")
    }

    #[test]
    fn a_note_is_an_interaction_of_type_note_dated_by_its_creation() {
        let row = note(
            r#"{
                "id": "no1",
                "title": "  Inbound DeCA ",
                "createdAt": "2026-09-08T13:50:45.750Z",
                "bodyV2": {"markdown": "Fernando pide cifra"}
            }"#,
        );
        let mapped =
            note_from(&row, Some("company-1".to_owned()), Vec::new(), None).expect("la nota mapea");
        let activity = mapped.value;
        assert_eq!(activity.kind, Kind::Interaction);
        assert_eq!(
            activity.activity_type,
            ActivityType::Note,
            "ActivityType::Note existe: no se inventa un tipo nuevo"
        );
        assert_eq!(activity.title, "Inbound DeCA");
        assert_eq!(
            activity.occurred_at.as_deref(),
            Some("2026-09-08T13:50:45.75Z")
        );
        assert_eq!(activity.status, Some(ActivityStatus::Done));
        assert_eq!(activity.summary.as_deref(), Some("Fernando pide cifra"));
        assert!(activity.due_at.is_none());
        assert!(mapped.warnings.is_empty());
    }

    #[test]
    fn a_note_without_company_keeps_the_warning() {
        let row = note(
            r#"{"id":"no1","title":"Suelta","createdAt":"2026-09-08T13:50:45.750Z","bodyV2":{"markdown":"x"}}"#,
        );
        let warning = RowIssue::new(NOTE_COMPANY_UNRESOLVED_CODE, "sin empresa");
        let mapped = note_from(&row, None, Vec::new(), Some(warning)).expect("la nota mapea");
        assert!(mapped.value.company_id.is_none());
        assert_eq!(mapped.warnings[0].code, NOTE_COMPANY_UNRESOLVED_CODE);
    }

    fn timeline(raw: &str) -> TwentyTimelineActivity {
        serde_json::from_str(raw).expect("evento de timeline válido")
    }

    #[test]
    fn a_timeline_event_is_historical_and_keeps_the_twenty_event_name() {
        let row = timeline(
            r#"{
                "id": "tl1",
                "happensAt": "2024-03-01T10:00:00.000Z",
                "createdAt": "2024-03-01T10:00:00.050Z",
                "timelineActivityTypeSnapshot": {
                    "name": "recordCreated",
                    "label": "was created by",
                    "action": "created"
                },
                "linkedRecordCachedName": "Acme",
                "targetCompanyId": "c1"
            }"#,
        );
        let mapped = timeline_from(&row, Some("company-1".to_owned()), Vec::new()).expect("mapea");
        let activity = mapped.value;
        assert_eq!(activity.kind, Kind::Interaction, "no genera pendientes");
        assert!(activity.due_at.is_none());
        assert_eq!(activity.activity_type, ActivityType::Other);
        assert_eq!(activity.title, "was created by");
        assert_eq!(
            activity.occurred_at.as_deref(),
            Some("2024-03-01T10:00:00Z")
        );
        assert_eq!(activity.status, Some(ActivityStatus::Done));
        let summary = activity.summary.unwrap_or_default();
        assert!(summary.contains("recordCreated"));
        assert!(summary.contains("Acme"));
    }

    #[test]
    fn a_timeline_event_without_a_name_is_reported() {
        let issue = timeline_from(
            &timeline(r#"{"id":"tl1","happensAt":"2024-03-01T10:00:00.000Z"}"#),
            Some("company-1".to_owned()),
            Vec::new(),
        )
        .expect_err("sin evento no hay actividad");
        assert_eq!(issue.code, TIMELINE_EVENT_MISSING_CODE);
    }

    #[test]
    fn activity_patch_respects_skip_and_overwrite() {
        let imported = CreateActivity {
            kind: Kind::Interaction,
            activity_type: ActivityType::Note,
            title: "Título nuevo".to_owned(),
            summary: Some("resumen nuevo".to_owned()),
            ..CreateActivity::default()
        };
        let existing = Activity {
            id: "a1".to_owned(),
            kind: Kind::Interaction,
            activity_type: ActivityType::Other,
            title: "Título viejo".to_owned(),
            summary: None,
            outcome: None,
            occurred_at: Some(DateTime::from_millis(1_700_000_000_000)),
            due_at: None,
            status: ActivityStatus::Done,
            priority: Priority::Normal,
            company_id: None,
            contact_ids: Vec::new(),
            deal_id: None,
            business_line_id: None,
            owner_id: None,
            duration_min: None,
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
            created_by: None,
            updated_by: None,
        };

        assert!(activity_patch(&existing, &imported, Policy::Skip).is_none());
        let patch = activity_patch(&existing, &imported, Policy::UpdateEmpty)
            .expect("rellena el resumen vacío");
        assert_eq!(patch.summary, Some(Some("resumen nuevo".to_owned())));
        assert_eq!(patch.title, None, "update_empty no pisa el título local");

        let patch =
            activity_patch(&existing, &imported, Policy::Overwrite).expect("overwrite sustituye");
        assert_eq!(patch.title.as_deref(), Some("Título nuevo"));
    }
}
