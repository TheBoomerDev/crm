//! Timeline compartida de una empresa o un contacto (F4-08).
//!
//! Cubre `GET /api/companies/:id/timeline` y `GET /api/contacts/:id/timeline`
//! (docs/API.md §Empresas y §Contactos) con una sola consulta: la única fuente
//! son las actividades, así que las dos fichas pintan lo mismo que el histórico
//! de `/activities`.
//!
//! ## Qué entra
//!
//! Interacciones ya ocurridas y acciones (tareas) en cualquier estado —abierta,
//! hecha o cancelada—: la timeline es el relato completo, y el estado viaja en
//! cada fila para que la UI lo coloree. Se excluyen las archivadas
//! (`deleted_at`), igual que las listas de API.md §Convenciones. Una actividad
//! sin fecha efectiva (`due_at` en tareas, `occurred_at` en interacciones) no
//! puede colocarse en el hilo y no se devuelve: tampoco cuenta en `total`, para
//! que el contador y las páginas hablen del mismo conjunto.
//!
//! ## Orden y paginación
//!
//! Descendente por **fecha efectiva** y desempate por `_id` (UUIDv7, ordenable
//! por tiempo). Como la fecha efectiva vive en dos columnas según el `kind`, se
//! calcula con `$addFields` en una agregación: ordenar por `due_at` a secas
//! pondría todas las interacciones al final (en Mongo un campo ausente es
//! `null` y en descendente va último). El cursor es el **mismo formato opaco**
//! del dominio de actividades ([`Cursor`]); su campo portador es `due_at`
//! porque ese repo solo conoce columnas de actividad, y la cláusula keyset se
//! aplica sobre la columna calculada `effective_at`.
//!
//! ## Sin N+1
//!
//! La empresa y los contactos de la página se resuelven en lote: se juntan los
//! ids y se hace un `$in` en trozos de [`BATCH_SIZE`]. Nunca una consulta por
//! fila. Una empresa o un contacto archivado no resucita: el resumen llega a
//! `null` (empresa) o se omite del array (contacto).
//!
//! ## Deduplicación
//!
//! La timeline de empresa filtra por `activities.company_id`, **no** por los
//! contactos de la empresa: una actividad con dos contactos aparece una vez, no
//! una por contacto. Además se deduplica por `_id` tras leer, por si una futura
//! fuente devolviera el mismo documento dos veces.

use std::collections::{HashMap, HashSet};

use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::domain::activities::model::{
    Activity, ActivityStatus, ActivityType, COLLECTION as ACTIVITIES, Kind, Priority,
};
use crate::domain::activities::repo::{Cursor, CursorKey, Sort, SortField};
use crate::domain::companies::model::COLLECTION as COMPANIES;
use crate::domain::contacts::model::COLLECTION as CONTACTS;
use crate::error::AppError;

use super::bad_request;
use super::dto::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT, iso8601};

/// Ids por consulta de `$in` al resolver empresas y contactos.
pub const BATCH_SIZE: usize = 500;

/// Orden canónico de la timeline: fecha efectiva descendente.
///
/// El campo portador del cursor es `due_at` (el repo de actividades no conoce
/// `effective_at`); el cliente trata el cursor como opaco.
pub const TIMELINE_SORT: Sort = Sort {
    field: SortField::DueAt,
    descending: true,
};

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

/// Empresa resumida de una fila: `{id, name}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompanyBrief {
    pub id: String,
    pub name: String,
}

/// Contacto resumido de una fila: `{id, full_name}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactBrief {
    pub id: String,
    pub full_name: String,
}

/// Una fila de la timeline.
///
/// `at` es la fecha efectiva en ISO-8601 UTC: `due_at` en tareas y
/// `occurred_at` en interacciones. `summary` viaja siempre (aunque sea `null`)
/// porque el contrato de la fila lo incluye; `company` es `null` en actividades
/// personales y `contacts` puede venir vacío.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimelineItem {
    pub id: String,
    pub kind: Kind,
    #[serde(rename = "type")]
    pub activity_type: ActivityType,
    pub title: String,
    pub summary: Option<String>,
    /// ISO-8601 UTC.
    pub at: String,
    pub status: ActivityStatus,
    pub priority: Priority,
    pub company: Option<CompanyBrief>,
    pub contacts: Vec<ContactBrief>,
}

