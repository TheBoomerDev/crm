//! Servicio de `business_lines`: las reglas de negocio encima del repositorio.
//!
//! Aquí se normaliza, se valida, se resuelve el slug único, se fija la autoría y
//! se aplica la regla que más duele: **una línea en uso no se borra**. Las rutas
//! HTTP y cualquier otro consumidor llaman a este servicio, así que ninguno puede
//! saltarse una regla.

use futures_util::TryStreamExt;
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::{Collection, Database};
use serde::Serialize;
use uuid::Uuid;

use crate::error::AppError;

use super::bad_request;
use super::dto::{BusinessLineView, CreateBusinessLine, UpdateBusinessLine};
use super::model::BusinessLine;
use super::normalize;
use super::repo::BusinessLineRepo;
use super::{name_conflict, not_found, slug_conflict};

/// Colección de empresas: el borrado de una línea consulta quién la usa.
const COMPANIES: &str = "companies";

/// Color neutro cuando el cliente no elige uno.
///
/// El catálogo siempre pinta un color; guardar `null` obligaría a cada consumidor
/// a inventarse uno. Es un gris de la paleta, no un dato de ejemplo.
pub const DEFAULT_COLOR: &str = "#64748b";

/// Referencia mínima a una empresa que bloquea el borrado de una línea.
///
/// Lleva el nombre además del `_id`: el `422` lo lee una persona, y con solo el
/// id tendría que abrir dos fichas para entender qué pasa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompanyReference {
    pub id: String,
    pub name: String,
}

/// Servicio del agregado `business_lines`.
#[derive(Debug, Clone)]
pub struct BusinessLineService {
    repo: BusinessLineRepo,
    companies: Collection<Document>,
}

impl BusinessLineService {
    /// Servicio sobre una base de datos (atajo para rutas, CLI y semillas).
    pub fn from_db(db: &Database) -> Self {
        Self {
            repo: BusinessLineRepo::new(db),
            companies: db.collection(COMPANIES),
        }
    }

    /// Servicio sobre un repositorio ya construido.
    pub fn new(repo: BusinessLineRepo, companies: Collection<Document>) -> Self {
        Self { repo, companies }
    }

    /// Repositorio subyacente, para consultas puntuales de otros agregados.
    pub fn repo(&self) -> &BusinessLineRepo {
        &self.repo
    }

    /// Catálogo ordenado por `position` y `name`.
    pub async fn list(&self, include_archived: bool) -> Result<Vec<BusinessLineView>, AppError> {
        Ok(self
            .repo
            .list(include_archived)
            .await?
            .iter()
            .map(BusinessLineView::from_line)
            .collect())
    }

