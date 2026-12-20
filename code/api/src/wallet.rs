//! Persistent wallet boundary for managed deployments.
//!
//! The wallet source of truth is an external persistent store. This module
//! deliberately contains no in-memory implementation: self-hosted disables the
//! meter and managed injects a real adapter (MongoDB or a managed service).

use std::future::Future;
use std::pin::Pin;

use mongodb::Database;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::billing::allows_new_metered_reservation;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WalletOperation {
    pub tenant_id: String,
    pub org_id: String,
    pub operation_code: String,
    pub tariff_version: String,
    pub units: u64,
    pub idempotency_key: String,
    pub request_digest: String,
    pub actor_id: String,
    pub resource_type: String,
    pub resource_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Allocation {
    pub plan: u64,
    pub promo: u64,
    pub packs: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReservationStatus {
    Pending,
    Confirmed,
    Reverted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reservation {
    pub reservation_id: String,
    pub tenant_id: String,
    pub org_id: String,
    pub idempotency_key: String,
    pub request_digest: String,
    pub status: ReservationStatus,
    pub amount: u64,
    pub tariff_version: String,
    pub allocation: Allocation,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WalletError {
    #[error("billing_disabled")]
    BillingDisabled,
    #[error("idempotency_key_conflict")]
    IdempotencyKeyConflict,
    #[error("entitlement_required")]
    EntitlementRequired,
    #[error("insufficient_credits")]
    InsufficientCredits,
    #[error("operation_not_cataloged")]
    OperationNotCataloged,
    #[error("reservation_not_found")]
    ReservationNotFound,
    #[error("invalid_state")]
    InvalidState,
    #[error("invalid_wallet_operation")]
    InvalidOperation,
    #[error("wallet_store_error")]
    Store,
}

pub type WalletFuture<T> = Pin<Box<dyn Future<Output = Result<T, WalletError>> + Send>>;

/// Explicit persistence boundary. Implementations must make reserve and each
/// state transition atomic and durable, and enforce tenant/org isolation.
pub trait ManagedWalletStore: Send + Sync {
    fn reserve(&self, operation: WalletOperation) -> WalletFuture<Reservation>;
    fn confirm(
        &self,
        tenant_id: String,
        org_id: String,
        reservation_id: String,
        idempotency_key: String,
    ) -> WalletFuture<Reservation>;
    fn revert(
        &self,
        tenant_id: String,
        org_id: String,
        reservation_id: String,
        idempotency_key: String,
        reason: String,
    ) -> WalletFuture<Reservation>;
}

/// Enforces the subscription gate before a managed meter reservation.
/// Existing reservations can still be confirmed by the store; this gate only
/// applies to new debits.
pub fn require_meter_entitlement(status: &str) -> Result<(), WalletError> {
    if allows_new_metered_reservation(status) {
        Ok(())
    } else {
        Err(WalletError::EntitlementRequired)
    }
}
/// Managed adapter backed by an injected persistent implementation.
pub struct ManagedWalletAdapter {
    store: std::sync::Arc<dyn ManagedWalletStore>,
}
impl ManagedWalletAdapter {
    pub fn new(store: std::sync::Arc<dyn ManagedWalletStore>) -> Self {
        Self { store }
    }
    pub fn store(&self) -> &std::sync::Arc<dyn ManagedWalletStore> {
        &self.store
    }
}

/// Marker for the real Mongo managed integration. The store implementation is
/// intentionally isolated behind this interface so billing policy can live in
/// the managed service without coupling self-hosted to it.
pub struct MongoWalletStore {
    pub db: Database,
}
impl MongoWalletStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

/// Self-hosted has no wallet and therefore no write path to billing state.
pub struct SelfHostedWallet;
impl SelfHostedWallet {
    pub fn reserve(&self, _op: WalletOperation) -> Result<Reservation, WalletError> {
        Err(WalletError::BillingDisabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn meter_requires_active_entitlement() {
        assert!(require_meter_entitlement("active").is_ok());
        assert_eq!(
            require_meter_entitlement("degraded"),
            Err(WalletError::EntitlementRequired)
        );
        assert_eq!(
            require_meter_entitlement("revoked"),
            Err(WalletError::EntitlementRequired)
        );
    }
    #[test]
    fn self_hosted_does_not_write_or_require_a_wallet() {
        let result = SelfHostedWallet.reserve(WalletOperation {
            tenant_id: "t".into(),
            org_id: "o".into(),
            operation_code: "x".into(),
            tariff_version: "v1".into(),
            units: 1,
            idempotency_key: "k".into(),
            request_digest: "d".into(),
            actor_id: "a".into(),
            resource_type: "r".into(),
            resource_id: None,
        });
        assert_eq!(result, Err(WalletError::BillingDisabled));
    }
}
