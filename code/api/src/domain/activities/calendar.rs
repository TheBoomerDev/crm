//! Calendario y próximas acciones: solo lectura, agregada en Mongo.
//!
//! Cubre docs/API.md §Calendario y próximas acciones y MODELO_DATOS §13 (la
//! «próxima acción» de una empresa es la tarea abierta con `due_at` mínimo).
//! Las reglas de escritura viven en [`ActivityService`](super::service::ActivityService);
//! aquí solo se consulta, así que este módulo no toca documentos ni eventos.
//!
//! ## Zona horaria: todo en UTC
//!
//! Las fechas se agrupan por **día UTC** y el rango de un mes empieza en
//! `YYYY-MM-01T00:00:00Z` y acaba en `YYYY-MM-últimoT23:59:59.999Z`. No se
//! convierte nada a `Europe/Madrid`: el huso horario es una **decisión de
//! presentación** del cliente (la UI puede reagrupar por día local con el `at`
//! de cada item), no del contrato. Si el backend agrupara en Madrid, un agente
//! que consulta `?month=2026-11` desde otra zona recibiría un mes distinto del
//! que pidió, y la respuesta dejaría de ser reproducible.
//!
//! ## Qué entra en `days`
//!
//! Cada item aparece en el día de su **fecha efectiva**: `due_at` en tareas y
//! `occurred_at` en interacciones. Se incluyen tareas abiertas y completadas
//! (una acción hecha sigue siendo parte del histórico del día) e interacciones.
//!
//! - **Canceladas**: no se devuelven salvo `include_cancelled=true`. No cuentan
//!   nunca en `counters` (ni `open` ni `overdue` ni `done_this_month`).
//! - **Borradas** (`deleted_at` no nulo): no se devuelven ni cuentan. API.md
//!   §Convenciones fija que las listas excluyen borrados salvo
//!   `include_archived`, y el calendario no expone ese flag: mezclar actividades
//!   archivadas en la rejilla haría que «deshacer un borrado» cambiara el mes.
//!
//! ## `counters`
//!
//! Se calculan con `count_documents` sobre índices existentes
//! (`{kind,status,due_at}`, `{due_at,status}`), no derivando de los items ya
//! cargados, porque un contador y una rejilla pueden discrepar: una tarea con
//! `due_at` en octubre y `completed_at` en noviembre cuenta en `done_this_month`
//! de noviembre sin aparecer en ningún día de noviembre.
//!
//! - `open`: tareas `status=open` con `due_at` dentro del rango.
//! - `overdue`: de esas, las que vencen **antes del día UTC de hoy**. Es
//!   granularidad de día, igual que `bucket`/`overdue_days` de
//!   [`CalendarService::next_actions`]: una tarea que vence hoy a las 09:00 y
//!   son las 12:00 no está «vencida», está «para hoy» (la UI la marca con el
//!   borde de vencidas solo cuando el día pasó).
//! - `done_this_month`: trabajo terminado dentro del rango — interacciones con
//!   `occurred_at` en el rango (una interacción *es* trabajo hecho) más tareas
//!   `done` con `completed_at` en el rango. El nombre es el que fija API.md
//!   aunque el rango sea `?from&to`: ahí significa «hecho en el rango».
//!
//! ## Sin N+1
//!
//! La empresa y el contacto se resuelven **por lote**: se juntan los ids de la
//! página y se hace un `$in` (en trozos de [`BATCH_SIZE`]) con proyección
//! `{name}` / `{full_name}`. Nunca una consulta por fila. Una empresa o un
//! contacto archivado no resucita: el resumen llega a `null`, igual que en la
//! ficha de contacto.

use std::collections::{BTreeMap, HashMap};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{Datelike, NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::auth::extractors::AuthUser;
use crate::domain::companies::model::COLLECTION as COMPANIES;
use crate::domain::contacts::model::COLLECTION as CONTACTS;
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::ActivitySummary;
use super::model::{Activity, ActivityStatus, ActivityType, Kind, Priority};
use super::repo::ActivityRepo;

/// `limit` de `/next-actions` cuando el cliente no lo envía.
pub const DEFAULT_NEXT_ACTIONS_LIMIT: u32 = 50;

/// `limit` máximo de `/next-actions`; por encima es `400` (no se recorta en
/// silencio: el cliente pidió algo que no se le va a dar).
pub const MAX_NEXT_ACTIONS_LIMIT: u32 = 200;

/// `horizon_days` por defecto: un mes vista.
pub const DEFAULT_HORIZON_DAYS: i64 = 30;

/// Horizonte máximo admitido (diez años no es un horizonte, es un listado).
pub const MAX_HORIZON_DAYS: i64 = 3_650;

/// Ids por consulta de `$in` al resolver empresas y contactos.
pub const BATCH_SIZE: usize = 500;

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

/// Empresa resumida tal y como la pinta el calendario: `{id, name}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyBrief {
    pub id: String,
    pub name: String,
}

/// Contacto resumido de una próxima acción.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactBrief {
    pub id: String,
    pub full_name: String,
}

/// Un evento dentro de un día del calendario.
///
/// `at` es la fecha efectiva (ISO-8601 UTC): `due_at` en tareas y
/// `occurred_at` en interacciones. No lleva `occurred_at`/`due_at` por separado
/// porque en la rejilla solo hay una hora por item (UI_UX §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalendarItem {
    pub id: String,
    pub kind: Kind,
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    pub title: String,
    /// ISO-8601 UTC (`2026-11-26T09:00:00Z`).
    pub at: String,
    pub status: ActivityStatus,
    pub priority: Priority,
    /// `null` si la actividad no tiene empresa o su empresa está archivada.
    pub company: Option<CompanyBrief>,
}

/// Rango cubierto por la respuesta, en fechas cortas (`2026-11-01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalendarRange {
    pub from: String,
    pub to: String,
}

