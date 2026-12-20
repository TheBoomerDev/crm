//! Import jobs (`import_jobs`, docs/IMPORTACION.md §2).
//!
//! Una importación **no es un botón mágico**: cada ejecución deja un documento
//! con contadores, errores por fila y los ids creados. Ese documento es lo que
//! permite responder después «¿qué entró, qué se saltó y de dónde vino?» sin
//! mirar logs.
//!
//! Reglas del documento:
//!
//! 1. **Nunca guarda secretos.** Del origen se guarda el host (`base_url`), no
//!    el token: un job es exportable a un issue sin filtrar credenciales.
//! 2. **Nunca borra.** Un job puede revertirse, pero revertir es marcar
//!    `deleted_at` en los registros creados, no eliminar documentos.
//! 3. **Sobrevive a sus errores.** Una fila mala no tumba el job: se anota en
//!    `issues` y se sigue, salvo error de autenticación o de esquema.

use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};

/// Colección de los informes de importación.
pub const COLLECTION: &str = "import_jobs";

/// Estados de un job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Escribiendo; si el proceso muere queda así y la UI lo marca huérfano.
    Running,
    /// Terminó, con o sin filas fallidas.
    Completed,
    /// No pudo empezar o se cortó por un error de origen.
    Failed,
}

impl JobStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// Política de conflicto cuando el registro ya existe (docs/IMPORTACION.md §2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    /// No toca nada; cuenta como `skipped`.
    #[default]
    Skip,
    /// Rellena solo los campos vacíos del registro existente.
    UpdateEmpty,
    /// Sobrescribe los campos importados (nunca notas locales ni autoría).
    Overwrite,
}

impl Policy {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "skip" => Some(Self::Skip),
            "update_empty" => Some(Self::UpdateEmpty),
            "overwrite" => Some(Self::Overwrite),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::UpdateEmpty => "update_empty",
            Self::Overwrite => "overwrite",
        }
    }
}

/// Contadores del job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportStats {
    pub created: u32,
    pub updated: u32,
    pub skipped: u32,
    pub failed: u32,
}

impl ImportStats {
    pub const fn total(&self) -> u32 {
        self.created + self.updated + self.skipped + self.failed
    }
}

/// Una fila que no entró, con el motivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportIssue {
    /// `company`, `contact` o `deal`.
    pub entity: String,
    /// Id en el sistema de origen, cuando se conoce.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    /// Código estable (`validation_failed`, `conflict`, `missing_company`…).
    pub code: String,
    /// Mensaje legible y sin secretos.
    pub message: String,
}

/// Informe de una importación, tal y como vive en `import_jobs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportJob {
    #[serde(rename = "_id")]
    pub id: String,
    /// `twenty`, `csv`, `hubspot`…
    pub source: String,
    pub status: JobStatus,
    /// `true` si no se escribió nada (previsualización).
    pub dry_run: bool,
    /// Entidades pedidas: `companies`, `contacts`, `deals`, `tasks`, `notes` o
    /// `timeline`.
    pub entities: Vec<String>,
    /// Política aplicada a los registros existentes.
    pub policy: Policy,
    pub stats: ImportStats,
    pub issues: Vec<ImportIssue>,
    /// Ids creados (para poder revertir el job).
    pub created_ids: Vec<String>,
    /// Host del origen; nunca incluye el token.
    pub base_url: String,
    /// Cuántas filas se pidieron como máximo por entidad (`None` = todas).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_per_entity: Option<u32>,
    /// `true` cuando el job tenía mapeo explícito de línea de negocio y por
    /// tanto procesó `deals`. Permite que `GET /api/imports/jobs/{id}` no
    /// reporte como bloqueada una entidad que sí se importó.
    #[serde(default)]
    pub deal_business_line_mapped: bool,
    pub started_at: DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime>,
    /// `_id` del usuario que lanzó el job.
    pub created_by: String,
    /// Error fatal, si lo hubo (el mensaje ya viene saneado).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
