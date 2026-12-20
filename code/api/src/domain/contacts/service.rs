//! Servicio de `contacts`: las reglas de negocio encima del repositorio.
//!
//! Aquí se normaliza, se valida, se comprueba que la empresa existe, se detecta
//! el email duplicado (con el `_id` existente en el mensaje) y se fija la
//! autoría. Las rutas HTTP (F3B-02) y la importación llaman a este servicio, así
//! que ninguna de las dos puede saltarse una regla.

use std::collections::{HashMap, HashSet};

use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document, doc};
use uuid::Uuid;

use crate::domain::companies::not_found as company_not_found;
use crate::domain::companies::repo::{CompanyLabel, CompanyRepo};
use crate::error::AppError;

use super::dto::{
    ConsentInput, ContactFilters, ContactSummary, CreateContact, ListContacts, UpdateContact,
};
use super::model::{Consent, Contact, ContactStatus};
use super::normalize;
use super::repo::{ContactRepo, Page};
use super::{bad_request, email_conflict, not_found};

/// Fuente que se guarda cuando el cliente no dice de dónde viene el contacto.
pub const DEFAULT_SOURCE: &str = "manual";

/// Tope de empresas que se traducen a ids al buscar contactos por nombre de
/// empresa.
///
/// El `$in` viaja en la consulta de contactos, así que el tope evita que una
/// búsqueda de una letra («a») construya un filtro con miles de ids. 200 cubre
/// con holgura los resultados de un término real y mantiene la traducción
/// estable entre páginas (se ordena por `_id` y se corta siempre igual).
pub const COMPANY_SEARCH_LIMIT: u32 = 200;

/// Servicio del agregado `contacts`.
#[derive(Debug, Clone)]
pub struct ContactService {
    repo: ContactRepo,
    companies: CompanyRepo,
}

impl ContactService {
    /// Servicio sobre los repositorios ya construidos.
    pub fn new(repo: ContactRepo, companies: CompanyRepo) -> Self {
        Self { repo, companies }
    }

    /// Servicio sobre una base de datos (atajo para rutas, CLI e importación).
    pub fn from_db(db: &Database) -> Self {
        Self::new(ContactRepo::new(db), CompanyRepo::new(db))
    }

    /// Repositorio subyacente, para consultas puntuales de otros agregados.
    pub fn repo(&self) -> &ContactRepo {
        &self.repo
    }

    /// `409` de email duplicado con lo que la UI necesita para enlazar: el id
    /// del contacto que ya lo tiene, su empresa y el **nombre** de la empresa.
    ///
    /// El nombre se resuelve aquí (una consulta extra solo en el camino de
    /// error) porque la fila del contacto guarda `company_id`, no el nombre; sin
    /// él la UI solo podría pintar un UUID.
    async fn duplicate_email_error(&self, email: &str, existing: &Contact) -> AppError {
        let company_name = match existing.company_id.as_deref() {
            Some(id) => self
                .companies
                .get(id)
                .await
                .ok()
                .flatten()
                .map(|company| company.name),
            None => None,
        };
        email_conflict(
            email,
            &existing.id,
            existing.company_id.as_deref(),
            company_name.as_deref(),
        )
    }