/// Contadores de la cabecera del calendario (ver la documentación del módulo).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CalendarCounters {
    pub open: u64,
    pub overdue: u64,
    pub done_this_month: u64,
}

/// `GET /api/calendar`: días con eventos y contadores.
///
/// `days` es un mapa `YYYY-MM-DD → items` ordenado por fecha. Los días sin
/// eventos **no aparecen**: la rejilla los pinta vacíos sin que el backend
/// tenga que enviar 31 listas vacías.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalendarResponse {
    pub range: CalendarRange,
    pub days: BTreeMap<String, Vec<CalendarItem>>,
    pub counters: CalendarCounters,
}

/// Banda temporal de una próxima acción, contra el inicio del día UTC de hoy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bucket {
    /// Vencía antes de hoy.
    Overdue,
    Today,
    Tomorrow,
    /// Del pasado mañana al final de la semana ISO en curso (lunes-domingo).
    ThisWeek,
    Later,
}

impl Bucket {
    /// Representación canónica (la que viaja en el JSON).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Overdue => "overdue",
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::ThisWeek => "this_week",
            Self::Later => "later",
        }
    }

    /// Todos los valores, para tests y documentación.
    pub const ALL: [Self; 5] = [
        Self::Overdue,
        Self::Today,
        Self::Tomorrow,
        Self::ThisWeek,
        Self::Later,
    ];
}

impl std::fmt::Display for Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fila de `GET /api/next-actions`: la actividad resumida más lo que la lista
/// necesita para pintarse sin un segundo request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NextActionItem {
    #[serde(flatten)]
    pub activity: ActivitySummary,
    pub company: Option<CompanyBrief>,
    /// Primer contacto de la tarea, si lo tiene.
    pub contact: Option<ContactBrief>,
    /// Días completos de retraso contra el inicio del día UTC de hoy; `0` si no
    /// está vencida.
    pub overdue_days: i64,
    pub bucket: Bucket,
}

// ---------------------------------------------------------------------------
// Parámetros de la query
// ---------------------------------------------------------------------------

/// Rango ya validado: un mes natural o un tramo de días, ambos en UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarSpan {
    /// `?month=YYYY-MM`.
    Month { year: i32, month: u32 },
    /// `?from=YYYY-MM-DD&to=YYYY-MM-DD`.
    Days { from: NaiveDate, to: NaiveDate },
}

impl CalendarSpan {
    /// Primer y último día del rango.
    pub fn bounds(self) -> Result<(NaiveDate, NaiveDate), AppError> {
        match self {
            Self::Month { year, month } => month_bounds(year, month),
            Self::Days { from, to } => {
                if from > to {
                    return Err(bad_request(
                        "validation_failed",
                        "from no puede ser posterior a to",
                    ));
                }
                Ok((from, to))
            }
        }
    }
}

/// Resultado de validar `GET /api/calendar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedCalendar {
    pub span: CalendarSpan,
    /// Si se devuelven también las actividades canceladas.
    pub include_cancelled: bool,
}

/// Query de `GET /api/calendar`: `?month=2026-11` **o** `?from=&to=`.
///
/// `deny_unknown_fields` convierte un typo (`?mont=2026-11`) en un `400` con el
/// sobre uniforme en vez de en un mes actual silencioso.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CalendarParams {
    /// `YYYY-MM`.
    pub month: Option<String>,
    /// `YYYY-MM-DD` o ISO-8601 (se toma su día UTC).
    pub from: Option<String>,
    /// Igual que `from`.
    pub to: Option<String>,
    /// Incluye canceladas en `days` (nunca en `counters`).
    pub include_cancelled: Option<bool>,
}

impl CalendarParams {
    /// Valida la query y resuelve el rango. Sin parámetros: mes actual, en la
    /// zona del equipo (`tz`), que es la que decide qué día es cada instante.
    pub fn resolve(self, tz: Tz) -> Result<ResolvedCalendar, AppError> {
        let month = trimmed(self.month.as_deref());
        let from = trimmed(self.from.as_deref());
        let to = trimmed(self.to.as_deref());
        let include_cancelled = self.include_cancelled.unwrap_or(false);

        let span = match (month, from, to) {
            (Some(raw), None, None) => {
                let (year, month) = parse_month(&raw)?;
                CalendarSpan::Month { year, month }
            }
            (None, Some(raw_from), Some(raw_to)) => CalendarSpan::Days {
                from: parse_day("from", &raw_from, tz)?,
                to: parse_day("to", &raw_to, tz)?,
            },
            (None, Some(_), None) | (None, None, Some(_)) => {
                return Err(bad_request(
                    "validation_failed",
                    "from y to deben venir juntos: un rango a medias no acota el calendario",
                ));
            }
            (Some(_), _, _) => {
                return Err(bad_request(
                    "validation_failed",
                    "usa month o from/to, no ambos: el rango sería ambiguo",
                ));
            }
            (None, None, None) => {
                let today = Utc::now().with_timezone(&tz).date_naive();
                CalendarSpan::Month {
                    year: today.year(),
                    month: today.month(),
                }
            }
        };

        // Un `month` fuera de 1..12 falla aquí y no en el servicio: la ruta
        // responde 400 antes de tocar Mongo.
        span.bounds()?;

        Ok(ResolvedCalendar {
            span,
            include_cancelled,
        })
    }
}

/// Query de `GET /api/next-actions` ya validada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextActionsQuery {
    pub limit: u32,
    pub horizon_days: i64,
    pub include_overdue: bool,
    pub owner_id: Option<String>,
    pub company_id: Option<String>,
}

/// Query de `GET /api/next-actions`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NextActionsParams {
    pub limit: Option<u32>,
    pub horizon_days: Option<i64>,
    pub include_overdue: Option<bool>,
    pub owner_id: Option<String>,
    pub company_id: Option<String>,
}

