//! DTOs de `deals`: cuerpos de entrada, filtros y forma JSON de salida.
//!
//! Igual que en `activities` y `business_lines`, los cuerpos llevan
//! `deny_unknown_fields`: un typo es un `400`, no un campo que se pierde en
//! silencio. Los campos anulables del `PATCH` son `Option<Option<T>>` para
//! distinguir «ausente» (no se toca), «null» (se limpia) y «valor».
//!
//! La fila pública ([`DealSummary`]) expone `value` como **string decimal** y
//! las fechas como ISO-8601: nunca se serializa [`Deal`](super::model::Deal),
//! cuyo `Decimal128` y `bson::DateTime` viajarían como Extended JSON.

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{Deal, Stage};
use super::repo::{Cursor, ListFilter, Sort};

/// `limit` por defecto del listado (API.md §Convenciones).
pub const DEFAULT_LIST_LIMIT: u32 = 50;

/// `limit` máximo admitido; por encima se recorta a este valor.
pub const MAX_LIST_LIMIT: u32 = 200;

/// Cuerpo de `POST /api/deals`.
///
/// `title`, `company_id` y `business_line_id` son obligatorios (PRD D2). La
/// etapa, el importe y la moneda son opcionales; el servicio aplica `new`,
/// `EUR` y la probabilidad sugerida por etapa.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateDeal {
    /// Título visible; obligatorio y no vacío.
    pub title: String,
    /// Empresa existente y viva.
    pub company_id: String,
    /// Línea de negocio existente y activa.
    pub business_line_id: String,
    /// Etapa inicial; por defecto `new`.
    #[serde(default)]
    pub stage: Option<Stage>,
    /// Importe como string decimal (`"14500.00"`), no como número JSON.
    #[serde(default)]
    pub value: Option<String>,
    /// ISO-4217; por defecto `EUR`.
    #[serde(default)]
    pub currency: Option<String>,
    /// 0–100; sin valor se usa la sugerencia de la etapa.
    #[serde(default)]
    pub probability: Option<i32>,
    /// `YYYY-MM-DD`.
    #[serde(default)]
    pub expected_close_date: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub primary_contact_id: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Obligatorio si la etapa inicial es `lost`.
    #[serde(default)]
    pub lost_reason: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Cuerpo de `PATCH /api/deals/:id`: parcial y con `deny_unknown_fields`.
///
/// `stage` no es anulable: una oportunidad siempre tiene etapa. Moverla a
/// `lost` exige motivo (en el parche o el que ya tuviera) y entrar o salir de
/// `won`/`lost` ajusta `closed_at` en el servicio.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDeal {
    pub title: Option<String>,
    pub company_id: Option<String>,
    pub business_line_id: Option<String>,
    pub stage: Option<Stage>,
    pub currency: Option<String>,
    pub probability: Option<i32>,
    /// Motivo opcional del movimiento; viaja en el `meta` del evento.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub value: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub expected_close_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub owner_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub primary_contact_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub source: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub lost_reason: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub notes: Option<Option<String>>,
}

impl UpdateDeal {
    /// `true` si el cuerpo no incluye ningún campo editable.
    ///
    /// `note` solo acompaña a otros cambios (es el motivo del evento), así que
    /// un `{"note":"x"}` no es una actualización.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.company_id.is_none()
            && self.business_line_id.is_none()
            && self.stage.is_none()
            && self.currency.is_none()
            && self.probability.is_none()
            && self.value.is_none()
            && self.expected_close_date.is_none()
            && self.owner_id.is_none()
            && self.primary_contact_id.is_none()
            && self.source.is_none()
            && self.lost_reason.is_none()
            && self.notes.is_none()
    }
}

/// `won` o `lost`: lo único que acepta `POST /api/deals/:id/close`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseResult {
    Won,
    Lost,
}

impl CloseResult {
    /// Etapa en la que termina la oportunidad.
    pub const fn stage(self) -> Stage {
        match self {
            Self::Won => Stage::Won,
            Self::Lost => Stage::Lost,
        }
    }
}

/// Cuerpo de `POST /api/deals/:id/close`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseDeal {
    /// Resultado humano del cierre (PRD D8).
    pub result: CloseResult,
    /// Obligatorio cuando `result=lost` (PRD D6).
    #[serde(default)]
    pub lost_reason: Option<String>,
}

