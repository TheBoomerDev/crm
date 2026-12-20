//! DTOs de `companies`: lo que entra por la API y el resumen que sale en listas.
//!
//! [`Company`](super::model::Company) es el documento; estos tipos son la
//! frontera con el cliente. `CreateCompany` y `UpdateCompany` prohíben campos
//! desconocidos (`deny_unknown_fields`): un typo en el nombre de un campo es un
//! `400`, no un cambio que se pierde en silencio.

use std::collections::HashMap;

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{Company, Relationship};
use super::repo::{Cursor, ListFilter, Sort, SortScope};

/// `limit` que se aplica cuando el cliente no lo envía (API.md §Convenciones).
pub const DEFAULT_LIST_LIMIT: u32 = 50;

/// `limit` máximo admitido; por encima se recorta a este valor.
pub const MAX_LIST_LIMIT: u32 = 200;

/// Cuerpo de `POST /api/companies`.
///
/// Solo `name` es obligatorio. `merged_into`, `created_by` y `updated_by` no se
/// aceptan del cliente: los fija el servidor (el merge y la sesión).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCompany {
    /// Nombre comercial; obligatorio.
    pub name: String,
    #[serde(default)]
    pub legal_name: Option<String>,
    /// Dominio o URL; se normaliza a host (`https://www.acme.es/x` → `acme.es`).
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub industry: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    /// Por defecto `prospect`.
    #[serde(default)]
    pub relationship: Option<Relationship>,
    #[serde(default)]
    pub business_line_ids: Option<Vec<String>>,
    #[serde(default)]
    pub primary_business_line_id: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Por defecto `manual`.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub external_ids: Option<HashMap<String, String>>,
}

/// Cuerpo de `PATCH /api/companies/:id`: parcial y con `deny_unknown_fields`.
///
/// Los campos anulables son `Option<Option<T>>` para distinguir tres casos:
/// ausente (no se toca), `null` (se limpia) y valor (se normaliza y se guarda).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCompany {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub legal_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub domain: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub website: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub industry: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub size: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub country: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub city: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub address: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub postal_code: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub phone: Option<Option<String>>,
    pub relationship: Option<Relationship>,
    pub business_line_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub primary_business_line_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub owner_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub source: Option<Option<String>>,
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub notes: Option<Option<String>>,
    pub external_ids: Option<HashMap<String, String>>,
}