impl NextActionsParams {
    /// Aplica los valores por defecto y valida los rangos.
    ///
    /// `limit` fuera de `1..=200` y `horizon_days` negativo son `400`
    /// `validation_failed`: recortar en silencio hace que el cliente crea que
    /// recibió todo.
    pub fn into_query(self) -> Result<NextActionsQuery, AppError> {
        let limit = self.limit.unwrap_or(DEFAULT_NEXT_ACTIONS_LIMIT);
        if !(1..=MAX_NEXT_ACTIONS_LIMIT).contains(&limit) {
            return Err(bad_request(
                "validation_failed",
                format!("limit debe estar entre 1 y {MAX_NEXT_ACTIONS_LIMIT} (llegó {limit})"),
            ));
        }

        let horizon_days = self.horizon_days.unwrap_or(DEFAULT_HORIZON_DAYS);
        if !(0..=MAX_HORIZON_DAYS).contains(&horizon_days) {
            return Err(bad_request(
                "validation_failed",
                format!(
                    "horizon_days debe estar entre 0 y {MAX_HORIZON_DAYS} (llegó {horizon_days})"
                ),
            ));
        }

        Ok(NextActionsQuery {
            limit,
            horizon_days,
            include_overdue: self.include_overdue.unwrap_or(true),
            owner_id: trimmed(self.owner_id.as_deref()),
            company_id: trimmed(self.company_id.as_deref()),
        })
    }
}

// ---------------------------------------------------------------------------
// Servicio
// ---------------------------------------------------------------------------

/// Servicio de lectura del calendario y de las próximas acciones.
#[derive(Debug, Clone)]
pub struct CalendarService {
    repo: ActivityRepo,
    /// Colección de empresas, con proyección mínima (`_id`, `name`).
    companies: Collection<Document>,
    /// Colección de contactos, con proyección mínima (`full_name`).
    contacts: Collection<Document>,
    /// Reloj del servicio: `DateTime::now()` salvo en tests.
    now: DateTime,
    /// Zona del equipo: define qué significa «hoy» y dónde empieza cada día.
    tz: Tz,
}

impl CalendarService {
    /// Servicio sobre la base de datos configurada, con el reloj real.
    pub fn from_db(db: &Database) -> Self {
        Self::with_clock(db, DateTime::now())
    }

    /// Servicio con un reloj fijo (tests deterministas de `bucket` y
    /// `overdue_days`, que dependen del día de hoy).
    pub fn with_clock(db: &Database, now: DateTime) -> Self {
        Self {
            repo: ActivityRepo::new(db),
            companies: db.collection(COMPANIES),
            contacts: db.collection(CONTACTS),
            now,
            tz: chrono_tz::Europe::Madrid,
        }
    }

    /// Cambia la zona horaria (la inyecta `calendar_routes` desde la config).
    pub fn with_timezone(mut self, tz: Tz) -> Self {
        self.tz = tz;
        self
    }

    /// Zona con la que agrupa y calcula «hoy».
    pub fn timezone(&self) -> Tz {
        self.tz
    }

    /// Instante que el servicio considera «ahora».
    pub fn now(&self) -> DateTime {
        self.now
    }

    /// Día local de hoy según el reloj y la zona del servicio.
    pub fn today(&self) -> NaiveDate {
        date_of(self.now, self.tz)
    }

    // -----------------------------------------------------------------------
    // Calendario
    // -----------------------------------------------------------------------

    /// Calendario de un mes natural (`month` en `1..=12`), sin canceladas.
    pub async fn month(&self, year: i32, month: u32) -> Result<CalendarResponse, AppError> {
        self.month_with(year, month, false).await
    }

    /// Calendario de un mes natural, incluyendo canceladas si se pide.
    pub async fn month_with(
        &self,
        year: i32,
        month: u32,
        include_cancelled: bool,
    ) -> Result<CalendarResponse, AppError> {
        let (from, to) = month_bounds(year, month)?;
        self.aggregate(from, to, include_cancelled).await
    }