/// Filtros y paginación de `GET /api/deals`, tal y como llegan en la query.
///
/// `q` es una búsqueda de texto libre sobre `title` (regex escapada e
/// insensible a mayúsculas). No hay índice de texto en `deals`
/// (MODELO_DATOS §11), así que es un filtro para carteras pequeñas, no un
/// buscador global.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DealFilters {
    pub stage: Option<String>,
    pub business_line_id: Option<String>,
    pub company_id: Option<String>,
    pub owner_id: Option<String>,
    pub q: Option<String>,
    /// `-updated_at` (por defecto), `created_at`, `-created_at`.
    pub sort: Option<String>,
    /// Cursor opaco devuelto en `next_cursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Consulta de listado ya validada: lo que consume el repositorio.
#[derive(Debug, Clone)]
pub struct ListDeals {
    pub filter: ListFilter,
    pub sort: Sort,
    pub cursor: Option<Cursor>,
    pub limit: u32,
}

impl DealFilters {
    /// Valida los filtros y aplica los valores por defecto de paginación.
    pub fn into_query(self) -> Result<ListDeals, AppError> {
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
            Some(raw) if !raw.is_empty() => Sort::parse(raw)?,
            _ => Sort::default(),
        };

        let cursor = match self.cursor.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Cursor::decode(raw, sort)?),
            _ => None,
        };

        let stage = match self.stage.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => Some(Stage::parse(raw)?),
            _ => None,
        };

        Ok(ListDeals {
            filter: ListFilter {
                stage,
                business_line_id: self.business_line_id.as_deref().and_then(trimmed),
                company_id: self.company_id.as_deref().and_then(trimmed),
                owner_id: self.owner_id.as_deref().and_then(trimmed),
                q: self.q.as_deref().and_then(trimmed),
                include_archived: false,
            },
            sort,
            cursor,
            limit,
        })
    }
}

/// Texto recortado; `None` si queda vacío.
fn trimmed(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

/// Deserializa `null` como `Some(None)` en vez de `None`.
fn explicit_null<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Fila pública de un deal: lista, alta, `PATCH` y `close`.
///
/// `value` viaja como string decimal (`"14500.00"`) para no perder céntimos en
/// un `f64`, y las fechas como ISO-8601 UTC. Los opcionales se serializan como
/// `null` (no se omiten): el tablero y la ficha distinguen «sin importe» de
/// «campo ausente» sin tener que mirar el esquema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DealSummary {
    pub id: String,
    pub title: String,
    pub company_id: String,
    pub business_line_id: String,
    pub stage: Stage,
    /// Importe decimal como string, o `null`.
    pub value: Option<String>,
    pub currency: String,
    pub probability: i32,
    /// `YYYY-MM-DD` o `null`.
    pub expected_close_date: Option<String>,
    pub owner_id: Option<String>,
    pub primary_contact_id: Option<String>,
    pub source: Option<String>,
    pub lost_reason: Option<String>,
    /// ISO-8601 UTC o `null`.
    pub closed_at: Option<String>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub created_by: Option<String>,
    pub updated_by: Option<String>,
}

impl DealSummary {
    /// Proyecta el documento a la fila pública.
    pub fn from_deal(deal: &Deal) -> Self {
        Self {
            id: deal.id.clone(),
            title: deal.title.clone(),
            company_id: deal.company_id.clone(),
            business_line_id: deal.business_line_id.clone(),
            stage: deal.stage,
            value: deal.value.map(|value| value.to_string()),
            currency: deal.currency.clone(),
            probability: deal.probability,
            expected_close_date: deal.expected_close_date.clone(),
            owner_id: deal.owner_id.clone(),
            primary_contact_id: deal.primary_contact_id.clone(),
            source: deal.source.clone(),
            lost_reason: deal.lost_reason.clone(),
            closed_at: deal.closed_at.map(iso),
            notes: deal.notes.clone(),
            created_at: iso(deal.created_at),
            updated_at: iso(deal.updated_at),
            deleted_at: deal.deleted_at.map(iso),
            created_by: deal.created_by.clone(),
            updated_by: deal.updated_by.clone(),
        }
    }
}

