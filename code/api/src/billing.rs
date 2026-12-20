//! Managed billing contract, independent from the self-hosted core.
//!
//! This module contains provider-neutral state transitions and Stripe's signed
//! event envelope validation. Network calls and catalog creation belong to a
//! managed deployment adapter and are deliberately not constructed here.

use crate::{auth::extractors::AuthUser, config::BillingMode, error::AppError, state::AppState};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use mongodb::bson::{DateTime, Document, doc};
use serde::{Deserialize, Serialize};

pub const BILLING_EVENTS: &str = "billing_events";
pub const BILLING_CUSTOMERS: &str = "billing_customers";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckoutInput {
    #[serde(default)]
    success_url: Option<String>,
    #[serde(default)]
    cancel_url: Option<String>,
}
#[derive(Debug, Serialize)]
struct CheckoutOutput {
    url: String,
    session_id: String,
}
#[derive(Debug, Serialize)]
struct PortalOutput {
    url: String,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/checkout", post(checkout))
        .route("/portal", post(portal))
        .route("/webhook", post(webhook))
}

fn managed(state: &AppState) -> Result<(), AppError> {
    if state.config.billing_mode != BillingMode::Managed {
        return Err(AppError::service("billing_disabled"));
    }
    Ok(())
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
    let price = state
        .config
        .stripe_managed_price_id()
        .ok_or_else(|| AppError::config("STRIPE_MANAGED_PRICE_ID no está aprobado"))?;
    let customer = ensure_customer(&state, &user.id, key).await?;
    let success = input
        .success_url
        .unwrap_or_else(|| "/billing/success".to_owned());
    let cancel = input
        .cancel_url
        .unwrap_or_else(|| "/billing/cancel".to_owned());
    let form = [
        ("mode", "subscription"),
        ("customer", customer.as_str()),
        ("line_items[0][price]", price),
        ("line_items[0][quantity]", "1"),
        ("success_url", success.as_str()),
        ("cancel_url", cancel.as_str()),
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

async fn portal(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<PortalOutput>, AppError> {
    managed(&state)?;
    let key = state
        .config
        .stripe_secret_key()
        .ok_or_else(|| AppError::config("Stripe managed no está configurado"))?;
    let customer = ensure_customer(&state, &user.id, key).await?;
    let form = [("customer", customer.as_str()), ("return_url", "/billing")];
    let value: serde_json::Value = reqwest::Client::new()
        .post("https://api.stripe.com/v1/billing_portal/sessions")
        .bearer_auth(key)
        .form(&form)
        .send()
        .await
        .map_err(|e| AppError::service(format!("Stripe portal no disponible: {e}")))?
        .error_for_status()
        .map_err(|e| AppError::service(format!("Stripe portal rechazado: {e}")))?
        .json()
        .await
        .map_err(|e| AppError::service(format!("Respuesta Stripe inválida: {e}")))?;
    Ok(Json(PortalOutput {
        url: value
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::service("Stripe no devolvió portal URL"))?
            .to_owned(),
    }))
}

async fn ensure_customer(state: &AppState, user_id: &str, key: &str) -> Result<String, AppError> {
    if let Some(row) = state
        .db
        .collection::<Document>(BILLING_CUSTOMERS)
        .find_one(doc! { "user_id": user_id })
        .await
        .map_err(db_error)?
    {
        return row
            .get_str("customer_id")
            .map(str::to_owned)
            .map_err(|_| AppError::internal("customer mapping inválido"));
    }
    let form = [("metadata[crm_user_id]", user_id)];
    let value: serde_json::Value = reqwest::Client::new()
        .post("https://api.stripe.com/v1/customers")
        .bearer_auth(key)
        .form(&form)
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
    let result = state
        .db
        .collection::<Document>(BILLING_CUSTOMERS)
        .insert_one(doc! {"_id": user_id, "user_id": user_id, "customer_id": &id, "created_at": DateTime::now()})
        .await;
    if let Err(err) = result {
        // Another request may have won the unique user_id race. Read it back
        // instead of creating a second local mapping.
        if err.to_string().contains("E11000") {
            return state
                .db
                .collection::<Document>(BILLING_CUSTOMERS)
                .find_one(doc! { "user_id": user_id })
                .await
                .map_err(db_error)?
                .and_then(|row| row.get_str("customer_id").ok().map(str::to_owned))
                .ok_or_else(|| AppError::internal("customer mapping inválido"));
        }
        return Err(db_error(err));
    }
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
        .ok_or_else(|| {
            AppError::new(
                "invalid_stripe_signature",
                StatusCode::BAD_REQUEST,
                "falta Stripe-Signature",
            )
        })?;
    verify_stripe_signature(&body, signature, secret.as_bytes(), current_unix_time())
        .map_err(|e| AppError::new(e.to_string(), StatusCode::BAD_REQUEST, e.to_string()))?;
    let event: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::new("invalid_webhook", StatusCode::BAD_REQUEST, "JSON inválido"))?;
    let id = event
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::new("invalid_webhook", StatusCode::BAD_REQUEST, "falta id"))?;
    let kind = event
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let object = event.get("data").and_then(|data| data.get("object"));
    let provider_status = object
        .and_then(|value| value.get("status"))
        .and_then(|value| value.as_str());
    let entitlement = match subscription_entitlement(kind, provider_status) {
        Some(value) => value,
        None => return Ok(StatusCode::OK),
    };
    let result = state.db.collection::<Document>(BILLING_EVENTS).insert_one(doc! {"_id": id, "event_id": id, "event_type": kind, "entitlement": entitlement, "payload": mongodb::bson::to_bson(&event).map_err(|e| AppError::internal(e.to_string()))?, "received_at": DateTime::now()}).await;
    if let Err(err) = result {
        if err.to_string().contains("E11000") {
            return Ok(StatusCode::OK);
        }
        return Err(db_error(err));
    }
    let customer_id = object
        .and_then(|value| value.get("customer"))
        .and_then(|value| value.as_str());
    if let Some(customer_id) = customer_id {
        let subscription_id = object
            .and_then(|value| value.get("id"))
            .and_then(|value| value.as_str());
        state
            .db
            .collection::<Document>("billing_subscriptions")
            .update_one(
                doc! { "customer_id": customer_id },
                doc! { "$set": {
                    "customer_id": customer_id,
                    "subscription_id": subscription_id,
                    "status": entitlement,
                    "event_id": id,
                    "event_type": kind,
                    "updated_at": DateTime::now()
                }},
            )
            .upsert(true)
            .await
            .map_err(db_error)?;
    }
    Ok(StatusCode::OK)
}

