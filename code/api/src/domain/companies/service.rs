//! Servicio de `companies`: las reglas de negocio encima del repositorio.
//!
//! Aquí se normaliza, se valida, se detecta el dominio duplicado (con el `_id`
//! existente en el mensaje) y se fija la autoría. Las rutas HTTP (F3-02) y la
//! importación llaman a este servicio, así que ninguna de las dos puede saltarse
//! una regla.

use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document};
use uuid::Uuid;

use crate::error::AppError;

use super::dto::{CompanyFilters, CompanySummary, CreateCompany, ListCompanies, UpdateCompany};
use super::model::Company;
use super::normalize;
use super::repo::{CompanyRepo, Page};
use super::{bad_request, domain_conflict, not_found};

/// Fuente que se guarda cuando el cliente no dice de dónde viene la empresa.
pub const DEFAULT_SOURCE: &str = "manual";

/// Servicio del agregado `companies`.
#[derive(Debug, Clone)]
pub struct CompanyService {
    repo: CompanyRepo,
}

impl CompanyService {
    /// Servicio sobre un repositorio ya construido.
    pub fn new(repo: CompanyRepo) -> Self {
        Self { repo }
    }

    /// Servicio sobre una base de datos (atajo para rutas, CLI e importación).
    pub fn from_db(db: &Database) -> Self {
        Self::new(CompanyRepo::new(db))
    }

    /// Repositorio subyacente, para consultas puntuales de otros agregados.
    pub fn repo(&self) -> &CompanyRepo {
        &self.repo
    }

