//! `ensure_indexes` — the executable copy of MODELO_DATOS §11.
//!
//! The pass is idempotent: `createIndexes` with an identical key pattern and
//! options is a no-op on the server, so it can run on every boot. Names are
//! explicit (`<collection>_<fields>`) so tests, logs and ops refer to a stable
//! identifier instead of the one MongoDB would generate.

use std::collections::BTreeMap;
use std::time::Duration;

use mongodb::bson::{Bson, Document, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};

use crate::error::AppError;

/// Result of one `ensure_indexes` pass.
#[derive(Debug, Clone, Default)]
pub struct IndexReport {
    /// Collections whose indexes were ensured, in the order they were visited.
    pub collections: Vec<&'static str>,
    /// Index names confirmed by the server (created now, or already present).
    pub index_names: Vec<String>,
}

/// Every index declared in MODELO_DATOS §11, grouped by collection.
///
/// The `BTreeMap` keeps the visit order deterministic (alphabetical), which
/// makes logs and failures reproducible.
pub fn specified_indexes() -> BTreeMap<&'static str, Vec<IndexModel>> {
    let mut by_collection: BTreeMap<&'static str, Vec<IndexModel>> = BTreeMap::new();

    // Managed billing is optional, but when enabled these unique keys make
    // customer mapping and webhook claiming safe across retries and workers.
    let billing_customers = by_collection.entry("billing_customers").or_default();
    billing_customers.push(unique_plain(
        doc! { "user_id": 1 },
        "billing_customers_user_unique",
    ));
    billing_customers.push(unique_plain(
        doc! { "customer_id": 1 },
        "billing_customers_customer_unique",
    ));
    let billing_events = by_collection.entry("billing_events").or_default();
    billing_events.push(unique_plain(
        doc! { "event_id": 1 },
        "billing_events_event_unique",
    ));
    let billing_subscriptions = by_collection.entry("billing_subscriptions").or_default();
    billing_subscriptions.push(unique_plain(
        doc! { "user_id": 1 },
        "billing_subscriptions_user_unique",
    ));

    // companies ------------------------------------------------------------
    let companies = by_collection.entry("companies").or_default();
    companies.push(unique_partial(
        doc! { "domain": 1 },
        "companies_domain_unique",
        doc! { "domain": { "$type": "string" }, "deleted_at": Bson::Null },
    ));
    companies.push(text_index(
        doc! { "name": "text", "notes": "text" },
        "companies_text",
    ));
    companies.push(plain(
        doc! { "relationship": 1, "updated_at": -1 },
        "companies_relationship_updated_at",
    ));
    companies.push(plain(
        doc! { "business_line_ids": 1 },
        "companies_business_line_ids",
    ));
    companies.push(plain(
        doc! { "owner_id": 1, "updated_at": -1 },
        "companies_owner_updated_at",
    ));
    companies.push(plain(doc! { "tags": 1 }, "companies_tags"));
    // Orden por dominio (el listado lo admite como `?sort=domain`). `domain` es
    // opcional: el keyset de Mongo pone los `null` primero en asc.
    companies.push(plain(doc! { "domain": 1 }, "companies_domain_sort"));
    companies.push(plain(doc! { "tags.0": 1 }, "companies_tags_sort"));

    // business_lines -------------------------------------------------------
    // Catálogo editable (MODELO_DATOS §3): el slug es la clave estable que usan
    // la UI y los filtros, así que solo es único entre líneas vivas — una línea
    // restaurada no debe chocar con la que ocupó su slug mientras estaba
    // archivada, y el índice parcial es lo que lo garantiza.
    let business_lines = by_collection.entry("business_lines").or_default();
    business_lines.push(unique_partial(
        doc! { "slug": 1 },
        "business_lines_slug_unique",
        doc! { "slug": { "$type": "string" }, "deleted_at": Bson::Null },
    ));
    business_lines.push(plain(
        doc! { "position": 1, "name": 1 },
        "business_lines_position_name",
    ));

    // contacts -------------------------------------------------------------
    let contacts = by_collection.entry("contacts").or_default();
    contacts.push(unique_partial(
        doc! { "email": 1 },
        "contacts_email_unique",
        doc! { "email": { "$type": "string" }, "deleted_at": Bson::Null },
    ));
    contacts.push(plain(
        doc! { "company_id": 1, "status": 1 },
        "contacts_company_status",
    ));
    contacts.push(text_index(
        doc! { "full_name": "text", "notes": "text" },
        "contacts_text",
    ));
    contacts.push(plain(
        doc! { "owner_id": 1, "updated_at": -1 },
        "contacts_owner_updated_at",
    ));
    contacts.push(sparse(
        doc! { "external_ids.twenty": 1 },
        "contacts_external_twenty",
    ));
    // Campos ordenables por cursor en la tabla de contactos. Los índices siguen
    // la misma columna y añaden `_id` como desempate estable.
    contacts.push(plain(
        doc! { "full_name": 1, "_id": 1 },
        "contacts_full_name_sort",
    ));
    contacts.push(plain(
        doc! { "job_title": 1, "_id": 1 },
        "contacts_job_title_sort",
    ));
    contacts.push(plain(
        doc! { "company_id": 1, "_id": 1 },
        "contacts_company_sort",
    ));
    contacts.push(plain(doc! { "email": 1, "_id": 1 }, "contacts_email_sort"));
    contacts.push(plain(
        doc! { "status": 1, "_id": 1 },
        "contacts_status_sort",
    ));
    contacts.push(plain(doc! { "phone": 1, "_id": 1 }, "contacts_phone_sort"));

    // activities -----------------------------------------------------------
    let activities = by_collection.entry("activities").or_default();
    activities.push(plain(
        doc! { "kind": 1, "status": 1, "due_at": 1 },
        "activities_kind_status_due_at",
    ));
    activities.push(plain(
        doc! { "due_at": 1, "status": 1 },
        "activities_due_at_status",
    ));
    activities.push(plain(doc! { "occurred_at": -1 }, "activities_occurred_at"));
    activities.push(plain(
        doc! { "company_id": 1, "occurred_at": -1 },
        "activities_company_occurred_at",
    ));
    activities.push(plain(
        doc! { "contact_ids": 1, "occurred_at": -1 },
        "activities_contact_occurred_at",
    ));
    activities.push(plain(
        doc! { "owner_id": 1, "kind": 1, "status": 1, "due_at": 1 },
        "activities_owner_kind_status_due_at",
    ));
    activities.push(text_index(
        doc! { "title": "text", "summary": "text" },
        "activities_text",
    ));
    // Clave de idempotencia del importador: una actividad importada se
    // reconoce por `external_ids.twenty` y una segunda pasada la salta.
    activities.push(sparse(
        doc! { "external_ids.twenty": 1 },
        "activities_external_twenty",
    ));

    // deals ----------------------------------------------------------------
    let deals = by_collection.entry("deals").or_default();
    deals.push(plain(
        doc! { "company_id": 1, "stage": 1 },
        "deals_company_stage",
    ));
    deals.push(plain(
        doc! { "business_line_id": 1, "stage": 1 },
        "deals_business_line_stage",
    ));
    deals.push(plain(
        doc! { "stage": 1, "expected_close_date": 1 },
        "deals_stage_expected_close",
    ));
    deals.push(plain(
        doc! { "owner_id": 1, "updated_at": -1 },
        "deals_owner_updated_at",
    ));
    // Misma clave de deduplicación que en `contacts`: el importador consulta
    // `external_ids.twenty` en cada lote de oportunidades.
    deals.push(sparse(
        doc! { "external_ids.twenty": 1 },
        "deals_external_twenty",
    ));

    // commercial offers ----------------------------------------------------
    let catalog_items = by_collection.entry("catalog_items").or_default();
    catalog_items.push(unique_partial(
        doc! { "code": 1 },
        "catalog_items_code_unique",
        doc! { "code": { "$type": "string" }, "active": true },
    ));
    catalog_items.push(plain(
        doc! { "active": 1, "name": 1 },
        "catalog_items_active_name",
    ));
    let discount_rules = by_collection.entry("discount_rules").or_default();
    discount_rules.push(plain(
        doc! { "active": 1, "priority": -1 },
        "discount_rules_active_priority",
    ));
    let offers = by_collection.entry("offers").or_default();
    offers.push(plain(
        doc! { "deal_id": 1, "created_at": -1 },
        "offers_deal_created_at",
    ));
    offers.push(plain(
        doc! { "company_id": 1, "status": 1 },
        "offers_company_status",
    ));
    let offer_events = by_collection.entry("offer_events").or_default();
    offer_events.push(plain(
        doc! { "offer_id": 1, "at": 1 },
        "offer_events_offer_at",
    ));

    // users / sessions / api_keys -----------------------------------------
    by_collection
        .entry("users")
        .or_default()
        .push(unique(doc! { "email": 1 }, "users_email_unique"));

    let sessions = by_collection.entry("sessions").or_default();
    sessions.push(plain(
        doc! { "user_id": 1, "revoked_at": 1 },
        "sessions_user_revoked",
    ));
    sessions.push(ttl(doc! { "expires_at": 1 }, "sessions_expires_ttl"));

    by_collection
        .entry("api_keys")
        .or_default()
        .push(unique(doc! { "prefix": 1 }, "api_keys_prefix_unique"));

    // events ---------------------------------------------------------------
    let events = by_collection.entry("events").or_default();
    events.push(plain(
        doc! { "entity_type": 1, "entity_id": 1, "at": -1 },
        "events_entity_at",
    ));
    events.push(plain(doc! { "at": -1 }, "events_at"));

    // wallet managed -------------------------------------------------------
    // Every wallet document carries tenantId + orgId. The compound unique
    // spend key prevents a retry from crossing an organization boundary.
    let wallet_reservations = by_collection.entry("wallet_reservations").or_default();
    wallet_reservations.push(unique(
        doc! { "tenantId": 1, "orgId": 1, "idempotencyKey": 1 },
        "wallet_reservations_tenant_org_idempotency_unique",
    ));
    wallet_reservations.push(plain(
        doc! { "tenantId": 1, "orgId": 1, "status": 1 },
        "wallet_reservations_tenant_org_status",
    ));
    let wallet_ledger = by_collection.entry("wallet_ledger").or_default();
    wallet_ledger.push(plain(
        doc! { "tenantId": 1, "orgId": 1, "reservationId": 1 },
        "wallet_ledger_tenant_org_reservation",
    ));
    wallet_ledger.push(unique(
        doc! { "tenantId": 1, "orgId": 1, "idempotencyKey": 1 },
        "wallet_ledger_tenant_org_idempotency_unique",
    ));

    let wallet_balances = by_collection.entry("wallet_balances").or_default();
    wallet_balances.push(unique(
        doc! { "tenantId": 1, "orgId": 1 },
        "wallet_balances_tenant_org_unique",
    ));

    // import_jobs ----------------------------------------------------------
    by_collection.entry("import_jobs").or_default().push(plain(
        doc! { "status": 1, "started_at": -1 },
        "import_jobs_status_started_at",
    ));

    by_collection
}

