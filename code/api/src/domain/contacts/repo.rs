//! Repositorio de `contacts`: acceso a Mongo, cursor keyset y borrado lógico.
//!
//! El repositorio no valida reglas de negocio (eso es [`super::service`]): sabe
//! construir filtros, ordenar, paginar por `(campo de orden, _id)` y escribir.
//!
//! El cursor, el orden y la página son los de `companies` (misma forma opaca
//! base64url, mismo `Page<T>`); lo único propio es el mapeo de nombres: donde
//! `companies` ordena por `name`, `contacts` ordena por `full_name`.

use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};

use crate::error::AppError;

use super::bad_request;
use super::model::{COLLECTION, Contact, ContactStatus, RoleInCompany};
use super::normalize::escape_regex;

pub use crate::domain::companies::repo::{Cursor, CursorKey, Page, Sort, SortField};

/// Filtros de listado ya validados (los construye
/// [`ContactFilters::into_query`](super::dto::ContactFilters::into_query)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// Texto a buscar **en cualquier posición** de `full_name`, `email`,
    /// `phone` y `mobile`, sin distinguir mayúsculas.
    pub q: Option<String>,
    /// `_id` de las empresas cuyo nombre coincide con `q`.
    ///
    /// Lo resuelve el servicio antes de consultar: el contacto solo guarda
    /// `company_id`, así que sin esta traducción «garcia» no encontraría a los
    /// contactos de «Transportes García». Los ids se suman al `$or` de la
    /// búsqueda, **no** como filtro aparte: un `company_id: {$in: …}` suelto
    /// dejaría fuera a los contactos que coinciden por su propio nombre.
    pub company_ids: Option<Vec<String>>,
    pub company_id: Option<String>,
    pub status: Option<ContactStatus>,
    pub role_in_company: Option<RoleInCompany>,
    pub owner_id: Option<String>,
    /// Incluye contactos archivados (`deleted_at` no nulo).
    pub include_archived: bool,
}

