//! DTOs de `contacts`: lo que entra por la API y el resumen que sale en listas.
//!
//! [`Contact`](super::model::Contact) es el documento; estos tipos son la
//! frontera con el cliente. `CreateContact` y `UpdateContact` prohíben campos
//! desconocidos (`deny_unknown_fields`): un typo en el nombre de un campo es un
//! `400`, no un cambio que se pierde en silencio.

use std::collections::HashMap;

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize};

use crate::domain::companies::repo::{CompanyLabel, SortScope};
use crate::error::AppError;

use super::bad_request;
use super::model::{Contact, ContactStatus, RoleInCompany};
use super::repo::{Cursor, ListFilter, Sort};

/// `limit` que se aplica cuando el cliente no lo envía (API.md §Convenciones).
pub const DEFAULT_LIST_LIMIT: u32 = 50;

/// `limit` máximo admitido; por encima se recorta a este valor.
pub const MAX_LIST_LIMIT: u32 = 200;

/// Cuerpo de `POST /api/contacts`.
///
/// `first_name` y `last_name` son obligatorios; el email es opcional porque un
/// contacto importado de una feria puede no tenerlo. `full_name`, `email_raw`,
/// `created_by` y `updated_by` no se aceptan del cliente: los deriva el servidor.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateContact {
    /// Nombre de pila; obligatorio.
    pub first_name: String,
    /// Apellidos; obligatorio.
    pub last_name: String,
    /// Email; se normaliza y se valida. Único entre contactos no borrados.
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub emails_secondary: Option<Vec<String>>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub mobile: Option<String>,
    #[serde(default)]
    pub job_title: Option<String>,
    /// Empresa del contacto; `null` es un contacto huérfano (MODELO_DATOS §2).
    #[serde(default)]
    pub company_id: Option<String>,
    #[serde(default)]
    pub role_in_company: Option<RoleInCompany>,
    #[serde(default)]
    pub is_primary: Option<bool>,
    #[serde(default)]
    pub linkedin: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    /// Por defecto `active`.
    #[serde(default)]
    pub status: Option<ContactStatus>,
    #[serde(default)]
    pub consent: Option<ConsentInput>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Por defecto `manual`.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub external_ids: Option<HashMap<String, String>>,
    #[serde(default)]
    pub owner_id: Option<String>,
}

/// Consentimiento tal y como llega por la API (`at` es ISO-8601).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentInput {
    pub marketing: bool,
    #[serde(default)]
    pub source: Option<String>,
    /// ISO-8601 (`2026-11-25T10:30:00Z`); si falta, se guarda el momento actual.
    #[serde(default)]
    pub at: Option<String>,
}

/// Cuerpo de `PATCH /api/contacts/:id`: parcial y con `deny_unknown_fields`.
///
/// Los campos anulables son `Option<Option<T>>` para distinguir tres casos:
/// ausente (no se toca), `null` (se limpia) y valor (se normaliza y se guarda).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateContact {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub email: Option<Option<String>>,
    pub emails_secondary: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub phone: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub mobile: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub job_title: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub company_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub role_in_company: Option<Option<RoleInCompany>>,
    pub is_primary: Option<bool>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub linkedin: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub locale: Option<Option<String>>,
    pub status: Option<ContactStatus>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub consent: Option<Option<ConsentInput>>,
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub notes: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub source: Option<Option<String>>,
    pub external_ids: Option<HashMap<String, String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub owner_id: Option<Option<String>>,
}

impl UpdateContact {
    /// `true` si el cuerpo no incluye ningún campo (un `PATCH {}` es un error).
    pub fn is_empty(&self) -> bool {
        self.first_name.is_none()
            && self.last_name.is_none()
            && self.email.is_none()
            && self.emails_secondary.is_none()
            && self.phone.is_none()
            && self.mobile.is_none()
            && self.job_title.is_none()
            && self.company_id.is_none()
            && self.role_in_company.is_none()
            && self.is_primary.is_none()
            && self.linkedin.is_none()
            && self.locale.is_none()
            && self.status.is_none()
            && self.consent.is_none()
            && self.tags.is_none()
            && self.notes.is_none()
            && self.source.is_none()
            && self.external_ids.is_none()
            && self.owner_id.is_none()
    }
}