    /// Crea un contacto: normaliza, valida, comprueba la empresa y el email.
    pub async fn create(&self, input: CreateContact, actor: &str) -> Result<Contact, AppError> {
        let now = DateTime::now();
        let first_name = normalize::person_name("first_name", &input.first_name)?;
        let last_name = normalize::person_name("last_name", &input.last_name)?;

        let email = normalize::email(input.email.as_deref().unwrap_or_default())?;
        let primary = email.as_ref().map(|email| email.normalized.clone());
        let emails_secondary = normalize::emails_secondary(
            input.emails_secondary.unwrap_or_default(),
            primary.as_deref(),
        )?;

        let company_id = self.ensure_company(input.company_id.as_deref()).await?;
        let (email_value, email_raw) = match email {
            Some(email) => (Some(email.normalized), email.raw),
            None => (None, None),
        };

        let contact = Contact {
            id: new_id(),
            full_name: normalize::full_name(&first_name, &last_name),
            first_name,
            last_name,
            email: email_value,
            email_raw,
            emails_secondary,
            phone: normalize_phone_field(input.phone.as_deref())?,
            mobile: normalize_phone_field(input.mobile.as_deref())?,
            job_title: input.job_title.as_deref().and_then(normalize::text),
            company_id,
            role_in_company: input.role_in_company,
            is_primary: input.is_primary.unwrap_or(false),
            linkedin: input.linkedin.as_deref().and_then(normalize::text),
            locale: input.locale.as_deref().and_then(normalize::locale),
            status: input.status.unwrap_or_default(),
            consent: build_consent(input.consent.as_ref(), now)?,
            tags: normalize::tags(input.tags.unwrap_or_default())?,
            notes: match input.notes.as_deref() {
                Some(raw) => normalize::notes(raw)?,
                None => None,
            },
            source: input
                .source
                .as_deref()
                .and_then(normalize::text)
                .or_else(|| Some(DEFAULT_SOURCE.to_owned())),
            external_ids: normalize::external_ids(input.external_ids.unwrap_or_default()),
            owner_id: input.owner_id.as_deref().and_then(normalize::text),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: actor_id(actor),
            updated_by: actor_id(actor),
        };

        if let Some(email) = &contact.email
            && let Some(existing) = self.repo.find_by_email(email).await?
        {
            return Err(self.duplicate_email_error(email, &existing).await);
        }

        match self.repo.insert(&contact).await {
            Ok(()) => Ok(contact),
            // Carrera con otra creación: el índice único decide y el mensaje
            // debe seguir llevando el id que ya lo tiene.
            Err(error) if error.code == "conflict" => {
                if let Some(email) = contact.email.as_deref()
                    && let Some(existing) = self.repo.find_by_email(email).await?
                {
                    return Err(self.duplicate_email_error(email, &existing).await);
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
        patch: UpdateContact,
        actor: &str,
    ) -> Result<Contact, AppError> {
        if patch.is_empty() {
            return Err(bad_request(
                "validation_failed",
                "la actualización no incluye ningún campo",
            ));
        }

        let current = self.repo.get(id).await?.ok_or_else(|| not_found(id))?;
        let now = DateTime::now();
        let mut set = Document::new();

        let first_name = patch
            .first_name
            .as_deref()
            .map(|raw| normalize::person_name("first_name", raw))
            .transpose()?;
        let last_name = patch
            .last_name
            .as_deref()
            .map(|raw| normalize::person_name("last_name", raw))
            .transpose()?;

        if let Some(first_name) = &first_name {
            set.insert("first_name", first_name.clone());
        }
        if let Some(last_name) = &last_name {
            set.insert("last_name", last_name.clone());
        }
        if first_name.is_some() || last_name.is_some() {
            let effective_first = first_name.as_deref().unwrap_or(&current.first_name);
            let effective_last = last_name.as_deref().unwrap_or(&current.last_name);
            set.insert(
                "full_name",
                normalize::full_name(effective_first, effective_last),
            );
        }

        // El email es la clave de dedupe: se renormaliza y se comprueba contra
        // los demás contactos activos antes de escribir.
        let mut effective_primary = current.email.clone();
        if let Some(value) = &patch.email {
            let parsed = match value.as_deref() {
                Some(raw) => normalize::email(raw)?,
                None => None,
            };
            let (email_value, email_raw) = match parsed {
                Some(email) => (Some(email.normalized), email.raw),
                None => (None, None),
            };

            if let Some(email) = &email_value
                && current.email.as_deref() != Some(email.as_str())
                && let Some(existing) = self.repo.find_by_email(email).await?
                && existing.id != current.id
            {
                return Err(self.duplicate_email_error(email, &existing).await);
            }

            set.insert("email", optional_string(email_value.clone()));
            set.insert("email_raw", optional_string(email_raw));
            effective_primary = email_value;
        }

        if let Some(raw) = &patch.emails_secondary {
            set.insert(
                "emails_secondary",
                normalize::emails_secondary(raw.clone(), effective_primary.as_deref())?,
            );
        }

        set_phone(&mut set, "phone", &patch.phone)?;
        set_phone(&mut set, "mobile", &patch.mobile)?;
        set_text(&mut set, "job_title", &patch.job_title, normalize::text);
        set_text(&mut set, "linkedin", &patch.linkedin, normalize::text);
        set_text(&mut set, "locale", &patch.locale, normalize::locale);
        set_text(&mut set, "source", &patch.source, normalize::text);
        set_text(&mut set, "owner_id", &patch.owner_id, normalize::text);

        if let Some(value) = &patch.notes {
            let notes = match value.as_deref() {
                Some(raw) => normalize::notes(raw)?,
                None => None,
            };
            set.insert("notes", optional_string(notes));
        }

        if let Some(value) = &patch.company_id {
            let company_id = self.ensure_company(value.as_deref()).await?;
            set.insert("company_id", optional_string(company_id));
        }

        if let Some(role) = patch.role_in_company {
            set.insert(
                "role_in_company",
                role.map(|role| Bson::String(role.as_str().to_owned()))
                    .unwrap_or(Bson::Null),
            );
        }

        if let Some(is_primary) = patch.is_primary {
            set.insert("is_primary", is_primary);
        }

        if let Some(status) = patch.status {
            set.insert("status", status.as_str());
        }

        if let Some(value) = &patch.consent {
            match build_consent(value.as_ref(), now)? {
                Some(consent) => set.insert("consent", consent_document(&consent)),
                None => set.insert("consent", Bson::Null),
            };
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
            .update(id, doc! { "$set": set })
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Archiva (soft delete). `created_by` se conserva; `updated_by` pasa a ser
    /// quien archiva.
    pub async fn archive(&self, id: &str, actor: &str) -> Result<Contact, AppError> {
        self.repo
            .soft_delete(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Restaura un contacto archivado.
    ///
    /// Si mientras estaba archivado otro contacto tomó su email, restaurar daría
    /// un 409 del índice único: se detecta antes y el mensaje lleva el id de
    /// quien lo tiene.
    pub async fn restore(&self, id: &str, actor: &str) -> Result<Contact, AppError> {
        let archived = self
            .repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))?;

        if archived.deleted_at.is_none() {
            return Err(not_found(id));
        }

        if let Some(email) = &archived.email
            && let Some(existing) = self.repo.find_by_email(email).await?
            && existing.id != archived.id
        {
            return Err(self.duplicate_email_error(email, &existing).await);
        }

        self.repo
            .restore(id, actor_id(actor).as_deref(), DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Contacto activo por `_id`; `404` si no existe o está archivado.
    pub async fn get(&self, id: &str) -> Result<Contact, AppError> {
        self.repo.get(id).await?.ok_or_else(|| not_found(id))
    }

    /// Contacto por `_id` aunque esté archivado (detalle de auditoría).
    pub async fn get_including_deleted(&self, id: &str) -> Result<Contact, AppError> {
        self.repo
            .get_including_deleted(id)
            .await?
            .ok_or_else(|| not_found(id))
    }

    /// Busca por email normalizando la entrada.
    pub async fn find_by_email(&self, raw_email: &str) -> Result<Option<Contact>, AppError> {
        match normalize::email(raw_email)? {
            Some(email) => self.repo.find_by_email(&email.normalized).await,
            None => Ok(None),
        }
    }

    /// Contactos activos de una empresa (ficha de empresa, F3B-02).
    pub async fn list_by_company(
        &self,
        company_id: &str,
        status: Option<ContactStatus>,
        limit: u32,
    ) -> Result<Vec<Contact>, AppError> {
        self.repo.list_by_company(company_id, status, limit).await
    }

    /// Listado con filtros, orden y cursor; devuelve filas de lista.
    ///
    /// La fila lleva el nombre de su empresa porque el documento del contacto
    /// solo guarda `company_id`: sin él la UI tenía que cruzar un directorio de
    /// empresas aparte (topado a 600) y la mayoría de filas mostraban «Abrir
    /// empresa». Se resuelve con **una** consulta `$in` por página (como mucho
    /// `limit` ids distintos, ≤ 50 en el uso normal) para no caer en un N+1.
    pub async fn list(&self, query: &ListContacts) -> Result<Page<ContactSummary>, AppError> {
        // La búsqueda por empresa se traduce antes de consultar `contacts`: el
        // contacto solo guarda `company_id`, así que «garcia» no puede
        // encontrar a los de «Transportes García» sin resolver primero los ids
        // de las empresas que coinciden. El cursor no se ve afectado: codifica
        // sort + último valor, no el filtro, y el cliente reenvía `q` en cada
        // página.
        let mut filter = query.filter.clone();
        if let Some(q) = filter.q.clone() {
            filter.company_ids = Some(
                self.companies
                    .ids_matching(&q, COMPANY_SEARCH_LIMIT)
                    .await?,
            );
        }

        let page = self
            .repo
            .list(&filter, query.sort, query.cursor.as_ref(), query.limit)
            .await?;

        let labels = self.company_labels(&page.items).await?;
        let items = page
            .items
            .iter()
            .map(|contact| {
                let label = contact.company_id.as_deref().and_then(|id| labels.get(id));
                ContactSummary::from_contact(contact).with_company(label)
            })
            .collect();

        Ok(Page {
            items,
            next_cursor: page.next_cursor,
            total: page.total,
        })
    }

    /// Etiquetas (`name` + `domain`) de las empresas vivas de la página.
    ///
    /// Los `company_id` se deduplican antes de consultar: varios contactos de la
    /// misma empresa comparten una sola entrada del `$in`. Las empresas
    /// archivadas o inexistentes no vuelven en el mapa, así que la fila deja
    /// `company_name`/`company_domain` a `null` (misma regla que la ficha, que
    /// no resucita empresas borradas).
    async fn company_labels(
        &self,
        contacts: &[Contact],
    ) -> Result<HashMap<String, CompanyLabel>, AppError> {
        let ids: Vec<String> = contacts
            .iter()
            .filter_map(|contact| contact.company_id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();

        self.companies.labels_by_ids(&ids).await
    }

    /// Atajo para las rutas: valida los filtros de la query y lista.
    pub async fn list_with_filters(
        &self,
        filters: ContactFilters,
    ) -> Result<Page<ContactSummary>, AppError> {
        self.list(&filters.into_query()?).await
    }

    /// Valida que la empresa exista y no esté borrada.
    ///
    /// Un contacto sin empresa es legítimo (huérfano de Mailchimp, MODELO_DATOS
    /// §2); una empresa inexistente o archivada es un `404`, no un campo que se
    /// guarda roto.
    async fn ensure_company(&self, raw: Option<&str>) -> Result<Option<String>, AppError> {
        let Some(id) = raw.and_then(normalize::text) else {
            return Ok(None);
        };

        match self.companies.get(&id).await? {
            Some(_) => Ok(Some(id)),
            None => Err(company_not_found(&id)),
        }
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
fn set_text(
    set: &mut Document,
    key: &str,
    value: &Option<Option<String>>,
    normalizer: fn(&str) -> Option<String>,
) {
    match value {
        None => {}
        Some(None) => {
            set.insert(key, Bson::Null);
        }
        Some(Some(raw)) => {
            set.insert(key, optional_string(normalizer(raw)));
        }
    }
}

/// Igual que [`set_text`] pero con [`normalize::phone`], que puede rechazar.
fn set_phone(
    set: &mut Document,
    key: &str,
    value: &Option<Option<String>>,
) -> Result<(), AppError> {
    match value {
        None => Ok(()),
        Some(None) => {
            set.insert(key, Bson::Null);
            Ok(())
        }
        Some(Some(raw)) => {
            let phone = normalize::phone(raw)?;
            set.insert(key, optional_string(phone));
            Ok(())
        }
    }
}

/// Teléfono de creación: `None` si no viene, error si viene basura.
fn normalize_phone_field(raw: Option<&str>) -> Result<Option<String>, AppError> {
    match raw {
        Some(raw) => normalize::phone(raw),
        None => Ok(None),
    }
}

/// Construye el consentimiento que se guarda, con su fecha.
fn build_consent(input: Option<&ConsentInput>, now: DateTime) -> Result<Option<Consent>, AppError> {
    let Some(input) = input else {
        return Ok(None);
    };

    let at = match input.at.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(DateTime::parse_rfc3339_str(raw).map_err(|err| {
            bad_request(
                "validation_failed",
                format!("consent.at inválido: «{raw}» ({err})"),
            )
        })?),
        _ => Some(now),
    };

    Ok(Some(Consent {
        marketing: input.marketing,
        source: input.source.as_deref().and_then(normalize::text),
        at,
    }))
}

/// Consentimiento como subdocumento BSON (`consent` es un objeto, no un struct
/// plano, y `at` debe viajar como fecha).
fn consent_document(consent: &Consent) -> Bson {
    let mut document = Document::new();
    document.insert("marketing", consent.marketing);
    document.insert("source", optional_string(consent.source.clone()));
    document.insert("at", consent.at.map(Bson::DateTime).unwrap_or(Bson::Null));
    Bson::Document(document)
}
