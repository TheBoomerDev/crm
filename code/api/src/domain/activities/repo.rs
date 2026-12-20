//! Repositorio de `activities` y `events`: acceso a Mongo, cursor keyset y
//! borrado lógico.
//!
//! El repositorio no valida reglas de negocio (eso es [`super::service`]): sabe
//! construir filtros, ordenar, paginar por `(campo de orden, _id)` y escribir.
//!
//! El cursor es el mismo formato opaco base64url que usan `companies` y
//! `contacts` (`{f, d, n|s, id}` sin relleno), pero con los campos de orden
//! propios de una actividad: `updated_at`, `created_at`, `due_at` y
//! `occurred_at`. No se reutiliza el `SortField` de `companies` porque allí
//! «name» significa otra cosa y `due_at` no existe; el formato de cable, que es
//! lo que ve el cliente, es idéntico.
//!
//! [`EventRepo`] es deliberadamente **append-only**: expone `append` y lecturas,
//! y no hay `update`, `soft_delete` ni `delete`. La auditoría no se reescribe
//! (MODELO_DATOS §9).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{Activity, ActivityStatus, ActivityType, COLLECTION, EVENTS, Event, Kind};

pub use crate::domain::companies::repo::Page;

/// Filtros de listado ya validados (los construye
/// [`ActivityFilters::into_query`](super::dto::ActivityFilters::into_query)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    pub kind: Option<Kind>,
    pub status: Option<ActivityStatus>,
    pub activity_type: Option<ActivityType>,
    pub company_id: Option<String>,
    /// Coincidencia dentro del array `contact_ids`.
    pub contact_id: Option<String>,
    pub deal_id: Option<String>,
    pub owner_id: Option<String>,
    /// Cota inferior del rango, inclusive.
    pub from: Option<DateTime>,
    /// Cota superior del rango, inclusive.
    pub to: Option<DateTime>,
    /// Incluye actividades archivadas (`deleted_at` no nulo).
    pub include_archived: bool,
}

impl ListFilter {
    /// Traduce el filtro al documento de consulta de Mongo.
    ///
    /// `from`/`to` acotan **la fecha efectiva** de la actividad: `occurred_at`
    /// en interacciones y `due_at` en tareas. Como conviven en la misma
    /// colección, el rango se aplica con un `$or` sobre ambos campos; cada
    /// documento solo puede cumplir una de las dos ramas porque las invariantes
    /// prohíben que tenga las dos fechas.
    pub fn to_document(&self) -> Document {
        let mut clauses: Vec<Document> = Vec::new();

        if !self.include_archived {
            clauses.push(doc! { "deleted_at": Bson::Null });
        }
        if let Some(kind) = self.kind {
            clauses.push(doc! { "kind": kind.as_str() });
        }
        if let Some(status) = self.status {
            clauses.push(doc! { "status": status.as_str() });
        }
        if let Some(activity_type) = self.activity_type {
            clauses.push(doc! { "type": activity_type.as_str() });
        }
        if let Some(id) = &self.company_id {
            clauses.push(doc! { "company_id": id });
        }
        if let Some(id) = &self.contact_id {
            clauses.push(doc! { "contact_ids": id });
        }
        if let Some(id) = &self.deal_id {
            clauses.push(doc! { "deal_id": id });
        }
        if let Some(id) = &self.owner_id {
            clauses.push(doc! { "owner_id": id });
        }

        if self.from.is_some() || self.to.is_some() {
            let mut range = Document::new();
            if let Some(from) = self.from {
                range.insert("$gte", Bson::DateTime(from));
            }
            if let Some(to) = self.to {
                range.insert("$lte", Bson::DateTime(to));
            }
            clauses.push(doc! {
                "$or": [
                    { "occurred_at": range.clone() },
                    { "due_at": range },
                ],
            });
        }

        combine(clauses)
    }
}

/// Une cláusulas sin repetir claves en el mismo nivel (`$and` cuando hay más de
/// una), porque dos `$or` hermanos en un documento se pisarían.
fn combine(mut clauses: Vec<Document>) -> Document {
    match clauses.len() {
        0 => Document::new(),
        1 => clauses.remove(0),
        _ => doc! { "$and": clauses },
    }
}

/// Campo por el que se puede ordenar (`?sort=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    UpdatedAt,
    CreatedAt,
    DueAt,
    OccurredAt,
}

impl SortField {
    /// Nombre canónico, el mismo en la query y en Mongo.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UpdatedAt => "updated_at",
            Self::CreatedAt => "created_at",
            Self::DueAt => "due_at",
            Self::OccurredAt => "occurred_at",
        }
    }
}

