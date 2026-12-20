//! Fusión (merge) de dos empresas: `POST /api/companies/merge`.
//!
//! Fusionar es mover los hijos del perdedor al ganador y archivar el perdedor
//! con `merged_into` apuntando al ganador; nunca se borra nada. El orden importa:
//!
//! 1. se **mueven** `contacts`, `activities` y `deals` (solo si la colección
//!    existe: F4 todavía no crea actividades),
//! 2. se **reclama** la fusión con un `find_one_and_update` condicionado a
//!    `merged_into: null`, que es el punto de serialización: dos llamadas
//!    simultáneas no pueden archivar dos veces ni apuntar a ganadores distintos,
//! 3. se **absorben** los campos del perdedor (tags, líneas, notas, dominio si el
//!    ganador no tenía), ya con el perdedor archivado para que su dominio quede
//!    libre para el índice único parcial,
//! 4. se escribe el `event` `merged` (MODELO_DATOS §9).
//!
//! Todo es **idempotente**: repetir la llamada con el mismo par devuelve
//! `already_merged = true`, `moved` a cero y no toca el ganador. Un perdedor que
//! ya fue fusionado en **otra** empresa es un `409 conflict`: fusionarlo otra vez
//! dejaría su historia apuntando a dos sitios.

use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::options::ReturnDocument;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::AppError;

use super::dto::iso8601;
use super::model::{COLLECTION as COMPANIES, Company};
use super::repo::CompanyRepo;
use super::{bad_request, not_found};

/// Colección de personas (los `company_id` se reescriben al ganador).
pub const CONTACTS: &str = "contacts";

/// Colección de actividades (interacciones y acciones); vacía hasta F4.
pub const ACTIVITIES: &str = "activities";

/// Colección de oportunidades.
pub const DEALS: &str = "deals";

/// Colección append-only de auditoría.
pub const EVENTS: &str = "events";

/// Cuerpo de `POST /api/companies/merge`.
///
/// `deny_unknown_fields`: un typo como `winer_id` es un `400`, no un merge a
/// ciegas. `keep_notes` decide si las notas del perdedor se anexan a las del
/// ganador (por defecto sí: perder notas es irreversible).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCompanies {
    /// Empresa que sobrevive.
    pub winner_id: String,
    /// Empresa absorbida y archivada.
    pub loser_id: String,
    /// Anexar las notas del perdedor a las del ganador (por defecto `true`).
    #[serde(default)]
    pub keep_notes: Option<bool>,
}

/// Documentos reasignados al ganador, por colección.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeMoved {
    pub contacts: u64,
    pub activities: u64,
    pub deals: u64,
}

impl MergeMoved {
    /// Total de documentos reasignados.
    pub fn total(&self) -> u64 {
        self.contacts + self.activities + self.deals
    }
}

/// Resultado de aplicar un merge.
#[derive(Debug, Clone)]
pub struct MergeReport {
    /// Ganador ya actualizado (el mismo documento si la fusión ya estaba hecha).
    pub winner: Company,
    /// Perdedor archivado, con `merged_into` apuntando al ganador.
    pub loser: Company,
    /// Documentos reasignados en esta llamada.
    pub moved: MergeMoved,
    /// `true` cuando la fusión ya estaba aplicada y esta llamada fue un no-op.
    pub already_merged: bool,
}

