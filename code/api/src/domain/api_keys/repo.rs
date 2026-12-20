//! Repositorio de `api_keys`: acceso a Mongo.
//!
//! El repositorio no decide reglas (eso es [`super::service`]): escribe, lee y
//! aplica las dos condiciones que protegen la colección:
//!
//! - **`prefix` único.** El índice `api_keys_prefix_unique` es la última
//!   palabra: si dos altas generan el mismo prefijo, la segunda recibe
//!   [`InsertOutcome::DuplicatePrefix`] y el servicio reintenta con otro.
//! - **`last_used_at` como máximo una vez por minuto.** La escritura es un
//!   `update_one` condicional —solo casa si el campo es nulo o más viejo que el
//!   umbral—, así que el límite se cumple en el servidor y no depende de que
//!   cada proceso recuerde cuándo tocó por última vez. Un `matched_count` de 0
//!   es la respuesta normal de la segunda petición seguida, no un error.
//!
//! La revocación es lógica (`revoked_at`) y **idempotente**: revocar dos veces
//! conserva la primera fecha, porque lo que importa es cuándo dejó de valer.
//!
//! Hay dos lecturas por prefijo, con propósitos distintos:
//!
//! - [`ApiKeyRepo::find_by_prefix`] devuelve el documento tipado, para la capa
//!   de gestión;
//! - [`ApiKeyRepo::find_document_by_prefix`] devuelve el BSON crudo, para el
//!   extractor de autenticación, que prefiere tratar una fila incompleta como
//!   "key no utilizable" en vez de convertirla en un `500`.

use futures_util::TryStreamExt;
use mongodb::bson::{DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};

use crate::error::AppError;

use super::model::{ApiKey, COLLECTION};

/// Resultado de un alta. `DuplicatePrefix` no es un fallo: es la señal para que
/// el servicio genere otro prefijo y lo intente otra vez.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOutcome {
    /// La fila se insertó.
    Inserted,
    /// Ya existía una key con ese `prefix` (índice único).
    DuplicatePrefix,
}

/// Repositorio de la colección `api_keys`.
#[derive(Debug, Clone)]
pub struct ApiKeyRepo {
    collection: Collection<ApiKey>,
}

