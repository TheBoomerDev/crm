//! Persistencia de `import_jobs` (docs/IMPORTACION.md §2).
//!
//! El job se inserta **antes** de escribir el primer registro, para que un
//! proceso que muere a mitad deje un `running` visible en vez de un import
//! fantasma. Al terminar se reemplaza el documento completo con los contadores,
//! issues e ids creados: no hay actualizaciones parciales que puedan quedar a
//! medias.
//!
//! No se crea índice nuevo: el único acceso por id usa `_id` y el aviso de
//! «importación reciente» ordena por `started_at` sobre una colección pequeña
//! (un documento por ejecución).

use mongodb::Collection;
use mongodb::Database;
use mongodb::bson::{DateTime, doc};

use crate::error::AppError;

use super::model::{COLLECTION, ImportJob, JobStatus};

/// Repositorio de informes de importación.
#[derive(Debug, Clone)]
pub struct JobRepo {
    collection: Collection<ImportJob>,
}

impl JobRepo {
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    pub fn collection(&self) -> &Collection<ImportJob> {
        &self.collection
    }

    /// Inserta el job en estado `running`.
    pub async fn insert(&self, job: &ImportJob) -> Result<(), AppError> {
        self.collection
            .insert_one(job)
            .await
            .map(|_| ())
            .map_err(|err| database_error("crear el job de importación", &err))
    }

    /// Job por `_id`; `None` si no existe.
    pub async fn get(&self, id: &str) -> Result<Option<ImportJob>, AppError> {
        self.collection
            .find_one(doc! { "_id": id })
            .await
            .map_err(|err| database_error("leer el job de importación", &err))
    }

    /// Último job de una fuente, para el aviso de reimportación reciente.
    pub async fn latest(&self, source: &str) -> Result<Option<ImportJob>, AppError> {
        self.collection
            .find_one(doc! { "source": source })
            .sort(doc! { "started_at": -1 })
            .await
            .map_err(|err| database_error("leer el último job de importación", &err))
    }

    /// `_id` de un job `running` de la misma fuente empezado después de `since`.
    ///
    /// Evita dos importaciones simultáneas sobre las mismas colecciones. Un
    /// `running` más viejo que el umbral se considera huérfano y no bloquea.
    pub async fn running_since(
        &self,
        source: &str,
        since: DateTime,
    ) -> Result<Option<String>, AppError> {
        let found = self
            .collection
            .find_one(doc! {
                "source": source,
                "status": JobStatus::Running.as_str(),
                "started_at": { "$gte": since },
            })
            .await
            .map_err(|err| database_error("comprobar importaciones en curso", &err))?;

        Ok(found.map(|job| job.id))
    }

    /// Cierra el job: reemplaza el documento entero con su estado final.
    pub async fn finish(&self, job: &ImportJob) -> Result<(), AppError> {
        let result = self
            .collection
            .replace_one(doc! { "_id": &job.id }, job)
            .await
            .map_err(|err| database_error("cerrar el job de importación", &err))?;

        if result.matched_count == 0 {
            return Err(AppError::internal(format!(
                "el job de importación {} desapareció antes de cerrarse",
                job.id
            )));
        }
        Ok(())
    }
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!("MongoDB: {operation}: {error}"))
}