    /// Calendario de un tramo de días UTC (`from`..`to`, ambos inclusive).
    pub async fn range(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<CalendarResponse, AppError> {
        self.range_with(from, to, false).await
    }

    /// Calendario de un tramo de días UTC, incluyendo canceladas si se pide.
    pub async fn range_with(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        include_cancelled: bool,
    ) -> Result<CalendarResponse, AppError> {
        if from > to {
            return Err(bad_request(
                "validation_failed",
                "from no puede ser posterior a to",
            ));
        }
        self.aggregate(from, to, include_cancelled).await
    }

    /// Agregación común a `month` y `range`.
    async fn aggregate(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        include_cancelled: bool,
    ) -> Result<CalendarResponse, AppError> {
        let (start, end) = day_window(from, to, self.tz);
        let activities = self.activities_in(start, end, include_cancelled).await?;
        let companies = self.company_briefs(&activities).await?;

        // Se guarda la fecha real junto al item para ordenar por instante y no
        // por la cadena ISO (que con milisegundos rompería el orden).
        let mut grouped: BTreeMap<String, Vec<(DateTime, CalendarItem)>> = BTreeMap::new();
        for activity in &activities {
            let Some(at) = effective_at(activity) else {
                continue;
            };
            let date = date_of(at, self.tz);
            if date < from || date > to {
                // Defensivo: el rango de Mongo es sobre `due_at`/`occurred_at`;
                // si un documento trae la otra fecha fuera, no se cuela.
                continue;
            }
            let item = CalendarItem {
                id: activity.id.clone(),
                kind: activity.kind,
                activity_type: activity.activity_type,
                title: activity.title.clone(),
                at: iso(at),
                status: activity.status,
                priority: activity.priority,
                company: activity
                    .company_id
                    .as_ref()
                    .and_then(|id| companies.get(id).cloned()),
            };
            grouped.entry(day_key(date)).or_default().push((at, item));
        }

        let mut days: BTreeMap<String, Vec<CalendarItem>> = BTreeMap::new();
        for (key, mut items) in grouped {
            items.sort_by(|(left_at, left), (right_at, right)| {
                left_at.cmp(right_at).then_with(|| left.id.cmp(&right.id))
            });
            days.insert(key, items.into_iter().map(|(_, item)| item).collect());
        }

        let counters = self.counters(start, end).await?;

        Ok(CalendarResponse {
            range: CalendarRange {
                from: day_key(from),
                to: day_key(to),
            },
            days,
            counters,
        })
    }

    /// Actividades con fecha efectiva dentro de `[start, end]`.
    ///
    /// Una sola consulta: el `$or` sobre `occurred_at`/`due_at` es el mismo que
    /// usa [`ListFilter::to_document`](super::repo::ListFilter::to_document),
    /// pero aquí no se pagina (un mes completo cabe en una rejilla) y se añade
    /// el filtro de canceladas, que el listado no necesita.
    async fn activities_in(
        &self,
        start: DateTime,
        end: DateTime,
        include_cancelled: bool,
    ) -> Result<Vec<Activity>, AppError> {
        let mut clauses = vec![
            doc! { "deleted_at": Bson::Null },
            doc! {
                "$or": [
                    { "occurred_at": { "$gte": start, "$lte": end } },
                    { "due_at": { "$gte": start, "$lte": end } },
                ],
            },
        ];
        if !include_cancelled {
            clauses.push(doc! { "status": { "$ne": ActivityStatus::Cancelled.as_str() } });
        }

        self.repo
            .collection()
            .find(doc! { "$and": clauses })
            .sort(doc! { "due_at": 1_i32, "occurred_at": 1_i32, "_id": 1_i32 })
            .await
            .map_err(|err| database_error("leer el calendario", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("leer el calendario", &err))
    }

    /// Contadores del rango (ver documentación del módulo).
    async fn counters(&self, start: DateTime, end: DateTime) -> Result<CalendarCounters, AppError> {
        let in_range = doc! { "$gte": start, "$lte": end };
        let today_start =
            DateTime::from_millis(day_start(self.today(), self.tz).timestamp_millis());

        let open = self
            .count(doc! {
                "kind": Kind::Task.as_str(),
                "status": ActivityStatus::Open.as_str(),
                "deleted_at": Bson::Null,
                "due_at": in_range.clone(),
            })
            .await?;

        // `$gte: start, $lt: hoy`: si hoy es anterior al rango, la consulta no
        // devuelve nada, que es exactamente lo que se quiere (rango futuro).
        let overdue = self
            .count(doc! {
                "kind": Kind::Task.as_str(),
                "status": ActivityStatus::Open.as_str(),
                "deleted_at": Bson::Null,
                "due_at": { "$gte": start, "$lt": today_start },
            })
            .await?;

        let done_interactions = self
            .count(doc! {
                "kind": Kind::Interaction.as_str(),
                "status": ActivityStatus::Done.as_str(),
                "deleted_at": Bson::Null,
                "occurred_at": in_range.clone(),
            })
            .await?;

        // Una tarea puede nacer `done` sin `completed_at` (importaciones), así
        // que el respaldo es su `due_at`: cuenta en el rango en el que se cerró
        // o, si no consta, en el que vencía.
        let done_tasks = self
            .count(doc! {
                "kind": Kind::Task.as_str(),
                "status": ActivityStatus::Done.as_str(),
                "deleted_at": Bson::Null,
                "$or": [
                    { "completed_at": in_range.clone() },
                    { "completed_at": Bson::Null, "due_at": in_range.clone() },
                ],
            })
            .await?;

        Ok(CalendarCounters {
            open,
            overdue,
            done_this_month: done_interactions + done_tasks,
        })
    }

    async fn count(&self, filter: Document) -> Result<u64, AppError> {
        self.repo
            .collection()
            .count_documents(filter)
            .await
            .map_err(|err| database_error("contar el calendario", &err))
    }

    // -----------------------------------------------------------------------
    // Próximas acciones
    // -----------------------------------------------------------------------

    /// Tareas abiertas ordenadas por `due_at` ascendente, con `priority` como
    /// desempate (alta primero) y `bucket`/`overdue_days` contra el inicio del
    /// día UTC de hoy.
    ///
    /// `horizon_days` acota el extremo superior (`due_at < inicio de hoy +
    /// horizon_days`), así que `horizon_days=1` devuelve lo de hoy. Con
    /// `include_overdue=false` se descarta todo lo anterior a hoy.
    pub async fn next_actions(
        &self,
        limit: u32,
        horizon_days: i64,
        include_overdue: bool,
        owner_id: Option<&str>,
        company_id: Option<&str>,
    ) -> Result<Vec<NextActionItem>, AppError> {
        if !(1..=MAX_NEXT_ACTIONS_LIMIT).contains(&limit) {
            return Err(bad_request(
                "validation_failed",
                format!("limit debe estar entre 1 y {MAX_NEXT_ACTIONS_LIMIT} (llegó {limit})"),
            ));
        }
        if !(0..=MAX_HORIZON_DAYS).contains(&horizon_days) {
            return Err(bad_request(
                "validation_failed",
                format!(
                    "horizon_days debe estar entre 0 y {MAX_HORIZON_DAYS} (llegó {horizon_days})"
                ),
            ));
        }

        let today = self.today();
        let today_start = DateTime::from_millis(day_start(today, self.tz).timestamp_millis());
        let horizon_end = DateTime::from_millis(
            day_start(add_days(today, horizon_days), self.tz).timestamp_millis(),
        );

        let mut filter = doc! {
            "kind": Kind::Task.as_str(),
            "status": ActivityStatus::Open.as_str(),
            "deleted_at": Bson::Null,
        };
        let mut due = Document::new();
        if !include_overdue {
            due.insert("$gte", Bson::DateTime(today_start));
        }
        due.insert("$lt", Bson::DateTime(horizon_end));
        filter.insert("due_at", due);
        if let Some(owner) = trimmed(owner_id) {
            filter.insert("owner_id", owner);
        }
        if let Some(company) = trimmed(company_id) {
            filter.insert("company_id", company);
        }

        let mut tasks: Vec<Activity> = self
            .repo
            .collection()
            .find(filter)
            .sort(doc! { "due_at": 1_i32, "_id": 1_i32 })
            .await
            .map_err(|err| database_error("leer las próximas acciones", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("leer las próximas acciones", &err))?;

        // El desempate por prioridad se hace aquí y no en Mongo: `priority` se
        // guarda como texto (`low`/`normal`/`high`) y ordenar por texto pondría
        // `high` antes que `normal` solo por alfabeto.
        tasks.sort_by(|left, right| {
            left.due_at
                .cmp(&right.due_at)
                .then_with(|| priority_rank(right.priority).cmp(&priority_rank(left.priority)))
                .then_with(|| left.id.cmp(&right.id))
        });
        tasks.truncate(limit as usize);

        let companies = self.company_briefs(&tasks).await?;
        let contacts = self.contact_briefs(&tasks).await?;

        let mut items = Vec::with_capacity(tasks.len());
        for task in &tasks {
            let Some(due_at) = task.due_at else {
                continue; // una tarea abierta sin `due_at` es residuo de importación
            };
            let due_date = date_of(due_at, self.tz);
            items.push(NextActionItem {
                activity: ActivitySummary::from_activity(task),
                company: task
                    .company_id
                    .as_ref()
                    .and_then(|id| companies.get(id).cloned()),
                contact: task
                    .contact_ids
                    .first()
                    .and_then(|id| contacts.get(id).cloned()),
                overdue_days: overdue_days(due_date, today),
                bucket: bucket_for(due_date, today),
            });
        }

        Ok(items)
    }

    // -----------------------------------------------------------------------
    // Resúmenes por lote (una consulta por trozo, nunca una por fila)
    // -----------------------------------------------------------------------

    async fn company_briefs(
        &self,
        activities: &[Activity],
    ) -> Result<HashMap<String, CompanyBrief>, AppError> {
        let ids = unique_company_ids(activities);
        let mut briefs = HashMap::with_capacity(ids.len());

        for chunk in ids.chunks(BATCH_SIZE) {
            let filter = doc! {
                "_id": { "$in": string_array(chunk) },
                "deleted_at": Bson::Null,
            };
            let mut cursor = self
                .companies
                .find(filter)
                .projection(doc! { "name": 1_i32 })
                .await
                .map_err(|err| database_error("resumir empresas", &err))?;

            while let Some(document) = cursor
                .try_next()
                .await
                .map_err(|err| database_error("resumir empresas", &err))?
            {
                let id = document.get_str("_id").unwrap_or_default().to_owned();
                if id.is_empty() {
                    continue;
                }
                let name = document.get_str("name").unwrap_or_default().to_owned();
                briefs.insert(id.clone(), CompanyBrief { id, name });
            }
        }

        Ok(briefs)
    }

    async fn contact_briefs(
        &self,
        activities: &[Activity],
    ) -> Result<HashMap<String, ContactBrief>, AppError> {
        let mut ids: Vec<String> = activities
            .iter()
            .filter_map(|activity| activity.contact_ids.first().cloned())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut briefs = HashMap::with_capacity(ids.len());

        for chunk in ids.chunks(BATCH_SIZE) {
            let filter = doc! {
                "_id": { "$in": string_array(chunk) },
                "deleted_at": Bson::Null,
            };
            let mut cursor = self
                .contacts
                .find(filter)
                .projection(doc! { "full_name": 1_i32, "first_name": 1_i32, "last_name": 1_i32 })
                .await
                .map_err(|err| database_error("resumir contactos", &err))?;

            while let Some(document) = cursor
                .try_next()
                .await
                .map_err(|err| database_error("resumir contactos", &err))?
            {
                let id = document.get_str("_id").unwrap_or_default().to_owned();
                if id.is_empty() {
                    continue;
                }
                let full_name = document
                    .get_str("full_name")
                    .map(str::to_owned)
                    .unwrap_or_else(|_| {
                        format!(
                            "{} {}",
                            document.get_str("first_name").unwrap_or_default(),
                            document.get_str("last_name").unwrap_or_default()
                        )
                        .trim()
                        .to_owned()
                    });
                briefs.insert(id.clone(), ContactBrief { id, full_name });
            }
        }

        Ok(briefs)
    }
}

// ---------------------------------------------------------------------------
// Rutas
// ---------------------------------------------------------------------------

/// Subrouter de solo lectura con `GET /calendar` y `GET /next-actions`.
///
/// Las rutas van **sin** el prefijo `/api`: lo pone el `nest` del router
/// principal, igual que en `companies` y `contacts`. Ambas exigen [`AuthUser`]
/// (cookie de sesión o API key): el calendario de un comercial no es público.
pub fn calendar_routes() -> Router<AppState> {
    Router::new()
        .route("/calendar", get(calendar))
        .route("/next-actions", get(next_actions))
}

/// `GET /api/calendar` — `?month=2026-11`, `?from&to` o, sin parámetros, el mes
/// actual en UTC.
async fn calendar(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<CalendarParams>, QueryRejection>,
) -> Result<Json<CalendarResponse>, AppError> {
    let service = CalendarService::from_db(&state.db).with_timezone(state.config.timezone);
    let resolved = query_or_validation(params)?.resolve(service.timezone())?;

    let response = match resolved.span {
        CalendarSpan::Month { year, month } => {
            service
                .month_with(year, month, resolved.include_cancelled)
                .await?
        }
        CalendarSpan::Days { from, to } => {
            service
                .range_with(from, to, resolved.include_cancelled)
                .await?
        }
    };

    Ok(Json(response))
}

/// `GET /api/next-actions` — `?limit&horizon_days&include_overdue&owner_id&company_id`.
async fn next_actions(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<NextActionsParams>, QueryRejection>,
) -> Result<Json<Vec<NextActionItem>>, AppError> {
    let query = query_or_validation(params)?.into_query()?;
    let service = CalendarService::from_db(&state.db);

    let items = service
        .next_actions(
            query.limit,
            query.horizon_days,
            query.include_overdue,
            query.owner_id.as_deref(),
            query.company_id.as_deref(),
        )
        .await?;

    Ok(Json(items))
}

/// `Query<T>` rechazado (`?limit=abc`, un filtro desconocido) → `400` con el
/// sobre uniforme: sin esto axum responde `400 text/plain` y el cliente no
/// puede leer `code`.
fn query_or_validation<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, AppError> {
    query.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })
}

// ---------------------------------------------------------------------------
// Fechas y validación
// ---------------------------------------------------------------------------

/// Primer y último día de un mes natural.
pub fn month_bounds(year: i32, month: u32) -> Result<(NaiveDate, NaiveDate), AppError> {
    if !(1..=12).contains(&month) {
        return Err(bad_request(
            "validation_failed",
            format!("month fuera de rango: {month}; se espera 1..12"),
        ));
    }
    if !(1..=9999).contains(&year) {
        return Err(bad_request(
            "validation_failed",
            format!("year fuera de rango: {year}; se espera 1..9999"),
        ));
    }

    let from = NaiveDate::from_ymd_opt(year, month, 1).ok_or_else(|| {
        bad_request(
            "validation_failed",
            format!("mes inválido: {year:04}-{month:02}"),
        )
    })?;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let to = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|date| date.pred_opt())
        .ok_or_else(|| {
            bad_request(
                "validation_failed",
                format!("mes inválido: {year:04}-{month:02}"),
            )
        })?;

