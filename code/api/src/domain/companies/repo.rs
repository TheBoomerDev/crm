//! Repositorio de `companies`: acceso a Mongo, cursor keyset y borrado lógico.
//!
//! El repositorio no valida reglas de negocio (eso es [`super::service`]): sabe
//! construir filtros, ordenar, paginar por `(updated_at, _id)` y escribir. El
//! paginado es *keyset*, no `skip`: con `skip` una inserción entre páginas
//! duplica o salta filas, y el CRM recibe escrituras mientras se navega.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{COLLECTION, Company, Relationship};
use super::normalize::escape_regex;

/// Filtros de listado ya validados (los construye
/// [`CompanyFilters::into_query`](super::dto::CompanyFilters::into_query)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// Prefijo a buscar en `name` y `domain`, sin distinguir mayúsculas.
    pub q: Option<String>,
    pub relationship: Option<Relationship>,
    pub business_line_id: Option<String>,
    pub owner_id: Option<String>,
    pub tag: Option<String>,
    /// Incluye empresas archivadas (`deleted_at` no nulo).
    pub include_archived: bool,
}

impl ListFilter {
    /// Traduce el filtro al documento de consulta de Mongo.
    ///
    /// `q` busca el término **en cualquier posición** del nombre o del dominio
    /// (`$regex` sin ancla, `$options: i`). Antes iba anclado a `^`, y eso hacía
    /// que «garcia» no encontrara «Transportes García»: el usuario no piensa en
    /// prefijos, piensa en «lo que recuerda». Un `$regex` sin ancla no puede
    /// apoyarse en el índice de prefijo de MODELO_DATOS §11, así que recorre la
    /// colección; con el volumen actual (miles de empresas) es unos pocos
    /// milisegundos, y sigue sin usarse `$text` porque no admite subcadenas.
    pub fn to_document(&self) -> Document {
        let mut clauses: Vec<Document> = Vec::new();

        if !self.include_archived {
            clauses.push(doc! { "deleted_at": Bson::Null });
        }
        if let Some(relationship) = self.relationship {
            clauses.push(doc! { "relationship": relationship.as_str() });
        }
        if let Some(id) = &self.business_line_id {
            clauses.push(doc! { "business_line_ids": id });
        }
        if let Some(id) = &self.owner_id {
            clauses.push(doc! { "owner_id": id });
        }
        if let Some(tag) = &self.tag {
            clauses.push(doc! { "tags": tag });
        }
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let pattern = escape_regex(q);
            clauses.push(doc! {
                "$or": [
                    { "name": { "$regex": &pattern, "$options": "i" } },
                    { "domain": { "$regex": &pattern, "$options": "i" } },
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
    Name,
    /// `domain` es opcional: sin dominio esas filas se ordenan juntas (null).
    Domain,
    Relationship,
    /// Ordena por la primera etiqueta (null para empresas sin etiquetas).
    Tags,
    JobTitle,
    CompanyId,
    Email,
    Status,
    Phone,
}

impl SortField {
    /// Nombre canónico, el mismo en la query y en Mongo.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UpdatedAt => "updated_at",
            Self::CreatedAt => "created_at",
            Self::Name => "name",
            Self::Domain => "domain",
            Self::Relationship => "relationship",
            Self::Tags => "tags",
            Self::JobTitle => "job_title",
            Self::CompanyId => "company_id",
            Self::Email => "email",
            Self::Status => "status",
            Self::Phone => "phone",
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

/// Colección que pide el orden. `SortField` se comparte entre agregados, pero
/// `domain` y `relationship` no existen en `contacts`: aceptarlos ahí sería un
/// orden por un campo ausente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortScope {
    Companies,
    Contacts,
}

impl Sort {
    /// Parsea `-updated_at`, `name`, `+created_at`, ...
    ///
    /// Cualquier otro campo es `400 invalid_sort`: aceptar un campo sin índice
    /// convertiría el listado en un *collection scan* silencioso.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        Self::parse_for(raw, SortScope::Companies)
    }

    /// Igual que [`Sort::parse`] pero rechazando los campos de la otra colección.
    pub fn parse_for(raw: &str, scope: SortScope) -> Result<Self, AppError> {
        let raw = raw.trim();
        let (descending, name) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw.strip_prefix('+').unwrap_or(raw)),
        };

        let field = match name.trim() {
            "updated_at" => SortField::UpdatedAt,
            "created_at" => SortField::CreatedAt,
            "name" => SortField::Name,
            "domain" if scope == SortScope::Companies => SortField::Domain,
            "relationship" if scope == SortScope::Companies => SortField::Relationship,
            "tags" if scope == SortScope::Companies => SortField::Tags,
            "job_title" | "company_id" | "email" | "status" | "phone"
                if scope == SortScope::Contacts =>
            {
                match name.trim() {
                    "job_title" => SortField::JobTitle,
                    "company_id" => SortField::CompanyId,
                    "email" => SortField::Email,
                    "status" => SortField::Status,
                    "phone" => SortField::Phone,
                    _ => unreachable!(),
                }
            }
            other => {
                return Err(bad_request(
                    "invalid_sort",
                    match scope {
                        SortScope::Companies => format!(
                            "sort no permitido: «{other}». Campos admitidos: updated_at, \
                             created_at, name, domain, relationship, tags (prefijo «-» para \
                             descendente)"
                        ),
                        SortScope::Contacts => format!(
                            "sort no permitido: «{other}». Campos admitidos: updated_at, \
                             created_at, name, job_title, company_id, email, status, phone \
                             (prefijo «-» para descendente)"
                        ),
                    },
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
    Text(String),
    /// Campo de texto opcional (`domain`): `None` es la fila sin valor.
    OptionalText(Option<String>),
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
/// lo trate como opaco y no dependa de su estructura.
#[derive(Debug, Serialize, Deserialize)]
struct RawCursor {
    f: String,
    d: bool,
    #[serde(default)]
    n: Option<i64>,
    #[serde(default)]
    s: Option<String>,
    id: String,
}

impl Cursor {
    /// Cursor que continúa después de `company` con el orden `sort`.
    pub fn from_company(company: &Company, sort: Sort) -> Self {
        let key = match sort.field {
            SortField::Name => CursorKey::Text(company.name.clone()),
            SortField::CreatedAt => CursorKey::Date(company.created_at.timestamp_millis()),
            SortField::UpdatedAt => CursorKey::Date(company.updated_at.timestamp_millis()),
            SortField::Domain => CursorKey::OptionalText(company.domain.clone()),
            SortField::Relationship => CursorKey::Text(company.relationship.as_str().to_owned()),
            SortField::Tags => CursorKey::OptionalText(company.tags.first().cloned()),
            SortField::JobTitle | SortField::CompanyId | SortField::Email | SortField::Phone => {
                CursorKey::OptionalText(None)
            }
            SortField::Status => CursorKey::Text(String::new()),
        };

        Self {
            field: sort.field,
            descending: sort.descending,
            key,
            id: company.id.clone(),
        }
    }

    /// Serializa a base64url sin relleno.
    pub fn encode(&self) -> String {
        let (n, s) = match &self.key {
            CursorKey::Date(value) => (Some(*value), None),
            CursorKey::Text(value) => (None, Some(value.clone())),
            CursorKey::OptionalText(value) => (None, value.clone()),
        };
        let raw = RawCursor {
            f: self.field.as_str().to_owned(),
            d: self.descending,
            n,
            s,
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
            "name" => SortField::Name,
            "domain" => SortField::Domain,
            "relationship" => SortField::Relationship,
            "tags" => SortField::Tags,
            "job_title" => SortField::JobTitle,
            "company_id" => SortField::CompanyId,
            "email" => SortField::Email,
            "status" => SortField::Status,
            "phone" => SortField::Phone,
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

        let key = match field {
            SortField::Name => CursorKey::Text(
                parsed
                    .s
                    .ok_or_else(|| invalid_cursor("falta el valor de nombre"))?,
            ),
            SortField::CreatedAt | SortField::UpdatedAt => CursorKey::Date(
                parsed
                    .n
                    .ok_or_else(|| invalid_cursor("falta la marca de tiempo"))?,
            ),
            // `None` es válido: la fila no tenía dominio y el cursor la representa igual.
            SortField::Domain
            | SortField::Tags
            | SortField::JobTitle
            | SortField::CompanyId
            | SortField::Email
            | SortField::Phone => CursorKey::OptionalText(parsed.s),
            SortField::Relationship | SortField::Status => CursorKey::Text(
                parsed
                    .s
                    .ok_or_else(|| invalid_cursor("falta el valor de relación"))?,
            ),
        };

        Ok(Self {
            field,
            descending: parsed.d,
            key,
            id: parsed.id,
        })
    }

    /// Cláusula keyset sobre `field`, el nombre que ese campo tiene en Mongo.
    ///
    /// `companies` ordena por `name` y `contacts` por `full_name`, así que el
    /// nombre de la columna es un parámetro; [`Self::filter_clause`] mantiene el
    /// atajo para el orden propio de la colección.
    pub fn clause_for(&self, field: &str) -> Document {
        let (primary, tie_break) = if self.descending {
            ("$lt", "$lt")
        } else {
            ("$gt", "$gt")
        };

        match &self.key {
            CursorKey::Date(millis) => {
                let value = DateTime::from_millis(*millis);
                doc! {
                    "$or": [
                        { field: { primary: value } },
                        { field: value, "_id": { tie_break: &self.id } },
                    ],
                }
            }
            CursorKey::Text(text) => doc! {
                "$or": [
                    { field: { primary: text } },
                    { field: text, "_id": { tie_break: &self.id } },
                ],
            },
            // Campo opcional: Mongo pone `null` antes que los strings en asc y
            // después en desc, así que la cláusula cambia con la dirección.
            CursorKey::OptionalText(None) => {
                if self.descending {
                    doc! { field: Bson::Null, "_id": { "$lt": &self.id } }
                } else {
                    doc! {
                        "$or": [
                            { field: { "$ne": Bson::Null } },
                            { field: Bson::Null, "_id": { "$gt": &self.id } },
                        ],
                    }
                }
            }
            CursorKey::OptionalText(Some(text)) => {
                if self.descending {
                    doc! {
                        "$or": [
                            { field: { "$lt": text } },
                            { field: Bson::Null },
                            { field: text, "_id": { "$lt": &self.id } },
                        ],
                    }
                } else {
                    doc! {
                        "$or": [
                            { field: { "$gt": text } },
                            { field: text, "_id": { "$gt": &self.id } },
                        ],
                    }
                }
            }
        }
    }

    /// Cláusula keyset en el orden propio del agregado (`companies`).
    fn filter_clause(&self) -> Document {
        // La tabla de empresas ordena tags por la primera etiqueta (`tags.0`),
        // igual que Mongo al aplicar sort a una ruta anidada.
        let field = if self.field == SortField::Tags {
            "tags.0"
        } else {
            self.field.as_str()
        };
        self.clause_for(field)
    }
}

fn invalid_cursor(reason: &str) -> AppError {
    bad_request("invalid_cursor", format!("cursor inválido: {reason}"))
}

/// Una página de resultados con su total y el cursor de la siguiente.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// `None` cuando no quedan más filas.
    pub next_cursor: Option<String>,
    /// Total de documentos que cumplen el filtro, ignorando el cursor.
    pub total: u64,
}

/// Lo mínimo de una empresa para pintar la fila de **otro** agregado.
///
/// El documento del contacto (y el de la actividad) guarda `company_id`, no el
/// nombre: sin esta etiqueta la UI solo puede mostrar un UUID y acaba pidiendo
/// un directorio de empresas aparte —que además viene topado— para traducirlo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyLabel {
    pub name: String,
    /// Dominio normalizado (`acme.es`), que la fila usa como subtítulo.
    pub domain: Option<String>,
}

/// Repositorio de la colección `companies`.
#[derive(Debug, Clone)]
pub struct CompanyRepo {
    collection: Collection<Company>,
}

impl CompanyRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<Company>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para agregaciones puntuales.
    pub fn collection(&self) -> &Collection<Company> {
        &self.collection
    }

    /// Inserta una empresa nueva.
    ///
    /// Un choque con el índice único de dominio se traduce a `409 conflict`; el
    /// servicio lo completa con el `_id` existente.
    pub async fn insert(&self, company: &Company) -> Result<(), AppError> {
        self.collection
            .insert_one(company)
            .await
            .map(|_| ())
            .map_err(|err| {
                if is_duplicate_key(&err) {
                    AppError::conflict(format!(
                        "ya existe una empresa con el dominio «{}»",
                        company.domain.as_deref().unwrap_or_default()
                    ))
                } else {
                    database_error("insertar", &err)
                }
            })
    }

    /// Empresa activa (no archivada) por `_id`.
    pub async fn get(&self, id: &str) -> Result<Option<Company>, AppError> {
        self.find_one(doc! { "_id": id, "deleted_at": Bson::Null })
            .await
    }

    /// Empresa por `_id` aunque esté archivada (restore y detalle de auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Option<Company>, AppError> {
        self.find_one(doc! { "_id": id }).await
    }

    /// Empresa activa con ese dominio normalizado.
    pub async fn find_by_domain(&self, domain: &str) -> Result<Option<Company>, AppError> {
        self.find_one(doc! { "domain": domain, "deleted_at": Bson::Null })
            .await
    }

    /// Nombre y dominio de las empresas vivas indicadas, indexados por `_id`.
    ///
    /// Una sola consulta `$in` por página (los ids salen de las filas ya
    /// leídas, así que nunca son más que el `limit`) en vez de un `get` por
    /// fila. Las empresas archivadas o inexistentes **no entran en el mapa**: la
    /// fila que las referencia deja el campo a `null` en lugar de pintar un
    /// nombre que ya no existe, igual que la ficha no resucita empresas.
    pub async fn labels_by_ids(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, CompanyLabel>, AppError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut cursor = self
            .collection
            .clone_with_type::<Document>()
            .find(doc! { "_id": { "$in": ids }, "deleted_at": Bson::Null })
            .projection(doc! { "name": 1_i32, "domain": 1_i32 })
            .await
            .map_err(|err| database_error("leer etiquetas", &err))?;

        let mut labels = HashMap::with_capacity(ids.len());
        while let Some(document) = cursor
            .try_next()
            .await
            .map_err(|err| database_error("leer etiquetas", &err))?
        {
            let Some(id) = document.get_str("_id").ok() else {
                continue;
            };
            let Some(name) = document.get_str("name").ok() else {
                continue;
            };
            labels.insert(
                id.to_owned(),
                CompanyLabel {
                    name: name.to_owned(),
                    domain: document.get_str("domain").ok().map(str::to_owned),
                },
            );
        }

        Ok(labels)
    }

    /// `_id` de hasta `limit` empresas vivas cuyo nombre o dominio **contiene**
    /// `needle` (la misma búsqueda del listado, reutilizada aquí).
    ///
    /// La usa la lista de contactos para que buscar «garcia» encuentre también a
    /// los contactos de «Transportes García»: el contacto solo guarda
    /// `company_id`, así que el texto hay que traducirlo a ids antes de
    /// consultar. El tope y el orden por `_id` mantienen la traducción estable
    /// entre páginas (el cursor no incluye el filtro, pero el cliente reenvía
    /// `q` en cada una).
    pub async fn ids_matching(&self, needle: &str, limit: u32) -> Result<Vec<String>, AppError> {
        let filter = ListFilter {
            q: Some(needle.to_owned()),
            ..Default::default()
        };

        let mut cursor = self
            .collection
            .clone_with_type::<Document>()
            .find(filter.to_document())
            .projection(doc! { "_id": 1_i32 })
            .sort(doc! { "_id": 1_i32 })
            .limit(i64::from(limit))
            .await
            .map_err(|err| database_error("buscar por nombre", &err))?;

        let mut ids = Vec::new();
        while let Some(document) = cursor
            .try_next()
            .await
            .map_err(|err| database_error("buscar por nombre", &err))?
        {
            if let Ok(id) = document.get_str("_id") {
                ids.push(id.to_owned());
            }
        }

        Ok(ids)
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
    ) -> Result<Page<Company>, AppError> {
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
                doc! { "$and": [base, cursor.filter_clause()] }
            }
            None => base,
        };

        let direction = if sort.descending { -1_i32 } else { 1_i32 };
        let mut sort_document = Document::new();
        sort_document.insert(sort.field.as_str(), direction);
        sort_document.insert("_id", direction);

        // Una fila de más: es lo que dice si hay página siguiente sin un count
        // extra y sin repetir la consulta.
        let mut items: Vec<Company> = self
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
                .map(|company| Cursor::from_company(company, sort).encode())
        } else {
            None
        };

        Ok(Page {
            items,
            next_cursor,
            total,
        })
    }

    /// Aplica un `$set` parcial a una empresa activa y devuelve el documento
    /// resultante (`None` si no existe o está archivada).
    pub async fn update(&self, id: &str, update: Document) -> Result<Option<Company>, AppError> {
        self.collection
            .find_one_and_update(doc! { "_id": id, "deleted_at": Bson::Null }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    /// Archiva (soft delete) una empresa activa y devuelve el documento.
    pub async fn soft_delete(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Company>, AppError> {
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

    /// Restaura una empresa archivada y devuelve el documento.
    pub async fn restore(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Company>, AppError> {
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

    async fn find_one(&self, filter: Document) -> Result<Option<Company>, AppError> {
        self.collection
            .find_one(filter)
            .await
            .map_err(|err| database_error("leer", &err))
    }
}

fn is_duplicate_key(error: &mongodb::error::Error) -> bool {
    match error.kind.as_ref() {
        ErrorKind::Write(WriteFailure::WriteError(write)) => write.code == 11000,
        _ => false,
    }
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!(
        "mongo: no se pudo {operation} en «{COLLECTION}»: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(id: &str, name: &str, updated_at_ms: i64) -> Company {
        Company {
            id: id.to_owned(),
            name: name.to_owned(),
            legal_name: None,
            domain: Some("acme.es".to_owned()),
            website: None,
            industry: None,
            size: None,
            country: None,
            city: None,
            address: None,
            postal_code: None,
            phone: None,
            relationship: Relationship::Prospect,
            business_line_ids: Vec::new(),
            primary_business_line_id: None,
            owner_id: None,
            source: None,
            tags: Vec::new(),
            notes: None,
            external_ids: Default::default(),
            merged_into: None,
            created_at: DateTime::from_millis(updated_at_ms),
            updated_at: DateTime::from_millis(updated_at_ms),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn default_sort_is_updated_at_descending() {
        assert_eq!(
            Sort::default(),
            Sort {
                field: SortField::UpdatedAt,
                descending: true
            }
        );
    }

    #[test]
    fn parse_sort_accepts_the_documented_forms() {
        assert_eq!(
            Sort::parse("-updated_at").expect("desc"),
            Sort {
                field: SortField::UpdatedAt,
                descending: true
            }
        );
        assert_eq!(
            Sort::parse("+created_at").expect("asc"),
            Sort {
                field: SortField::CreatedAt,
                descending: false
            }
        );
        assert_eq!(
            Sort::parse(" name ").expect("nombre"),
            Sort {
                field: SortField::Name,
                descending: false
            }
        );
    }

    #[test]
    fn parse_sort_rejects_unknown_fields() {
        let error = Sort::parse("-company_size").expect_err("campo no permitido");
        assert_eq!(error.code, "invalid_sort");
        assert!(error.message.contains("updated_at, created_at, name"));
    }

    #[test]
    fn cursor_round_trips_a_date_key() {
        let cursor =
            Cursor::from_company(&company("0193", "Acme", 1_700_000_000_123), Sort::default());
        let decoded = Cursor::decode(&cursor.encode(), Sort::default()).expect("cursor válido");
        assert_eq!(decoded, cursor);
        assert_eq!(decoded.key, CursorKey::Date(1_700_000_000_123));
    }

    #[test]
    fn cursor_round_trips_a_name_key() {
        let sort = Sort {
            field: SortField::Name,
            descending: false,
        };
        let cursor = Cursor::from_company(&company("0193", "Ácme Ibérica", 1), sort);
        let decoded = Cursor::decode(&cursor.encode(), sort).expect("cursor válido");
        assert_eq!(decoded, cursor);
        assert_eq!(decoded.key, CursorKey::Text("Ácme Ibérica".to_owned()));
    }

    #[test]
    fn cursor_rejects_garbage_and_foreign_orders() {
        assert_eq!(
            Cursor::decode("no-es-un-cursor", Sort::default())
                .expect_err("basura")
                .code,
            "invalid_cursor"
        );

        let encoded = Cursor::from_company(&company("0193", "Acme", 1), Sort::default()).encode();
        let other = Sort {
            field: SortField::Name,
            descending: true,
        };
        assert_eq!(
            Cursor::decode(&encoded, other)
                .expect_err("otro orden")
                .code,
            "invalid_cursor"
        );
    }

    #[test]
    fn cursor_clause_walks_in_the_requested_direction() {
        let cursor = Cursor {
            field: SortField::UpdatedAt,
            descending: true,
            key: CursorKey::Date(1_700_000_000_000),
            id: "0193".to_owned(),
        };
        let clause = cursor.filter_clause();
        let branches = clause.get_array("$or").expect("la cláusula usa $or");
        assert_eq!(branches.len(), 2);

        let first = branches[0].as_document().expect("rama documento");
        let comparison = first
            .get_document("updated_at")
            .expect("rama por fecha")
            .get("$lt");
        assert_eq!(
            comparison.and_then(Bson::as_datetime),
            Some(&DateTime::from_millis(1_700_000_000_000))
        );

        let ascending = Cursor {
            descending: false,
            ..cursor
        }
        .filter_clause();
        let first = ascending
            .get_array("$or")
            .expect("$or")
            .first()
            .and_then(Bson::as_document)
            .expect("rama documento")
            .get_document("updated_at")
            .expect("rama por fecha");
        assert!(first.contains_key("$gt"));
    }

    #[test]
    fn filter_document_excludes_archived_and_applies_every_filter() {
        let filter = ListFilter {
            q: Some("acme".to_owned()),
            relationship: Some(Relationship::Client),
            business_line_id: Some("bl-1".to_owned()),
            owner_id: Some("user-1".to_owned()),
            tag: Some("feria-2026".to_owned()),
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
        assert!(has("relationship"));
        assert!(has("business_line_ids"));
        assert!(has("owner_id"));
        assert!(has("tags"));
        assert!(has("$or"));
    }

    #[test]
    fn filter_document_keeps_a_single_clause_unwrapped() {
        let document = ListFilter::default().to_document();
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
        assert!(document.get("$and").is_none());
    }

    #[test]
    fn filter_document_escapes_the_search_without_anchoring_it() {
        let document = ListFilter {
            q: Some("a.c*(1)".to_owned()),
            ..Default::default()
        }
        .to_document();

        let search = document
            .get_array("$and")
            .expect("filtro + búsqueda → $and")
            .iter()
            .filter_map(Bson::as_document)
            .find_map(|clause| clause.get_array("$or").ok())
            .expect("la búsqueda vive en su propio $or");

        let pattern = search[0]
            .as_document()
            .and_then(|branch| branch.get_document("name").ok())
            .and_then(|name| name.get_str("$regex").ok());
        // Sin `^`: el término se busca en cualquier posición (subcadena).
        assert_eq!(pattern, Some("a\\.c\\*\\(1\\)"));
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
    fn sort_accepts_domain_and_relationship_for_companies_only() {
        let by_domain = Sort::parse("-domain").expect("domain es ordenable en empresas");
        assert_eq!(by_domain.field, SortField::Domain);
        assert!(by_domain.descending);

        let by_relationship = Sort::parse("relationship").expect("relationship es ordenable");
        assert_eq!(by_relationship.field, SortField::Relationship);
        assert!(!by_relationship.descending);

        // En contactos esos campos no existen: aceptarlos ordenaría por nada.
        let rejected = Sort::parse_for("domain", SortScope::Contacts)
            .expect_err("contactos no ordena por dominio");
        assert_eq!(rejected.code, "invalid_sort");
        assert!(
            rejected.message.contains("name"),
            "el mensaje lista los campos válidos: {}",
            rejected.message
        );
    }

    #[test]
    fn domain_cursor_round_trips_including_rows_without_domain() {
        let sort = Sort {
            field: SortField::Domain,
            descending: false,
        };

        // Fila con dominio.
        let con = Cursor::from_company(&company("0193", "Acme", 1), sort);
        assert_eq!(con.key, CursorKey::OptionalText(Some("acme.es".to_owned())));
        assert_eq!(Cursor::decode(&con.encode(), sort).expect("válido"), con);

        // Fila sin dominio: el cursor la representa con `None`, no se pierde.
        let mut sin = company("0194", "Sindominio", 1);
        sin.domain = None;
        let cursor = Cursor::from_company(&sin, sort);
        assert_eq!(cursor.key, CursorKey::OptionalText(None));
        assert_eq!(
            Cursor::decode(&cursor.encode(), sort).expect("válido"),
            cursor
        );
    }

    #[test]
    fn optional_text_clause_handles_nulls_before_and_after_the_cursor() {
        let sort = Sort {
            field: SortField::Domain,
            descending: false,
        };

        // Ascendente desde una fila sin dominio: primero los null restantes
        // (por id) y después todos los que sí tienen dominio.
        let desde_null = Cursor {
            field: SortField::Domain,
            descending: sort.descending,
            key: CursorKey::OptionalText(None),
            id: "0193".to_owned(),
        }
        .filter_clause();
        let ramas = desde_null.get_array("$or").expect("$or");
        assert_eq!(ramas.len(), 2);
        assert!(
            ramas[0]
                .as_document()
                .and_then(|d| d.get_document("domain").ok())
                .and_then(|d| d.get("$ne"))
                .is_some_and(|v| v == &Bson::Null)
        );

        // Ascendente desde "acme.es": los mayores y el desempate por id.
        let desde_texto = Cursor {
            field: SortField::Domain,
            descending: false,
            key: CursorKey::OptionalText(Some("acme.es".to_owned())),
            id: "0193".to_owned(),
        }
        .filter_clause();
        assert_eq!(desde_texto.get_array("$or").expect("$or").len(), 2);

        // Descendente desde un dominio: quedan los menores y **todos** los null.
        let desc = Cursor {
            field: SortField::Domain,
            descending: true,
            key: CursorKey::OptionalText(Some("acme.es".to_owned())),
            id: "0193".to_owned(),
        }
        .filter_clause();
        let ramas = desc.get_array("$or").expect("$or");
        assert_eq!(ramas.len(), 3);
        assert!(ramas.iter().any(|rama| {
            rama.as_document()
                .is_some_and(|d| d.get("domain") == Some(&Bson::Null))
        }));
    }
}