/// Aplica el merge descrito por `input` atribuyéndolo a `actor`.
///
/// Errores: `400` si los ids están vacíos o son iguales, `404` si alguna de las
/// dos empresas no existe, `409` si el perdedor ya fue fusionado en otra.
pub async fn merge_companies(
    db: &Database,
    input: &MergeCompanies,
    actor: Option<&str>,
) -> Result<MergeReport, AppError> {
    let winner_id = input.winner_id.trim();
    let loser_id = input.loser_id.trim();

    if winner_id.is_empty() || loser_id.is_empty() {
        return Err(bad_request(
            "validation_failed",
            "winner_id y loser_id son obligatorios",
        ));
    }
    if winner_id == loser_id {
        return Err(bad_request(
            "validation_failed",
            "una empresa no puede fusionarse consigo misma",
        ));
    }

    let repo = CompanyRepo::new(db);
    let winner = repo
        .get(winner_id)
        .await?
        .ok_or_else(|| not_found(winner_id))?;
    let loser = repo
        .get_including_deleted(loser_id)
        .await?
        .ok_or_else(|| not_found(loser_id))?;

    // Ya fusionado: mismo ganador → idempotente; otro ganador → conflicto.
    if let Some(target) = loser.merged_into.as_deref() {
        if target == winner.id {
            return Ok(MergeReport {
                winner,
                loser,
                moved: MergeMoved::default(),
                already_merged: true,
            });
        }
        return Err(already_merged_conflict(loser_id, target, winner_id));
    }

    if winner.is_archived() {
        return Err(bad_request(
            "validation_failed",
            format!(
                "la empresa ganadora «{winner_id}» está archivada; restáurala antes de fusionar"
            ),
        ));
    }

    let now = DateTime::now();
    let existing = existing_collections(db).await?;
    let mut moved = MergeMoved::default();

    for (collection, slot) in [
        (CONTACTS, &mut moved.contacts),
        (ACTIVITIES, &mut moved.activities),
        (DEALS, &mut moved.deals),
    ] {
        if existing.iter().any(|name| name == collection) {
            *slot = move_children(db, collection, &winner.id, &loser.id, actor, now).await?;
        }
    }

    let Some(loser) = claim_merge(db, &winner.id, &loser.id, actor, now).await? else {
        // Otra llamada se nos adelantó entre la lectura y el claim.
        let current = repo
            .get_including_deleted(&loser.id)
            .await?
            .ok_or_else(|| not_found(&loser.id))?;

        if current.merged_into.as_deref() == Some(winner.id.as_str()) {
            return Ok(MergeReport {
                winner,
                loser: current,
                moved: MergeMoved::default(),
                already_merged: true,
            });
        }

        return Err(already_merged_conflict(
            &loser.id,
            current.merged_into.as_deref().unwrap_or_default(),
            &winner.id,
        ));
    };

    let keep_notes = input.keep_notes.unwrap_or(true);
    let winner = absorb(db, &winner, &loser, keep_notes, actor, now).await?;

    // Auditoría best-effort: si el `insert` falla, la fusión ya está hecha y el
    // cliente no debe ver un 500 que le incite a repetirla; se registra el fallo.
    if let Err(error) = record_event(db, &winner.id, &loser.id, moved, actor, now).await {
        tracing::warn!(
            winner_id = %winner.id,
            loser_id = %loser.id,
            error = %error,
            "el merge se aplicó pero no se pudo escribir el evento de auditoría"
        );
    }

    Ok(MergeReport {
        winner,
        loser,
        moved,
        already_merged: false,
    })
}

/// `409` uniforme para un perdedor ya fusionado en otra empresa.
fn already_merged_conflict(loser_id: &str, target: &str, winner_id: &str) -> AppError {
    AppError::conflict(format!(
        "la empresa «{loser_id}» ya fue fusionada en «{target}»; no se puede fusionar en \
         «{winner_id}»"
    ))
}

/// Nombres de las colecciones que existen en la base.
///
/// `update_many` sobre una colección inexistente no es fiable entre versiones:
/// preguntar primero mantiene el merge honesto sobre lo que movió.
async fn existing_collections(db: &Database) -> Result<Vec<String>, AppError> {
    db.list_collection_names().await.map_err(|err| {
        AppError::internal(format!("mongo: no se pudieron listar colecciones: {err}"))
    })
}