    Ok((from, to))
}

/// `YYYY-MM` estricto (cuatro dígitos, guion, dos dígitos), sin espacios
/// alrededor.
fn parse_month(raw: &str) -> Result<(i32, u32), AppError> {
    let raw = raw.trim();
    let invalid = || {
        bad_request(
            "validation_failed",
            format!("month inválido: «{raw}»; se espera YYYY-MM (por ejemplo 2026-11)"),
        )
    };

    let (year, month) = raw.split_once('-').ok_or_else(invalid)?;
    let digits = |value: &str| value.chars().all(|c| c.is_ascii_digit());
    if year.len() != 4 || month.len() != 2 || !digits(year) || !digits(month) {
        return Err(invalid());
    }

    let year: i32 = year.parse().map_err(|_| invalid())?;
    let month: u32 = month.parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&month) {
        return Err(bad_request(
            "validation_failed",
            format!("month inválido: «{raw}»; el mes debe estar entre 01 y 12"),
        ));
    }

    Ok((year, month))
}

/// Fecha corta `YYYY-MM-DD` o ISO-8601 completo (se toma su día local).
fn parse_day(field: &str, raw: &str, tz: Tz) -> Result<NaiveDate, AppError> {
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Ok(date);
    }
    if let Ok(instant) = DateTime::parse_rfc3339_str(raw) {
        return Ok(date_of(instant, tz));
    }
    Err(bad_request(
        "validation_failed",
        format!("{field} inválido: «{raw}»; se espera YYYY-MM-DD o ISO-8601 UTC"),
    ))
}

