//! Provider-neutral managed wallet ledger.
//!
//! The managed implementation persists reservations and append-only ledger
//! entries in MongoDB. Self-hosted never gets a store and remains disabled.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mongodb::bson::{DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{ClientSession, Database};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{billing::allows_new_metered_reservation, config::BillingMode};

const RESERVATIONS: &str = "wallet_reservations";
const LEDGER: &str = "wallet_ledger";
const BALANCES: &str = "wallet_balances";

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

impl ReservationStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::Reverted => "reverted",
        }
    }
}

impl WalletOperation {
    fn validate(&self) -> Result<(), WalletError> {
        if self.units == 0
            || self.tenant_id.is_empty()
            || self.org_id.is_empty()
            || self.operation_code.is_empty()
            || self.tariff_version.is_empty()
            || self.idempotency_key.is_empty()
            || self.request_digest.is_empty()
            || self.actor_id.is_empty()
            || self.resource_type.is_empty()
        {
            return Err(WalletError::InvalidOperation);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreditReceipt {
    pub credits: u64,
    pub already_applied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WalletBalance {
    pub tenant_id: String,
    pub org_id: String,
    pub available: u64,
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
    #[error("entitlement_required")]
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

pub trait ManagedWalletStore: Send + Sync {
    fn credit_pack(
        &self,
        tenant_id: String,
        org_id: String,
        credits: u64,
        idempotency_key: String,
        payment_id: String,
        pack_id: String,
    ) -> WalletFuture<CreditReceipt>;
    fn balance(&self, tenant_id: String, org_id: String) -> WalletFuture<WalletBalance>;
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

pub fn require_meter_entitlement(status: &str) -> Result<(), WalletError> {
    allows_new_metered_reservation(status)
        .then_some(())
        .ok_or(WalletError::EntitlementRequired)
}

pub struct ManagedWalletAdapter {
    store: Arc<dyn ManagedWalletStore>,
}
impl ManagedWalletAdapter {
    pub fn new(store: Arc<dyn ManagedWalletStore>) -> Self {
        Self { store }
    }
    pub fn for_mode(
        mode: BillingMode,
        store: Arc<dyn ManagedWalletStore>,
    ) -> Result<Self, WalletError> {
        (mode == BillingMode::Managed)
            .then_some(Self { store })
            .ok_or(WalletError::BillingDisabled)
    }
    pub fn store(&self) -> &Arc<dyn ManagedWalletStore> {
        &self.store
    }
}

pub struct MongoWalletStore {
    pub db: Database,
}
impl MongoWalletStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    async fn start_transaction(&self) -> Result<ClientSession, WalletError> {
        let mut session = self
            .db
            .client()
            .start_session()
            .await
            .map_err(|_| WalletError::Store)?;
        session
            .start_transaction()
            .await
            .map_err(|_| WalletError::Store)?;
        Ok(session)
    }

    async fn abort(session: &mut ClientSession) {
        let _ = session.abort_transaction().await;
    }

    fn reservation_from(doc: Document) -> Result<Reservation, WalletError> {
        Ok(Reservation {
            reservation_id: doc
                .get_str("_id")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            tenant_id: doc
                .get_str("tenantId")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            org_id: doc
                .get_str("orgId")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            idempotency_key: doc
                .get_str("idempotencyKey")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            request_digest: doc
                .get_str("requestDigest")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            status: match doc.get_str("status").map_err(|_| WalletError::Store)? {
                "pending" => ReservationStatus::Pending,
                "confirmed" => ReservationStatus::Confirmed,
                "reverted" => ReservationStatus::Reverted,
                _ => return Err(WalletError::Store),
            },
            amount: doc
                .get_i64("amount")
                .map_err(|_| WalletError::Store)?
                .try_into()
                .map_err(|_| WalletError::Store)?,
            tariff_version: doc
                .get_str("tariffVersion")
                .map_err(|_| WalletError::Store)?
                .to_owned(),
            allocation: Allocation {
                plan: doc.get_i64("allocation.plan").unwrap_or(0) as u64,
                promo: doc.get_i64("allocation.promo").unwrap_or(0) as u64,
                packs: doc.get_i64("allocation.packs").unwrap_or(0) as u64,
            },
        })
    }

    async fn existing(
        &self,
        tenant: &str,
        org: &str,
        key: &str,
    ) -> Result<Option<Reservation>, WalletError> {
        self.db
            .collection::<Document>(RESERVATIONS)
            .find_one(doc! { "tenantId": tenant, "orgId": org, "idempotencyKey": key })
            .await
            .map_err(|_| WalletError::Store)?
            .map(Self::reservation_from)
            .transpose()
    }
}

fn is_duplicate_key(error: &mongodb::error::Error) -> bool {
    matches!(error.kind.as_ref(), ErrorKind::Write(WriteFailure::WriteError(write)) if write.code == 11000)
}

impl ManagedWalletStore for MongoWalletStore {
    fn credit_pack(
        &self,
        tenant_id: String,
        org_id: String,
        credits: u64,
        idempotency_key: String,
        payment_id: String,
        pack_id: String,
    ) -> WalletFuture<CreditReceipt> {
        let store = self.clone_for_task();
        Box::pin(async move {
            if tenant_id.is_empty()
                || org_id.is_empty()
                || credits == 0
                || idempotency_key.is_empty()
            {
                return Err(WalletError::InvalidOperation);
            }
            let mut session = store.start_transaction().await?;
            let ledger = doc! {
                "_id": Uuid::now_v7().to_string(), "tenantId": &tenant_id, "orgId": &org_id,
                "idempotencyKey": &idempotency_key, "entryType": "pack_credit",
                "units": credits as i64, "paymentId": &payment_id, "packId": &pack_id, "at": DateTime::now()
            };
            let insert = store
                .db
                .collection::<Document>(LEDGER)
                .insert_one(ledger)
                .session(&mut session)
                .await;
            if let Err(error) = insert {
                MongoWalletStore::abort(&mut session).await;
                if is_duplicate_key(&error) {
                    return Ok(CreditReceipt {
                        credits,
                        already_applied: true,
                    });
                }
                return Err(WalletError::Store);
            }
            let balance_id = format!("{}:{}", tenant_id, org_id);
            store.db.collection::<Document>(BALANCES).update_one(
                doc! { "_id": &balance_id, "tenantId": &tenant_id, "orgId": &org_id },
                doc! { "$inc": { "available": credits as i64 }, "$set": { "updatedAt": DateTime::now() }, "$setOnInsert": { "_id": &balance_id, "tenantId": &tenant_id, "orgId": &org_id } }
            ).upsert(true).session(&mut session).await.map_err(|_| WalletError::Store)?;
            session
                .commit_transaction()
                .await
                .map_err(|_| WalletError::Store)?;
            Ok(CreditReceipt {
                credits,
                already_applied: false,
            })
        })
    }

    fn balance(&self, tenant_id: String, org_id: String) -> WalletFuture<WalletBalance> {
        let store = self.clone_for_task();
        Box::pin(async move {
            if tenant_id.is_empty() || org_id.is_empty() {
                return Err(WalletError::InvalidOperation);
            }
            let balance_id = format!("{}:{}", tenant_id, org_id);
            let available = store
                .db
                .collection::<Document>(BALANCES)
                .find_one(doc! { "_id": balance_id, "tenantId": &tenant_id, "orgId": &org_id })
                .await
                .map_err(|_| WalletError::Store)?
                .and_then(|row| row.get_i64("available").ok())
                .unwrap_or(0);
            Ok(WalletBalance {
                tenant_id,
                org_id,
                available: available.try_into().map_err(|_| WalletError::Store)?,
            })
        })
    }

    fn reserve(&self, operation: WalletOperation) -> WalletFuture<Reservation> {
        let store = self.clone_for_task();
        Box::pin(async move {
            operation.validate()?;
            if let Some(existing) = store
                .existing(
                    &operation.tenant_id,
                    &operation.org_id,
                    &operation.idempotency_key,
                )
                .await?
            {
                return (existing.request_digest == operation.request_digest)
                    .then_some(existing)
                    .ok_or(WalletError::IdempotencyKeyConflict);
            }
            let mut session = store.start_transaction().await?;
            let balance_id = format!("{}:{}", operation.tenant_id, operation.org_id);
            let balance = store.db.collection::<Document>(BALANCES).find_one_and_update(
                doc! { "_id": &balance_id, "tenantId": &operation.tenant_id, "orgId": &operation.org_id, "available": { "$gte": operation.units as i64 } },
                doc! { "$inc": { "available": -(operation.units as i64) }, "$set": { "updatedAt": DateTime::now() } },
            ).session(&mut session).return_document(ReturnDocument::After).await.map_err(|_| WalletError::Store)?;
            if balance.is_none() {
                MongoWalletStore::abort(&mut session).await;
                return Err(WalletError::InsufficientCredits);
            }
            let reservation_id = Uuid::now_v7().to_string();
            let now = DateTime::now();
            let reservation = doc! { "_id": &reservation_id, "tenantId": &operation.tenant_id, "orgId": &operation.org_id, "operationCode": &operation.operation_code, "tariffVersion": &operation.tariff_version, "amount": operation.units as i64, "idempotencyKey": &operation.idempotency_key, "requestDigest": &operation.request_digest, "actorId": &operation.actor_id, "resourceType": &operation.resource_type, "resourceId": operation.resource_id.clone(), "status": "pending", "createdAt": now, "updatedAt": now, "allocation": { "plan": 0_i64, "promo": 0_i64, "packs": 0_i64 } };
            let result = store
                .db
                .collection::<Document>(RESERVATIONS)
                .insert_one(reservation.clone())
                .session(&mut session)
                .await;
            if result.is_err() {
                MongoWalletStore::abort(&mut session).await;
                return Err(WalletError::IdempotencyKeyConflict);
            }
            let ledger = doc! { "_id": Uuid::now_v7().to_string(), "tenantId": &operation.tenant_id, "orgId": &operation.org_id, "reservationId": &reservation_id, "idempotencyKey": &operation.idempotency_key, "entryType": "debit_reserved", "units": operation.units as i64, "at": now, "actorId": &operation.actor_id };
            if store
                .db
                .collection::<Document>(LEDGER)
                .insert_one(ledger)
                .session(&mut session)
                .await
                .is_err()
            {
                MongoWalletStore::abort(&mut session).await;
                return Err(WalletError::Store);
            }
            session
                .commit_transaction()
                .await
                .map_err(|_| WalletError::Store)?;
            MongoWalletStore::reservation_from(reservation)
        })
    }

    fn confirm(
        &self,
        tenant_id: String,
        org_id: String,
        reservation_id: String,
        idempotency_key: String,
    ) -> WalletFuture<Reservation> {
        self.transition(
            tenant_id,
            org_id,
            reservation_id,
            idempotency_key,
            "confirmed",
            None,
        )
    }
    fn revert(
        &self,
        tenant_id: String,
        org_id: String,
        reservation_id: String,
        idempotency_key: String,
        reason: String,
    ) -> WalletFuture<Reservation> {
        self.transition(
            tenant_id,
            org_id,
            reservation_id,
            idempotency_key,
            "reverted",
            Some(reason),
        )
    }
}

impl MongoWalletStore {
    fn clone_for_task(&self) -> Self {
        Self {
            db: self.db.clone(),
        }
    }
    fn transition(
        &self,
        tenant_id: String,
        org_id: String,
        reservation_id: String,
        idempotency_key: String,
        target: &'static str,
        reason: Option<String>,
    ) -> WalletFuture<Reservation> {
        let store = self.clone_for_task();
        Box::pin(async move {
            let mut session = store.start_transaction().await?;
            let reservations = store.db.collection::<Document>(RESERVATIONS);
            let current = reservations
                .find_one(doc! { "_id": &reservation_id, "tenantId": &tenant_id, "orgId": &org_id })
                .session(&mut session)
                .await
                .map_err(|_| WalletError::Store)?
                .ok_or(WalletError::ReservationNotFound)?;
            let reservation = MongoWalletStore::reservation_from(current.clone())?;
            if reservation.idempotency_key != idempotency_key {
                MongoWalletStore::abort(&mut session).await;
                return Err(WalletError::IdempotencyKeyConflict);
            }
            if reservation.status.as_str() == target {
                MongoWalletStore::abort(&mut session).await;
                return Ok(reservation);
            }
            if reservation.status != ReservationStatus::Pending {
                MongoWalletStore::abort(&mut session).await;
                return Err(WalletError::InvalidState);
            }
            let now = DateTime::now();
            let updated = reservations.find_one_and_update(doc! { "_id": &reservation_id, "tenantId": &tenant_id, "orgId": &org_id, "status": "pending" }, doc! { "$set": { "status": target, "updatedAt": now } }).session(&mut session).return_document(ReturnDocument::After).await.map_err(|_| WalletError::Store)?.ok_or(WalletError::InvalidState)?;
            if target == "reverted" {
                let balance_id = format!("{}:{}", tenant_id, org_id);
                store.db.collection::<Document>(BALANCES).update_one(doc! { "_id": balance_id }, doc! { "$inc": { "available": reservation.amount as i64 }, "$set": { "updatedAt": now } }).session(&mut session).await.map_err(|_| WalletError::Store)?;
            }
            store.db.collection::<Document>(LEDGER).insert_one(doc! { "_id": Uuid::now_v7().to_string(), "tenantId": tenant_id, "orgId": org_id, "reservationId": reservation_id, "idempotencyKey": format!("{}:{}", idempotency_key, target), "entryType": format!("reservation_{target}"), "units": if target == "reverted" { reservation.amount as i64 } else { 0_i64 }, "reason": reason, "at": now }).session(&mut session).await.map_err(|_| WalletError::Store)?;
            session
                .commit_transaction()
                .await
                .map_err(|_| WalletError::Store)?;
            MongoWalletStore::reservation_from(updated)
        })
    }
}

pub struct SelfHostedWallet;
impl SelfHostedWallet {
    pub fn reserve(&self, _op: WalletOperation) -> Result<Reservation, WalletError> {
        Err(WalletError::BillingDisabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn operation(units: u64) -> WalletOperation {
        WalletOperation {
            tenant_id: "tenant".into(),
            org_id: "org".into(),
            operation_code: "export".into(),
            tariff_version: "managed-v1".into(),
            units,
            idempotency_key: "request-1".into(),
            request_digest: "digest-1".into(),
            actor_id: "user".into(),
            resource_type: "contact".into(),
            resource_id: Some("resource".into()),
        }
    }
    #[test]
    fn zero_units_are_rejected_before_persistence() {
        assert_eq!(operation(0).validate(), Err(WalletError::InvalidOperation));
    }
    #[test]
    fn debit_contract_requires_all_tenant_and_audit_fields() {
        let mut op = operation(1);
        op.org_id.clear();
        assert_eq!(op.validate(), Err(WalletError::InvalidOperation));
    }
    #[test]
    fn reservation_transitions_have_stable_persisted_values() {
        assert_eq!(ReservationStatus::Pending.as_str(), "pending");
        assert_eq!(ReservationStatus::Confirmed.as_str(), "confirmed");
        assert_eq!(ReservationStatus::Reverted.as_str(), "reverted");
    }
    #[test]
    fn self_hosted_remains_disabled() {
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