/// Deserializa `null` como `Some(None)` en vez de `None`.
///
/// Sin esto, `{"notes": null}` (limpia) y `{}` (no toca) serían indistinguibles.
fn explicit_null<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Filtros y paginación de `GET /api/contacts`, tal y como llegan en la query.
///
/// Los valores se validan en [`ContactFilters::into_query`], que es donde se
/// convierte cada error en el código que documenta API.md (`invalid_sort`,
/// `invalid_cursor`, `validation_failed`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContactFilters {
    /// Texto contenido en el nombre, email, teléfono, móvil o **nombre de la
    /// empresa** del contacto, sin distinguir mayúsculas.
    pub q: Option<String>,
    pub company_id: Option<String>,
    pub status: Option<String>,
    pub role_in_company: Option<String>,
    pub owner_id: Option<String>,
    /// Incluye contactos archivados (`deleted_at` no nulo).
    pub include_archived: Option<bool>,
    /// `-updated_at` (por defecto), `updated_at`, `-created_at`, `-name`, ...
    pub sort: Option<String>,
    /// Cursor opaco devuelto en `next_cursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Consulta de listado ya validada: lo que consume el repositorio.
#[derive(Debug, Clone)]
pub struct ListContacts {
    pub filter: ListFilter,
    pub sort: Sort,
    pub cursor: Option<Cursor>,
    pub limit: u32,
}

impl ContactFilters {
    /// Valida los filtros y aplica los valores por defecto de paginación.
    pub fn into_query(self) -> Result<ListContacts, AppError> {
        let limit = match self.limit {
            Some(0) => {
                return Err(bad_request(
                    "validation_failed",
                    "limit debe ser mayor que 0",
                ));
            }
            Some(value) => value.min(MAX_LIST_LIMIT),
            None => DEFAULT_LIST_LIMIT,
        };

        let sort = match self.sort.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Sort::parse_for(raw, SortScope::Contacts)?,
            _ => Sort::default(),
        };

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Cursor::decode(raw, sort)?),
            _ => None,
        };

        let status = match self.status.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(ContactStatus::parse(raw)?),
            _ => None,
        };

        let role_in_company = match self.role_in_company.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(RoleInCompany::parse(raw)?),
            _ => None,
        };

        let filter = ListFilter {
            q: self.q.as_deref().and_then(normalized_needle),
            // Los ids de las empresas que coinciden con `q` los resuelve el
            // servicio: aquí no hay base de datos.
            company_ids: None,
            company_id: self.company_id.as_deref().and_then(trimmed),
            status,
            role_in_company,
            owner_id: self.owner_id.as_deref().and_then(trimmed),
            include_archived: self.include_archived.unwrap_or(false),
        };

        Ok(ListContacts {
            filter,
            sort,
            cursor,
            limit,
        })
    }
}

fn trimmed(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

/// Needle de búsqueda: misma forma que los campos indexados (minúsculas).
fn normalized_needle(raw: &str) -> Option<String> {
    super::normalize::text(raw).map(|value| value.to_lowercase())
}

/// Fila de `GET /api/contacts`.
///
/// Es la forma JSON de un contacto en listas: fechas ISO-8601 en vez de
/// `bson::DateTime` (que serializa como Extended JSON) y sin los campos que solo
/// interesan en la ficha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactSummary {
    pub id: String,
    pub first_name: String,
    pub last_name: String,
    pub full_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_raw: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<String>,
    /// Nombre de la empresa, resuelto en la capa de servicio para la lista.
    ///
    /// El documento solo guarda `company_id`; sin este campo la UI tenía que
    /// pedir un directorio de empresas aparte (y topado) para traducirlo, y la
    /// mayoría de las filas acababan mostrando «Abrir empresa». Queda `null`
    /// cuando el contacto es huérfano, su empresa está archivada o ya no existe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    /// Dominio normalizado de esa misma empresa (`acme.es`), como subtítulo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_in_company: Option<RoleInCompany>,
    pub is_primary: bool,
    pub status: ContactStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// ISO-8601 UTC (`2026-11-25T16:31:00Z`).
    pub updated_at: String,
    pub created_at: String,
    /// `null` mientras el contacto está activo.
    pub deleted_at: Option<String>,
}

impl ContactSummary {
    /// Proyecta el documento a la fila de lista.
    pub fn from_contact(contact: &Contact) -> Self {
        Self {
            id: contact.id.clone(),
            first_name: contact.first_name.clone(),
            last_name: contact.last_name.clone(),
            full_name: contact.full_name.clone(),
            email: contact.email.clone(),
            email_raw: contact.email_raw.clone(),
            phone: contact.phone.clone(),
            mobile: contact.mobile.clone(),
            job_title: contact.job_title.clone(),
            company_id: contact.company_id.clone(),
            // La empresa no vive en el documento del contacto: la rellena el
            // servicio de lista con una sola consulta por página.
            company_name: None,
            company_domain: None,
            role_in_company: contact.role_in_company,
            is_primary: contact.is_primary,
            status: contact.status,
            owner_id: contact.owner_id.clone(),
            tags: contact.tags.clone(),
            updated_at: iso(contact.updated_at),
            created_at: iso(contact.created_at),
            deleted_at: contact.deleted_at.map(iso),
        }
    }

