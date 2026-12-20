//! Repositorio de `business_lines`: acceso a Mongo y borrado lógico.
//!
//! El repositorio no decide reglas de negocio (eso es [`super::service`]): sabe
//! leer en el orden del catálogo, buscar por slug o nombre y escribir. El
//! catálogo es pequeño y se sirve entero, así que el listado no pagina: el orden
//! estable `(position, name)` es todo lo que la UI necesita.

use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};

use crate::error::AppError;

use super::model::{BusinessLine, COLLECTION, POSITION_STEP};
use super::normalize;

/// Repositorio de la colección `business_lines`.
#[derive(Debug, Clone)]
pub struct BusinessLineRepo {
    collection: Collection<BusinessLine>,
}

impl BusinessLineRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<BusinessLine>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para consultas puntuales de otros agregados.
    pub fn collection(&self) -> &Collection<BusinessLine> {
        &self.collection
    }

    /// Inserta una línea nueva.
    ///
    /// Un choque con el índice único de slug se traduce a `409 conflict`; el
    /// servicio lo completa con el `_id` de la línea que ya lo tiene.
    pub async fn insert(&self, line: &BusinessLine) -> Result<(), AppError> {
        self.collection
            .insert_one(line)
            .await
            .map(|_| ())
            .map_err(|err| {
                if is_duplicate_key(&err) {
                    AppError::conflict(format!(
                        "ya existe una línea de negocio con el slug «{}»",
                        line.slug
                    ))
                } else {
                    database_error("insertar", &err)
                }
            })
    }

    /// Línea viva por `_id`.
    pub async fn get(&self, id: &str) -> Result<Option<BusinessLine>, AppError> {
        self.find_one(doc! { "_id": id, "deleted_at": Bson::Null })
            .await
    }

    /// Línea por `_id` aunque esté archivada (restore y detalle de auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Option<BusinessLine>, AppError> {
        self.find_one(doc! { "_id": id }).await
    }

    /// Línea viva con ese slug.
    pub async fn find_by_slug(&self, slug: &str) -> Result<Option<BusinessLine>, AppError> {
        self.find_one(doc! { "slug": slug, "deleted_at": Bson::Null })
            .await
    }

    /// Línea viva con ese nombre, sin distinguir mayúsculas.
    ///
    /// El nombre visible es único (MODELO_DATOS §3). La comparación es una regex
    /// anclada y escapada sobre el campo indexado por `position`: el catálogo
    /// tiene decenas de filas, no millones.
    pub async fn find_by_name(&self, name: &str) -> Result<Option<BusinessLine>, AppError> {
        let pattern = format!("^{}$", normalize::escape_regex(name));
        self.find_one(doc! {
            "name": { "$regex": &pattern, "$options": "i" },
            "deleted_at": Bson::Null,
        })
        .await
    }

    /// Catálogo vivo, ordenado por `position` y, a igualdad, por `name`.
    pub async fn list(&self, include_archived: bool) -> Result<Vec<BusinessLine>, AppError> {
        let filter = if include_archived {
            Document::new()
        } else {
            doc! { "deleted_at": Bson::Null }
        };

        self.collection
            .find(filter)
            .sort(doc! { "position": 1_i32, "name": 1_i32 })
            .await
            .map_err(|err| database_error("listar", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("listar", &err))
    }

    /// Posición para una línea nueva: la siguiente después de la última viva.
    pub async fn next_position(&self) -> Result<i64, AppError> {
        let last: Option<BusinessLine> = self
            .collection
            .find(doc! { "deleted_at": Bson::Null })
            .sort(doc! { "position": -1_i32 })
            .limit(1)
            .await
            .map_err(|err| database_error("leer la última posición", &err))?
            .try_next()
            .await
            .map_err(|err| database_error("leer la última posición", &err))?;

        Ok(last
            .map(|line| line.position.saturating_add(POSITION_STEP))
            .unwrap_or(POSITION_STEP))
    }

    /// Aplica un `$set` parcial a una línea viva y devuelve el documento
    /// resultante (`None` si no existe o está archivada).
    pub async fn update(
        &self,
        id: &str,
        update: Document,
    ) -> Result<Option<BusinessLine>, AppError> {
        self.collection
            .find_one_and_update(doc! { "_id": id, "deleted_at": Bson::Null }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    /// Archiva (soft delete) una línea viva y devuelve el documento.
    pub async fn soft_delete(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<BusinessLine>, AppError> {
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

    /// Restaura una línea archivada y devuelve el documento.
    pub async fn restore(
        &self,
        id: &str,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<BusinessLine>, AppError> {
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

    async fn find_one(&self, filter: Document) -> Result<Option<BusinessLine>, AppError> {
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

    #[test]
    fn duplicate_key_detection_ignores_other_write_errors() {
        // El índice único de slug es la única fuente de 11000 en esta colección;
        // el resto de fallos de escritura debe viajar como 500, no como 409.
        let error = mongodb::error::Error::custom("sin código");
        assert!(!is_duplicate_key(&error));
    }

    #[test]
    fn navigation_queries_are_anchored_and_escaped() {
        let pattern = format!("^{}$", normalize::escape_regex("Rutas S.L."));
        assert_eq!(pattern, "^Rutas S\\.L\\.$");
    }
}
