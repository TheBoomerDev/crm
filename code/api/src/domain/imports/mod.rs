//! Importación desde otros CRM (docs/IMPORTACION.md).
//!
//! Este módulo es el **borde** del pipeline descrito en §2: lee la fuente,
//! normaliza con las reglas de `companies`/`contacts`, aplica la política de
//! conflicto y escribe un `import_job` con contadores y errores por fila.
//!
//! Reglas de diseño que se sostienen en todo el módulo:
//!
//! 1. **Ningún mapeo se inventa.** Si la fuente no trae un campo obligatorio del
//!    modelo (por ejemplo `deals.business_line_id`), la entidad se bloquea con
//!    un motivo explícito en vez de rellenarla con un valor plausible. `deals`
//!    solo se importa cuando el cuerpo trae `deal_business_lines` y/o
//!    `deal_business_line_default`; sin mapeo sigue bloqueada.
//! 2. **La previsualización no escribe.** `preview` recorre y matchea igual que
//!    `run`, pero no crea ni actualiza documentos ni jobs.
//! 3. **La reimportación es idempotente.** Se matchea por
//!    `external_ids.twenty`, después por dominio (empresas) o email (contactos),
//!    y la política por defecto es `skip`.
//! 4. **El job es durable.** Se inserta en `import_jobs` como `running` antes de
//!    la primera escritura y se cierra como `completed`/`failed` con sus
//!    contadores, issues e ids creados.
//! 5. **Nunca se guarda ni se loguea la credencial.** Del origen solo se
//!    persiste el host.

pub mod dto;
pub mod mapping;
pub mod model;
pub mod repo;
pub mod routes;
pub mod service;
pub mod twenty;

pub use dto::{
    BlockedEntity, Entity, EntityStatus, ImportReport, ImportRequest, JobSummary, StatusResponse,
    ValidatedRequest,
};
pub use mapping::{DEAL_BLOCK_CODE, DEAL_BLOCK_MESSAGE, SOURCE};
pub use routes::imports_routes;
pub use service::ImportService;
