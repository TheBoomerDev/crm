//! Agregación del pipeline (PRD D7, MODELO_DATOS §13).
//!
//! `GET /api/pipeline` devuelve **las seis columnas** siempre, aunque estén
//! vacías, para que el tablero no tenga que inventar las etapas. Cada columna
//! lleva `count`, `value_by_currency` (mapa `moneda → suma decimal en string`,
//! nunca un `f64`) y sus items, con la empresa, la línea de negocio y la
//! próxima acción ya resueltas: la vista se pinta con **un** request.
//!
//! Los contadores y las sumas se calculan sobre **los mismos documentos** que
//! se devuelven como items, así que el total de una columna no puede discrepar
//! de su contenido (gate de F5). La suma se hace con aritmética entera de
//! escala fija sobre el string decimal del `Decimal128`, no con coma flotante.
//!
//! La próxima acción de una oportunidad es la tarea abierta con `due_at` más
//! próximo ligada por `deal_id`; se resuelve con una sola consulta a
//! `activities` para todas las oportunidades de la respuesta.
//!
//! [`enrich`] es la pieza compartida con las rutas: la lista, el alta, el
//! `PATCH`, el cierre y la ficha devuelven la **misma** fila enriquecida
//! ([`DealRow`]), no solo el tablero.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, doc};
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::auth::extractors::AuthUser;
use crate::domain::activities::Activity;
use crate::domain::business_lines::{BusinessLine, BusinessLineRepo};
use crate::domain::companies::{Company, CompanyRepo};
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{BusinessLineRef, CompanyRef, DealRow, DealSummary, NextActionRef};
use super::model::{Deal, Stage};
use super::repo::{DealRepo, ListFilter};

/// Filtros de `GET /api/pipeline`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PipelineFilters {
    pub business_line_id: Option<String>,
    pub owner_id: Option<String>,
}