fn db_error(err: impl std::fmt::Display) -> AppError {
    AppError::internal(format!("MongoDB: {err}"))
}

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha2::Sha256;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entitlement {
    Active,
    Degraded,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillingEvent {
    pub id: String,
    pub event_type: String,
    pub customer_id: String,
    pub subscription_id: Option<String>,
    pub entitlement: Entitlement,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BillingError {
    #[error("billing_disabled")]
    BillingDisabled,
    #[error("invalid_stripe_signature")]
    InvalidSignature,
    #[error("stale_stripe_signature")]
    StaleSignature,
    #[error("malformed_stripe_signature")]
    MalformedSignature,
    #[error("duplicate_billing_event")]
    DuplicateEvent,
    #[error("unsupported_billing_event")]
    UnsupportedEvent,
}

/// Returns whether managed billing may be used for this request.
pub fn require_managed(managed: bool) -> Result<(), BillingError> {
    managed.then_some(()).ok_or(BillingError::BillingDisabled)
}

/// Verify Stripe's `Stripe-Signature` header without exposing any key.
///
/// Accepted format: `t=<unix>,v1=<hex HMAC-SHA256>`. A five minute replay
/// window is used by default. The raw request body must be passed unchanged.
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

/// Small durable-store seam. Production adapters must persist the event ID
/// before applying effects atomically (unique index on `event_id`).
pub trait BillingEventStore {
    fn claim_event(&mut self, event_id: &str) -> Result<(), BillingError>;
}

/// Maps a provider lifecycle event to the entitlement persisted for the user.
/// Subscription updates require a qualifying provider status; this prevents a
/// paused or incomplete subscription from retaining active access.
pub fn subscription_entitlement(
    event_type: &str,
    provider_status: Option<&str>,
) -> Option<&'static str> {
    match event_type {
        "checkout.session.completed" | "invoice.paid" => Some("active"),
        "customer.subscription.created" | "customer.subscription.updated" => {
            match provider_status {
                Some("active" | "trialing") => Some("active"),
                Some("past_due" | "unpaid" | "incomplete" | "incomplete_expired") => {
                    Some("degraded")
                }
                Some("canceled") => Some("revoked"),
                _ => None,
            }
        }
        "invoice.payment_failed" => Some("degraded"),
        "customer.subscription.deleted" | "customer.subscription.expired" => Some("revoked"),
        _ => None,
    }
}

/// Returns whether a subscription state may start a new metered reservation.
pub fn allows_new_metered_reservation(status: &str) -> bool {
    status == "active"
}
/// Applies the supported subscription lifecycle exactly once.
pub fn apply_subscription_event<S: BillingEventStore>(
    store: &mut S,
    event_id: &str,
    event_type: &str,
) -> Result<Entitlement, BillingError> {
    let entitlement = match event_type {
        "checkout.session.completed"
        | "customer.subscription.created"
        | "customer.subscription.updated"
        | "invoice.paid" => Entitlement::Active,
        "invoice.payment_failed" => Entitlement::Degraded,
        "customer.subscription.deleted" | "customer.subscription.expired" => Entitlement::Revoked,
        _ => return Err(BillingError::UnsupportedEvent),
    };
    store.claim_event(event_id)?;
    Ok(entitlement)
}

/// Test store documenting the idempotency contract; production uses Mongo.
#[derive(Default)]
pub struct MemoryEventStore {
    events: HashSet<String>,
}
impl BillingEventStore for MemoryEventStore {
    fn claim_event(&mut self, event_id: &str) -> Result<(), BillingError> {
        if !self.events.insert(event_id.to_owned()) {
            return Err(BillingError::DuplicateEvent);
        }
        Ok(())
    }
}

pub fn current_unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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
    fn subscription_status_controls_access_and_metering() {
        assert_eq!(
            subscription_entitlement("customer.subscription.updated", Some("active")),
            Some("active")
        );
        assert_eq!(
            subscription_entitlement("customer.subscription.updated", Some("past_due")),
            Some("degraded")
        );
        assert_eq!(
            subscription_entitlement("customer.subscription.updated", Some("canceled")),
            Some("revoked")
        );
        assert!(!allows_new_metered_reservation("degraded"));
        assert!(!allows_new_metered_reservation("revoked"));
        assert!(allows_new_metered_reservation("active"));
    }

    #[test]
    fn unknown_subscription_state_does_not_grant_access() {
        assert_eq!(
            subscription_entitlement("customer.subscription.updated", None),
            None
        );
        assert_eq!(
            subscription_entitlement("unknown.event", Some("active")),
            None
        );
    }
    #[test]
    fn duplicate_events_have_no_second_effect() {
        let mut store = MemoryEventStore::default();
        assert_eq!(
            apply_subscription_event(&mut store, "evt_1", "customer.subscription.created"),
            Ok(Entitlement::Active)
        );
        assert_eq!(
            apply_subscription_event(&mut store, "evt_1", "customer.subscription.created"),
            Err(BillingError::DuplicateEvent)
        );
        assert_eq!(
            apply_subscription_event(&mut store, "evt_2", "customer.subscription.deleted"),
            Ok(Entitlement::Revoked)
        );
    }

    #[test]
    fn self_hosted_is_blocked_before_provider_use() {
        assert_eq!(require_managed(false), Err(BillingError::BillingDisabled));
        assert!(require_managed(true).is_ok());
    }
}