/// Orden pedido: campo y dirección. Por defecto `-updated_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub field: SortField,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            field: SortField::UpdatedAt,
            descending: true,
        }
    }
}

impl Sort {
    /// Parsea `-updated_at`, `due_at`, `+occurred_at`, ...
    ///
    /// Cualquier otro campo es `400 invalid_sort`: aceptar un campo sin índice
    /// convertiría el listado en un *collection scan* silencioso.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let raw = raw.trim();
        let (descending, name) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw.strip_prefix('+').unwrap_or(raw)),
        };

        let field = match name.trim() {
            "updated_at" => SortField::UpdatedAt,
            "created_at" => SortField::CreatedAt,
            "due_at" => SortField::DueAt,
            "occurred_at" => SortField::OccurredAt,
            other => {
                return Err(bad_request(
                    "invalid_sort",
                    format!(
                        "sort no permitido: «{other}». Campos admitidos: updated_at, created_at, \
                         due_at, occurred_at (prefijo «-» para descendente)"
                    ),
                ));
            }
        };

        Ok(Self { field, descending })
    }
}

/// Valor de la última fila de una página, en el campo de orden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorKey {
    Date(i64),
}

/// Cursor opaco de paginación: `(campo de orden, _id)` de la última fila.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub field: SortField,
    pub descending: bool,
    pub key: CursorKey,
    pub id: String,
}

/// Forma serializada del cursor. Se codifica en base64url para que el cliente
/// lo trate como opaco y no dependa de su estructura; las claves son las mismas
/// que en `companies`/`contacts` (`f`, `d`, `n`, `id`).
#[derive(Debug, Serialize, Deserialize)]
struct RawCursor {
    f: String,
    d: bool,
    #[serde(default)]
    n: Option<i64>,
    id: String,
}

impl Cursor {
    /// Cursor que continúa después de `activity` con el orden `sort`.
    pub fn from_activity(activity: &Activity, sort: Sort) -> Self {
        let key = match sort.field {
            SortField::UpdatedAt => CursorKey::Date(activity.updated_at.timestamp_millis()),
            SortField::CreatedAt => CursorKey::Date(activity.created_at.timestamp_millis()),
            SortField::DueAt => CursorKey::Date(
                activity
                    .due_at
                    .unwrap_or(activity.updated_at)
                    .timestamp_millis(),
            ),
            SortField::OccurredAt => CursorKey::Date(
                activity
                    .occurred_at
                    .unwrap_or(activity.updated_at)
                    .timestamp_millis(),
            ),
        };

        Self {
            field: sort.field,
            descending: sort.descending,
            key,
            id: activity.id.clone(),
        }
    }

    /// Serializa a base64url sin relleno.
    pub fn encode(&self) -> String {
        let CursorKey::Date(value) = &self.key;
        let raw = RawCursor {
            f: self.field.as_str().to_owned(),
            d: self.descending,
            n: Some(*value),
            id: self.id.clone(),
        };
        let json = serde_json::to_vec(&raw).expect("el cursor solo contiene tipos serializables");
        URL_SAFE_NO_PAD.encode(json)
    }

    /// Decodifica y valida un cursor recibido del cliente.
    ///
    /// Un cursor de otro orden (o de otro campo) es `400 invalid_cursor`: seguir
    /// con él devolvería una página incoherente en vez de un error.
    pub fn decode(raw: &str, sort: Sort) -> Result<Self, AppError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(raw.trim())
            .map_err(|_| invalid_cursor("no es base64url válido"))?;
        let parsed: RawCursor =
            serde_json::from_slice(&bytes).map_err(|_| invalid_cursor("estructura desconocida"))?;

        let field = match parsed.f.as_str() {
            "updated_at" => SortField::UpdatedAt,
            "created_at" => SortField::CreatedAt,
            "due_at" => SortField::DueAt,
            "occurred_at" => SortField::OccurredAt,
            _ => return Err(invalid_cursor("campo de orden desconocido")),
        };

        if field != sort.field || parsed.d != sort.descending {
            return Err(invalid_cursor(
                "el cursor pertenece a otro orden; repite el listado sin cursor",
            ));
        }

        if parsed.id.trim().is_empty() {
            return Err(invalid_cursor("no incluye id"));
        }

        let key = CursorKey::Date(
            parsed
                .n
                .ok_or_else(|| invalid_cursor("falta la marca de tiempo"))?,
        );