impl ApiKeyRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Inserta una key nueva. Un choque con `api_keys_prefix_unique` se informa
    /// como [`InsertOutcome::DuplicatePrefix`] en vez de como error.
    pub async fn insert(&self, key: &ApiKey) -> Result<InsertOutcome, AppError> {
        match self.collection.insert_one(key).await {
            Ok(_) => Ok(InsertOutcome::Inserted),
            Err(err) if is_duplicate_key(&err) => Ok(InsertOutcome::DuplicatePrefix),
            Err(err) => Err(database_error("insertar", &err)),
        }
    }

    /// Key por `_id`, revocada o no. `None` si no existe.
    pub async fn get(&self, id: &str) -> Result<Option<ApiKey>, AppError> {
        self.collection
            .find_one(doc! { "_id": id })
            .await
            .map_err(|err| database_error("leer", &err))
    }

    /// Keys **de un usuario**, incluidas las revocadas, de la más reciente a la
    /// más antigua.
    ///
    /// Las revocadas se listan a propósito: su dueño necesita ver que siguen
    /// ahí (y que ya no valen) para no reutilizar el nombre ni sospechar que
    /// desaparecieron.
    pub async fn list_for_user(&self, user_id: &str) -> Result<Vec<ApiKey>, AppError> {
        self.list_with_filter(doc! { "user_id": user_id }).await
    }

    /// Todas las keys (vista de administración).
    pub async fn list_all(&self) -> Result<Vec<ApiKey>, AppError> {
        self.list_with_filter(Document::new()).await
    }

    async fn list_with_filter(&self, filter: Document) -> Result<Vec<ApiKey>, AppError> {
        self.collection
            .find(filter)
            .sort(doc! { "created_at": -1_i32, "_id": -1_i32 })
            .await
            .map_err(|err| database_error("listar", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("listar", &err))
    }

    /// Key con ese `prefix` exacto, tipada.
    pub async fn find_by_prefix(&self, prefix: &str) -> Result<Option<ApiKey>, AppError> {
        self.collection
            .find_one(doc! { "prefix": prefix })
            .await
            .map_err(|err| database_error("buscar por prefijo", &err))
    }

    /// Key con ese `prefix`, como BSON crudo (lo consume [`crate::auth`]).
    ///
    /// No tipado a propósito: el extractor tolera filas a las que les falta un
    /// campo y las trata como no utilizables; un `deserialize` estricto
    /// convertiría ese caso en un `500` de toda la petición.
    pub async fn find_document_by_prefix(
        &self,
        prefix: &str,
    ) -> Result<Option<Document>, AppError> {
        self.collection
            .clone_with_type::<Document>()
            .find_one(doc! { "prefix": prefix })
            .await
            .map_err(|err| database_error("buscar por prefijo", &err))
    }

    /// Marca la key como revocada en `at` si aún no lo estaba.
    ///
    /// Devuelve el documento resultante, o `None` si no existe. Si ya estaba
    /// revocada devuelve la fila **sin tocar** `revoked_at`: la primera fecha es
    /// la que explica cuándo dejó de valer.
    pub async fn revoke(&self, id: &str, at: DateTime) -> Result<Option<ApiKey>, AppError> {
        let existing = self.get(id).await?;
        match existing {
            None => Ok(None),
            Some(key) if key.is_revoked() => Ok(Some(key)),
            Some(_) => self
                .collection
                .find_one_and_update(
                    doc! { "_id": id, "revoked_at": mongodb::bson::Bson::Null },
                    doc! { "$set": { "revoked_at": at } },
                )
                .return_document(ReturnDocument::After)
                .await
                .map_err(|err| database_error("revocar", &err)),
        }
    }

    /// Revoca todas las API keys de `user_id` (clave ante desactivación de un agente).
    pub async fn revoke_all_for_user(&self, user_id: &str, at: DateTime) -> Result<(), AppError> {
        self.collection
            .update_many(
                doc! { "user_id": user_id, "revoked_at": mongodb::bson::Bson::Null },
                doc! { "$set": { "revoked_at": at } },
            )
            .await
            .map_err(|err| database_error("revocar todas las keys del usuario", &err))?;
        Ok(())
    }

    /// Registra un uso de la key **solo** si `last_used_at` es nulo o anterior a
    /// `stale_before`. `true` si esta llamada escribió.
    ///
    /// El umbral lo calcula el llamante (`ahora - intervalo`) y viaja en el
    /// filtro, así que dos procesos que atiendan la misma key no pueden escribir
    /// dos veces dentro del mismo minuto: la condición y el `$set` son una sola
    /// operación atómica.
    pub async fn touch_last_used(
        &self,
        key_id: &str,
        at: DateTime,
        stale_before: DateTime,
    ) -> Result<bool, AppError> {
        let result = self
            .collection
            .update_one(
                last_used_filter(key_id, stale_before),
                doc! { "$set": { "last_used_at": at } },
            )
            .await
            .map_err(|err| database_error("actualizar last_used_at", &err))?;

        Ok(result.modified_count > 0)
    }
}

/// Filtro del `touch`: la key existe **y** su `last_used_at` está vacío o es
/// más viejo que `stale_before`.
///
/// `{ last_used_at: null }` casa también con documentos donde el campo no
/// existe, que es justo lo que se quiere para una fila antigua.
fn last_used_filter(key_id: &str, stale_before: DateTime) -> Document {
    doc! {
        "_id": key_id,
        "$or": [
            { "last_used_at": mongodb::bson::Bson::Null },
            { "last_used_at": { "$lt": stale_before } },
        ],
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
    use mongodb::bson::Bson;

    use super::*;

    #[test]
    fn the_touch_filter_accepts_null_missing_and_stale_rows() {
        let cutoff = DateTime::from_millis(1_700_000_060_000);
        let filter = last_used_filter("k1", cutoff);

        assert_eq!(filter.get_str("_id"), Ok("k1"));
        let branches = filter.get_array("$or").expect("$or");
        assert_eq!(branches.len(), 2);
        assert_eq!(
            branches[0].as_document().expect("rama")["last_used_at"],
            Bson::Null
        );

        let stale = branches[1].as_document().expect("rama");
        let comparison = stale.get_document("last_used_at").expect("comparación");
        assert_eq!(
            comparison.get("$lt"),
            Some(&Bson::DateTime(cutoff)),
            "solo las filas anteriores al umbral entran"
        );
    }
}