    /// Añade el nombre y el dominio de la empresa de la fila.
    ///
    /// La resuelve el servicio (una consulta `$in` por página) porque el
    /// documento solo guarda `company_id`. Sin etiqueta —contacto huérfano,
    /// empresa archivada o borrada— la fila deja ambos campos a `null` en vez de
    /// inventar un texto: el cliente ya sabe pintar «sin empresa».
    pub fn with_company(mut self, label: Option<&CompanyLabel>) -> Self {
        if let Some(label) = label {
            self.company_name = Some(label.name.clone());
            self.company_domain = label.domain.clone();
        }
        self
    }
}

/// `bson::DateTime` → ISO-8601 UTC. El fallback solo cubre fechas fuera del
/// rango representable en RFC 3339, que no pueden venir de un reloj real.
fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

impl From<&Contact> for ContactSummary {
    fn from(contact: &Contact) -> Self {
        Self::from_contact(contact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::companies::repo::{CursorKey, SortField};

    #[test]
    fn create_requires_both_names_and_rejects_unknown_fields() {
        let input: CreateContact = serde_json::from_str(
            r#"{"first_name":"Marta","last_name":"Ruiz","email":"Marta.Ruiz@Acme.es"}"#,
        )
        .expect("nombres obligatorios");
        assert_eq!(input.first_name, "Marta");
        assert_eq!(input.email.as_deref(), Some("Marta.Ruiz@Acme.es"));

        let error = serde_json::from_str::<CreateContact>(r#"{"first_name":"Marta"}"#)
            .expect_err("last_name es obligatorio");
        assert!(error.to_string().contains("last_name"));

        let error = serde_json::from_str::<CreateContact>(
            r#"{"first_name":"Marta","last_name":"Ruiz","full_name":"Marta Ruiz"}"#,
        )
        .expect_err("full_name lo deriva el servidor");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn update_distinguishes_absent_from_null() {
        let empty: UpdateContact = serde_json::from_str("{}").expect("cuerpo vacío válido");
        assert!(empty.is_empty());

        let cleared: UpdateContact =
            serde_json::from_str(r#"{"email":null,"notes":null}"#).expect("null válido");
        assert_eq!(cleared.email, Some(None));
        assert_eq!(cleared.notes, Some(None));
        assert!(!cleared.is_empty());

        let set: UpdateContact = serde_json::from_str(
            r#"{"first_name":"Marta","status":"do_not_contact","role_in_company":"champion"}"#,
        )
        .expect("valores válidos");
        assert_eq!(set.first_name.as_deref(), Some("Marta"));
        assert_eq!(set.status, Some(ContactStatus::DoNotContact));
        assert_eq!(set.role_in_company, Some(Some(RoleInCompany::Champion)));
    }

    #[test]
    fn update_rejects_unknown_fields_and_bad_enums() {
        let error = serde_json::from_str::<UpdateContact>(r#"{"deleted_at":"2026-01-01"}"#)
            .expect_err("deleted_at no se edita por PATCH");
        assert!(error.to_string().contains("unknown field"));

        assert!(serde_json::from_str::<UpdateContact>(r#"{"status":"Active"}"#).is_err());
    }

    #[test]
    fn filters_default_to_fifty_items_and_updated_at_desc() {
        let query = ContactFilters::default()
            .into_query()
            .expect("filtros vacíos válidos");
        assert_eq!(query.limit, DEFAULT_LIST_LIMIT);
        assert_eq!(query.sort.field, SortField::UpdatedAt);
        assert!(query.sort.descending);
        assert!(query.filter.q.is_none());
        assert!(query.filter.company_id.is_none());
        assert!(query.filter.status.is_none());
        assert!(!query.filter.include_archived);
    }

    #[test]
    fn filters_cap_limit_at_two_hundred_and_reject_zero() {
        let query = ContactFilters {
            limit: Some(500),
            ..Default::default()
        }
        .into_query()
        .expect("limit alto se recorta");
        assert_eq!(query.limit, MAX_LIST_LIMIT);

        let error = ContactFilters {
            limit: Some(0),
            ..Default::default()
        }
        .into_query()
        .expect_err("limit 0 no tiene sentido");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_parse_status_and_role_and_reject_unknown_values() {
        let query = ContactFilters {
            status: Some(" Do_Not_Contact ".to_owned()),
            role_in_company: Some("Decision_Maker".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("filtros válidos");
        assert_eq!(query.filter.status, Some(ContactStatus::DoNotContact));
        assert_eq!(
            query.filter.role_in_company,
            Some(RoleInCompany::DecisionMaker)
        );

        let error = ContactFilters {
            status: Some("bounced".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("estado desconocido");
        assert_eq!(error.code, "validation_failed");

        let error = ContactFilters {
            role_in_company: Some("boss".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("papel desconocido");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_reject_invalid_sort_and_cursor() {
        let error = ContactFilters {
            sort: Some("age".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("sort no permitido");
        assert_eq!(error.code, "invalid_sort");

        let error = ContactFilters {
            cursor: Some("no-es-un-cursor".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("cursor corrupto");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn filters_reject_a_cursor_from_another_sort() {
        let cursor = Cursor {
            field: SortField::UpdatedAt,
            descending: true,
            key: CursorKey::Date(1_700_000_000_000),
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
        }
        .encode();

        let error = ContactFilters {
            sort: Some("name".to_owned()),
            cursor: Some(cursor),
            ..Default::default()
        }
        .into_query()
        .expect_err("cursor de otro orden");
        assert_eq!(error.code, "invalid_cursor");
    }

    #[test]
    fn filters_trim_and_lowercase_the_text_needle() {
        let query = ContactFilters {
            q: Some("  MARTA  ".to_owned()),
            company_id: Some("  0193  ".to_owned()),
            owner_id: Some("  ".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("filtros válidos");
        assert_eq!(query.filter.q.as_deref(), Some("marta"));
        assert_eq!(query.filter.company_id.as_deref(), Some("0193"));
        assert!(query.filter.owner_id.is_none());
    }

    #[test]
    fn summary_exposes_iso_dates_and_hides_empty_fields() {
        let contact = Contact {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            first_name: "Marta".to_owned(),
            last_name: "Ruiz".to_owned(),
            full_name: "Marta Ruiz".to_owned(),
            email: Some("marta.ruiz@acme.es".to_owned()),
            email_raw: Some("Marta.Ruiz@Acme.es".to_owned()),
            emails_secondary: Vec::new(),
            phone: None,
            mobile: None,
            job_title: Some("Directora de Operaciones".to_owned()),
            company_id: Some("0193".to_owned()),
            role_in_company: Some(RoleInCompany::DecisionMaker),
            is_primary: true,
            linkedin: None,
            locale: Some("es".to_owned()),
            status: ContactStatus::Active,
            consent: None,
            tags: vec!["operaciones".to_owned()],
            notes: None,
            source: Some("manual".to_owned()),
            external_ids: HashMap::new(),
            owner_id: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        };

        let summary = ContactSummary::from_contact(&contact);
        assert_eq!(summary.updated_at, "2023-11-14T22:13:20Z");
        assert_eq!(summary.deleted_at, None);

        let json = serde_json::to_value(&summary).expect("el resumen debe serializar");
        assert_eq!(json["role_in_company"], "decision_maker");
        assert_eq!(json["status"], "active");
        assert_eq!(json["updated_at"], "2023-11-14T22:13:20Z");
        assert!(json.get("phone").is_none(), "los campos vacíos no viajan");
        // La empresa la rellena el servicio de lista; sin resolverla, la fila
        // (y la ficha, que aplana el resumen) no inventan un nombre.
        assert!(json.get("company_name").is_none());
        assert!(json.get("company_domain").is_none());
    }

    #[test]
    fn summary_takes_the_company_label_when_it_is_known() {
        let mut contact = Contact {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            first_name: "Marta".to_owned(),
            last_name: "Ruiz".to_owned(),
            full_name: "Marta Ruiz".to_owned(),
            email: None,
            email_raw: None,
            emails_secondary: Vec::new(),
            phone: None,
            mobile: None,
            job_title: None,
            company_id: Some("0193".to_owned()),
            role_in_company: None,
            is_primary: false,
            linkedin: None,
            locale: None,
            status: ContactStatus::Active,
            consent: None,
            tags: Vec::new(),
            notes: None,
            source: None,
            external_ids: HashMap::new(),
            owner_id: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let label = CompanyLabel {
            name: "Transportes García".to_owned(),
            domain: Some("transportesgarcia.es".to_owned()),
        };
        let summary = ContactSummary::from_contact(&contact).with_company(Some(&label));
        assert_eq!(summary.company_name.as_deref(), Some("Transportes García"));
        assert_eq!(
            summary.company_domain.as_deref(),
            Some("transportesgarcia.es")
        );

        // Sin etiqueta (archivada o inexistente) los campos siguen vacíos.
        let without = ContactSummary::from_contact(&contact).with_company(None);
        assert!(without.company_name.is_none());
        assert!(without.company_domain.is_none());

        contact.company_id = None;
        let orphan = ContactSummary::from_contact(&contact).with_company(None);
        assert!(orphan.company_name.is_none());
    }
}
