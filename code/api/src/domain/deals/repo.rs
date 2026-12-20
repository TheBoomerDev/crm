//! Repositorio de `deals`: acceso a Mongo y paginación keyset.
//!
//! El repositorio no decide reglas de negocio (eso es [`super::service`]): sabe
//! construir filtros, ordenar por `(campo, _id)` y escribir. El cursor es el
//! mismo formato opaco base64url que usan `companies`, `contacts` y
//! `activities` (`{f, d, n, id}` sin relleno), pero solo admite los campos que
//! **siempre** existen en el documento: `updated_at` y `created_at`. Ordenar
//! por `expected_close_date` (opcional) dejaría un keyset con huecos donde el
//! campo falta, así que se rechaza con `400 invalid_sort` en vez de devolver
//! una página incoherente.
//!
//! Los eventos se leen a través del [`EventRepo`] de `activities`: la auditoría
//! es una sola colección append-only para todos los agregados (MODELO_DATOS §9).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{Deal, Stage};

pub use crate::domain::activities::repo::EventRepo;
pub use crate::domain::companies::repo::Page;

/// Filtros de listado ya validados
/// ([`DealFilters::into_query`](super::dto::DealFilters::into_query)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    pub stage: Option<Stage>,
    pub business_line_id: Option<String>,
    pub company_id: Option<String>,
    pub owner_id: Option<String>,
    /// Texto libre sobre `title` (regex escapada, insensible a mayúsculas).
    pub q: Option<String>,
    /// Incluye archivadas (`deleted_at` no nulo); las rutas nunca lo activan.
    pub include_archived: bool,
}

impl ListFilter {
    /// Traduce el filtro al documento de consulta de Mongo.
    pub fn to_document(&self) -> Document {
        let mut clauses: Vec<Document> = Vec::new();

        if !self.include_archived {
            clauses.push(doc! { "deleted_at": Bson::Null });
        }
        if let Some(stage) = self.stage {
            clauses.push(doc! { "stage": stage.as_str() });
        }
        if let Some(id) = &self.business_line_id {
            clauses.push(doc! { "business_line_id": id });
        }
        if let Some(id) = &self.company_id {
            clauses.push(doc! { "company_id": id });
        }
        if let Some(id) = &self.owner_id {
            clauses.push(doc! { "owner_id": id });
        }
        if let Some(q) = &self.q {
            // Anclada y escapada: el texto del usuario no es una expresión
            // regular. No hay índice de texto en `deals`, así que esto es un
            // filtro para carteras pequeñas, no el buscador global.
            let pattern = escape_regex(q);
            clauses.push(doc! {
                "title": { "$regex": pattern, "$options": "i" },
            });
        }

        combine(clauses)
    }
}