/// Página de timeline: filas, cursor de continuación y total real.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimelineResponse {
    pub items: Vec<TimelineItem>,
    pub next_cursor: Option<String>,
    /// Total de filas que cumplen el filtro, ignorando el cursor.
    pub total: u64,
}

impl TimelineResponse {
    fn new(page: TimelinePage) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        }
    }
}

/// Resultado interno de [`page`].
#[derive(Debug, Clone, PartialEq)]
pub struct TimelinePage {
    pub items: Vec<TimelineItem>,
    pub next_cursor: Option<String>,
    pub total: u64,
}

/// Entidad cuya timeline se pide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Company(String),
    Contact(String),
}

impl Scope {
    /// Cláusula que acota las actividades de la entidad.
    fn filter(&self) -> Document {
        match self {
            // Solo `company_id`: la actividad lo lleva propio, así que no se
            // repite una vez por cada contacto de la empresa.
            Self::Company(id) => doc! { "company_id": id },
            // Coincidencia dentro del array `contact_ids`.
            Self::Contact(id) => doc! { "contact_ids": id },
        }
    }
}

// ---------------------------------------------------------------------------
// Filtros de query
// ---------------------------------------------------------------------------

/// Query de la timeline: solo `limit` y `cursor` (API.md la fija descendente).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimelineFilters {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

impl TimelineFilters {
    /// Valida `limit`/`cursor` con las reglas de paginación de `companies`.
    pub fn into_query(self) -> Result<(u32, Option<Cursor>), AppError> {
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

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Cursor::decode(raw, TIMELINE_SORT)?),
            _ => None,
        };

        Ok((limit, cursor))
    }
}

// ---------------------------------------------------------------------------
// Consulta
// ---------------------------------------------------------------------------

/// Página de timeline de `scope`, descendente por fecha efectiva.
pub async fn page(
    db: &Database,
    scope: &Scope,
    limit: u32,
    cursor: Option<&Cursor>,
) -> Result<TimelinePage, AppError> {
    let total = count(db, scope).await?;

    let mut rows = read_rows(db, scope, limit, cursor).await?;

    // Defensivo: el `_id` es único en Mongo, pero una deduplicación explícita
    // documenta la regla (una actividad, una fila) y protege si mañana se
    // añadiera otra fuente.
    let mut seen = HashSet::with_capacity(rows.len());
    rows.retain(|(_, activity)| seen.insert(activity.id.clone()));

    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);

    let next_cursor = if has_more {
        rows.last().map(|(millis, activity)| {
            Cursor {
                field: SortField::DueAt,
                descending: true,
                key: CursorKey::Date(*millis),
                id: activity.id.clone(),
            }
            .encode()
        })
    } else {
        None
    };

    let companies = company_briefs(db, &rows).await?;
    let contacts = contact_briefs(db, &rows).await?;

    let items = rows
        .into_iter()
        .map(|(millis, activity)| TimelineItem {
            id: activity.id.clone(),
            kind: activity.kind,
            activity_type: activity.activity_type,
            title: activity.title.clone(),
            summary: activity.summary.clone(),
            at: iso8601(DateTime::from_millis(millis)),
            status: activity.status,
            priority: activity.priority,
            company: activity
                .company_id
                .as_ref()
                .and_then(|id| companies.get(id).cloned()),
            contacts: activity
                .contact_ids
                .iter()
                .filter_map(|id| contacts.get(id).cloned())
                .collect(),
        })
        .collect();

    Ok(TimelinePage {
        items,
        next_cursor,
        total,
    })
}

/// Respuesta lista para serializar (evita repetir el `new` en las dos rutas).
pub async fn response(
    db: &Database,
    scope: &Scope,
    limit: u32,
    cursor: Option<&Cursor>,
) -> Result<TimelineResponse, AppError> {
    page(db, scope, limit, cursor)
        .await
        .map(TimelineResponse::new)
}