impl UpdateCompany {
    /// `true` si el cuerpo no incluye ningún campo (un `PATCH {}` es un error).
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.legal_name.is_none()
            && self.domain.is_none()
            && self.website.is_none()
            && self.industry.is_none()
            && self.size.is_none()
            && self.country.is_none()
            && self.city.is_none()
            && self.address.is_none()
            && self.postal_code.is_none()
            && self.phone.is_none()
            && self.relationship.is_none()
            && self.business_line_ids.is_none()
            && self.primary_business_line_id.is_none()
            && self.owner_id.is_none()
            && self.source.is_none()
            && self.tags.is_none()
            && self.notes.is_none()
            && self.external_ids.is_none()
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

/// Filtros y paginación de `GET /api/companies`, tal y como llegan en la query.
///
/// Los valores se validan en [`CompanyFilters::into_query`], que es donde se
/// convierte cada error en el código que documenta API.md (`invalid_sort`,
/// `invalid_cursor`, `validation_failed`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompanyFilters {
    /// Prefijo de nombre o dominio, sin distinguir mayúsculas.
    pub q: Option<String>,
    pub relationship: Option<String>,
    pub business_line_id: Option<String>,
    pub owner_id: Option<String>,
    pub tag: Option<String>,
    pub include_archived: Option<bool>,
    /// `-updated_at` (por defecto), `updated_at`, `-created_at`, `-name`, ...
    pub sort: Option<String>,
    /// Cursor opaco devuelto en `next_cursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Consulta de listado ya validada: lo que consume el repositorio.
#[derive(Debug, Clone)]
pub struct ListCompanies {
    pub filter: ListFilter,
    pub sort: Sort,
    pub cursor: Option<Cursor>,
    pub limit: u32,
}

impl CompanyFilters {
    /// Valida los filtros y aplica los valores por defecto de paginación.
    pub fn into_query(self) -> Result<ListCompanies, AppError> {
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
            Some(raw) if !raw.is_empty() => Sort::parse_for(raw, SortScope::Companies)?,
            _ => Sort::default(),
        };

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Cursor::decode(raw, sort)?),
            _ => None,
        };

        let relationship = match self.relationship.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Relationship::parse(raw)?),
            _ => None,
        };

        let filter = ListFilter {
            q: self.q.as_deref().and_then(normalized_needle),
            relationship,
            business_line_id: self.business_line_id.as_deref().and_then(trimmed),
            owner_id: self.owner_id.as_deref().and_then(trimmed),
            tag: self.tag.as_deref().and_then(normalized_tag),
            include_archived: self.include_archived.unwrap_or(false),
        };

        Ok(ListCompanies {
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

/// Etiqueta de filtro: misma forma que la almacenada (minúsculas, un espacio).
fn normalized_tag(raw: &str) -> Option<String> {
    let tag = super::normalize::collapse_whitespace(raw).to_ascii_lowercase();
    if tag.is_empty() { None } else { Some(tag) }
}

fn normalized_needle(raw: &str) -> Option<String> {
    super::normalize::text(raw).map(|value| value.to_lowercase())
}

/// Fila de `GET /api/companies`.
///
/// Es la forma JSON de una empresa en listas: fechas ISO-8601 en vez de
/// `bson::DateTime` (que serializa como Extended JSON) y sin los campos que solo
/// interesan en la ficha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanySummary {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legal_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub industry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    pub relationship: Relationship,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub business_line_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_business_line_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// ISO-8601 UTC (`2026-11-25T16:31:00Z`).
    pub updated_at: String,
    pub created_at: String,
    /// `null` mientras la empresa está activa.
    pub deleted_at: Option<String>,
}

impl CompanySummary {
    /// Proyecta el documento a la fila de lista.
    pub fn from_company(company: &Company) -> Self {
        Self {
            id: company.id.clone(),
            name: company.name.clone(),
            legal_name: company.legal_name.clone(),
            domain: company.domain.clone(),
            industry: company.industry.clone(),
            city: company.city.clone(),
            country: company.country.clone(),
            relationship: company.relationship,
            owner_id: company.owner_id.clone(),
            business_line_ids: company.business_line_ids.clone(),
            primary_business_line_id: company.primary_business_line_id.clone(),
            tags: company.tags.clone(),
            updated_at: iso(company.updated_at),
            created_at: iso(company.created_at),
            deleted_at: company.deleted_at.map(iso),
        }
    }
}

/// `bson::DateTime` → ISO-8601 UTC. El fallback solo cubre fechas fuera del
/// rango representable en RFC 3339, que no pueden venir de un reloj real.
pub fn iso8601(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

fn iso(value: DateTime) -> String {
    iso8601(value)
}

impl From<&Company> for CompanySummary {
    fn from(company: &Company) -> Self {
        Self::from_company(company)
    }
}

/// Contadores de la ficha (`GET /api/companies/:id`).
///
/// Se calculan en consulta (MODELO_DATOS §13), nunca se almacenan. Mientras el
/// dominio de actividades no exista (F4) `open_tasks` vale `0`: la colección se
/// crea vacía con los índices y el `count` responde sin error.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyCounts {
    /// Contactos vivos de la empresa.
    pub contacts: u64,
    /// Oportunidades vivas (abiertas o cerradas).
    pub deals: u64,
    /// Oportunidades sin cerrar (`stage` distinto de `won`/`lost`).
    pub open_deals: u64,
    /// Acciones (`kind=task`, `status=open`) con la empresa como sujeto.
    pub open_tasks: u64,
}

/// Ficha completa de una empresa: la fila de lista más los campos de detalle,
/// los contadores y la próxima acción.
///
/// Se deriva del documento ([`CompanyDetail::from_company`]); el documento
/// **nunca** se serializa directamente porque sus `bson::DateTime` viajarían
/// como Extended JSON (`{"$date": …}`) en vez de ISO-8601.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompanyDetail {
    /// Campos de la fila de lista (`id`, `name`, `relationship`, fechas ISO…).
    #[serde(flatten)]
    pub summary: CompanySummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub external_ids: HashMap<String, String>,
    /// `_id` de la empresa que la absorbió, si fue fusionada.
    #[serde(default)]
    pub merged_into: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<String>,
    /// Contadores derivados (MODELO_DATOS §13).
    pub counts: CompanyCounts,
    /// Próxima acción: la `task` abierta con `due_at` mínimo.
    ///
    /// TODO(F4): se rellena cuando exista el dominio de actividades; hasta
    /// entonces la clave viaja siempre como `null` (contrato de F3-02).
    pub next_action: Option<serde_json::Value>,
}