/// Reescribe `company_id` de los documentos del perdedor al ganador.
async fn move_children(
    db: &Database,
    collection: &'static str,
    winner_id: &str,
    loser_id: &str,
    actor: Option<&str>,
    now: DateTime,
) -> Result<u64, AppError> {
    let mut set = doc! { "company_id": winner_id, "updated_at": now };
    if let Some(actor) = actor {
        set.insert("updated_by", actor);
    }

    let result = db
        .collection::<Document>(collection)
        .update_many(doc! { "company_id": loser_id }, doc! { "$set": set })
        .await
        .map_err(|err| {
            AppError::internal(format!(
                "mongo: no se pudieron mover los documentos de `{collection}`: {err}"
            ))
        })?;

    Ok(result.modified_count)
}

/// Archiva el perdedor apuntando al ganador, solo si nadie lo hizo ya.
///
/// El filtro `merged_into: null` (que en Mongo también casa con el campo
/// ausente) es la barrera de idempotencia: la primera llamada gana.
async fn claim_merge(
    db: &Database,
    winner_id: &str,
    loser_id: &str,
    actor: Option<&str>,
    now: DateTime,
) -> Result<Option<Company>, AppError> {
    let mut set = doc! {
        "merged_into": winner_id,
        "deleted_at": now,
        "updated_at": now,
    };
    if let Some(actor) = actor {
        set.insert("updated_by", actor);
    }

    db.collection::<Company>(COMPANIES)
        .find_one_and_update(
            doc! { "_id": loser_id, "merged_into": Bson::Null },
            doc! { "$set": set },
        )
        .return_document(ReturnDocument::After)
        .await
        .map_err(|err| AppError::internal(format!("mongo: no se pudo archivar el perdedor: {err}")))
}

/// Absorbe en el ganador los campos del perdedor que el ganador no tenía.
///
/// Reglas: unión de `tags`, `business_line_ids` y `external_ids` (el ganador
/// gana en los ids externos), `owner_id` y `primary_business_line_id` solo si el
/// ganador no los tenía, notas anexadas cuando `keep_notes`, y el dominio del
/// perdedor solo si el ganador no tiene ninguno y nadie más lo ocupa.
async fn absorb(
    db: &Database,
    winner: &Company,
    loser: &Company,
    keep_notes: bool,
    actor: Option<&str>,
    now: DateTime,
) -> Result<Company, AppError> {
    let mut set = Document::new();

    let tags = union(&winner.tags, &loser.tags);
    if tags != winner.tags {
        set.insert("tags", tags);
    }

    let business_lines = union(&winner.business_line_ids, &loser.business_line_ids);
    if business_lines != winner.business_line_ids {
        set.insert("business_line_ids", business_lines.clone());
    }

    if winner.primary_business_line_id.is_none()
        && let Some(primary) = loser
            .primary_business_line_id
            .clone()
            .filter(|primary| business_lines.contains(primary))
    {
        set.insert("primary_business_line_id", primary);
    }

    if winner.owner_id.is_none()
        && let Some(owner) = &loser.owner_id
    {
        set.insert("owner_id", owner.clone());
    }

    let mut external_ids = loser.external_ids.clone();
    for (source, value) in &winner.external_ids {
        external_ids.insert(source.clone(), value.clone());
    }
    if external_ids != winner.external_ids {
        let mut document = Document::new();
        for (source, value) in external_ids {
            document.insert(source, value);
        }
        set.insert("external_ids", document);
    }

    if keep_notes {
        match merged_notes(winner.notes.as_deref(), loser.notes.as_deref()) {
            Some(notes) if Some(&notes) != winner.notes.as_ref() => {
                set.insert("notes", notes);
            }
            _ => {}
        }
    }

    // El perdedor ya está archivado, así que su dominio quedó libre; se adopta
    // solo si el ganador no tiene y ninguna otra empresa activa lo ocupa.
    if winner.domain.is_none()
        && let Some(domain) = &loser.domain
        && CompanyRepo::new(db).find_by_domain(domain).await?.is_none()
    {
        set.insert("domain", domain.clone());
    }

    if set.is_empty() {
        return Ok(winner.clone());
    }

    set.insert("updated_at", now);
    if let Some(actor) = actor {
        set.insert("updated_by", actor);
    }

    CompanyRepo::new(db)
        .update(&winner.id, doc! { "$set": set })
        .await?
        .ok_or_else(|| not_found(&winner.id))
}