/// Límites BSON (inclusive) del tramo `from`..`to`, en días **locales**.
fn day_window(from: NaiveDate, to: NaiveDate, tz: Tz) -> (DateTime, DateTime) {
    let start = DateTime::from_millis(day_start(from, tz).timestamp_millis());
    let end = DateTime::from_millis(
        day_start(add_days(to, 1), tz).timestamp_millis() - 1, // último milisegundo del día
    );
    (start, end)
}

/// Medianoche local de `date` en la zona del equipo, devuelta en UTC.
///
/// Con `Europe/Madrid` el 26 empieza a las 23:00 UTC del 25 (o 22:00 en verano).
/// Agrupar en UTC ponía una tarea de las 23:30 en «Hoy» con fecha de mañana.
fn day_start(date: NaiveDate, tz: Tz) -> chrono::DateTime<Utc> {
    let naive = date
        .and_hms_opt(0, 0, 0)
        .expect("medianoche siempre existe");
    // `single()` puede ser `None` en el salto de DST: en ese caso se usa el
    // instante posterior válido, que es lo que hace el sistema operativo.
    tz.from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(|| tz.from_utc_datetime(&naive))
        .with_timezone(&Utc)
}

fn add_days(date: NaiveDate, days: i64) -> NaiveDate {
    date.checked_add_signed(TimeDelta::days(days))
        .unwrap_or(NaiveDate::MAX)
}

/// Día **local** (zona del equipo) de un `bson::DateTime`.
fn date_of(value: DateTime, tz: Tz) -> NaiveDate {
    chrono::DateTime::<Utc>::from_timestamp_millis(value.timestamp_millis())
        .map(|instant| instant.with_timezone(&tz).date_naive())
        .unwrap_or(NaiveDate::MIN)
}