        Ok(Self {
            field,
            descending: parsed.d,
            key,
            id: parsed.id,
        })
    }

    /// Cláusula keyset sobre `field`, el nombre que ese campo tiene en Mongo.
    pub fn clause_for(&self, field: &str) -> Document {
        let CursorKey::Date(millis) = &self.key;
        let value = DateTime::from_millis(*millis);
        let (primary, tie_break) = if self.descending {
            ("$lt", "$lt")
        } else {
            ("$gt", "$gt")
        };

        doc! {
            "$or": [
                { field: { primary: value } },
                { field: value, "_id": { tie_break: &self.id } },
            ],
        }
    }
}

fn invalid_cursor(reason: &str) -> AppError {
    bad_request("invalid_cursor", format!("cursor inválido: {reason}"))
}

/// Repositorio de la colección `activities`.
#[derive(Debug, Clone)]
pub struct ActivityRepo {
    collection: Collection<Activity>,
}

impl ActivityRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<Activity>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para agregaciones puntuales.
    pub fn collection(&self) -> &Collection<Activity> {
        &self.collection
    }

    /// Inserta una actividad nueva.
    pub async fn insert(&self, activity: &Activity) -> Result<(), AppError> {
        self.collection
            .insert_one(activity)
            .await
            .map(|_| ())
            .map_err(|err| database_error("insertar", &err))
    }

    /// Actividad viva (no archivada) por `_id`.
    pub async fn get(&self, id: &str) -> Result<Option<Activity>, AppError> {
        self.find_one(doc! { "_id": id, "deleted_at": Bson::Null })
            .await
    }

    /// Actividad por `_id` aunque esté archivada (restore y auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Option<Activity>, AppError> {
        self.find_one(doc! { "_id": id }).await
    }

    /// Número de documentos que cumplen el filtro.
    pub async fn count(&self, filter: &ListFilter) -> Result<u64, AppError> {
        self.collection
            .count_documents(filter.to_document())
            .await
            .map_err(|err| database_error("contar", &err))
    }

    /// Listado con filtros, orden y paginación keyset.
    pub async fn list(
        &self,
        filter: &ListFilter,
        sort: Sort,
        cursor: Option<&Cursor>,
        limit: u32,
    ) -> Result<Page<Activity>, AppError> {
        let base = filter.to_document();
        let total = self
            .collection
            .count_documents(base.clone())
            .await
            .map_err(|err| database_error("contar", &err))?;

        let page_filter = match cursor {
            Some(cursor) => {
                if cursor.field != sort.field || cursor.descending != sort.descending {
                    return Err(invalid_cursor(
                        "el cursor pertenece a otro orden; repite el listado sin cursor",
                    ));
                }
                doc! {
                    "$and": [base, cursor.clause_for(sort.field.as_str())],
                }
            }
            None => base,
        };

        let direction = if sort.descending { -1_i32 } else { 1_i32 };
        let mut sort_document = Document::new();
        sort_document.insert(sort.field.as_str(), direction);
        sort_document.insert("_id", direction);

        // Una fila de más: es lo que dice si hay página siguiente sin un count
        // extra y sin repetir la consulta.
        let mut items: Vec<Activity> = self
            .collection
            .find(page_filter)
            .sort(sort_document)
            .limit(i64::from(limit) + 1)
            .await
            .map_err(|err| database_error("listar", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("listar", &err))?;

        let has_more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_cursor = if has_more {
            items
                .last()
                .map(|activity| Cursor::from_activity(activity, sort).encode())
        } else {
            None
        };

        Ok(Page {
            items,
            next_cursor,
            total,
        })
    }

    /// Aplica un `$set` parcial a una actividad viva y devuelve el documento
    /// resultante (`None` si no existe o está archivada).
    pub async fn update(&self, id: &str, update: Document) -> Result<Option<Activity>, AppError> {
        self.collection
            .find_one_and_update(doc! { "_id": id, "deleted_at": Bson::Null }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    /// Archiva (soft delete) una actividad viva y devuelve el documento.
    pub async fn soft_delete(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Activity>, AppError> {
        let mut set = doc! { "deleted_at": at, "updated_at": at };
        if let Some(actor) = actor {
            set.insert("updated_by", actor);
        }

        self.collection
            .find_one_and_update(
                doc! { "_id": id, "deleted_at": Bson::Null },
                doc! { "$set": set },
            )
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("archivar", &err))
    }

    /// Restaura una actividad archivada y devuelve el documento.
    pub async fn restore(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Activity>, AppError> {
        let mut set = doc! { "deleted_at": Bson::Null, "updated_at": at };
        if let Some(actor) = actor {
            set.insert("updated_by", actor);
        }

        self.collection
            .find_one_and_update(
                doc! { "_id": id, "deleted_at": { "$ne": Bson::Null } },
                doc! { "$set": set },
            )
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("restaurar", &err))
    }

    async fn find_one(&self, filter: Document) -> Result<Option<Activity>, AppError> {
        self.collection
            .find_one(filter)
            .await
            .map_err(|err| database_error("leer", &err))
    }
}

/// Repositorio append-only de la colección `events`.
///
/// Solo tiene `append` y lecturas. Si en el futuro alguien necesita mutar la
/// auditoría, tendrá que añadir el método aquí y el test
/// `events_are_append_only_and_the_repo_exposes_no_mutation_api` dejará de
/// describir la realidad: es la señal para discutirlo, no para escribirlo.
#[derive(Debug, Clone)]
pub struct EventRepo {
    collection: Collection<Event>,
}

impl EventRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(EVENTS),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<Event>) -> Self {
        Self { collection }
    }

    /// Añade un evento. Nunca lee-modifica-escribe: cada evento es un insert.
    pub async fn append(&self, event: &Event) -> Result<(), AppError> {
        self.collection
            .insert_one(event)
            .await
            .map(|_| ())
            .map_err(|err| database_error("escribir el evento", &err))
    }

    /// Eventos de un agregado, del más antiguo al más reciente.
    pub async fn list_for(
        &self,
        entity_type: &str,
        entity_id: &str,
    ) -> Result<Vec<Event>, AppError> {
        self.collection
            .find(doc! { "entity_type": entity_type, "entity_id": entity_id })
            .sort(doc! { "at": 1_i32, "_id": 1_i32 })
            .await
            .map_err(|err| database_error("leer los eventos", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("leer los eventos", &err))
    }

    /// Cuántos eventos tiene un agregado.
    pub async fn count_for(&self, entity_type: &str, entity_id: &str) -> Result<u64, AppError> {
        self.collection
            .count_documents(doc! { "entity_type": entity_type, "entity_id": entity_id })
            .await
            .map_err(|err| database_error("contar los eventos", &err))
    }
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!("mongo: no se pudo {operation}: {error}"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mongodb::bson::Bson;

    use super::*;
    use crate::domain::activities::model::{Priority, actions};

    fn activity(id: &str, due_at_ms: Option<i64>, updated_at_ms: i64) -> Activity {
        Activity {
            id: id.to_owned(),
            kind: Kind::Task,
            activity_type: ActivityType::Email,
            title: "Enviar propuesta".to_owned(),
            summary: None,
            outcome: None,
            occurred_at: None,
            due_at: due_at_ms.map(DateTime::from_millis),
            status: ActivityStatus::Open,
            priority: Priority::Normal,
            company_id: Some("0193".to_owned()),
            contact_ids: vec!["0194".to_owned()],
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
            created_at: DateTime::from_millis(updated_at_ms),
            updated_at: DateTime::from_millis(updated_at_ms),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn sort_fields_map_to_the_document_columns() {
        assert_eq!(SortField::UpdatedAt.as_str(), "updated_at");
        assert_eq!(SortField::CreatedAt.as_str(), "created_at");
        assert_eq!(SortField::DueAt.as_str(), "due_at");
        assert_eq!(SortField::OccurredAt.as_str(), "occurred_at");
    }

    #[test]
    fn sort_parses_prefixes_and_rejects_unknown_columns() {
        let sort = Sort::parse("-due_at").expect("descendente");
        assert_eq!(sort.field, SortField::DueAt);
        assert!(sort.descending);

        let sort = Sort::parse("+occurred_at").expect("ascendente");
        assert_eq!(sort.field, SortField::OccurredAt);
        assert!(!sort.descending);

        assert_eq!(Sort::default().field, SortField::UpdatedAt);
        assert!(Sort::default().descending);

        let error = Sort::parse("title").expect_err("title no está indexado");
        assert_eq!(error.code, "invalid_sort");
        assert!(error.message.contains("due_at"));
    }

    #[test]
    fn cursor_round_trips_a_date_key() {
        let sort = Sort {
            field: SortField::DueAt,
            descending: false,
        };
        let cursor = Cursor::from_activity(&activity("0193", Some(1_700_000_000_123), 1), sort);
        let decoded = Cursor::decode(&cursor.encode(), sort).expect("cursor válido");
        assert_eq!(decoded, cursor);
        assert_eq!(decoded.key, CursorKey::Date(1_700_000_000_123));
        assert_eq!(decoded.id, "0193");
    }

    #[test]
    fn cursor_from_another_sort_is_rejected() {
        let cursor = Cursor::from_activity(
            &activity("0193", Some(1), 1),
            Sort {
                field: SortField::DueAt,
                descending: false,
            },
        );
        let error = Cursor::decode(&cursor.encode(), Sort::default())
            .expect_err("el cursor no sirve para otro orden");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn cursor_clause_uses_the_requested_column_and_direction() {
        let cursor = Cursor {
            field: SortField::DueAt,
            descending: true,
            key: CursorKey::Date(1_700_000_000_123),
            id: "0193".to_owned(),
        };
        let clause = cursor.clause_for("due_at");
        let branches = clause.get_array("$or").expect("la cláusula usa $or");
        assert_eq!(branches.len(), 2);
        let comparison = branches[0]
            .as_document()
            .and_then(|document| document.get_document("due_at").ok())
            .and_then(|due| due.get("$lt"));
        assert!(matches!(comparison, Some(Bson::DateTime(_))));

        let ascending = Cursor {
            descending: false,
            ..cursor
        }
        .clause_for("due_at");
        let first = ascending
            .get_array("$or")
            .expect("$or")
            .first()
            .and_then(Bson::as_document)
            .and_then(|document| document.get_document("due_at").ok());
        assert!(first.is_some_and(|due| due.contains_key("$gt")));
    }

    #[test]
    fn filter_document_excludes_archived_and_applies_every_filter() {
        let filter = ListFilter {
            kind: Some(Kind::Task),
            status: Some(ActivityStatus::Open),
            activity_type: Some(ActivityType::Call),
            company_id: Some("0193".to_owned()),
            contact_id: Some("0194".to_owned()),
            deal_id: Some("0195".to_owned()),
            owner_id: Some("user-1".to_owned()),
            from: Some(DateTime::from_millis(1_700_000_000_000)),
            to: Some(DateTime::from_millis(1_700_100_000_000)),
            include_archived: false,
        };

        let document = filter.to_document();
        let clauses = document.get_array("$and").expect("varias cláusulas → $and");
        assert_eq!(clauses.len(), 9);

        let has = |key: &str| {
            clauses.iter().any(|clause| {
                clause
                    .as_document()
                    .is_some_and(|document| document.contains_key(key))
            })
        };
        assert!(has("deleted_at"));
        assert!(has("kind"));
        assert!(has("status"));
        assert!(has("type"));
        assert!(has("company_id"));
        assert!(has("contact_ids"));
        assert!(has("deal_id"));
        assert!(has("owner_id"));
        assert!(has("$or"));
    }

    #[test]
    fn the_date_range_only_covers_the_effective_date() {
        let filter = ListFilter {
            from: Some(DateTime::from_millis(1_700_000_000_000)),
            to: Some(DateTime::from_millis(1_700_100_000_000)),
            ..Default::default()
        };
        let document = filter.to_document();
        let clauses = document.get_array("$and").expect("$and");
        let range = clauses
            .iter()
            .filter_map(Bson::as_document)
            .find_map(|clause| clause.get_array("$or").ok())
            .expect("el rango vive en su propio $or");
        assert_eq!(range.len(), 2);
        let mut keys: Vec<&str> = range
            .iter()
            .filter_map(Bson::as_document)
            .filter_map(|branch| branch.iter().next().map(|(key, _)| key.as_str()))
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["due_at", "occurred_at"]);
    }

    #[test]
    fn include_archived_drops_the_deleted_at_clause() {
        let document = ListFilter {
            include_archived: true,
            ..Default::default()
        }
        .to_document();
        assert!(document.is_empty());
    }

    #[test]
    fn existing_events_cannot_be_updated_through_the_event_type() {
        // `Event` no tiene `updated_at` ni `deleted_at`, y `EventRepo` no expone
        // `update`/`delete`: la comprobación estructural es que el documento
        // serializado solo contiene los campos de MODELO_DATOS §9.
        let event = Event::new(
            "activity",
            "0193",
            actions::CREATED,
            None,
            crate::domain::activities::model::ActorKind::User,
            DateTime::from_millis(1_700_000_000_000),
        );
        let document = mongodb::bson::to_document(&event).expect("BSON válido");
        let mut keys: Vec<&str> = document.iter().map(|(key, _)| key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "_id",
                "action",
                "actor_id",
                "actor_kind",
                "at",
                "entity_id",
                "entity_type",
                "from",
                "meta",
                "to",
            ]
        );
    }
}