/// Escapa los metacaracteres de regex para buscar el texto tal cual.
fn escape_regex(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for character in raw.chars() {
        if "\\^$.|?*+()[]{}".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// Une cláusulas sin repetir claves en el mismo nivel (`$and` cuando hay más de
/// una).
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
}

impl SortField {
    /// Nombre canónico, el mismo en la query y en Mongo.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UpdatedAt => "updated_at",
            Self::CreatedAt => "created_at",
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
    /// Parsea `-updated_at`, `created_at`, `+created_at`, ...
    ///
    /// Cualquier otro campo es `400 invalid_sort`: aceptar una columna sin
    /// índice convierte el listado en un *collection scan* silencioso.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let raw = raw.trim();
        let (descending, name) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw.strip_prefix('+').unwrap_or(raw)),
        };

        let field = match name.trim() {
            "updated_at" => SortField::UpdatedAt,
            "created_at" => SortField::CreatedAt,
            other => {
                return Err(bad_request(
                    "invalid_sort",
                    format!(
                        "sort no permitido: «{other}». Campos admitidos: updated_at, created_at \
                         (prefijo «-» para descendente)"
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

/// Forma serializada del cursor; mismas claves que en el resto de agregados.
#[derive(Debug, Serialize, Deserialize)]
struct RawCursor {
    f: String,
    d: bool,
    #[serde(default)]
    n: Option<i64>,
    id: String,
}

impl Cursor {
    /// Cursor que continúa después de `deal` con el orden `sort`.
    pub fn from_deal(deal: &Deal, sort: Sort) -> Self {
        let key = match sort.field {
            SortField::UpdatedAt => CursorKey::Date(deal.updated_at.timestamp_millis()),
            SortField::CreatedAt => CursorKey::Date(deal.created_at.timestamp_millis()),
        };

        Self {
            field: sort.field,
            descending: sort.descending,
            key,
            id: deal.id.clone(),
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
    pub fn decode(raw: &str, sort: Sort) -> Result<Self, AppError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(raw.trim())
            .map_err(|_| invalid_cursor("no es base64url válido"))?;
        let parsed: RawCursor =
            serde_json::from_slice(&bytes).map_err(|_| invalid_cursor("estructura desconocida"))?;

        let field = match parsed.f.as_str() {
            "updated_at" => SortField::UpdatedAt,
            "created_at" => SortField::CreatedAt,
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

/// Repositorio de la colección `deals`.
#[derive(Debug, Clone)]
pub struct DealRepo {
    collection: Collection<Deal>,
}

impl DealRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(super::model::COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<Deal>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para consultas puntuales y agregaciones.
    pub fn collection(&self) -> &Collection<Deal> {
        &self.collection
    }

    /// Inserta una oportunidad nueva.
    pub async fn insert(&self, deal: &Deal) -> Result<(), AppError> {
        self.collection
            .insert_one(deal)
            .await
            .map(|_| ())
            .map_err(|err| database_error("insertar", &err))
    }

    /// Oportunidad viva (no archivada) por `_id`.
    pub async fn get(&self, id: &str) -> Result<Option<Deal>, AppError> {
        self.find_one(doc! { "_id": id, "deleted_at": Bson::Null })
            .await
    }

    /// Oportunidad por `_id` aunque esté archivada (auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Option<Deal>, AppError> {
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
    ) -> Result<Page<Deal>, AppError> {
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
        let mut items: Vec<Deal> = self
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
                .map(|deal| Cursor::from_deal(deal, sort).encode())
        } else {
            None
        };

        Ok(Page {
            items,
            next_cursor,
            total,
        })
    }

    /// Oportunidades de un pipeline, sin paginar: el tablero pinta todas las
    /// columnas de una vez. Se ordena por etapa, fecha objetivo y `_id` para
    /// que el resultado sea estable.
    pub async fn pipeline(&self, filter: &ListFilter) -> Result<Vec<Deal>, AppError> {
        self.collection
            .find(filter.to_document())
            .sort(doc! {
                "stage": 1_i32,
                "expected_close_date": 1_i32,
                "_id": 1_i32,
            })
            .limit(5_000)
            .await
            .map_err(|err| database_error("leer el pipeline", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("leer el pipeline", &err))
    }

    /// Aplica un `$set` parcial a una oportunidad viva y devuelve el documento
    /// resultante (`None` si no existe o está archivada).
    pub async fn update(&self, id: &str, update: Document) -> Result<Option<Deal>, AppError> {
        self.collection
            .find_one_and_update(doc! { "_id": id, "deleted_at": Bson::Null }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    async fn find_one(&self, filter: Document) -> Result<Option<Deal>, AppError> {
        self.collection
            .find_one(filter)
            .await
            .map_err(|err| database_error("leer", &err))
    }
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!("mongo: no se pudo {operation}: {error}"))
}

#[cfg(test)]
mod tests {
    use mongodb::bson::Bson;

    use super::*;
    use crate::domain::deals::model::Deal;
    use std::collections::HashMap;

    fn deal(id: &str, updated_at_ms: i64) -> Deal {
        Deal {
            id: id.to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "0193-company".to_owned(),
            business_line_id: "0193-line".to_owned(),
            stage: Stage::Qualified,
            value: None,
            currency: "EUR".to_owned(),
            probability: 60,
            expected_close_date: Some("2026-12-20".to_owned()),
            owner_id: None,
            primary_contact_id: None,
            source: None,
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: None,
            notes: None,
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
        assert_eq!(Sort::default().field, SortField::UpdatedAt);
        assert!(Sort::default().descending);
    }

    #[test]
    fn sort_parses_prefixes_and_rejects_unknown_columns() {
        let sort = Sort::parse("-created_at").expect("descendente");
        assert_eq!(sort.field, SortField::CreatedAt);
        assert!(sort.descending);

        let sort = Sort::parse("+updated_at").expect("ascendente");
        assert!(!sort.descending);

        let error = Sort::parse("value").expect_err("sin keyset");
        assert_eq!(error.code, "invalid_sort");
        assert!(error.message.contains("created_at"));
    }

    #[test]
    fn cursor_round_trips_and_rejects_another_sort() {
        let sort = Sort {
            field: SortField::CreatedAt,
            descending: false,
        };
        let cursor = Cursor::from_deal(&deal("0193", 1_700_000_000_123), sort);
        let decoded = Cursor::decode(&cursor.encode(), sort).expect("cursor válido");
        assert_eq!(decoded, cursor);
        assert_eq!(decoded.key, CursorKey::Date(1_700_000_000_123));

        let error = Cursor::decode(&cursor.encode(), Sort::default()).expect_err("otro orden");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn cursor_clause_uses_the_requested_column_and_direction() {
        let cursor = Cursor {
            field: SortField::CreatedAt,
            descending: true,
            key: CursorKey::Date(1_700_000_000_123),
            id: "0193".to_owned(),
        };
        let clause = cursor.clause_for("created_at");
        let branches = clause.get_array("$or").expect("la cláusula usa $or");
        assert_eq!(branches.len(), 2);
        let comparison = branches[0]
            .as_document()
            .and_then(|document| document.get_document("created_at").ok())
            .and_then(|created| created.get("$lt"));
        assert!(matches!(comparison, Some(Bson::DateTime(_))));

        let ascending = Cursor {
            descending: false,
            ..cursor
        }
        .clause_for("created_at");
        let first = ascending
            .get_array("$or")
            .expect("$or")
            .first()
            .and_then(Bson::as_document)
            .and_then(|document| document.get_document("created_at").ok());
        assert!(first.is_some_and(|created| created.contains_key("$gt")));
    }

    #[test]
    fn filter_document_applies_every_filter_and_excludes_archived() {
        let filter = ListFilter {
            stage: Some(Stage::Proposal),
            business_line_id: Some("line-1".to_owned()),
            company_id: Some("company-1".to_owned()),
            owner_id: Some("user-1".to_owned()),
            q: Some("rutas".to_owned()),
            include_archived: false,
        };

        let document = filter.to_document();
        let clauses = document.get_array("$and").expect("varias cláusulas → $and");
        assert_eq!(clauses.len(), 6);

        let has = |key: &str| {
            clauses.iter().any(|clause| {
                clause
                    .as_document()
                    .is_some_and(|document| document.contains_key(key))
            })
        };
        assert!(has("deleted_at"));
        assert!(has("stage"));
        assert!(has("business_line_id"));
        assert!(has("company_id"));
        assert!(has("owner_id"));
        assert!(has("title"));
    }

    #[test]
    fn q_is_escaped_so_it_cannot_inject_a_regex() {
        let document = ListFilter {
            q: Some("acme (sl)".to_owned()),
            ..Default::default()
        }
        .to_document();
        let title = document
            .get_array("$and")
            .expect("$and")
            .iter()
            .filter_map(Bson::as_document)
            .find(|clause| clause.contains_key("title"))
            .expect("cláusula de título");
        let pattern = title
            .get_document("title")
            .and_then(|title| title.get_str("$regex"))
            .expect("regex");
        assert_eq!(pattern, r"acme \(sl\)");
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
}
