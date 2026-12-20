//! Catálogo comercial, reglas de descuento y ofertas versionadas.
//!
//! Los importes se guardan como texto decimal para mantener el contrato JSON del
//! CRM y evitar floats. La aritmética usa céntimos enteros y rechaza valores que
//! no caben en i64.

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::Database;
use mongodb::bson::{Bson, DateTime, Document, doc};
use serde::{Deserialize, Serialize};

use crate::auth::extractors::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

pub const CATALOG: &str = "catalog_items";
pub const RULES: &str = "discount_rules";
pub const OFFERS: &str = "offers";
pub const OFFER_EVENTS: &str = "offer_events";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogItemInput {
    pub code: String,
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub business_line_id: Option<String>,
    pub unit: String,
    pub base_price: String,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default = "default_true")]
    pub active: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscountRuleInput {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub catalog_item_ids: Vec<String>,
    #[serde(default)]
    pub deal_stages: Vec<String>,
    #[serde(default)]
    pub min_subtotal: Option<String>,
    pub kind: String,
    pub value: String,
    #[serde(default)]
    pub stackable: bool,
    #[serde(default)]
    pub approval_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferInput {
    pub company_id: String,
    #[serde(default)]
    pub contact_ids: Vec<String>,
    pub currency: String,
    #[serde(default)]
    pub valid_until: Option<String>,
    #[serde(default)]
    pub terms: Option<String>,
    #[serde(default)]
    pub internal_notes: Option<String>,
    pub lines: Vec<OfferLineInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferLineInput {
    pub catalog_item_id: String,
    pub quantity: String,
    #[serde(default)]
    pub discount: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuoteLine {
    pub catalog_item_id: String,
    pub code: String,
    pub name: String,
    pub unit: String,
    pub quantity: String,
    pub unit_price: String,
    pub discount: String,
    pub subtotal: String,
    pub applied_rule_id: Option<String>,
    pub applied_rule_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuoteResponse {
    pub deal_id: String,
    pub currency: String,
    pub lines: Vec<QuoteLine>,
    pub subtotal: String,
    pub discount_total: String,
    pub total: String,
    pub evaluated_rules: Vec<serde_json::Value>,
}

pub fn offers_routes() -> Router<AppState> {
    Router::new()
        .route("/catalog-items", get(list_catalog).post(create_catalog))
        .route("/discount-rules", get(list_rules).post(create_rule))
        .route(
            "/deals/{deal_id}/offers",
            get(list_offers).post(create_offer),
        )
        .route("/deals/{deal_id}/offers/quote", post(quote_offer))
        .route("/offers/{id}/propose", post(propose_offer))
        .route("/offers/{id}/accept", post(accept_offer))
        .route("/offers/{id}/history", get(offer_history))
}

async fn list_catalog(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<Document>>, AppError> {
    let rows = state
        .db
        .collection::<Document>(CATALOG)
        .find(doc! { "active": true })
        .sort(doc! { "name": 1_i32 })
        .await
        .map_err(db_error)?;
    use futures_util::TryStreamExt;
    Ok(Json(rows.try_collect().await.map_err(db_error)?))
}

async fn create_catalog(
    State(state): State<AppState>,
    user: AuthUser,
    body: Result<Json<CatalogItemInput>, JsonRejection>,
) -> Result<(StatusCode, Json<Document>), AppError> {
    let Json(input) = body
        .map_err(|e| AppError::new("validation_failed", StatusCode::BAD_REQUEST, e.to_string()))?;
    let now = DateTime::now();
    let id = uuid::Uuid::now_v7().to_string();
    let mut item = doc! {
        "_id": &id, "code": input.code.trim(), "name": input.name.trim(), "kind": input.kind,
        "unit": input.unit, "base_price": input.base_price, "currency": input.currency.to_ascii_uppercase(),
        "active": input.active, "created_at": now, "updated_at": now, "created_by": &user.id,
    };
    if !valid_money(item.get_str("base_price").unwrap_or("")) {
        return Err(validation("base_price debe ser decimal positivo"));
    }
    if let Some(value) = input.description {
        item.insert("description", value);
    }
    if let Some(value) = input.business_line_id {
        item.insert("business_line_id", value);
    }
    state
        .db
        .collection::<Document>(CATALOG)
        .insert_one(item.clone())
        .await
        .map_err(db_error)?;
    Ok((StatusCode::CREATED, Json(item)))
}

async fn list_rules(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<Document>>, AppError> {
    let rows = state
        .db
        .collection::<Document>(RULES)
        .find(doc! { "active": true })
        .sort(doc! { "priority": -1_i32 })
        .await
        .map_err(db_error)?;
    use futures_util::TryStreamExt;
    Ok(Json(rows.try_collect().await.map_err(db_error)?))
}

async fn create_rule(
    State(state): State<AppState>,
    user: AuthUser,
    body: Result<Json<DiscountRuleInput>, JsonRejection>,
) -> Result<(StatusCode, Json<Document>), AppError> {
    let Json(input) = body
        .map_err(|e| AppError::new("validation_failed", StatusCode::BAD_REQUEST, e.to_string()))?;
    if input.kind != "percent_max" && input.kind != "fixed_max" {
        return Err(validation("kind debe ser percent_max o fixed_max"));
    }
    if !valid_money(&input.value) {
        return Err(validation("value debe ser decimal positivo"));
    }
    let now = DateTime::now();
    let id = uuid::Uuid::now_v7().to_string();
    let rule = doc! {
        "_id": &id, "name": input.name.trim(), "description": input.description, "priority": input.priority,
        "active": input.active, "catalog_item_ids": input.catalog_item_ids, "deal_stages": input.deal_stages,
        "min_subtotal": input.min_subtotal, "kind": input.kind, "value": input.value,
        "stackable": input.stackable, "approval_mode": input.approval_mode.unwrap_or_else(|| "automatic".to_owned()),
        "created_at": now, "updated_at": now, "created_by": &user.id,
    };
    state
        .db
        .collection::<Document>(RULES)
        .insert_one(rule.clone())
        .await
        .map_err(db_error)?;
    Ok((StatusCode::CREATED, Json(rule)))
}

async fn quote_offer(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(deal_id): Path<String>,
    body: Result<Json<OfferInput>, JsonRejection>,
) -> Result<Json<QuoteResponse>, AppError> {
    Ok(Json(
        calculate(
            &state.db,
            &deal_id,
            body.map_err(|e| {
                AppError::new("validation_failed", StatusCode::BAD_REQUEST, e.to_string())
            })?
            .0,
        )
        .await?,
    ))
}

async fn create_offer(
    State(state): State<AppState>,
    user: AuthUser,
    Path(deal_id): Path<String>,
    body: Result<Json<OfferInput>, JsonRejection>,
) -> Result<(StatusCode, Json<Document>), AppError> {
    let Json(input) = body
        .map_err(|e| AppError::new("validation_failed", StatusCode::BAD_REQUEST, e.to_string()))?;
    let quote = calculate(&state.db, &deal_id, input.clone()).await?;
    let id = uuid::Uuid::now_v7().to_string();
    let now = DateTime::now();
    let mut offer = doc! {
        "_id": &id, "deal_id": &deal_id, "company_id": input.company_id, "contact_ids": input.contact_ids,
        "version": 1_i32, "status": "draft", "currency": quote.currency, "valid_until": input.valid_until,
        "lines": mongodb::bson::to_bson(&quote.lines).map_err(|e| AppError::internal(e.to_string()))?,
        "subtotal": &quote.subtotal, "discount_total": &quote.discount_total, "total": &quote.total,
        "terms": input.terms, "internal_notes": input.internal_notes, "created_by": &user.id,
        "created_at": now, "updated_at": now,
    };
    state
        .db
        .collection::<Document>(OFFERS)
        .insert_one(offer.clone())
        .await
        .map_err(db_error)?;
    state.db.collection::<Document>(OFFER_EVENTS).insert_one(doc! {
        "_id": uuid::Uuid::now_v7().to_string(), "offer_id": &id, "action": "created", "actor_id": &user.id,
        "at": now, "snapshot": &offer,
    }).await.map_err(db_error)?;
    offer.insert(
        "evaluated_rules",
        mongodb::bson::to_bson(&quote.evaluated_rules).unwrap_or(Bson::Array(vec![])),
    );
    Ok((StatusCode::CREATED, Json(offer)))
}

async fn list_offers(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(deal_id): Path<String>,
) -> Result<Json<Vec<Document>>, AppError> {
    let rows = state
        .db
        .collection::<Document>(OFFERS)
        .find(doc! { "deal_id": deal_id })
        .sort(doc! { "created_at": -1_i32 })
        .await
        .map_err(db_error)?;
    use futures_util::TryStreamExt;
    Ok(Json(rows.try_collect().await.map_err(db_error)?))
}

async fn propose_offer(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Document>, AppError> {
    transition(&state.db, &id, "proposed", &user.id).await
}
async fn accept_offer(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Document>, AppError> {
    transition(&state.db, &id, "accepted", &user.id).await
}

async fn transition(
    db: &Database,
    id: &str,
    status: &str,
    actor: &str,
) -> Result<Json<Document>, AppError> {
    let now = DateTime::now();
    let offers = db.collection::<Document>(OFFERS);
    let offer = offers
        .find_one_and_update(
            doc! { "_id": id, "status": { "$in": ["draft", "proposed"] } },
            doc! { "$set": { "status": status, "updated_at": now } },
        )
        .await
        .map_err(db_error)?
        .ok_or_else(|| {
            AppError::not_found(format!("oferta no encontrada o no transicionable: {id}"))
        })?;
    db.collection::<Document>(OFFER_EVENTS).insert_one(doc! { "_id": uuid::Uuid::now_v7().to_string(), "offer_id": id, "action": status, "actor_id": actor, "at": now, "snapshot": &offer }).await.map_err(db_error)?;
    Ok(Json(offer))
}

async fn offer_history(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<Document>>, AppError> {
    let rows = state
        .db
        .collection::<Document>(OFFER_EVENTS)
        .find(doc! { "offer_id": id })
        .sort(doc! { "at": 1_i32 })
        .await
        .map_err(db_error)?;
    use futures_util::TryStreamExt;
    Ok(Json(rows.try_collect().await.map_err(db_error)?))
}

async fn calculate(
    db: &Database,
    deal_id: &str,
    input: OfferInput,
) -> Result<QuoteResponse, AppError> {
    if input.lines.is_empty() {
        return Err(validation("lines no puede estar vacío"));
    }
    let catalog = db.collection::<Document>(CATALOG);
    let rules = db.collection::<Document>(RULES);
    let mut lines = Vec::new();
    let mut subtotal = 0_i64;
    let mut discount_total = 0_i64;
    let mut evaluated = Vec::new();
    for line in input.lines {
        let item = catalog
            .find_one(doc! { "_id": &line.catalog_item_id, "active": true })
            .await
            .map_err(db_error)?
            .ok_or_else(|| {
                AppError::not_found(format!(
                    "producto o servicio no encontrado: {}",
                    line.catalog_item_id
                ))
            })?;
        let qty = parse_cents(&line.quantity)?;
        let unit = parse_cents(
            item.get_str("base_price")
                .map_err(|_| validation("catalog item sin base_price"))?,
        )?;
        let gross = qty
            .checked_mul(unit)
            .and_then(|v| v.checked_div(100))
            .ok_or_else(|| validation("importe fuera de rango"))?;
        let mut discount = line
            .discount
            .as_deref()
            .map(parse_cents)
            .transpose()?
            .unwrap_or(0);
        let mut applied_id = None;
        let mut applied_name = None;
        let mut cursor = rules
            .find(doc! { "active": true })
            .sort(doc! { "priority": -1_i32 })
            .await
            .map_err(db_error)?;
        use futures_util::TryStreamExt;
        while let Some(rule) = cursor.try_next().await.map_err(db_error)? {
            let ids = rule.get_array("catalog_item_ids").ok();
            if ids
                .map(|a| {
                    !a.is_empty()
                        && !a
                            .iter()
                            .any(|v| v.as_str() == Some(line.catalog_item_id.as_str()))
                })
                .unwrap_or(false)
            {
                continue;
            }
            let kind = rule.get_str("kind").unwrap_or("");
            let value = parse_cents(rule.get_str("value").unwrap_or("0"))?;
            let candidate = if kind == "percent_max" {
                gross.checked_mul(value).and_then(|v| v.checked_div(10000))
            } else if kind == "fixed_max" {
                Some(value.min(gross))
            } else {
                None
            };
            if let Some(candidate) = candidate
                && candidate > discount
            {
                discount = candidate;
                applied_id = rule.get_str("_id").ok().map(str::to_owned);
                applied_name = rule.get_str("name").ok().map(str::to_owned);
                evaluated.push(serde_json::json!({"rule_id": applied_id, "matched": true, "result": "selected"}));
                break;
            }
        }
        let net = gross
            .checked_sub(discount)
            .ok_or_else(|| validation("descuento superior al importe"))?;
        subtotal = subtotal
            .checked_add(gross)
            .ok_or_else(|| validation("subtotal fuera de rango"))?;
        discount_total = discount_total
            .checked_add(discount)
            .ok_or_else(|| validation("descuento fuera de rango"))?;
        lines.push(QuoteLine {
            catalog_item_id: line.catalog_item_id,
            code: item.get_str("code").unwrap_or("").to_owned(),
            name: item.get_str("name").unwrap_or("").to_owned(),
            unit: item.get_str("unit").unwrap_or("").to_owned(),
            quantity: format_cents(qty),
            unit_price: format_cents(unit),
            discount: format_cents(discount),
            subtotal: format_cents(net),
            applied_rule_id: applied_id,
            applied_rule_name: applied_name,
        });
    }
    Ok(QuoteResponse {
        deal_id: deal_id.to_owned(),
        currency: input.currency.to_ascii_uppercase(),
        lines,
        subtotal: format_cents(subtotal),
        discount_total: format_cents(discount_total),
        total: format_cents(subtotal - discount_total),
        evaluated_rules: evaluated,
    })
}

fn parse_cents(raw: &str) -> Result<i64, AppError> {
    let value = raw.trim();
    let parts: Vec<_> = value.split('.').collect();
    if parts.len() > 2 || value.starts_with('-') || value.is_empty() {
        return Err(validation("importe decimal inválido"));
    }
    let whole: i64 = parts[0]
        .parse()
        .map_err(|_| validation("importe decimal inválido"))?;
    let fraction = parts.get(1).map(|v| v.as_bytes()).unwrap_or_default();
    if fraction.len() > 2 || !fraction.iter().all(u8::is_ascii_digit) {
        return Err(validation("importe decimal inválido"));
    }
    let cents = match fraction.len() {
        0 => 0,
        1 => ((fraction[0] - b'0') as i64) * 10,
        _ => ((fraction[0] - b'0') as i64) * 10 + (fraction[1] - b'0') as i64,
    };
    whole
        .checked_mul(100)
        .and_then(|v| v.checked_add(cents))
        .ok_or_else(|| validation("importe fuera de rango"))
}
fn format_cents(value: i64) -> String {
    format!("{}.{:02}", value / 100, value.abs() % 100)
}
fn valid_money(raw: &str) -> bool {
    parse_cents(raw).map(|v| v >= 0).unwrap_or(false)
}
fn validation(message: &str) -> AppError {
    AppError::new("validation_failed", StatusCode::BAD_REQUEST, message)
}
fn db_error<E: std::fmt::Display>(error: E) -> AppError {
    AppError::internal(format!("mongo: {error}"))
}
fn default_true() -> bool {
    true
}
fn default_kind() -> String {
    "service".to_owned()
}
fn default_currency() -> String {
    "EUR".to_owned()
}

// Keep the rejection type in the module's public surface for route composition.
#[allow(dead_code)]
fn _path_error(_: PathRejection) {}