fn day_key(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

/// Fecha efectiva de una actividad: `due_at` en tareas, `occurred_at` en
/// interacciones.
fn effective_at(activity: &Activity) -> Option<DateTime> {
    match activity.kind {
        Kind::Task => activity.due_at,
        Kind::Interaction => activity.occurred_at,
    }
}

/// `bucket` de una tarea contra el día de hoy (UTC).
fn bucket_for(due: NaiveDate, today: NaiveDate) -> Bucket {
    if due < today {
        Bucket::Overdue
    } else if due == today {
        Bucket::Today
    } else if due == add_days(today, 1) {
        Bucket::Tomorrow
    } else if due <= end_of_week(today) {
        Bucket::ThisWeek
    } else {
        Bucket::Later
    }
}

/// Días completos de retraso; `0` si la tarea no está vencida.
fn overdue_days(due: NaiveDate, today: NaiveDate) -> i64 {
    (today - due).num_days().max(0)
}

/// Domingo de la semana ISO (lunes-domingo) que contiene `today`.
fn end_of_week(today: NaiveDate) -> NaiveDate {
    let elapsed = today.weekday().num_days_from_monday();
    add_days(today, 6 - i64::from(elapsed))
}

const fn priority_rank(priority: Priority) -> u8 {
    match priority {
        Priority::Low => 0,
        Priority::Normal => 1,
        Priority::High => 2,
    }
}

// ---------------------------------------------------------------------------
// Ayudantes
// ---------------------------------------------------------------------------

fn trimmed(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn string_array(values: &[String]) -> Bson {
    Bson::Array(values.iter().cloned().map(Bson::String).collect())
}

fn unique_company_ids(activities: &[Activity]) -> Vec<String> {
    let mut ids: Vec<String> = activities
        .iter()
        .filter_map(|activity| activity.company_id.clone())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!("mongo: no se pudo {operation}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zona de referencia de los tests: la misma por defecto del producto.
    const MADRID: Tz = chrono_tz::Europe::Madrid;

    #[test]
    fn month_bounds_cover_the_whole_natural_month() {
        let (from, to) = month_bounds(2026, 11).expect("noviembre");
        assert_eq!(from, NaiveDate::from_ymd_opt(2026, 11, 1).expect("fecha"));
        assert_eq!(to, NaiveDate::from_ymd_opt(2026, 11, 30).expect("fecha"));

        let (_, december_end) = month_bounds(2026, 12).expect("diciembre");
        assert_eq!(
            december_end,
            NaiveDate::from_ymd_opt(2026, 12, 31).expect("fecha")
        );

        let (_, leap_february) = month_bounds(2028, 2).expect("febrero bisiesto");
        assert_eq!(
            leap_february,
            NaiveDate::from_ymd_opt(2028, 2, 29).expect("fecha")
        );
    }

    #[test]
    fn month_out_of_range_is_a_400() {
        for (year, month) in [(2026, 0), (2026, 13), (0, 1)] {
            let error = month_bounds(year, month).expect_err("mes inválido");
            assert_eq!(error.code, "validation_failed");
            assert_eq!(error.status, 400);
        }
    }

    #[test]
    fn month_parsing_is_strict() {
        assert_eq!(parse_month("2026-11").expect("válido"), (2026, 11));
        assert_eq!(parse_month(" 2026-01 ").expect("válido"), (2026, 1));

        for raw in [
            "2026-1",
            "2026-11-01",
            "noviembre",
            "26-11",
            "2026/11",
            "2026-00",
            "2026-13",
        ] {
            let error = parse_month(raw).expect_err("mes inválido");
            assert_eq!(error.code, "validation_failed", "«{raw}»");
            assert_eq!(error.status, 400, "«{raw}»");
        }
    }

    #[test]
    fn params_resolve_month_days_and_default() {
        let resolved = CalendarParams {
            month: Some("2026-11".to_owned()),
            ..Default::default()
        }
        .resolve(chrono_tz::Europe::Madrid)
        .expect("mes válido");
        assert_eq!(
            resolved.span,
            CalendarSpan::Month {
                year: 2026,
                month: 11
            }
        );
        assert!(!resolved.include_cancelled);

        let resolved = CalendarParams {
            from: Some("2026-11-01".to_owned()),
            to: Some("2026-11-30".to_owned()),
            include_cancelled: Some(true),
            ..Default::default()
        }
        .resolve(MADRID)
        .expect("rango válido");
        assert_eq!(
            resolved.span,
            CalendarSpan::Days {
                from: NaiveDate::from_ymd_opt(2026, 11, 1).expect("fecha"),
                to: NaiveDate::from_ymd_opt(2026, 11, 30).expect("fecha"),
            }
        );
        assert!(resolved.include_cancelled);

        // Un ISO completo se interpreta como instante y se lleva a la zona del
        // equipo: las 23:59 UTC del 30 son, en Madrid, la 01:00 del 1 de
        // diciembre. Devolver el 30 aquí sería agrupar en UTC, que es justo el
        // fallo que este cambio corrige.
        let resolved = CalendarParams {
            from: Some("2026-11-30T23:59:00Z".to_owned()),
            to: Some("2026-12-01".to_owned()),
            ..Default::default()
        }
        .resolve(MADRID)
        .expect("rango ISO válido");
        assert_eq!(
            resolved.span,
            CalendarSpan::Days {
                from: NaiveDate::from_ymd_opt(2026, 12, 1).expect("fecha"),
                to: NaiveDate::from_ymd_opt(2026, 12, 1).expect("fecha"),
            }
        );

        let today = Utc::now().with_timezone(&MADRID).date_naive();
        let resolved = CalendarParams::default()
            .resolve(MADRID)
            .expect("sin filtros");
        assert_eq!(
            resolved.span,
            CalendarSpan::Month {
                year: today.year(),
                month: today.month()
            }
        );
    }

    #[test]
    fn params_reject_ambiguous_or_incomplete_ranges() {
        for params in [
            CalendarParams {
                month: Some("2026-11".to_owned()),
                from: Some("2026-11-01".to_owned()),
                to: Some("2026-11-30".to_owned()),
                ..Default::default()
            },
            CalendarParams {
                from: Some("2026-11-01".to_owned()),
                ..Default::default()
            },
            CalendarParams {
                to: Some("2026-11-30".to_owned()),
                ..Default::default()
            },
            CalendarParams {
                from: Some("2026-12-01".to_owned()),
                to: Some("2026-11-30".to_owned()),
                ..Default::default()
            },
            CalendarParams {
                month: Some("2026-13".to_owned()),
                ..Default::default()
            },
        ] {
            let error = params.resolve(MADRID).expect_err("query inválida");
            assert_eq!(error.code, "validation_failed");
            assert_eq!(error.status, 400);
        }
    }

    #[test]
    fn next_actions_params_apply_defaults_and_validate_ranges() {
        let query = NextActionsParams::default()
            .into_query()
            .expect("sin filtros");
        assert_eq!(query.limit, DEFAULT_NEXT_ACTIONS_LIMIT);
        assert_eq!(query.horizon_days, DEFAULT_HORIZON_DAYS);
        assert!(query.include_overdue);
        assert!(query.owner_id.is_none());
        assert!(query.company_id.is_none());

        let query = NextActionsParams {
            limit: Some(MAX_NEXT_ACTIONS_LIMIT),
            horizon_days: Some(0),
            include_overdue: Some(false),
            owner_id: Some(" user-1 ".to_owned()),
            company_id: Some("".to_owned()),
        }
        .into_query()
        .expect("bordes válidos");
        assert_eq!(query.limit, 200);
        assert_eq!(query.horizon_days, 0);
        assert!(!query.include_overdue);
        assert_eq!(query.owner_id.as_deref(), Some("user-1"));
        assert!(query.company_id.is_none(), "un id vacío no filtra");

        for params in [
            NextActionsParams {
                limit: Some(0),
                ..Default::default()
            },
            NextActionsParams {
                limit: Some(MAX_NEXT_ACTIONS_LIMIT + 1),
                ..Default::default()
            },
            NextActionsParams {
                horizon_days: Some(-1),
                ..Default::default()
            },
            NextActionsParams {
                horizon_days: Some(MAX_HORIZON_DAYS + 1),
                ..Default::default()
            },
        ] {
            let error = params.into_query().expect_err("fuera de rango");
            assert_eq!(error.code, "validation_failed");
            assert_eq!(error.status, 400);
        }
    }

    #[test]
    fn buckets_and_overdue_days_use_the_utc_day() {
        // Jueves 26 de noviembre de 2026: semana del 23 al 29.
        let today = NaiveDate::from_ymd_opt(2026, 11, 26).expect("fecha");
        assert_eq!(today.weekday(), chrono::Weekday::Thu);

        let cases = [
            ("2026-11-20", Bucket::Overdue, 6),
            ("2026-11-25", Bucket::Overdue, 1),
            ("2026-11-26", Bucket::Today, 0),
            ("2026-11-27", Bucket::Tomorrow, 0),
            ("2026-11-28", Bucket::ThisWeek, 0),
            ("2026-11-29", Bucket::ThisWeek, 0),
            ("2026-11-30", Bucket::Later, 0),
            ("2026-12-05", Bucket::Later, 0),
        ];

        for (raw, bucket, days) in cases {
            let due = NaiveDate::parse_from_str(raw, "%Y-%m-%d").expect("fecha");
            assert_eq!(bucket_for(due, today), bucket, "{raw}");
            assert_eq!(overdue_days(due, today), days, "{raw}");
        }
    }

    #[test]
    fn a_sunday_has_no_this_week_left() {
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 29).expect("fecha");
        assert_eq!(sunday.weekday(), chrono::Weekday::Sun);
        assert_eq!(
            bucket_for(
                NaiveDate::from_ymd_opt(2026, 11, 30).expect("fecha"),
                sunday
            ),
            Bucket::Tomorrow,
            "«mañana» manda sobre «esta semana» aunque el lunes ya sea otra semana"
        );
        assert_eq!(
            bucket_for(NaiveDate::from_ymd_opt(2026, 12, 1).expect("fecha"), sunday),
            Bucket::Later,
            "desde el domingo no queda nada más en la semana en curso"
        );
    }

    #[test]
    fn the_day_window_is_inclusive_to_the_last_millisecond() {
        let from = NaiveDate::from_ymd_opt(2026, 11, 1).expect("fecha");
        let to = NaiveDate::from_ymd_opt(2026, 11, 30).expect("fecha");
        let (start, end) = day_window(from, to, MADRID);

        // Madrid es UTC+1 en noviembre: el día local empieza a las 23:00 UTC
        // del día anterior. Agrupar en UTC dejaba fuera la última hora.
        assert_eq!(
            start.try_to_rfc3339_string().expect("iso"),
            "2026-10-31T23:00:00Z"
        );
        assert_eq!(
            end.try_to_rfc3339_string().expect("iso"),
            "2026-11-30T22:59:59.999Z"
        );
        assert_eq!(date_of(start, MADRID), from);
        assert_eq!(date_of(end, MADRID), to);
    }

    #[test]
    fn effective_date_depends_on_the_kind() {
        let due = DateTime::from_millis(1_700_000_000_000);
        let occurred = DateTime::from_millis(1_600_000_000_000);

        let mut activity = sample_activity();
        activity.kind = Kind::Task;
        activity.due_at = Some(due);
        assert_eq!(effective_at(&activity), Some(due));

        activity.kind = Kind::Interaction;
        activity.occurred_at = Some(occurred);
        assert_eq!(
            effective_at(&activity),
            Some(occurred),
            "una interacción se pinta el día que ocurrió, no el día que vencía"
        );
    }

    #[test]
    fn buckets_serialize_with_the_documented_names() {
        for bucket in Bucket::ALL {
            let json = serde_json::to_value(bucket).expect("serializa");
            assert_eq!(json.as_str(), Some(bucket.as_str()));
        }
        assert_eq!(Bucket::ThisWeek.as_str(), "this_week");
    }

    fn sample_activity() -> Activity {
        use std::collections::HashMap;

        Activity {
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
            company_id: Some("company-1".to_owned()),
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
        }
    }
}