/// Actividades vivas con fecha efectiva, en orden descendente.
async fn read_rows(
    db: &Database,
    scope: &Scope,
    limit: u32,
    cursor: Option<&Cursor>,
) -> Result<Vec<(i64, Activity)>, AppError> {
    let base = base_filter(scope);

    let mut pipeline = vec![
        doc! { "$match": &base },
        // Fecha efectiva: `due_at` en tareas, `occurred_at` en interacciones.
        doc! {
            "$addFields": {
                "effective_at": {
                    "$cond": [
                        { "$eq": ["$kind", Kind::Task.as_str()] },
                        "$due_at",
                        "$occurred_at",
                    ],
                },
            },
        },
    ];

    if let Some(cursor) = cursor {
        pipeline.push(doc! { "$match": cursor.clause_for("effective_at") });
    }

    pipeline.push(doc! { "$sort": { "effective_at": -1_i32, "_id": -1_i32 } });
    // Una fila de más: dice si hay página siguiente sin un count extra.
    pipeline.push(doc! { "$limit": i64::from(limit) + 1 });

    let cursor_rows: Vec<Document> = db
        .collection::<Document>(ACTIVITIES)
        .aggregate(pipeline)
        .await
        .map_err(|err| database_error("leer la timeline", &err))?
        .try_collect()
        .await
        .map_err(|err| database_error("leer la timeline", &err))?;

    let mut rows = Vec::with_capacity(cursor_rows.len());
    for document in cursor_rows {
        let effective = document
            .get_datetime("effective_at")
            .map_err(|err| {
                AppError::internal(format!(
                    "mongo: la timeline devolvió una fila sin fecha efectiva: {err}"
                ))
            })?
            .timestamp_millis();
        let activity: Activity = mongodb::bson::from_document(document).map_err(|err| {
            AppError::internal(format!("mongo: actividad ilegible en la timeline: {err}"))
        })?;
        rows.push((effective, activity));
    }

    Ok(rows)
}

/// Cuántas actividades cumplen el filtro de la entidad (sin cursor).
async fn count(db: &Database, scope: &Scope) -> Result<u64, AppError> {
    db.collection::<Document>(ACTIVITIES)
        .count_documents(base_filter(scope))
        .await
        .map_err(|err| database_error("contar la timeline", &err))
}

/// Cláusulas comunes: vivas, con fecha efectiva y de la entidad.
fn base_filter(scope: &Scope) -> Document {
    doc! {
        "$and": [
            { "deleted_at": Bson::Null },
            {
                "$or": [
                    {
                        "kind": Kind::Task.as_str(),
                        "due_at": { "$ne": Bson::Null },
                    },
                    {
                        "kind": Kind::Interaction.as_str(),
                        "occurred_at": { "$ne": Bson::Null },
                    },
                ],
            },
            scope.filter(),
        ],
    }
}

// ---------------------------------------------------------------------------
// Resúmenes por lote (una consulta por trozo, nunca una por fila)
// ---------------------------------------------------------------------------

async fn company_briefs(
    db: &Database,
    rows: &[(i64, Activity)],
) -> Result<HashMap<String, CompanyBrief>, AppError> {
    let mut ids: Vec<String> = rows
        .iter()
        .filter_map(|(_, activity)| activity.company_id.clone())
        .collect();
    ids.sort_unstable();
    ids.dedup();

    let collection: Collection<Document> = db.collection(COMPANIES);
    let mut briefs = HashMap::with_capacity(ids.len());

    for chunk in ids.chunks(BATCH_SIZE) {
        let filter = doc! {
            "_id": { "$in": string_array(chunk) },
            "deleted_at": Bson::Null,
        };
        let mut documents = collection
            .find(filter)
            .projection(doc! { "name": 1_i32 })
            .await
            .map_err(|err| database_error("resumir empresas", &err))?
            .try_collect::<Vec<Document>>()
            .await
            .map_err(|err| database_error("resumir empresas", &err))?;

        for document in documents.drain(..) {
            let Ok(id) = document.get_str("_id") else {
                continue;
            };
            let name = document.get_str("name").unwrap_or_default();
            briefs.insert(
                id.to_owned(),
                CompanyBrief {
                    id: id.to_owned(),
                    name: name.to_owned(),
                },
            );
        }
    }

    Ok(briefs)
}