impl ListFilter {
    /// Traduce el filtro al documento de consulta de Mongo.
    ///
    /// `q` es un `$regex` **sin ancla** (`$options: i`) sobre los campos donde
    /// el usuario espera encontrar a una persona. Antes iba anclado a `^`, y
    /// buscar «garcia» no encontraba «Transportes García» ni un teléfono que no
    /// empezara por el término; en una lista de contactos se busca por «lo que
    /// se recuerda», no por prefijo. El precio es que el índice de prefijo de
    /// MODELO_DATOS §11 no puede usarse y la consulta recorre la colección: con
    /// los ~2.100 contactos de producción son milisegundos, pero si el volumen
    /// crece habrá que añadir un índice de texto o un `$search` y volver a
    /// medir. `$text` no sirve aquí porque no admite subcadenas.
    pub fn to_document(&self) -> Document {
        let mut clauses: Vec<Document> = Vec::new();

        if !self.include_archived {
            clauses.push(doc! { "deleted_at": Bson::Null });
        }
        if let Some(id) = &self.company_id {
            clauses.push(doc! { "company_id": id });
        }
        if let Some(status) = self.status {
            clauses.push(doc! { "status": status.as_str() });
        }
        if let Some(role) = self.role_in_company {
            clauses.push(doc! { "role_in_company": role.as_str() });
        }
        if let Some(id) = &self.owner_id {
            clauses.push(doc! { "owner_id": id });
        }
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let pattern = escape_regex(q);
            let mut branches = vec![
                doc! { "full_name": { "$regex": &pattern, "$options": "i" } },
                doc! { "email": { "$regex": &pattern, "$options": "i" } },
                // Teléfono y móvil se guardan como dígitos (o `+dígitos`), así
                // que buscar «622» encuentra el número esté donde esté.
                doc! { "phone": { "$regex": &pattern, "$options": "i" } },
                doc! { "mobile": { "$regex": &pattern, "$options": "i" } },
            ];

            // La búsqueda por empresa entra en el mismo `$or`: o el contacto
            // coincide por sus datos, o pertenece a una empresa que coincide.
            if let Some(ids) = &self.company_ids
                && !ids.is_empty()
            {
                branches.push(doc! { "company_id": { "$in": ids } });
            }

            clauses.push(doc! { "$or": branches });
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

/// Nombre en Mongo del campo de orden.
///
/// [`SortField::Name`] es «el nombre visible del agregado»: `name` en `companies`
/// y `full_name` aquí. El resto de campos se llaman igual en ambos documentos.
pub const fn mongo_sort_field(field: SortField) -> &'static str {
    match field {
        SortField::Name => "full_name",
        SortField::UpdatedAt => "updated_at",
        SortField::CreatedAt => "created_at",
        SortField::JobTitle => "job_title",
        SortField::CompanyId => "company_id",
        SortField::Email => "email",
        SortField::Status => "status",
        SortField::Phone => "phone",
        // El listado de contactos no los admite (`Sort::parse_for(.., Contacts)`),
        // así que estos brazos son inalcanzables; existen para no romper la
        // exhaustividad del `match` si se añade otro campo compartido.
        SortField::Domain | SortField::Relationship | SortField::Tags => "full_name",
    }
}

/// Cursor que continúa después de `contact` con el orden `sort`.
fn cursor_after(contact: &Contact, sort: Sort) -> Cursor {
    let key = match sort.field {
        SortField::Name => CursorKey::Text(contact.full_name.clone()),
        SortField::CreatedAt => CursorKey::Date(contact.created_at.timestamp_millis()),
        SortField::UpdatedAt => CursorKey::Date(contact.updated_at.timestamp_millis()),
        SortField::JobTitle => CursorKey::OptionalText(contact.job_title.clone()),
        SortField::CompanyId => CursorKey::OptionalText(contact.company_id.clone()),
        SortField::Email => CursorKey::OptionalText(contact.email.clone()),
        SortField::Status => CursorKey::Text(contact.status.as_str().to_owned()),
        SortField::Phone => CursorKey::OptionalText(contact.phone.clone()),
        // Inalcanzables por el parseo de contactos (ver `mongo_sort_field`).
        SortField::Domain | SortField::Relationship | SortField::Tags => {
            CursorKey::OptionalText(None)
        }
    };

    Cursor {
        field: sort.field,
        descending: sort.descending,
        key,
        id: contact.id.clone(),
    }
}

fn invalid_cursor(reason: &str) -> AppError {
    bad_request("invalid_cursor", format!("cursor inválido: {reason}"))
}

/// Repositorio de la colección `contacts`.
#[derive(Debug, Clone)]
pub struct ContactRepo {
    collection: Collection<Contact>,
}

impl ContactRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<Contact>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para agregaciones puntuales.
    pub fn collection(&self) -> &Collection<Contact> {
        &self.collection
    }

    /// Inserta un contacto nuevo.
    ///
    /// Un choque con el índice único de email se traduce a `409 conflict`; el
    /// servicio lo completa con el `_id` existente.
    pub async fn insert(&self, contact: &Contact) -> Result<(), AppError> {
        self.collection
            .insert_one(contact)
            .await
            .map(|_| ())
            .map_err(|err| {
                if is_duplicate_key(&err) {
                    AppError::conflict(format!(
                        "ya existe un contacto con el email «{}»",
                        contact.email.as_deref().unwrap_or_default()
                    ))
                } else {
                    database_error("insertar", &err)
                }
            })
    }

    /// Contacto activo (no archivado) por `_id`.
    pub async fn get(&self, id: &str) -> Result<Option<Contact>, AppError> {
        self.find_one(doc! { "_id": id, "deleted_at": Bson::Null })
            .await
    }

