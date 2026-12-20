//! Versioned schema migrations.
//!
//! MongoDB is schemaless, but a backfill (a new field, a normalised domain, a
//! renamed enum value) still has to run exactly once. The contract is:
//!
//! - one file per change in `migrations/`, named `NNNN_slug.json` (`0001_…`);
//! - every applied file is recorded in the `schema_migrations` collection;
//! - files already recorded are skipped, so running on every boot is safe.
//!
//! Statements are declarative on purpose (no JavaScript): `mongod` has not
//! accepted server-side JS since 4.2, so the driver executes the steps.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::options::UpdateModifications;
use mongodb::{Collection, Database};

use crate::error::AppError;

/// Collection that records which files have run.
pub const MIGRATIONS_COLLECTION: &str = "schema_migrations";

/// Environment variable that overrides the location of the scripts.
pub const ENV_MIGRATIONS_DIR: &str = "CRM_MIGRATIONS_DIR";

/// Directory name, resolved relative to the crate or the working directory.
pub const DEFAULT_MIGRATIONS_DIR: &str = "migrations";

/// One migration file, parsed and validated.
#[derive(Debug, Clone)]
pub struct Migration {
    /// Numeric prefix (`0001_backfill_domains.json` -> `1`).
    pub version: u32,
    /// Slug after the prefix (`backfill_domains`).
    pub name: String,
    /// File name without extension; also the `_id` in `schema_migrations`.
    pub id: String,
    /// Optional free text, copied into `schema_migrations` for humans.
    pub description: Option<String>,
    /// Statements, applied in order.
    pub steps: Vec<MigrationStep>,
}

/// A single write, scoped to one collection.
#[derive(Debug, Clone)]
pub struct MigrationStep {
    pub collection: String,
    pub filter: Document,
    pub update: UpdateKind,
}

/// `update` (operator document) or `pipeline` (aggregation stages).
#[derive(Debug, Clone)]
pub enum UpdateKind {
    Document(Document),
    Pipeline(Vec<Document>),
}

/// Outcome of one `apply_pending_migrations` pass.
#[derive(Debug, Clone, Default)]
pub struct MigrationReport {
    /// Ids applied during this pass, in order.
    pub applied: Vec<String>,
    /// Ids that were already recorded and got skipped.
    pub skipped: Vec<String>,
}

impl MigrationReport {
    /// True when the pass found nothing to do.
    pub fn is_noop(&self) -> bool {
        self.applied.is_empty()
    }
}

/// Directory holding the scripts: `CRM_MIGRATIONS_DIR`, the crate's
/// `migrations/` when it exists, or `./migrations` in the container.
pub fn default_migrations_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(ENV_MIGRATIONS_DIR) {
        return PathBuf::from(dir);
    }

    let from_manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_MIGRATIONS_DIR);
    if from_manifest.is_dir() {
        from_manifest
    } else {
        PathBuf::from(DEFAULT_MIGRATIONS_DIR)
    }
}

/// Reads and validates every `NNNN_slug.json` in `dir`, sorted by version.
///
/// A missing directory is not fatal (a container may ship without backfills);
/// a malformed file is: shipping a migration that silently does not run is
/// worse than failing startup.
pub fn load_migrations(dir: &Path) -> Result<Vec<Migration>, AppError> {
    if !dir.exists() {
        tracing::warn!(
            dir = %dir.display(),
            "no existe el directorio de migraciones; no hay scripts que aplicar"
        );
        return Ok(Vec::new());
    }

    let entries = std::fs::read_dir(dir).map_err(|err| {
        AppError::internal(format!(
            "no se pudo leer el directorio de migraciones `{}`: {err}",
            dir.display()
        ))
    })?;

    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            AppError::internal(format!(
                "no se pudo leer una entrada de `{}`: {err}",
                dir.display()
            ))
        })?;
        paths.push(entry.path());
    }
    paths.sort();

    let mut migrations = Vec::new();
    for path in paths {
        if let Some(migration) = parse_migration(&path)? {
            migrations.push(migration);
        }
    }

    migrations.sort_by_key(|migration| migration.version);
    for pair in migrations.windows(2) {
        if pair[0].version == pair[1].version {
            return Err(AppError::internal(format!(
                "dos scripts comparten el número de versión {}: `{}` y `{}`",
                pair[0].version, pair[0].id, pair[1].id
            )));
        }
    }

    Ok(migrations)
}