async fn contact_briefs(
    db: &Database,
    rows: &[(i64, Activity)],
) -> Result<HashMap<String, ContactBrief>, AppError> {
    let mut ids: Vec<String> = rows
        .iter()
        .flat_map(|(_, activity)| activity.contact_ids.iter().cloned())
        .collect();
    ids.sort_unstable();
    ids.dedup();

    let collection: Collection<Document> = db.collection(CONTACTS);
    let mut briefs = HashMap::with_capacity(ids.len());

    for chunk in ids.chunks(BATCH_SIZE) {
        let filter = doc! {
            "_id": { "$in": string_array(chunk) },
            "deleted_at": Bson::Null,
        };
        let mut documents = collection
            .find(filter)
            .projection(doc! {
                "full_name": 1_i32,
                "first_name": 1_i32,
                "last_name": 1_i32,
            })
            .await
            .map_err(|err| database_error("resumir contactos", &err))?
            .try_collect::<Vec<Document>>()
            .await
            .map_err(|err| database_error("resumir contactos", &err))?;

        for document in documents.drain(..) {
            let Ok(id) = document.get_str("_id") else {
                continue;
            };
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
            briefs.insert(
                id.to_owned(),
                ContactBrief {
                    id: id.to_owned(),
                    full_name,
                },
            );
        }
    }

    Ok(briefs)
}

fn string_array(values: &[String]) -> Bson {
    Bson::Array(values.iter().cloned().map(Bson::String).collect())
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!("mongo: no se pudo {operation}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_default_cap_and_validate_the_cursor() {
        let (limit, cursor) = TimelineFilters::default()
            .into_query()
            .expect("filtros vacíos");
        assert_eq!(limit, DEFAULT_LIST_LIMIT);
        assert!(cursor.is_none());

        let (limit, _) = TimelineFilters {
            limit: Some(999),
            ..Default::default()
        }
        .into_query()
        .expect("limit alto");
        assert_eq!(limit, MAX_LIST_LIMIT);

        let error = TimelineFilters {
            limit: Some(0),
            ..Default::default()
        }
        .into_query()
        .expect_err("limit 0");
        assert_eq!(error.code, "validation_failed");

        let error = TimelineFilters {
            cursor: Some("basura".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("cursor corrupto");
        assert_eq!(error.code, "invalid_cursor");

        let error = serde_json::from_value::<TimelineFilters>(serde_json::json!({
            "company_id": "x"
        }))
        .expect_err("campo desconocido");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn the_company_filter_uses_the_activity_company_id_only() {
        let document = base_filter(&Scope::Company("c-1".to_owned()));
        let clauses = document.get_array("$and").expect("cláusulas");
        let has_company = clauses.iter().any(|clause| {
            clause
                .as_document()
                .is_some_and(|clause| clause.get_str("company_id") == Ok("c-1"))
        });
        assert!(has_company, "la empresa filtra por su propio company_id");

        let serialized = format!("{document:?}");
        assert!(
            !serialized.contains("contact_ids"),
            "filtrar también por contactos repetiría la fila: {serialized}"
        );
    }

    #[test]
    fn the_contact_filter_matches_the_array() {
        let document = base_filter(&Scope::Contact("p-1".to_owned()));
        let serialized = format!("{document:?}");
        assert!(serialized.contains("contact_ids"));
    }

    #[test]
    fn the_cursor_round_trips_and_continues_on_the_effective_date() {
        let cursor = Cursor {
            field: SortField::DueAt,
            descending: true,
            key: CursorKey::Date(1_700_000_000_000),
            id: "a-1".to_owned(),
        };
        let decoded = Cursor::decode(&cursor.encode(), TIMELINE_SORT).expect("cursor válido");
        assert_eq!(decoded, cursor);

        let clause = format!("{:?}", decoded.clause_for("effective_at"));
        assert!(clause.contains("effective_at"));
        assert!(clause.contains("$lt"));
    }
}