    /// Contacto por `_id` aunque esté archivado (restore y detalle de auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Option<Contact>, AppError> {
        self.find_one(doc! { "_id": id }).await
    }

    /// Contacto activo con ese email normalizado (clave de dedupe de §12).
    pub async fn find_by_email(&self, email: &str) -> Result<Option<Contact>, AppError> {
        self.find_one(doc! { "email": email, "deleted_at": Bson::Null })
            .await
    }

    /// Contactos activos de una empresa, el principal primero y luego por nombre.
    pub async fn list_by_company(
        &self,
        company_id: &str,
        status: Option<ContactStatus>,
        limit: u32,
    ) -> Result<Vec<Contact>, AppError> {
        let mut filter = doc! { "company_id": company_id, "deleted_at": Bson::Null };
        if let Some(status) = status {
            filter.insert("status", status.as_str());
        }

        self.collection
            .find(filter)
            .sort(doc! { "is_primary": -1, "full_name": 1, "_id": 1 })
            .limit(i64::from(limit))
            .await
            .map_err(|err| database_error("listar por empresa", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("listar por empresa", &err))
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
    ) -> Result<Page<Contact>, AppError> {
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
                    "$and": [base, cursor.clause_for(mongo_sort_field(sort.field))],
                }
            }
            None => base,
        };

        let direction = if sort.descending { -1_i32 } else { 1_i32 };
        let mut sort_document = Document::new();
        sort_document.insert(mongo_sort_field(sort.field), direction);
        sort_document.insert("_id", direction);

        // Una fila de más: es lo que dice si hay página siguiente sin un count
        // extra y sin repetir la consulta.
        let mut items: Vec<Contact> = self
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
                .map(|contact| cursor_after(contact, sort).encode())
        } else {
            None
        };

        Ok(Page {
            items,
            next_cursor,
            total,
        })
    }

    /// Aplica un `$set` parcial a un contacto activo y devuelve el documento
    /// resultante (`None` si no existe o está archivado).
    pub async fn update(&self, id: &str, update: Document) -> Result<Option<Contact>, AppError> {
        self.collection
            .find_one_and_update(doc! { "_id": id, "deleted_at": Bson::Null }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    /// Archiva (soft delete) un contacto activo y devuelve el documento.
    pub async fn soft_delete(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Contact>, AppError> {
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

    /// Restaura un contacto archivado y devuelve el documento.
    pub async fn restore(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<Contact>, AppError> {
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

    async fn find_one(&self, filter: Document) -> Result<Option<Contact>, AppError> {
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

    fn contact(id: &str, full_name: &str, updated_at_ms: i64) -> Contact {
        Contact {
            id: id.to_owned(),
            first_name: full_name.split(' ').next().unwrap_or_default().to_owned(),
            last_name: "Ruiz".to_owned(),
            full_name: full_name.to_owned(),
            email: Some("marta@acme.es".to_owned()),
            email_raw: None,
            emails_secondary: Vec::new(),
            phone: None,
            mobile: None,
            job_title: None,
            company_id: Some("0193".to_owned()),
            role_in_company: None,
            is_primary: false,
            linkedin: None,
            locale: None,
            status: ContactStatus::Active,
            consent: None,
            tags: Vec::new(),
            notes: None,
            source: None,
            external_ids: Default::default(),
            owner_id: None,
            created_at: DateTime::from_millis(updated_at_ms),
            updated_at: DateTime::from_millis(updated_at_ms),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn sort_name_maps_to_the_full_name_column() {
        assert_eq!(mongo_sort_field(SortField::Name), "full_name");
        assert_eq!(mongo_sort_field(SortField::UpdatedAt), "updated_at");
        assert_eq!(mongo_sort_field(SortField::CreatedAt), "created_at");
    }

    #[test]
    fn cursor_round_trips_a_full_name_key() {
        let sort = Sort {
            field: SortField::Name,
            descending: false,
        };
        let cursor = cursor_after(&contact("0193", "Ácme Ibérica", 1), sort);
        let decoded = Cursor::decode(&cursor.encode(), sort).expect("cursor válido");
        assert_eq!(decoded, cursor);
        assert_eq!(decoded.key, CursorKey::Text("Ácme Ibérica".to_owned()));
    }

    #[test]
    fn cursor_round_trips_a_date_key() {
        let cursor = cursor_after(
            &contact("0193", "Marta Ruiz", 1_700_000_000_123),
            Sort::default(),
        );
        let decoded = Cursor::decode(&cursor.encode(), Sort::default()).expect("cursor válido");
        assert_eq!(decoded.key, CursorKey::Date(1_700_000_000_123));
        assert_eq!(decoded.id, "0193");
    }

    #[test]
    fn cursor_clause_uses_the_requested_column_and_direction() {
        let cursor = Cursor {
            field: SortField::Name,
            descending: true,
            key: CursorKey::Text("Marta Ruiz".to_owned()),
            id: "0193".to_owned(),
        };
        let clause = cursor.clause_for("full_name");
        let branches = clause.get_array("$or").expect("la cláusula usa $or");
        assert_eq!(branches.len(), 2);

        let first = branches[0].as_document().expect("rama documento");
        let comparison = first
            .get_document("full_name")
            .expect("rama por nombre")
            .get("$lt");
        assert_eq!(comparison.and_then(Bson::as_str), Some("Marta Ruiz"));

        let ascending = Cursor {
            descending: false,
            ..cursor
        }
        .clause_for("full_name");
        let first = ascending
            .get_array("$or")
            .expect("$or")
            .first()
            .and_then(Bson::as_document)
            .expect("rama documento")
            .get_document("full_name")
            .expect("rama por nombre");
        assert!(first.contains_key("$gt"));
    }

    #[test]
    fn filter_document_excludes_archived_and_applies_every_filter() {
        let filter = ListFilter {
            q: Some("marta".to_owned()),
            company_ids: None,
            company_id: Some("0193".to_owned()),
            status: Some(ContactStatus::DoNotContact),
            role_in_company: Some(RoleInCompany::Champion),
            owner_id: Some("user-1".to_owned()),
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
        assert!(has("company_id"));
        assert!(has("status"));
        assert!(has("role_in_company"));
        assert!(has("owner_id"));
        assert!(has("$or"));
    }

    #[test]
    fn filter_document_keeps_a_single_clause_unwrapped_and_searches_anywhere() {
        let document = ListFilter::default().to_document();
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
        assert!(document.get("$and").is_none());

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

        // Cuatro campos de texto: nombre, email, teléfono y móvil.
        assert_eq!(search.len(), 4);
        let pattern = search[0]
            .as_document()
            .and_then(|branch| branch.get_document("full_name").ok())
            .and_then(|name| name.get_str("$regex").ok());
        // Sin `^`: el término se busca en cualquier posición (subcadena).
        assert_eq!(pattern, Some("a\\.c\\*\\(1\\)"));
    }

    #[test]
    fn filter_document_adds_the_matching_companies_to_the_same_or() {
        let document = ListFilter {
            q: Some("garcia".to_owned()),
            company_ids: Some(vec!["0193".to_owned(), "0194".to_owned()]),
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

        // El `company_id: {$in: …}` va dentro del `$or`, no como cláusula
        // aparte: si estuviera suelto, exigiría pertenecer a una de esas
        // empresas y perdería las coincidencias por nombre o teléfono.
        assert_eq!(search.len(), 5);
        let companies = search
            .iter()
            .filter_map(Bson::as_document)
            .find(|branch| branch.contains_key("company_id"))
            .and_then(|branch| branch.get_document("company_id").ok())
            .and_then(|company| company.get_array("$in").ok())
            .expect("la empresa coincide en el mismo $or");
        assert_eq!(companies.len(), 2);
    }

    #[test]
    fn filter_document_skips_an_empty_company_list() {
        // Sin empresas coincidentes la búsqueda sigue siendo la de texto:
        // `$in: []` no aporta nada y solo ensucia el documento.
        let document = ListFilter {
            q: Some("garcia".to_owned()),
            company_ids: Some(Vec::new()),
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
        assert_eq!(search.len(), 4);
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