    /// Crea una línea: normaliza, deriva el slug, comprueba unicidad y autoría.
    pub async fn create(
        &self,
        input: CreateBusinessLine,
        actor: &str,
    ) -> Result<BusinessLine, AppError> {
        let now = DateTime::now();
        let name = normalize::name(&input.name)?;
        let slug = resolve_slug(input.slug.as_deref(), &name)?;
        let color = match input.color.as_deref() {
            Some(raw) => normalize::color(raw)?,
            None => DEFAULT_COLOR.to_owned(),
        };
        let description = match input.description.as_deref() {
            Some(raw) => normalize::description(raw)?,
            None => None,
        };
        let position = match input.position {
            Some(value) => normalize::position(value)?,
            None => self.repo.next_position().await?,
        };

        if let Some(existing) = self.repo.find_by_slug(&slug).await? {
            return Err(slug_conflict(&slug, &existing.id));
        }
        if let Some(existing) = self.repo.find_by_name(&name).await? {
            return Err(name_conflict(&name, &existing.id));
        }

        let line = BusinessLine {
            id: new_id(),
            name,
            slug,
            color,
            position,
            description,
            active: input.active.unwrap_or(true),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        match self.repo.insert(&line).await {
            Ok(()) => Ok(line),
            // Carrera con otra creación: el índice único decide y el mensaje
            // debe seguir nombrando a quien ya tiene el slug.
            Err(error) if error.code == "conflict" => {
                if let Some(existing) = self.repo.find_by_slug(&line.slug).await? {
                    return Err(slug_conflict(&line.slug, &existing.id));
                }
                if let Some(existing) = self.repo.find_by_name(&line.name).await? {
                    return Err(name_conflict(&line.name, &existing.id));
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Aplica un PATCH parcial: normaliza lo que llega, conserva lo que no.
    pub async fn update(
        &self,
        id: &str,
        patch: UpdateBusinessLine,
        actor: &str,
    ) -> Result<BusinessLine, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.repo.get(id).await?.ok_or_else(|| not_found(id))?;
        let now = DateTime::now();
        let mut set = Document::new();

        let name = match &patch.name {
            Some(raw) => Some(normalize::name(raw)?),
            None => None,
        };

        if let Some(name) = &name {
            if *name != current.name
                && let Some(existing) = self.repo.find_by_name(name).await?
                && existing.id != current.id
            {
                return Err(name_conflict(name, &existing.id));
            }
            set.insert("name", name.clone());
        }

        if let Some(raw) = &patch.slug {
            // Renormalizar el propio slug (`Rutas` → `rutas`) no puede chocar
            // consigo mismo.
            let slug = resolve_slug(Some(raw), &current.name)?;
            if slug != current.slug
                && let Some(existing) = self.repo.find_by_slug(&slug).await?
                && existing.id != current.id
            {
                return Err(slug_conflict(&slug, &existing.id));
            }
            set.insert("slug", slug);
        }

        if let Some(raw) = &patch.color {
            set.insert("color", normalize::color(raw)?);
        }

        if let Some(value) = patch.position {
            set.insert("position", normalize::position(value)?);
        }

        if let Some(active) = patch.active {
            set.insert("active", active);
        }

        if let Some(value) = &patch.description {
            let description = match value.as_deref() {
                Some(raw) => normalize::description(raw)?,
                None => None,
            };
            set.insert(
                "description",
                description.map(Bson::String).unwrap_or(Bson::Null),
            );
        }

        set.insert("updated_at", now);
        if let Some(actor) = actor_id(actor) {
            set.insert("updated_by", actor);
        }

        self.repo
            .update(id, doc! { "$set": set })
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Archiva una línea que nadie referencia.
    ///
    /// Si alguna empresa la usa en `business_line_ids` (o como línea principal)
    /// devuelve `422 rule_violation` con `details.in_use`. **No se reescriben las
    /// referencias**: borrar la línea dejaría a esas empresas apuntando a un id
    /// inexistente, así que se informa y se niega. La alternativa correcta es
    /// desactivarla (`active: false`) o reasignar antes las empresas.
    pub async fn archive(&self, id: &str, actor: &str) -> Result<BusinessLine, AppError> {
        let current = self.repo.get(id).await?.ok_or_else(|| not_found(id))?;
        let in_use = self.companies_using(&current.id).await?;

        if !in_use.is_empty() {
            let message = format!(
                "la línea de negocio «{}» está en uso por {} empresas; desactívala o \
                 reasígnalas antes de borrarla",
                current.name,
                in_use.len()
            );
            return Err(AppError::unprocessable(message)
                .with_details(serde_json::json!({ "in_use": in_use })));
        }

        self.repo
            .soft_delete(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Restaura una línea archivada.
    ///
    /// Si mientras estaba archivada otra línea tomó su slug, restaurar daría un
    /// `409` del índice único: se detecta antes y el mensaje lleva el `_id` de la
    /// que lo tiene.
    pub async fn restore(&self, id: &str, actor: &str) -> Result<BusinessLine, AppError> {
        let archived = self
            .repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))?;

        if archived.deleted_at.is_none() {
            return Err(not_found(id));
        }

        if let Some(existing) = self.repo.find_by_slug(&archived.slug).await?
            && existing.id != archived.id
        {
            return Err(slug_conflict(&archived.slug, &existing.id));
        }

        self.repo
            .restore(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Línea viva por `_id`; `404` si no existe o está archivada.
    pub async fn get(&self, id: &str) -> Result<BusinessLine, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Empresas que referencian la línea, vivas o archivadas.
    ///
    /// Se incluyen las archivadas a propósito: una empresa archivada sigue
    /// apuntando a la línea y restaurarla con un id huérfano rompería su ficha.
    async fn companies_using(
        &self,
        business_line_id: &str,
    ) -> Result<Vec<CompanyReference>, AppError> {
        let filter = doc! {
            "$or": [
                { "business_line_ids": business_line_id },
                { "primary_business_line_id": business_line_id },
            ],
        };

        let documents: Vec<Document> = self
            .companies
            .find(filter)
            .projection(doc! { "_id": 1_i32, "name": 1_i32 })
            .sort(doc! { "name": 1_i32 })
            .await
            .map_err(|err| {
                AppError::internal(format!(
                    "mongo: no se pudo comprobar el uso de la línea en «{COMPANIES}»: {err}"
                ))
            })?
            .try_collect()
            .await
            .map_err(|err| {
                AppError::internal(format!(
                    "mongo: no se pudo comprobar el uso de la línea en «{COMPANIES}»: {err}"
                ))
            })?;

        Ok(documents
            .into_iter()
            .filter_map(|document| {
                let id = document.get_str("_id").ok()?.to_owned();
                let name = document
                    .get_str("name")
                    .map(str::to_owned)
                    .unwrap_or_else(|_| id.clone());
                Some(CompanyReference { id, name })
            })
            .collect())
    }
}

/// Slug efectivo: el explícito normalizado o el derivado del nombre.
fn resolve_slug(raw: Option<&str>, name: &str) -> Result<String, AppError> {
    if let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        return normalize::slug(raw).ok_or_else(|| {
            bad_request(
                "validation_failed",
                format!("slug inválido: «{raw}» no contiene letras ni dígitos"),
            )
        });
    }

    normalize::slug(name).ok_or_else(|| {
        bad_request(
            "validation_failed",
            format!("el nombre «{name}» no produce un slug válido; envía un slug explícito"),
        )
    })
}

/// UUIDv7 generado en la aplicación (ordenable por tiempo).
fn new_id() -> String {
    Uuid::now_v7().to_string()
}

/// Autoría: `None` cuando no hay usuario (semillas y jobs de sistema).
fn actor_id(actor: &str) -> Option<String> {
    let actor = actor.trim();
    if actor.is_empty() {
        None
    } else {
        Some(actor.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_derived_from_the_name_when_missing() {
        assert_eq!(
            resolve_slug(None, "Consultoría TI").expect("slug derivado"),
            "consultoria-ti"
        );
        assert_eq!(
            resolve_slug(Some("  "), "Software").expect("slug derivado"),
            "software"
        );
    }

    #[test]
    fn explicit_slug_is_normalized_too() {
        assert_eq!(
            resolve_slug(Some("Rutas y Optimización"), "Otro nombre").expect("slug explícito"),
            "rutas-y-optimizacion"
        );
    }

    #[test]
    fn a_name_without_alphanumerics_needs_an_explicit_slug() {
        assert_eq!(
            resolve_slug(None, "###").expect_err("sin slug").code,
            "validation_failed"
        );
        assert_eq!(
            resolve_slug(Some("###"), "Software")
                .expect_err("slug vacío")
                .code,
            "validation_failed"
        );
    }

    #[test]
    fn default_color_is_a_valid_hex() {
        assert_eq!(
            normalize::color(DEFAULT_COLOR).expect("válido"),
            DEFAULT_COLOR
        );
    }

    #[test]
    fn slug_resolution_is_idempotent() {
        let once = resolve_slug(None, "Consultoría TI").expect("slug");
        assert_eq!(
            resolve_slug(Some(&once), "Consultoría TI").expect("slug"),
            once
        );
    }
}