/// Une dos listas conservando el orden del ganador y sin duplicados.
fn union(winner: &[String], loser: &[String]) -> Vec<String> {
    let mut merged = winner.to_vec();
    for value in loser {
        if !merged.contains(value) {
            merged.push(value.clone());
        }
    }
    merged
}

/// Anexa las notas del perdedor a las del ganador sin duplicarlas.
///
/// Si las notas del perdedor ya están contenidas (merge repetido o notas
/// idénticas) devuelve `None` para no reescribir el campo.
fn merged_notes(winner: Option<&str>, loser: Option<&str>) -> Option<String> {
    let loser = loser.map(str::trim).filter(|notes| !notes.is_empty())?;
    match winner.map(str::trim).filter(|notes| !notes.is_empty()) {
        None => Some(loser.to_owned()),
        Some(winner) if winner.contains(loser) => None,
        Some(winner) => Some(format!("{winner}\n\n{loser}")),
    }
}

/// Escribe el `event` `merged` de auditoría sobre el ganador.
async fn record_event(
    db: &Database,
    winner_id: &str,
    loser_id: &str,
    moved: MergeMoved,
    actor: Option<&str>,
    now: DateTime,
) -> Result<(), AppError> {
    let event = doc! {
        "_id": Uuid::now_v7().to_string(),
        "entity_type": "company",
        "entity_id": winner_id,
        "action": "merged",
        "from": loser_id,
        "to": winner_id,
        "actor_id": actor.map(|id| Bson::String(id.to_owned())).unwrap_or(Bson::Null),
        "actor_kind": "user",
        "meta": {
            "loser_id": loser_id,
            "contacts": i64::try_from(moved.contacts).unwrap_or(i64::MAX),
            "activities": i64::try_from(moved.activities).unwrap_or(i64::MAX),
            "deals": i64::try_from(moved.deals).unwrap_or(i64::MAX),
        },
        "at": now,
    };

    db.collection::<Document>(EVENTS)
        .insert_one(event)
        .await
        .map(|_| ())
        .map_err(|err| AppError::internal(format!("mongo: no se pudo escribir el evento: {err}")))
}

/// `at` de un evento en ISO-8601, para la timeline.
pub fn event_at(event: &Document) -> Option<String> {
    event.get_datetime("at").ok().map(|at| iso8601(*at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_keeps_the_winner_order_and_drops_duplicates() {
        let winner = vec!["inbound".to_owned(), "feria".to_owned()];
        let loser = vec!["feria".to_owned(), "partner".to_owned()];

        assert_eq!(
            union(&winner, &loser),
            vec![
                "inbound".to_owned(),
                "feria".to_owned(),
                "partner".to_owned()
            ]
        );
    }

    #[test]
    fn notes_are_appended_once() {
        assert_eq!(
            merged_notes(Some("del ganador"), Some("  del perdedor ")),
            Some("del ganador\n\ndel perdedor".to_owned())
        );
        assert_eq!(
            merged_notes(None, Some("solo perdedor")),
            Some("solo perdedor".to_owned())
        );
        assert_eq!(
            merged_notes(Some("ya contiene: del perdedor"), Some("del perdedor")),
            None,
            "un merge repetido no duplica las notas"
        );
        assert_eq!(merged_notes(Some("x"), Some("   ")), None);
        assert_eq!(merged_notes(Some("x"), None), None);
    }

    #[test]
    fn moved_totals_add_every_collection() {
        let moved = MergeMoved {
            contacts: 2,
            activities: 3,
            deals: 1,
        };
        assert_eq!(moved.total(), 6);
    }

    #[test]
    fn merge_input_rejects_unknown_fields() {
        let error = serde_json::from_str::<MergeCompanies>(
            r#"{"winner_id":"a","loser_id":"b","winer_id":"c"}"#,
        )
        .expect_err("campo desconocido");
        assert!(error.to_string().contains("unknown field"));
    }
}