impl PipelineFilters {
    /// Ids recortados; un parámetro en blanco es «sin filtro».
    fn into_filter(self) -> ListFilter {
        ListFilter {
            business_line_id: self.business_line_id.as_deref().and_then(trimmed),
            owner_id: self.owner_id.as_deref().and_then(trimmed),
            include_archived: false,
            ..Default::default()
        }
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

/// Una columna del tablero.
#[derive(Debug, Clone, Serialize)]
pub struct PipelineColumn {
    pub stage: Stage,
    pub count: u64,
    /// `moneda → suma decimal` (string, nunca `f64`); `{}` si no hay importes.
    pub value_by_currency: BTreeMap<String, String>,
    pub items: Vec<DealRow>,
}

/// Respuesta de `GET /api/pipeline`: las seis columnas en el orden del embudo.
#[derive(Debug, Clone, Serialize)]
pub struct PipelineResponse {
    pub columns: Vec<PipelineColumn>,
}

/// Servicio de la vista de pipeline.
#[derive(Debug, Clone)]
pub struct PipelineService {
    db: Database,
    deals: DealRepo,
}

impl PipelineService {
    /// Servicio sobre la base de datos configurada.
    pub fn from_db(db: &Database) -> Self {
        Self {
            db: db.clone(),
            deals: DealRepo::new(db),
        }
    }

    /// Construye las seis columnas con sus items y sus totales.
    pub async fn build(&self, filters: PipelineFilters) -> Result<PipelineResponse, AppError> {
        let deals = self.deals.pipeline(&filters.into_filter()).await?;
        let rows = enrich(&self.db, &deals).await?;

        let mut buckets: BTreeMap<&'static str, Vec<&Deal>> = Stage::ALL
            .iter()
            .map(|stage| (stage.as_str(), Vec::new()))
            .collect();

        for deal in &deals {
            if let Some(bucket) = buckets.get_mut(deal.stage.as_str()) {
                bucket.push(deal);
            }
        }

        let mut columns = Vec::with_capacity(Stage::ALL.len());
        for stage in Stage::ALL {
            let bucket = buckets
                .get(stage.as_str())
                .map(Vec::as_slice)
                .unwrap_or_default();

            let mut totals: BTreeMap<String, Amount> = BTreeMap::new();
            let mut items = Vec::with_capacity(bucket.len());

            for deal in bucket {
                if let Some(value) = deal.value.map(|value| value.to_string())
                    && let Some(amount) = Amount::parse(&value)
                {
                    totals
                        .entry(deal.currency.clone())
                        .and_modify(|total| total.add(amount))
                        .or_insert(amount);
                }

                if let Some(row) = rows.get(&deal.id) {
                    items.push(row.clone());
                }
            }

            columns.push(PipelineColumn {
                stage,
                count: items.len() as u64,
                value_by_currency: totals
                    .into_iter()
                    .map(|(currency, amount)| (currency, amount.render()))
                    .collect(),
                items,
            });
        }

        Ok(PipelineResponse { columns })
    }
}

/// Resuelve empresa, línea y próxima acción de un conjunto de oportunidades con
/// tres consultas en total (una por colección), no una por deal.
///
/// Es público porque las rutas devuelven la misma fila enriquecida en la lista,
/// el alta, el `PATCH`, el cierre y la ficha.
pub async fn enrich(db: &Database, deals: &[Deal]) -> Result<HashMap<String, DealRow>, AppError> {
    let companies = companies_for(db, deals).await?;
    let lines = lines_for(db, deals).await?;
    let next_actions = next_actions_for(db, deals).await?;

    Ok(deals
        .iter()
        .map(|deal| {
            (
                deal.id.clone(),
                DealRow {
                    deal: DealSummary::from_deal(deal),
                    company: companies.get(&deal.company_id).map(|company| CompanyRef {
                        id: company.id.clone(),
                        name: company.name.clone(),
                    }),
                    business_line: lines
                        .get(&deal.business_line_id)
                        .map(|line| BusinessLineRef {
                            id: line.id.clone(),
                            name: line.name.clone(),
                            color: line.color.clone(),
                        }),
                    next_action: next_actions.get(&deal.id).cloned(),
                },
            )
        })
        .collect())
}

/// Fila enriquecida de **una** oportunidad (alta, `PATCH`, cierre y detalle).
pub async fn row_for(db: &Database, deal: &Deal) -> Result<DealRow, AppError> {
    let mut rows = enrich(db, std::slice::from_ref(deal)).await?;
    rows.remove(&deal.id)
        .ok_or_else(|| AppError::internal("no se pudo enriquecer la oportunidad recién leída"))
}

/// Empresas de los deals, en una sola consulta.
async fn companies_for(
    db: &Database,
    deals: &[Deal],
) -> Result<HashMap<String, Company>, AppError> {
    let ids: Vec<String> = deals
        .iter()
        .map(|deal| deal.company_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let collection: Collection<Company> = CompanyRepo::new(db).collection().clone();
    let found: Vec<Company> = collection
        .find(doc! { "_id": { "$in": &ids } })
        .await
        .map_err(|err| {
            AppError::internal(format!("mongo: no se pudieron leer las empresas: {err}"))
        })?
        .try_collect()
        .await
        .map_err(|err| {
            AppError::internal(format!("mongo: no se pudieron leer las empresas: {err}"))
        })?;

    Ok(found
        .into_iter()
        .map(|company| (company.id.clone(), company))
        .collect())
}

/// Líneas de negocio de los deals, en una sola consulta.
async fn lines_for(
    db: &Database,
    deals: &[Deal],
) -> Result<HashMap<String, BusinessLine>, AppError> {
    let ids: Vec<String> = deals
        .iter()
        .map(|deal| deal.business_line_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let collection: Collection<BusinessLine> = BusinessLineRepo::new(db).collection().clone();
    let found: Vec<BusinessLine> = collection
        .find(doc! { "_id": { "$in": &ids } })
        .await
        .map_err(|err| AppError::internal(format!("mongo: no se pudieron leer las líneas: {err}")))?
        .try_collect()
        .await
        .map_err(|err| {
            AppError::internal(format!("mongo: no se pudieron leer las líneas: {err}"))
        })?;

    Ok(found
        .into_iter()
        .map(|line| (line.id.clone(), line))
        .collect())
}

/// Próxima acción abierta (la de `due_at` más próximo) por `deal_id`.
async fn next_actions_for(
    db: &Database,
    deals: &[Deal],
) -> Result<HashMap<String, NextActionRef>, AppError> {
    let ids: Vec<String> = deals.iter().map(|deal| deal.id.clone()).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let collection: Collection<Activity> = crate::domain::activities::ActivityRepo::new(db)
        .collection()
        .clone();

    let tasks: Vec<Activity> = collection
        .find(doc! {
            "kind": "task",
            "status": "open",
            "deal_id": { "$in": &ids },
            "deleted_at": Bson::Null,
        })
        .sort(doc! { "due_at": 1_i32, "_id": 1_i32 })
        .await
        .map_err(|err| AppError::internal(format!("mongo: no se pudieron leer las tareas: {err}")))?
        .try_collect()
        .await
        .map_err(|err| {
            AppError::internal(format!("mongo: no se pudieron leer las tareas: {err}"))
        })?;

    // El orden ya es `due_at` ascendente: la primera tarea de cada deal es su
    // próxima acción.
    let mut next: HashMap<String, NextActionRef> = HashMap::new();
    for task in tasks {
        let Some(deal_id) = task.deal_id.clone() else {
            continue;
        };
        next.entry(deal_id).or_insert_with(|| NextActionRef {
            id: task.id.clone(),
            title: task.title.clone(),
            due_at: task.due_at.map(iso),
        });
    }

    Ok(next)
}

/// Monta `GET /api/pipeline` en el router de `/api`.
///
/// Va suelto (no anidado bajo `/deals`) porque la ruta documentada es
/// `/api/pipeline` (API.md §Oportunidades y pipeline).
pub fn pipeline_routes() -> Router<AppState> {
    Router::new().route("/pipeline", get(get_pipeline))
}

/// `GET /api/pipeline?business_line_id=&owner_id=`.
async fn get_pipeline(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<PipelineFilters>, QueryRejection>,
) -> Result<Json<PipelineResponse>, AppError> {
    let filters = params.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })?;

    Ok(Json(
        PipelineService::from_db(&state.db).build(filters).await?,
    ))
}

/// `bson::DateTime` → ISO-8601 UTC.
fn iso(value: mongodb::bson::DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

/// Suma decimal exacta con aritmética entera de escala fija.
///
/// `Decimal128` no implementa `Add` y convertir a `f64` perdería céntimos, así
/// que el agregado se hace sobre el string decimal: `units` es el entero sin
/// punto y `scale` los decimales. La escala final es la mayor de las sumadas,
/// que es lo que un humano espera al sumar importes con distinto número de
/// decimales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Amount {
    negative: bool,
    units: i128,
    scale: u32,
}

impl Amount {
    /// Parsea `-?digits(.digits)?([eE][+-]?digits)?`.
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }

        let (negative, body) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw.strip_prefix('+').unwrap_or(raw)),
        };
        let body = body.trim();
        if body.is_empty() {
            return None;
        }

        let (mantissa, exponent) = match body.find(['e', 'E']) {
            Some(index) => (&body[..index], body[index + 1..].parse::<i64>().ok()?),
            None => (body, 0),
        };

        let mut parts = mantissa.split('.');
        let integer = parts.next().unwrap_or_default();
        let fraction = parts.next().unwrap_or_default();
        if parts.next().is_some() {
            return None;
        }
        if integer.is_empty() && fraction.is_empty() {
            return None;
        }
        if !integer.chars().all(|c| c.is_ascii_digit())
            || !fraction.chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }

        let digits_text = format!("{integer}{fraction}");
        let digits = digits_text.trim_start_matches('0');
        let mut units = if digits.is_empty() {
            0
        } else {
            digits.parse::<i128>().ok()?
        };

        let mut scale = fraction.len() as i64 - exponent;
        if scale < 0 {
            units = units.checked_mul(10_i128.checked_pow((-scale) as u32)?)?;
            scale = 0;
        }
        if scale > 38 {
            return None;
        }

        Some(Self {
            negative,
            units,
            scale: scale as u32,
        })
    }

    /// Suma alineando escalas; el resultado queda en la mayor de las dos.
    fn add(&mut self, other: Self) {
        let scale = self.scale.max(other.scale);
        let left = self.rescaled(scale);
        let right = other.rescaled(scale);

        let left = if self.negative { -left } else { left };
        let right = if other.negative { -right } else { right };
        let total = left.saturating_add(right);

        self.negative = total < 0;
        self.units = total.unsigned_abs() as i128;
        self.scale = scale;
    }

    fn rescaled(&self, scale: u32) -> i128 {
        let factor = 10_i128
            .checked_pow(scale.saturating_sub(self.scale))
            .unwrap_or(1);
        self.units.saturating_mul(factor)
    }

    /// String decimal con **la escala acumulada** (`1250.75`, `15000.00`).
    fn render(&self) -> String {
        let digits = self.units.to_string();
        let scale = self.scale as usize;
        let body = if scale == 0 {
            digits
        } else if digits.len() <= scale {
            format!("0.{}{}", "0".repeat(scale - digits.len()), digits)
        } else {
            let split = digits.len() - scale;
            format!("{}.{}", &digits[..split], &digits[split..])
        };

        if self.negative && self.units != 0 {
            format!("-{body}")
        } else {
            body
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_deal(stage: Stage) -> Deal {
        let now = mongodb::bson::DateTime::from_millis(1_700_000_000_000);
        Deal {
            id: "0193".to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "company-1".to_owned(),
            business_line_id: "line-1".to_owned(),
            stage,
            value: Some("14500.00".parse().expect("decimal")),
            currency: "EUR".to_owned(),
            probability: stage.probability(),
            expected_close_date: Some("2026-12-20".to_owned()),
            owner_id: None,
            primary_contact_id: None,
            source: None,
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: None,
            notes: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn amounts_sum_exactly_across_scales() {
        let mut total = Amount::parse("1000.50").expect("válido");
        total.add(Amount::parse("250.25").expect("válido"));
        assert_eq!(total.render(), "1250.75");

        let mut whole = Amount::parse("14500").expect("válido");
        whole.add(Amount::parse("0.99").expect("válido"));
        assert_eq!(whole.render(), "14500.99");

        let mut cents = Amount::parse("0.10").expect("válido");
        cents.add(Amount::parse("0.20").expect("válido"));
        assert_eq!(cents.render(), "0.30", "sin errores de coma flotante");

        let mut cancel = Amount::parse("10.00").expect("válido");
        cancel.add(Amount::parse("-10.00").expect("válido"));
        assert_eq!(cancel.render(), "0.00");
    }

    #[test]
    fn amounts_accept_exponents_and_reject_garbage() {
        assert_eq!(
            Amount::parse("1.05E+3").map(|a| a.render()).as_deref(),
            Some("1050")
        );
        assert_eq!(
            Amount::parse("1.5e-2").map(|a| a.render()).as_deref(),
            Some("0.015")
        );
        for raw in ["", "abc", "1,5", "1.2.3", "1e", "."] {
            assert!(Amount::parse(raw).is_none(), "raw={raw}");
        }
    }

    #[test]
    fn filters_are_deny_unknown_and_trim_values() {
        assert!(
            serde_json::from_str::<PipelineFilters>(r#"{"stage":"won"}"#).is_err(),
            "un filtro que no aplica no se ignora"
        );

        let filter = PipelineFilters {
            business_line_id: Some("  line-1  ".to_owned()),
            owner_id: Some("   ".to_owned()),
        }
        .into_filter();
        assert_eq!(filter.business_line_id.as_deref(), Some("line-1"));
        assert!(filter.owner_id.is_none());
        assert!(!filter.include_archived);
    }

    #[test]
    fn an_enriched_row_flattens_the_deal_and_keeps_references() {
        let item = DealRow {
            deal: DealSummary::from_deal(&sample_deal(Stage::Proposal)),
            company: Some(CompanyRef {
                id: "company-1".to_owned(),
                name: "Acme".to_owned(),
            }),
            business_line: Some(BusinessLineRef {
                id: "line-1".to_owned(),
                name: "Rutas".to_owned(),
                color: "#0ea5e9".to_owned(),
            }),
            next_action: None,
        };

        let json = serde_json::to_value(&item).expect("serializa");
        assert_eq!(json["id"], "0193");
        assert_eq!(json["title"], "Implantación rutas");
        assert_eq!(json["value"], "14500.00");
        assert_eq!(json["company"]["name"], "Acme");
        assert_eq!(json["business_line"]["color"], "#0ea5e9");
        assert!(json["next_action"].is_null());
    }
}