/// Creates every index in MODELO_DATOS §11, creating only what is missing.
pub async fn ensure_indexes(db: &Database) -> Result<IndexReport, AppError> {
    let mut report = IndexReport::default();

    for (collection_name, models) in specified_indexes() {
        let collection: Collection<Document> = db.collection(collection_name);
        let result = collection.create_indexes(models).await.map_err(|err| {
            AppError::internal(format!(
                "no se pudieron crear los índices de `{collection_name}`: {err}"
            ))
        })?;

        tracing::debug!(
            collection = collection_name,
            indexes = result.index_names.len(),
            "índices de la colección asegurados"
        );

        report.collections.push(collection_name);
        report.index_names.extend(result.index_names);
    }

    tracing::info!(
        collections = report.collections.len(),
        indexes = report.index_names.len(),
        "ensure_indexes completado"
    );

    Ok(report)
}

/// Index with an explicit name and nothing else.
fn plain(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(IndexOptions::builder().name(name.to_owned()).build())
        .build()
}

fn unique_plain(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .unique(true)
                .build(),
        )
        .build()
}

/// Unique index over the whole collection.
fn unique(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .unique(true)
                .build(),
        )
        .build()
}

/// Unique index limited to live documents: soft-deleted rows never collide.
fn unique_partial(keys: Document, name: &'static str, filter: Document) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .unique(true)
                .partial_filter_expression(filter)
                .build(),
        )
        .build()
}

