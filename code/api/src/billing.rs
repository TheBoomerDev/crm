//! Managed prepaid Stripe credit packs. No subscription or portal semantics.
use crate::{
    auth::extractors::AuthUser,
    config::BillingMode,
    error::AppError,
    state::AppState,
    wallet::{ManagedWalletStore, MongoWalletStore},
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use hmac::{Hmac, Mac};
use mongodb::bson::{DateTime, Document, doc};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const BILLING_EVENTS: &str = "billing_events";
pub const BILLING_CUSTOMERS: &str = "billing_customers";

#[derive(Debug, Serialize)]
struct WalletEntryOutput {
    entry_type: String,
    units: i64,
    at: String,
}

#[derive(Debug, Serialize)]
struct WalletOutput {
    available: u64,
    ledger: Vec<WalletEntryOutput>,
    approved_pack_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckoutInput {
    pack_id: String,
}
#[derive(Debug, Serialize)]
struct CheckoutOutput {
    url: String,
    session_id: String,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/wallet", get(wallet))
        .route("/checkout", post(checkout))
        .route("/webhook", post(webhook))
}

async fn wallet(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<WalletOutput>, AppError> {
    managed(&state)?;
    let wallet = MongoWalletStore::new(state.db.clone());
    let balance = wallet
        .balance(user.id.clone(), user.id.clone())
        .await
        .map_err(|error| AppError::service(error.to_string()))?;

    let mut rows = state
        .db
        .collection::<Document>("wallet_ledger")
        .find(doc! { "tenantId": &user.id, "orgId": &user.id })
        .sort(doc! { "at": -1_i32 })
        .limit(20)
        .await
        .map_err(db_error)?;
    let mut ledger = Vec::new();
    while rows.advance().await.map_err(db_error)? {
        let row: Document = rows.deserialize_current().map_err(db_error)?;
        let at = row
            .get_datetime("at")
            .map(|value| value.try_to_rfc3339_string().unwrap_or_default())
            .unwrap_or_default();
        ledger.push(WalletEntryOutput {
            entry_type: row.get_str("entryType").unwrap_or("unknown").to_owned(),
            units: row.get_i64("units").unwrap_or_default(),
            at,
        });
    }

    Ok(Json(WalletOutput {
        available: balance.available,
        ledger,
        approved_pack_ids: state.config.credit_pack_ids().map(str::to_owned).collect(),
    }))
}

fn managed(state: &AppState) -> Result<(), AppError> {
    (state.config.billing_mode == BillingMode::Managed)
        .then_some(())
        .ok_or_else(|| AppError::service("billing_disabled"))
}

async fn checkout(
    State(state): State<AppState>,
    user: AuthUser,
    Json(input): Json<CheckoutInput>,
) -> Result<Json<CheckoutOutput>, AppError> {
    managed(&state)?;
    let key = state
        .config
        .stripe_secret_key()
        .ok_or_else(|| AppError::config("Stripe managed no está configurado"))?;
    let pack = state
        .config
        .credit_pack(input.pack_id.trim())
        .ok_or_else(|| AppError::bad_request("pack_id no está aprobado"))?;
    let customer = ensure_customer(&state, &user.id, key).await?;
    let success = "/billing/success";
    let cancel = "/billing/cancel";
    let pack_id = input.pack_id.trim().to_owned();
    let form = [
        ("mode", "payment"),
        ("customer", customer.as_str()),
        ("line_items[0][price]", pack.price_id.as_str()),
        ("line_items[0][quantity]", "1"),
        ("success_url", success),
        ("cancel_url", cancel),
        ("metadata[pack_id]", pack_id.as_str()),
        ("metadata[crm_user_id]", user.id.as_str()),
        ("payment_intent_data[metadata][pack_id]", pack_id.as_str()),
        (
            "payment_intent_data[metadata][crm_user_id]",
            user.id.as_str(),
        ),
    ];
    let value: serde_json::Value = reqwest::Client::new()
        .post("https://api.stripe.com/v1/checkout/sessions")
        .bearer_auth(key)
        .form(&form)
        .send()
        .await
        .map_err(|e| AppError::service(format!("Stripe checkout no disponible: {e}")))?
        .error_for_status()
        .map_err(|e| AppError::service(format!("Stripe checkout rechazado: {e}")))?
        .json()
        .await
        .map_err(|e| AppError::service(format!("Respuesta Stripe inválida: {e}")))?;
    Ok(Json(CheckoutOutput {
        url: value
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::service("Stripe no devolvió checkout URL"))?
            .to_owned(),
        session_id: value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned(),
    }))
}

async fn ensure_customer(state: &AppState, user_id: &str, key: &str) -> Result<String, AppError> {
    if let Some(row) = state
        .db
        .collection::<Document>(BILLING_CUSTOMERS)
        .find_one(doc! {"user_id": user_id})
        .await
        .map_err(db_error)?
    {
        return row
            .get_str("customer_id")
            .map(str::to_owned)
            .map_err(|_| AppError::internal("customer mapping inválido"));
    }
    let value: serde_json::Value = reqwest::Client::new()
        .post("https://api.stripe.com/v1/customers")
        .bearer_auth(key)
        .form(&[("metadata[crm_user_id]", user_id)])
        .send()
        .await
        .map_err(|e| AppError::service(format!("Stripe customer no disponible: {e}")))?
        .error_for_status()
        .map_err(|e| AppError::service(format!("Stripe customer rechazado: {e}")))?
        .json()
        .await
        .map_err(|e| AppError::service(format!("Respuesta Stripe inválida: {e}")))?;
    let id = value
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::service("Stripe no devolvió customer ID"))?
        .to_owned();
    state.db.collection::<Document>(BILLING_CUSTOMERS).insert_one(doc! {"_id": user_id, "user_id": user_id, "customer_id": &id, "created_at": DateTime::now()}).await.map_err(db_error)?;
    Ok(id)
}

async fn webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, AppError> {
    managed(&state)?;
    let secret = state
        .config
        .stripe_webhook_secret()
        .ok_or_else(|| AppError::config("Stripe webhook no está configurado"))?;
    let signature = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::bad_request("falta Stripe-Signature"))?;
    verify_stripe_signature(&body, signature, secret.as_bytes(), current_unix_time())
        .map_err(|e| AppError::new(e.to_string(), StatusCode::BAD_REQUEST, e.to_string()))?;
    let event: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| AppError::bad_request("JSON inválido"))?;
    let event_id = event
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::bad_request("falta id de evento"))?;
    if event.get("type").and_then(|v| v.as_str()) != Some("checkout.session.completed") {
        return Ok(StatusCode::OK);
    }
    let object = event
        .get("data")
        .and_then(|v| v.get("object"))
        .ok_or_else(|| AppError::bad_request("falta checkout session"))?;
    if object.get("mode").and_then(|v| v.as_str()) != Some("payment")
        || object.get("payment_status").and_then(|v| v.as_str()) != Some("paid")
    {
        return Err(AppError::bad_request("checkout no es un pago confirmado"));
    }
    let customer_id = object
        .get("customer")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::bad_request("falta customer"))?;
    let payment_id = object
        .get("payment_intent")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::bad_request("falta payment_intent"))?;
    let metadata = object
        .get("metadata")
        .ok_or_else(|| AppError::bad_request("falta metadata"))?;
    let user_id = metadata
        .get("crm_user_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::bad_request("falta identidad de pago"))?;
    let pack_id = metadata
        .get("pack_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::bad_request("falta pack_id"))?;
    let pack = state
        .config
        .credit_pack(pack_id)
        .ok_or_else(|| AppError::bad_request("pack_id no aprobado"))?;
    let customer = state
        .db
        .collection::<Document>(BILLING_CUSTOMERS)
        .find_one(doc! {"user_id": user_id})
        .await
        .map_err(db_error)?
        .ok_or_else(|| AppError::bad_request("customer no vinculado"))?;
    if customer.get_str("customer_id").ok() != Some(customer_id) {
        return Err(AppError::bad_request("identidad de customer no coincide"));
    }
    let wallet = MongoWalletStore::new(state.db.clone());
    wallet
        .credit_pack(
            user_id.to_owned(),
            user_id.to_owned(),
            pack.credits,
            event_id.to_owned(),
            payment_id.to_owned(),
            pack_id.to_owned(),
        )
        .await
        .map_err(|e| AppError::service(e.to_string()))?;
    let result = state.db.collection::<Document>(BILLING_EVENTS).insert_one(doc! {"_id": event_id, "event_id": event_id, "event_type": "checkout.session.completed", "payment_id": payment_id, "user_id": user_id, "pack_id": pack_id, "received_at": DateTime::now()}).await;
    if let Err(err) = result {
        if !err.to_string().contains("E11000") {
            return Err(db_error(err));
        }
    }
    Ok(StatusCode::OK)
}
fn db_error(err: impl std::fmt::Display) -> AppError {
    AppError::internal(format!("MongoDB: {err}"))
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BillingError {
    #[error("invalid_stripe_signature")]
    InvalidSignature,
    #[error("stale_stripe_signature")]
    StaleSignature,
    #[error("malformed_stripe_signature")]
    MalformedSignature,
}
pub fn verify_stripe_signature(
    payload: &[u8],
    signature: &str,
    webhook_secret: &[u8],
    now_unix: u64,
) -> Result<(), BillingError> {
    let mut timestamp = None;
    let mut digest = None;
    for item in signature.split(',') {
        let (key, value) = item
            .split_once('=')
            .ok_or(BillingError::MalformedSignature)?;
        match key {
            "t" => {
                timestamp = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| BillingError::MalformedSignature)?,
                )
            }
            "v1" => digest = Some(value),
            _ => {}
        }
    }
    let timestamp = timestamp.ok_or(BillingError::MalformedSignature)?;
    let digest = digest.ok_or(BillingError::MalformedSignature)?;
    if now_unix.abs_diff(timestamp) > 300 {
        return Err(BillingError::StaleSignature);
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(webhook_secret)
        .map_err(|_| BillingError::MalformedSignature)?;
    mac.update(format!("{timestamp}.").as_bytes());
    mac.update(payload);
    let expected = hex::encode(mac.finalize().into_bytes());
    if expected.len() != digest.len()
        || !expected
            .bytes()
            .zip(digest.bytes())
            .fold(true, |same, (a, b)| same & (a == b))
    {
        return Err(BillingError::InvalidSignature);
    }
    Ok(())
}
pub fn current_unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
/// Only an active managed entitlement can start a metered reservation.
pub fn allows_new_metered_reservation(status: &str) -> bool {
    status == "active"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_signature_is_accepted_and_invalid_one_rejected() {
        let body = br#"{"id":"evt_1"}"#;
        let secret = b"whsec_test";
        let timestamp = 1_700_000_000;
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(format!("{timestamp}.").as_bytes());
        mac.update(body);
        let header = format!(
            "t={timestamp},v1={}",
            hex::encode(mac.finalize().into_bytes())
        );
        assert!(verify_stripe_signature(body, &header, secret, timestamp).is_ok());
        assert_eq!(
            verify_stripe_signature(body, "t=1700000000,v1=bad", secret, timestamp),
            Err(BillingError::InvalidSignature)
        );
    }
    #[test]
    fn self_hosted_has_no_metering_entitlement() {
        assert!(!allows_new_metered_reservation("revoked"));
        assert!(allows_new_metered_reservation("active"));
    }
}