impl CompanyDetail {
    /// Proyecta el documento a la ficha, con los contadores ya calculados.
    pub fn from_company(company: &Company, counts: CompanyCounts) -> Self {
        Self {
            summary: CompanySummary::from_company(company),
            website: company.website.clone(),
            size: company.size.clone(),
            address: company.address.clone(),
            postal_code: company.postal_code.clone(),
            phone: company.phone.clone(),
            source: company.source.clone(),
            notes: company.notes.clone(),
            external_ids: company.external_ids.clone(),
            merged_into: company.merged_into.clone(),
            created_by: company.created_by.clone(),
            updated_by: company.updated_by.clone(),
            counts,
            next_action: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::companies::repo::{CursorKey, SortField};

    #[test]
    fn create_accepts_name_only_and_rejects_unknown_fields() {
        let input: CreateCompany =
            serde_json::from_str(r#"{"name":"Acme"}"#).expect("name es el único obligatorio");
        assert_eq!(input.name, "Acme");
        assert!(input.domain.is_none());

        let error = serde_json::from_str::<CreateCompany>(r#"{"name":"Acme","owner":"x"}"#)
            .expect_err("campo desconocido");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn update_distinguishes_absent_from_null() {
        let empty: UpdateCompany = serde_json::from_str("{}").expect("cuerpo vacío válido");
        assert!(empty.is_empty());

        let cleared: UpdateCompany =
            serde_json::from_str(r#"{"notes":null}"#).expect("null válido");
        assert_eq!(cleared.notes, Some(None));
        assert!(!cleared.is_empty());

        let set: UpdateCompany =
            serde_json::from_str(r#"{"notes":"hola","name":"Acme"}"#).expect("valores válidos");
        assert_eq!(set.notes, Some(Some("hola".to_owned())));
        assert_eq!(set.name.as_deref(), Some("Acme"));
    }

    #[test]
    fn update_rejects_unknown_fields() {
        let error = serde_json::from_str::<UpdateCompany>(r#"{"deleted_at":"2026-01-01"}"#)
            .expect_err("deleted_at no se edita por PATCH");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn filters_default_to_fifty_items_and_updated_at_desc() {
        let query = CompanyFilters::default()
            .into_query()
            .expect("filtros vacíos válidos");
        assert_eq!(query.limit, DEFAULT_LIST_LIMIT);
        assert_eq!(query.sort, Sort::default());
        assert_eq!(query.sort.field, SortField::UpdatedAt);
        assert!(query.sort.descending);
        assert!(query.filter.q.is_none());
        assert!(!query.filter.include_archived);
    }

    #[test]
    fn filters_cap_limit_at_two_hundred_and_reject_zero() {
        let query = CompanyFilters {
            limit: Some(500),
            ..Default::default()
        }
        .into_query()
        .expect("limit alto se recorta");
        assert_eq!(query.limit, MAX_LIST_LIMIT);

        let error = CompanyFilters {
            limit: Some(0),
            ..Default::default()
        }
        .into_query()
        .expect_err("limit 0 no tiene sentido");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_parse_relationship_and_reject_unknown_values() {
        let query = CompanyFilters {
            relationship: Some(" Client ".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("relación válida");
        assert_eq!(query.filter.relationship, Some(Relationship::Client));

        let error = CompanyFilters {
            relationship: Some("customer".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("relación desconocida");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn filters_reject_invalid_sort_and_cursor() {
        let error = CompanyFilters {
            sort: Some("age".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect_err("sort no permitido");
        assert_eq!(error.code, "invalid_sort");

        let error = CompanyFilters {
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

        let error = CompanyFilters {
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
        let query = CompanyFilters {
            q: Some("  ACME  ".to_owned()),
            tag: Some("  Feria-2026 ".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("filtros válidos");
        assert_eq!(query.filter.q.as_deref(), Some("acme"));
        assert_eq!(query.filter.tag.as_deref(), Some("feria-2026"));
    }

    #[test]
    fn summary_exposes_iso_dates() {
        let company = Company {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            name: "Acme".to_owned(),
            legal_name: None,
            domain: Some("acme.es".to_owned()),
            website: None,
            industry: None,
            size: None,
            country: Some("ES".to_owned()),
            city: Some("Valencia".to_owned()),
            address: None,
            postal_code: None,
            phone: None,
            relationship: Relationship::Client,
            business_line_ids: vec!["bl-1".to_owned()],
            primary_business_line_id: Some("bl-1".to_owned()),
            owner_id: None,
            source: Some("manual".to_owned()),
            tags: vec!["inbound".to_owned()],
            notes: None,
            external_ids: HashMap::new(),
            merged_into: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        };

        let summary = CompanySummary::from_company(&company);
        assert_eq!(summary.updated_at, "2023-11-14T22:13:20Z");
        assert_eq!(summary.deleted_at, None);

        let json = serde_json::to_value(&summary).expect("el resumen debe serializar");
        assert_eq!(json["relationship"], "client");
        assert_eq!(json["updated_at"], "2023-11-14T22:13:20Z");
        assert!(json.get("website").is_none(), "los campos vacíos no viajan");
    }
}