/// Applies every file not yet recorded in `schema_migrations`.
///
/// Steps run outside a transaction (a standalone `mongod` has no replica set),
/// so `schema_migrations` is written only after all the steps of a file
/// succeeded: a failure leaves the file pending and it is retried next boot.
pub async fn apply_pending_migrations(
    db: &Database,
    dir: &Path,
) -> Result<MigrationReport, AppError> {
    let migrations = load_migrations(dir)?;
    if migrations.is_empty() {
        return Ok(MigrationReport::default());
    }

    let already_applied = applied_ids(db).await?;
    let mut report = MigrationReport::default();

    for migration in migrations {
        if already_applied.contains(&migration.id) {
            report.skipped.push(migration.id);
            continue;
        }

        for step in &migration.steps {
            apply_step(db, step).await.map_err(|err| {
                AppError::internal(format!(
                    "la migración `{}` falló en `{}`: {}",
                    migration.id, step.collection, err.message
                ))
            })?;
        }

        record_applied(db, &migration).await?;
        tracing::info!(
            migration = %migration.id,
            steps = migration.steps.len(),
            "migración aplicada"
        );
        report.applied.push(migration.id);
    }

    Ok(report)
}

/// Documents already recorded, oldest version first.
pub async fn applied_migrations(db: &Database) -> Result<Vec<Document>, AppError> {
    let collection: Collection<Document> = db.collection(MIGRATIONS_COLLECTION);
    let mut cursor = collection.find(doc! {}).await.map_err(|err| {
        AppError::internal(format!("no se pudo leer `{MIGRATIONS_COLLECTION}`: {err}"))
    })?;

    let mut docs = Vec::new();
    while cursor.advance().await.map_err(|err| {
        AppError::internal(format!(
            "no se pudo recorrer `{MIGRATIONS_COLLECTION}`: {err}"
        ))
    })? {
        docs.push(cursor.deserialize_current().map_err(|err| {
            AppError::internal(format!(
                "documento inválido en `{MIGRATIONS_COLLECTION}`: {err}"
            ))
        })?);
    }

    docs.sort_by_key(|document| document.get_i64("version").unwrap_or_default());
    Ok(docs)
}

async fn applied_ids(db: &Database) -> Result<BTreeSet<String>, AppError> {
    Ok(applied_migrations(db)
        .await?
        .iter()
        .filter_map(|document| document.get_str("_id").ok().map(str::to_owned))
        .collect())
}

async fn apply_step(db: &Database, step: &MigrationStep) -> Result<(), AppError> {
    let collection: Collection<Document> = db.collection(&step.collection);
    let update = match &step.update {
        UpdateKind::Document(document) => UpdateModifications::Document(document.clone()),
        UpdateKind::Pipeline(stages) => UpdateModifications::Pipeline(stages.clone()),
    };

    collection
        .update_many(step.filter.clone(), update)
        .await
        .map(|_| ())
        .map_err(|err| AppError::internal(format!("update_many falló: {err}")))
}

async fn record_applied(db: &Database, migration: &Migration) -> Result<(), AppError> {
    let collection: Collection<Document> = db.collection(MIGRATIONS_COLLECTION);
    let description = match &migration.description {
        Some(text) => Bson::String(text.clone()),
        None => Bson::Null,
    };

    let document = doc! {
        "_id": migration.id.as_str(),
        "version": i64::from(migration.version),
        "name": migration.name.as_str(),
        "description": description,
        "steps": migration.steps.len() as i64,
        "applied_at": DateTime::now(),
    };

    collection
        .insert_one(document)
        .await
        .map(|_| ())
        .map_err(|err| {
            AppError::internal(format!(
                "no se pudo registrar la migración `{}`: {err}",
                migration.id
            ))
        })
}