    /// Crea una empresa: normaliza, valida y rechaza el dominio ya usado.
    pub async fn create(&self, input: CreateCompany, actor: &str) -> Result<Company, AppError> {
        let now = DateTime::now();
        let name = normalize::name(&input.name)?;
        let website = input.website.as_deref().and_then(normalize::text);

        // El dominio puede venir en `domain` o, si falta, deducirse de `website`.
        let declared = match input.domain.as_deref() {
            Some(raw) => normalize::domain(raw)?,
            None => None,
        };
        let domain = match declared {
            Some(domain) => Some(domain),
            None => match website.as_deref() {
                Some(url) => normalize::domain(url)?,
                None => None,
            },
        };

        let business_line_ids = normalize::ids(input.business_line_ids.unwrap_or_default());
        let primary_business_line_id = validate_primary(
            input.primary_business_line_id.as_deref(),
            &business_line_ids,
        )?;

        let company = Company {
            id: new_id(),
            name,
            legal_name: input.legal_name.as_deref().and_then(normalize::text),
            domain,
            website,
            industry: input.industry.as_deref().and_then(normalize::text),
            size: input.size.as_deref().and_then(normalize::text),
            country: input.country.as_deref().and_then(normalize::country),
            city: input.city.as_deref().and_then(normalize::text),
            address: input.address.as_deref().and_then(normalize::text),
            postal_code: input.postal_code.as_deref().and_then(normalize::text),
            phone: input.phone.as_deref().and_then(normalize::text),
            relationship: input.relationship.unwrap_or_default(),
            business_line_ids,
            primary_business_line_id,
            owner_id: input.owner_id.as_deref().and_then(normalize::text),
            source: input
                .source
                .as_deref()
                .and_then(normalize::text)
                .or_else(|| Some(DEFAULT_SOURCE.to_owned())),
            tags: normalize::tags(input.tags.unwrap_or_default())?,
            notes: match input.notes.as_deref() {
                Some(raw) => normalize::notes(raw)?,
                None => None,
            },
            external_ids: normalize::external_ids(input.external_ids.unwrap_or_default()),
            merged_into: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        if let Some(domain) = &company.domain
            && let Some(existing) = self.repo.find_by_domain(domain).await?
        {
            return Err(domain_conflict(domain, &existing.id));
        }

        match self.repo.insert(&company).await {
            Ok(()) => Ok(company),
            // Carrera con otra creación: el índice único decide y el mensaje
            // debe seguir llevando el id que ya lo tiene.
            Err(error) if error.code == "conflict" => {
                if let Some(domain) = company.domain.as_deref()
                    && let Some(existing) = self.repo.find_by_domain(domain).await?
                {
                    return Err(domain_conflict(domain, &existing.id));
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
        patch: UpdateCompany,
        actor: &str,
    ) -> Result<Company, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.repo.get(id).await?.ok_or_else(|| not_found(id))?;
        let now = DateTime::now();
        let mut set = Document::new();

        if let Some(raw) = &patch.name {
            set.insert("name", normalize::name(raw)?);
        }
        set_text(&mut set, "legal_name", &patch.legal_name);
        set_text(&mut set, "website", &patch.website);
        set_text(&mut set, "industry", &patch.industry);
        set_text(&mut set, "size", &patch.size);
        set_text(&mut set, "city", &patch.city);
        set_text(&mut set, "address", &patch.address);
        set_text(&mut set, "postal_code", &patch.postal_code);
        set_text(&mut set, "phone", &patch.phone);
        set_text(&mut set, "owner_id", &patch.owner_id);
        set_text(&mut set, "source", &patch.source);

        if let Some(value) = &patch.country {
            set.insert(
                "country",
                optional_string(value.as_deref().and_then(normalize::country)),
            );
        }

        if let Some(value) = &patch.notes {
            let notes = match value.as_deref() {
                Some(raw) => normalize::notes(raw)?,
                None => None,
            };
            set.insert("notes", optional_string(notes));
        }

        if let Some(value) = &patch.domain {
            let domain = match value.as_deref() {
                Some(raw) => normalize::domain(raw)?,
                None => None,
            };
            // Renormalizar `ACME.es/` a `acme.es` no puede chocar consigo mismo.
            if domain != current.domain
                && let Some(domain) = &domain
                && let Some(existing) = self.repo.find_by_domain(domain).await?
                && existing.id != current.id
            {
                return Err(domain_conflict(domain, &existing.id));
            }
            set.insert("domain", optional_string(domain));
        }

        if let Some(relationship) = patch.relationship {
            set.insert("relationship", relationship.as_str());
        }

        let business_line_ids = patch
            .business_line_ids
            .as_ref()
            .map(|raw| normalize::ids(raw.clone()));
        if let Some(ids) = &business_line_ids {
            set.insert("business_line_ids", ids.clone());
        }

        // El primary se valida contra las líneas efectivas (las del patch si
        // vienen, si no las guardadas) para no dejar una referencia colgando.
        let effective_ids = business_line_ids.unwrap_or_else(|| current.business_line_ids.clone());
        if let Some(value) = &patch.primary_business_line_id {
            let primary = validate_primary(value.as_deref(), &effective_ids)?;
            set.insert("primary_business_line_id", optional_string(primary));
        } else if patch.business_line_ids.is_some()
            && let Some(primary) = &current.primary_business_line_id
            && !effective_ids.is_empty()
            && !effective_ids.contains(primary)
        {
            return Err(bad_request(
                "validation_failed",
                format!(
                    "business_line_ids ya no contiene la línea principal «{primary}»; envía \
                     primary_business_line_id en la misma petición"
                ),
            ));
        }

        if let Some(raw) = &patch.tags {
            set.insert("tags", normalize::tags(raw.clone())?);
        }

        if let Some(raw) = &patch.external_ids {
            let mut external = Document::new();
            for (key, value) in normalize::external_ids(raw.clone()) {
                external.insert(key, value);
            }
            set.insert("external_ids", external);
        }

        set.insert("updated_at", now);
        if let Some(actor) = actor_id(actor) {
            set.insert("updated_by", actor);
        }

        self.repo
            .update(id, doc_set(set))
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Archiva (soft delete). `created_by` se conserva; `updated_by` pasa a ser
    /// quien archiva.
    pub async fn archive(&self, id: &str, actor: &str) -> Result<Company, AppError> {
        self.repo
            .soft_delete(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Restaura una empresa archivada.
    ///
    /// Si mientras estaba archivada otra empresa tomó su dominio, restaurar
    /// daría un 409 del índice único: se detecta antes y el mensaje lleva el id
    /// de la que lo tiene.
    pub async fn restore(&self, id: &str, actor: &str) -> Result<Company, AppError> {
        let archived = self
            .repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))?;

        if archived.deleted_at.is_none() {
            return Err(not_found(id));
        }

        if let Some(domain) = &archived.domain
            && let Some(existing) = self.repo.find_by_domain(domain).await?
            && existing.id != archived.id
        {
            return Err(domain_conflict(domain, &existing.id));
        }

        self.repo
            .restore(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Empresa activa por `_id`; `404` si no existe o está archivada.
    pub async fn get(&self, id: &str) -> Result<Company, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Empresa por `_id` aunque esté archivada (detalle de auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Company, AppError> {
        self.repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Busca por dominio normalizando la entrada.
    pub async fn find_by_domain(&self, raw_domain: &str) -> Result<Option<Company>, AppError> {
        match normalize::domain(raw_domain)? {
            Some(domain) => self.repo.find_by_domain(&domain).await,
            None => Ok(None),
        }
    }

    /// Listado con filtros, orden y cursor; devuelve filas de lista.
    pub async fn list(&self, query: &ListCompanies) -> Result<Page<CompanySummary>, AppError> {
        let page = self
            .repo
            .list(
                &query.filter,
                query.sort,
                query.cursor.as_ref(),
                query.limit,
            )
            .await?;

        Ok(Page {
            items: page
                .items
                .iter()
                .map(CompanySummary::from_company)
                .collect(),
            next_cursor: page.next_cursor,
            total: page.total,
        })
    }

    /// Atajo para las rutas: valida los filtros de la query y lista.
    pub async fn list_with_filters(
        &self,
        filters: CompanyFilters,
    ) -> Result<Page<CompanySummary>, AppError> {
        self.list(&filters.into_query()?).await
    }
}

/// UUIDv7 generado en la aplicación (ordenable por tiempo).
fn new_id() -> String {
    Uuid::now_v7().to_string()
}

/// Autoría: `None` cuando no hay usuario (jobs de sistema sin actor).
fn actor_id(actor: &str) -> Option<String> {
    let actor = actor.trim();
    if actor.is_empty() {
        None
    } else {
        Some(actor.to_owned())
    }
}

/// `Some(texto)` como Bson, o `Null` cuando el campo se limpia.
fn optional_string(value: Option<String>) -> Bson {
    value.map(Bson::String).unwrap_or(Bson::Null)
}

/// Aplica un campo anulable del PATCH al `$set` (`None` = no tocar).
fn set_text(set: &mut Document, key: &str, value: &Option<Option<String>>) {
    match value {
        None => {}
        Some(None) => {
            set.insert(key, Bson::Null);
        }
        Some(Some(raw)) => {
            set.insert(key, optional_string(normalize::text(raw)));
        }
    }
}

/// Envuelve el `$set` en la forma que espera el driver.
fn doc_set(set: Document) -> Document {
    mongodb::bson::doc! { "$set": set }
}

/// Valida que la línea principal esté entre las líneas declaradas (si hay).
fn validate_primary(
    raw: Option<&str>,
    business_line_ids: &[String],
) -> Result<Option<String>, AppError> {
    let Some(primary) = raw.and_then(normalize::text) else {
        return Ok(None);
    };

    if !business_line_ids.is_empty() && !business_line_ids.contains(&primary) {
        return Err(bad_request(
            "validation_failed",
            format!(
                "primary_business_line_id «{primary}» no está en business_line_ids; añádela a la \
                 lista o cambia la línea principal"
            ),
        ));
    }

    Ok(Some(primary))
}