impl From<&Deal> for DealSummary {
    fn from(deal: &Deal) -> Self {
        Self::from_deal(deal)
    }
}

/// `bson::DateTime` → ISO-8601 UTC. El fallback solo cubre fechas fuera del
/// rango representable en RFC 3339, que no pueden venir de un reloj real.
fn iso(value: mongodb::bson::DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

/// Empresa resumida tal y como la pinta la tarjeta del tablero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyRef {
    pub id: String,
    pub name: String,
}

/// Línea de negocio resumida: el color es lo que colorea la tarjeta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessLineRef {
    pub id: String,
    pub name: String,
    pub color: String,
}

/// Próxima acción abierta de una oportunidad.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextActionRef {
    pub id: String,
    pub title: String,
    /// ISO-8601 UTC.
    pub due_at: Option<String>,
}

/// Fila enriquecida de una oportunidad: los campos del deal aplanados más las
/// referencias que pinta la UI.
///
/// Es **la misma forma** en la lista, en el alta, en el `PATCH`, en el detalle y
/// en el pipeline: el `DealSummary` de la API pública siempre viaja con
/// `company`, `business_line` y `next_action` resueltos, así que ninguna vista
/// necesita una segunda consulta para pintar la tarjeta o la ficha.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DealRow {
    #[serde(flatten)]
    pub deal: DealSummary,
    /// `null` si la empresa está archivada o ya no existe.
    pub company: Option<CompanyRef>,
    /// `null` si la línea está archivada o ya no existe.
    pub business_line: Option<BusinessLineRef>,
    /// `null` si la oportunidad no tiene tareas abiertas.
    pub next_action: Option<NextActionRef>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::deals::repo::SortField;
    use std::collections::HashMap;

    #[test]
    fn create_requires_the_three_identifying_fields_and_rejects_unknown_ones() {
        let input: CreateDeal = serde_json::from_str(
            r#"{"title":"Implantación rutas","company_id":"c1","business_line_id":"l1"}"#,
        )
        .expect("cuerpo mínimo válido");
        assert_eq!(input.title, "Implantación rutas");
        assert!(input.stage.is_none());

        let error = serde_json::from_str::<CreateDeal>(r#"{"title":"x","company_id":"c1"}"#)
            .expect_err("business_line_id es obligatorio");
        assert!(error.to_string().contains("business_line_id"));

        let error = serde_json::from_str::<CreateDeal>(
            r#"{"title":"x","company_id":"c1","business_line_id":"l1","amount":"10"}"#,
        )
        .expect_err("un typo no se ignora");
        assert!(error.to_string().contains("unknown field"));

        assert!(
            serde_json::from_str::<CreateDeal>(
                r#"{"title":"x","company_id":"c1","business_line_id":"l1","stage":"New"}"#
            )
            .is_err(),
            "las etapas no se aceptan capitalizadas"
        );
    }

    #[test]
    fn update_distinguishes_absent_from_null() {
        let empty: UpdateDeal = serde_json::from_str("{}").expect("cuerpo vacío válido");
        assert!(empty.is_empty());

        let cleared: UpdateDeal =
            serde_json::from_str(r#"{"value":null,"expected_close_date":null,"lost_reason":null}"#)
                .expect("null válido");
        assert_eq!(cleared.value, Some(None));
        assert_eq!(cleared.expected_close_date, Some(None));
        assert_eq!(cleared.lost_reason, Some(None));
        assert!(!cleared.is_empty());

        let note_only: UpdateDeal = serde_json::from_str(r#"{"note":"Enviada"}"#).expect("válido");
        assert!(note_only.is_empty(), "note solo no cambia nada");

        let set: UpdateDeal =
            serde_json::from_str(r#"{"stage":"proposal","value":"14500.00","probability":75}"#)
                .expect("valores válidos");
        assert_eq!(set.stage, Some(Stage::Proposal));
        assert_eq!(set.value, Some(Some("14500.00".to_owned())));
        assert_eq!(set.probability, Some(75));

        assert!(
            serde_json::from_str::<UpdateDeal>(r#"{"closed_at":"2026-01-01"}"#).is_err(),
            "closed_at lo fija el servidor"
        );
    }

    #[test]
    fn close_parses_the_result_and_rejects_unknown_fields() {
        let won: CloseDeal = serde_json::from_str(r#"{"result":"won"}"#).expect("cuerpo mínimo");
        assert_eq!(won.result, CloseResult::Won);
        assert_eq!(won.result.stage(), Stage::Won);

        let lost: CloseDeal =
            serde_json::from_str(r#"{"result":"lost","lost_reason":"Sin presupuesto"}"#)
                .expect("motivo aceptado");
        assert_eq!(lost.result.stage(), Stage::Lost);
        assert_eq!(lost.lost_reason.as_deref(), Some("Sin presupuesto"));

        assert!(serde_json::from_str::<CloseDeal>(r#"{"result":"closed"}"#).is_err());
        assert!(serde_json::from_str::<CloseDeal>(r#"{"result":"won","stage":"lost"}"#).is_err());
    }

    #[test]
    fn filters_default_to_fifty_and_updated_at_desc() {
        let query = DealFilters::default()
            .into_query()
            .expect("filtros vacíos válidos");
        assert_eq!(query.limit, DEFAULT_LIST_LIMIT);
        assert_eq!(query.sort.field, SortField::UpdatedAt);
        assert!(query.sort.descending);
        assert!(query.filter.stage.is_none());
        assert!(query.filter.q.is_none());
        assert!(!query.filter.include_archived);
    }

    #[test]
    fn filters_cap_limit_and_parse_enums_and_q() {
        let query = DealFilters {
            limit: Some(500),
            stage: Some(" Qualified ".to_owned()),
            q: Some("  rutas  ".to_owned()),
            ..Default::default()
        }
        .into_query()
        .expect("filtros válidos");
        assert_eq!(query.limit, MAX_LIST_LIMIT);
        assert_eq!(query.filter.stage, Some(Stage::Qualified));
        assert_eq!(query.filter.q.as_deref(), Some("rutas"));

        assert_eq!(
            DealFilters {
                limit: Some(0),
                ..Default::default()
            }
            .into_query()
            .expect_err("limit 0")
            .code,
            "validation_failed"
        );
        assert_eq!(
            DealFilters {
                stage: Some("closed".to_owned()),
                ..Default::default()
            }
            .into_query()
            .expect_err("etapa inválida")
            .code,
            "validation_failed"
        );
    }

    #[test]
    fn filters_reject_invalid_sort_and_cursor() {
        assert_eq!(
            DealFilters {
                sort: Some("value".to_owned()),
                ..Default::default()
            }
            .into_query()
            .expect_err("campo sin keyset")
            .code,
            "invalid_sort"
        );
        assert_eq!(
            DealFilters {
                cursor: Some("no-es-un-cursor".to_owned()),
                ..Default::default()
            }
            .into_query()
            .expect_err("cursor corrupto")
            .code,
            "invalid_cursor"
        );
    }

    #[test]
    fn summary_exposes_decimal_strings_and_iso_dates() {
        let deal = Deal {
            id: "0193".to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "0193-company".to_owned(),
            business_line_id: "0193-line".to_owned(),
            stage: Stage::Proposal,
            value: Some("14500.00".parse().expect("decimal")),
            currency: "EUR".to_owned(),
            probability: 80,
            expected_close_date: Some("2026-12-20".to_owned()),
            owner_id: None,
            primary_contact_id: None,
            source: Some("referral".to_owned()),
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: None,
            notes: None,
            created_at: mongodb::bson::DateTime::from_millis(1_700_000_000_000),
            updated_at: mongodb::bson::DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let json = serde_json::to_value(DealSummary::from_deal(&deal)).expect("serializa");
        assert_eq!(json["value"], "14500.00");
        assert_eq!(json["stage"], "proposal");
        assert_eq!(json["expected_close_date"], "2026-12-20");
        assert_eq!(json["created_at"], "2023-11-14T22:13:20Z");
        assert!(json["lost_reason"].is_null());
        assert!(json["closed_at"].is_null());
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn filters_validate_the_query_string_shape() {
        let error = serde_json::from_str::<DealFilters>(r#"{"stages":"won"}"#)
            .expect_err("filtro desconocido");
        assert!(error.to_string().contains("unknown field"));

        assert!(
            serde_json::from_str::<DealFilters>(
                r#"{"business_line_id":"l1","include_archived":true}"#
            )
            .is_err(),
            "include_archived no existe en deals"
        );
    }
}