/// Parses one file. `Ok(None)` for entries that are not migrations (`README.md`).
fn parse_migration(path: &Path) -> Result<Option<Migration>, AppError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();

    let Some(stem) = file_name.strip_suffix(".json") else {
        return Ok(None);
    };

    let (version, name) = parse_stem(stem).ok_or_else(|| {
        AppError::internal(format!(
            "el script de migración `{file_name}` no sigue el patrón `NNNN_slug.json` \
             (cuatro dígitos, guion bajo y minúsculas)"
        ))
    })?;

    let raw = std::fs::read_to_string(path)
        .map_err(|err| AppError::internal(format!("no se pudo leer `{file_name}`: {err}")))?;

    let document: Document = serde_json::from_str(&raw).map_err(|err| {
        AppError::internal(format!("`{file_name}` no es JSON BSON válido: {err}"))
    })?;

    let description = document.get_str("description").ok().map(str::to_owned);

    let raw_steps = document
        .get_array("steps")
        .map_err(|_| AppError::internal(format!("`{file_name}` debe declarar un array `steps`")))?;

    if raw_steps.is_empty() {
        return Err(AppError::internal(format!(
            "`{file_name}` no declara ningún paso"
        )));
    }

    let mut steps = Vec::with_capacity(raw_steps.len());
    for (position, value) in raw_steps.iter().enumerate() {
        steps.push(parse_step(value, &file_name, position)?);
    }

    Ok(Some(Migration {
        version,
        name,
        id: stem.to_owned(),
        description,
        steps,
    }))
}

fn parse_step(value: &Bson, file_name: &str, position: usize) -> Result<MigrationStep, AppError> {
    let document = value.as_document().ok_or_else(|| {
        AppError::internal(format!(
            "`{file_name}` paso {position}: cada paso debe ser un documento"
        ))
    })?;

    let collection = document.get_str("collection").map_err(|_| {
        AppError::internal(format!("`{file_name}` paso {position}: falta `collection`"))
    })?;

    let filter = match document.get("filter") {
        None => Document::new(),
        Some(Bson::Document(filter)) => filter.clone(),
        Some(_) => {
            return Err(AppError::internal(format!(
                "`{file_name}` paso {position}: `filter` debe ser un documento"
            )));
        }
    };

    let update = match (document.get("update"), document.get("pipeline")) {
        (Some(Bson::Document(update)), None) => UpdateKind::Document(update.clone()),
        (None, Some(Bson::Array(stages))) => {
            let mut documents = Vec::with_capacity(stages.len());
            for stage in stages {
                documents.push(stage.as_document().cloned().ok_or_else(|| {
                    AppError::internal(format!(
                        "`{file_name}` paso {position}: cada etapa del pipeline debe ser un documento"
                    ))
                })?);
            }
            UpdateKind::Pipeline(documents)
        }
        _ => {
            return Err(AppError::internal(format!(
                "`{file_name}` paso {position}: declara exactamente uno de `update` (documento) \
                 o `pipeline` (array de etapas)"
            )));
        }
    };

    Ok(MigrationStep {
        collection: collection.to_owned(),
        filter,
        update,
    })
}

/// `0001_backfill_domains` -> `(1, "backfill_domains")`.
fn parse_stem(stem: &str) -> Option<(u32, String)> {
    let (prefix, slug) = stem.split_once('_')?;
    if prefix.len() != 4 || !prefix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if slug.is_empty()
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }

    Some((prefix.parse().ok()?, slug.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_file_naming_convention() {
        assert_eq!(
            parse_stem("0001_backfill"),
            Some((1, "backfill".to_owned()))
        );
        assert_eq!(
            parse_stem("0042_normalize_domain_v2"),
            Some((42, "normalize_domain_v2".to_owned()))
        );
    }

    #[test]
    fn rejects_names_that_would_sort_wrong_or_read_badly() {
        assert_eq!(parse_stem("1_backfill"), None);
        assert_eq!(parse_stem("0001"), None);
        assert_eq!(parse_stem("0001_Backfill"), None);
        assert_eq!(parse_stem("0001_back-fill"), None);
        assert_eq!(parse_stem("abcd_backfill"), None);
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let dir = std::env::temp_dir().join("crm-migrations-does-not-exist-0000");
        assert!(load_migrations(&dir).expect("no debe fallar").is_empty());
    }

    #[test]
    fn malformed_file_fails_loudly() {
        let dir = std::env::temp_dir().join(format!("crm-migrations-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("crear directorio temporal");
        std::fs::write(dir.join("README.md"), "no es un script").expect("escribir README");
        std::fs::write(dir.join("0001_sin_steps.json"), "{\"description\":\"x\"}")
            .expect("escribir script inválido");

        let err = load_migrations(&dir).expect_err("debe fallar");
        assert!(
            err.message.contains("0001_sin_steps.json"),
            "{}",
            err.message
        );

        std::fs::remove_dir_all(&dir).expect("limpiar directorio temporal");
    }
}