/// Full-text index without stemming: the CRM stores Spanish and English text, so
/// no single stemmer would serve both. `none` indexes words as-is, which is what
/// company and person names need.
fn text_index(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .default_language("none".to_owned())
                .build(),
        )
        .build()
}

/// Index that only references documents where the field exists.
fn sparse(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .sparse(true)
                .build(),
        )
        .build()
}

/// TTL index: MongoDB deletes the document when the date is reached.
fn ttl(keys: Document, name: &'static str) -> IndexModel {
    IndexModel::builder()
        .keys(keys)
        .options(
            IndexOptions::builder()
                .name(name.to_owned())
                .expire_after(Duration::ZERO)
                .build(),
        )
        .build()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn declares_every_index_from_the_data_model() {
        let grouped = specified_indexes();
        assert_eq!(grouped.len(), 20, "veinte colecciones con índices");

        let names: Vec<String> = grouped
            .values()
            .flatten()
            .filter_map(|model| {
                model
                    .options
                    .as_ref()
                    .and_then(|options| options.name.clone())
            })
            .collect();

        assert_eq!(
            names.len(),
            56,
            "MODELO_DATOS §11 más los índices del catálogo, ofertas y wallet managed, hay {}",
            names.len()
        );

        let unique: BTreeSet<&String> = names.iter().collect();
        assert_eq!(
            unique.len(),
            names.len(),
            "los nombres de índice no se repiten"
        );
    }

    #[test]
    fn each_collection_gets_exactly_its_documented_indexes() {
        let counts: BTreeMap<&'static str, usize> = specified_indexes()
            .into_iter()
            .map(|(collection, models)| (collection, models.len()))
            .collect();

        assert_eq!(counts["companies"], 8);
        assert_eq!(counts["business_lines"], 2);
        assert_eq!(counts["contacts"], 11);
        assert_eq!(counts["activities"], 8);
        assert_eq!(counts["deals"], 5);
        assert_eq!(counts["users"], 1);
        assert_eq!(counts["sessions"], 2);
        assert_eq!(counts["api_keys"], 1);
        assert_eq!(counts["events"], 2);
        assert_eq!(counts["wallet_reservations"], 2);
        assert_eq!(counts["wallet_ledger"], 2);
        assert_eq!(counts["wallet_balances"], 1);
        assert_eq!(counts["import_jobs"], 1);
    }
}
