//! Integration tests for the persistence layer against a **real** MongoDB 7.
//!
//! No mocks: the suite starts a `mongo:7` container on a free port (>= 27100,
//! away from the development server on 27027), runs the production code paths
//! and removes the container before asserting that it is gone. The container is
//! also removed by `Drop` if an assertion panics halfway.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mongodb::bson::{Bson, Document, doc};
use mongodb::{Collection, Database, IndexModel};

use crm::db::indexes::{ensure_indexes, specified_indexes};
use crm::db::migrations::{applied_migrations, apply_pending_migrations, load_migrations};
use crm::db::mongo::{connect_with, ping};

mod common;

use common::{MongoContainer, unique_suffix};

/// Database created inside the ephemeral server.
const DATABASE: &str = "crm_test";

/// One index the test expects to exist, with its documented options.
struct ExpectedIndex {
    collection: &'static str,
    name: &'static str,
    keys: &'static [(&'static str, &'static str)],
    unique: bool,
    sparse: bool,
    partial: bool,
    expires: bool,
}

const fn expected(
    collection: &'static str,
    name: &'static str,
    keys: &'static [(&'static str, &'static str)],
    unique: bool,
    sparse: bool,
    partial: bool,
    expires: bool,
) -> ExpectedIndex {
    ExpectedIndex {
        collection,
        name,
        keys,
        unique,
        sparse,
        partial,
        expires,
    }
}

/// MODELO_DATOS §11, written out independently from the implementation so a
/// drift in `indexes.rs` fails here instead of silently shipping.
const EXPECTED: &[ExpectedIndex] = &[
    // companies
    expected(
        "companies",
        "companies_domain_unique",
        &[("domain", "1")],
        true,
        false,
        true,
        false,
    ),
    expected(
        "companies",
        "companies_text",
        &[("name", "text"), ("notes", "text")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_relationship_updated_at",
        &[("relationship", "1"), ("updated_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_business_line_ids",
        &[("business_line_ids", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_owner_updated_at",
        &[("owner_id", "1"), ("updated_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_tags",
        &[("tags", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_tags_sort",
        &[("tags.0", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "companies",
        "companies_domain_sort",
        &[("domain", "1")],
        false,
        false,
        false,
        false,
    ),
    // business_lines
    expected(
        "business_lines",
        "business_lines_slug_unique",
        &[("slug", "1")],
        true,
        false,
        true,
        false,
    ),
    expected(
        "business_lines",
        "business_lines_position_name",
        &[("position", "1"), ("name", "1")],
        false,
        false,
        false,
        false,
    ),
    // contacts
    expected(
        "contacts",
        "contacts_email_unique",
        &[("email", "1")],
        true,
        false,
        true,
        false,
    ),
    expected(
        "contacts",
        "contacts_company_status",
        &[("company_id", "1"), ("status", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_text",
        &[("full_name", "text"), ("notes", "text")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_owner_updated_at",
        &[("owner_id", "1"), ("updated_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_full_name_sort",
        &[("full_name", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_job_title_sort",
        &[("job_title", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_company_sort",
        &[("company_id", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_email_sort",
        &[("email", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_status_sort",
        &[("status", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_phone_sort",
        &[("phone", "1"), ("_id", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "contacts",
        "contacts_external_twenty",
        &[("external_ids.twenty", "1")],
        false,
        true,
        false,
        false,
    ),
    // activities
    expected(
        "activities",
        "activities_kind_status_due_at",
        &[("kind", "1"), ("status", "1"), ("due_at", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_due_at_status",
        &[("due_at", "1"), ("status", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_occurred_at",
        &[("occurred_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_company_occurred_at",
        &[("company_id", "1"), ("occurred_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_contact_occurred_at",
        &[("contact_ids", "1"), ("occurred_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_owner_kind_status_due_at",
        &[
            ("owner_id", "1"),
            ("kind", "1"),
            ("status", "1"),
            ("due_at", "1"),
        ],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_text",
        &[("title", "text"), ("summary", "text")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "activities",
        "activities_external_twenty",
        &[("external_ids.twenty", "1")],
        false,
        true,
        false,
        false,
    ),
    // deals
    expected(
        "deals",
        "deals_company_stage",
        &[("company_id", "1"), ("stage", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "deals",
        "deals_business_line_stage",
        &[("business_line_id", "1"), ("stage", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "deals",
        "deals_stage_expected_close",
        &[("stage", "1"), ("expected_close_date", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "deals",
        "deals_owner_updated_at",
        &[("owner_id", "1"), ("updated_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "deals",
        "deals_external_twenty",
        &[("external_ids.twenty", "1")],
        false,
        true,
        false,
        false,
    ),
    // commercial offers
    expected(
        "catalog_items",
        "catalog_items_code_unique",
        &[("code", "1")],
        true,
        false,
        true,
        false,
    ),
    expected(
        "catalog_items",
        "catalog_items_active_name",
        &[("active", "1"), ("name", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "discount_rules",
        "discount_rules_active_priority",
        &[("active", "1"), ("priority", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "offers",
        "offers_deal_created_at",
        &[("deal_id", "1"), ("created_at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "offers",
        "offers_company_status",
        &[("company_id", "1"), ("status", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "offer_events",
        "offer_events_offer_at",
        &[("offer_id", "1"), ("at", "1")],
        false,
        false,
        false,
        false,
    ),
    // wallet managed
    expected(
        "wallet_reservations",
        "wallet_reservations_tenant_org_idempotency_unique",
        &[("tenantId", "1"), ("orgId", "1"), ("idempotencyKey", "1")],
        true,
        false,
        false,
        false,
    ),
    expected(
        "wallet_reservations",
        "wallet_reservations_tenant_org_status",
        &[("tenantId", "1"), ("orgId", "1"), ("status", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "wallet_ledger",
        "wallet_ledger_tenant_org_reservation",
        &[("tenantId", "1"), ("orgId", "1"), ("reservationId", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "wallet_ledger",
        "wallet_ledger_tenant_org_idempotency_unique",
        &[("tenantId", "1"), ("orgId", "1"), ("idempotencyKey", "1")],
        true,
        false,
        false,
        false,
    ),
    // users / sessions / api_keys
    expected(
        "users",
        "users_email_unique",
        &[("email", "1")],
        true,
        false,
        false,
        false,
    ),
    expected(
        "sessions",
        "sessions_user_revoked",
        &[("user_id", "1"), ("revoked_at", "1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "sessions",
        "sessions_expires_ttl",
        &[("expires_at", "1")],
        false,
        false,
        false,
        true,
    ),
    expected(
        "api_keys",
        "api_keys_prefix_unique",
        &[("prefix", "1")],
        true,
        false,
        false,
        false,
    ),
    // events
    expected(
        "events",
        "events_entity_at",
        &[("entity_type", "1"), ("entity_id", "1"), ("at", "-1")],
        false,
        false,
        false,
        false,
    ),
    expected(
        "events",
        "events_at",
        &[("at", "-1")],
        false,
        false,
        false,
        false,
    ),
    // import_jobs
    expected(
        "import_jobs",
        "import_jobs_status_started_at",
        &[("status", "1"), ("started_at", "-1")],
        false,
        false,
        false,
        false,
    ),
];

#[tokio::test]
async fn creates_documented_indexes_idempotently_and_applies_migrations() {
    let container = MongoContainer::start();
    container.wait_until_ready().await;

    let connection = connect_with(&container.uri(), DATABASE)
        .await
        .expect("connect_with debe conectar al contenedor");
    ping(&connection.db)
        .await
        .expect("ping contra el contenedor");

    let db = connection.db.clone();

    check_indexes(&db).await;
    check_idempotency(&db).await;
    check_migrations(&db).await;

    container.remove();
    assert!(
        !container.exists(),
        "el contenedor `{}` no se eliminó al acabar el test",
        container.name()
    );
}

/// Every index from MODELO_DATOS §11 exists, with the right keys and options.
async fn check_indexes(db: &Database) {
    let declared = specified_indexes();
    let report = ensure_indexes(db)
        .await
        .expect("ensure_indexes debe crear los índices");

    assert_eq!(
        report.collections.len(),
        declared.len(),
        "ensure_indexes debe visitar todas las colecciones"
    );
    assert_eq!(
        report.index_names.len(),
        EXPECTED.len(),
        "MODELO_DATOS §11 declara {} índices",
        EXPECTED.len()
    );

    for expected in EXPECTED {
        let index = index_by_name(db, expected.collection, expected.name)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "falta el índice `{}` en la colección `{}`",
                    expected.name, expected.collection
                )
            });

        assert_keys(&index, expected);

        let options = index
            .options
            .as_ref()
            .unwrap_or_else(|| panic!("el índice `{}` no tiene opciones", expected.name));

        assert_eq!(
            options.unique.unwrap_or(false),
            expected.unique,
            "opción `unique` del índice `{}`",
            expected.name
        );
        assert_eq!(
            options.sparse.unwrap_or(false),
            expected.sparse,
            "opción `sparse` del índice `{}`",
            expected.name
        );
        assert_eq!(
            options.partial_filter_expression.is_some(),
            expected.partial,
            "opción `partialFilterExpression` del índice `{}`",
            expected.name
        );
        assert_eq!(
            options.expire_after,
            expected.expires.then_some(Duration::ZERO),
            "opción `expireAfterSeconds` del índice `{}`",
            expected.name
        );
    }

    // Count per collection: the implicit `_id_` plus the documented ones, no extra.
    for (collection, models) in &declared {
        let actual = list_indexes(db, collection).await.len();
        assert_eq!(
            actual,
            models.len() + 1,
            "la colección `{collection}` tiene {actual} índices, se esperaban {}",
            models.len() + 1
        );
    }

    // The unique partial indexes must ignore soft-deleted documents.
    for (collection, name) in [
        ("companies", "companies_domain_unique"),
        ("contacts", "contacts_email_unique"),
    ] {
        let index = index_by_name(db, collection, name)
            .await
            .unwrap_or_else(|| panic!("falta `{name}`"));

        let filter = index
            .options
            .and_then(|options| options.partial_filter_expression)
            .unwrap_or_else(|| panic!("`{name}` no es un índice parcial"));

        assert_eq!(
            filter.get("deleted_at"),
            Some(&Bson::Null),
            "`{name}` debe limitarse a documentos no borrados"
        );
        assert!(
            filter.contains_key("domain") || filter.contains_key("email"),
            "`{name}` debe exigir que el campo clave exista"
        );
    }
}

/// Running the pass twice changes nothing and never fails.
async fn check_idempotency(db: &Database) {
    let before = total_index_count(db).await;

    let report = ensure_indexes(db)
        .await
        .expect("la segunda pasada debe ser un no-op, no un error");

    let after = total_index_count(db).await;

    assert_eq!(
        before, after,
        "la segunda pasada no debe crear índices nuevos"
    );
    assert_eq!(
        report.index_names.len(),
        EXPECTED.len(),
        "la segunda pasada debe confirmar los mismos índices"
    );
}

/// Migrations: applied once, recorded in `schema_migrations`, skipped afterwards.
async fn check_migrations(db: &Database) {
    // The project directory ships the contract (README) and no scripts yet.
    let project_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    load_migrations(&project_dir).expect("el directorio `migrations/` del crate debe ser legible");

    let dir = temp_migrations_dir();
    std::fs::create_dir_all(&dir).expect("crear directorio temporal de migraciones");

    std::fs::write(dir.join("README.md"), "# no es una migración\n").expect("escribir README");
    std::fs::write(
        dir.join("0001_backfill_flag.json"),
        r#"{
            "description": "migración de prueba",
            "steps": [
                {
                    "collection": "companies",
                    "filter": { "_id": "test-company" },
                    "update": { "$set": { "migrated": true } }
                },
                {
                    "collection": "companies",
                    "filter": { "_id": "test-company" },
                    "pipeline": [ { "$set": { "name_upper": { "$toUpper": "$name" } } } ]
                }
            ]
        }"#,
    )
    .expect("escribir migración de prueba");

    let companies: Collection<Document> = db.collection("companies");
    companies
        .insert_one(doc! { "_id": "test-company", "name": "Acme" })
        .await
        .expect("insertar empresa de prueba");

    let first = apply_pending_migrations(db, &dir)
        .await
        .expect("la primera pasada debe aplicar la migración");

    assert_eq!(first.applied, vec!["0001_backfill_flag".to_owned()]);
    assert!(
        first.skipped.is_empty(),
        "nada que saltar en la primera pasada"
    );

    let updated = companies
        .find_one(doc! { "_id": "test-company" })
        .await
        .expect("leer la empresa de prueba")
        .expect("la empresa de prueba debe existir");

    assert!(
        updated.get_bool("migrated").expect("campo `migrated`"),
        "el paso con `update` no se aplicó"
    );
    assert_eq!(
        updated.get_str("name_upper").expect("campo `name_upper`"),
        "ACME",
        "el paso con `pipeline` no se aplicó"
    );

    let second = apply_pending_migrations(db, &dir)
        .await
        .expect("la segunda pasada debe ser un no-op");
    assert!(
        second.applied.is_empty(),
        "una migración registrada no se reaplica"
    );
    assert_eq!(second.skipped, vec!["0001_backfill_flag".to_owned()]);

    let recorded = applied_migrations(db)
        .await
        .expect("leer `schema_migrations`");
    assert_eq!(recorded.len(), 1, "debe haber exactamente un registro");
    assert_eq!(
        recorded[0].get_str("_id").expect("_id"),
        "0001_backfill_flag"
    );
    assert_eq!(recorded[0].get_i64("version").expect("version"), 1);
    assert!(recorded[0].get_datetime("applied_at").is_ok());

    std::fs::remove_dir_all(&dir).expect("limpiar el directorio temporal");
}

async fn index_by_name(db: &Database, collection: &str, name: &str) -> Option<IndexModel> {
    list_indexes(db, collection)
        .await
        .into_iter()
        .find(|index| index_name(index).as_deref() == Some(name))
}

async fn list_indexes(db: &Database, collection: &str) -> Vec<IndexModel> {
    let collection: Collection<Document> = db.collection(collection);
    let mut cursor = collection
        .list_indexes()
        .await
        .expect("`list_indexes` debe funcionar");

    let mut indexes = Vec::new();
    while cursor.advance().await.expect("recorrer los índices") {
        indexes.push(cursor.deserialize_current().expect("índice válido"));
    }

    indexes
}

async fn total_index_count(db: &Database) -> usize {
    let mut total = 0;
    for collection in specified_indexes().keys() {
        total += list_indexes(db, collection).await.len();
    }
    total
}

fn index_name(index: &IndexModel) -> Option<String> {
    index
        .options
        .as_ref()
        .and_then(|options| options.name.clone())
}

fn assert_keys(index: &IndexModel, expected: &ExpectedIndex) {
    if expected
        .keys
        .iter()
        .any(|(_, direction)| *direction == "text")
    {
        assert_text_index(index, expected);
        return;
    }

    assert_eq!(
        index.keys.len(),
        expected.keys.len(),
        "número de campos del índice `{}`: {:?}",
        expected.name,
        index.keys
    );

    for (field, direction) in expected.keys {
        let actual = index.keys.get(*field).unwrap_or_else(|| {
            panic!(
                "el índice `{}` no indexa `{field}`; campos: {:?}",
                expected.name, index.keys
            )
        });

        assert_eq!(
            key_direction(actual),
            *direction,
            "el índice `{}` no ordena `{field}` como se esperaba (valor: {actual:?})",
            expected.name
        );
    }
}

/// MongoDB stores a text index as `{ _fts: "text", _ftsx: 1 }` and keeps the
/// real field list in `weights`, so that is what gets verified here.
fn assert_text_index(index: &IndexModel, expected: &ExpectedIndex) {
    assert_eq!(
        key_direction(index.keys.get("_fts").unwrap_or(&Bson::Null)),
        "text",
        "el índice `{}` no es un índice de texto: {:?}",
        expected.name,
        index.keys
    );

    let weights = index
        .options
        .as_ref()
        .and_then(|options| options.weights.clone())
        .unwrap_or_default();

    assert_eq!(
        weights.len(),
        expected.keys.len(),
        "el índice `{}` indexa {:?}, se esperaban {:?}",
        expected.name,
        weights.keys().collect::<Vec<_>>(),
        expected
            .keys
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>()
    );

    for (field, _) in expected.keys {
        let weight = weights.get(*field).unwrap_or_else(|| {
            panic!(
                "el índice de texto `{}` no incluye `{field}`; pesos: {weights:?}",
                expected.name
            )
        });

        assert!(
            matches!(weight, Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_)),
            "el peso de `{field}` en `{}` no es numérico: {weight:?}",
            expected.name
        );
    }
}

/// `1` / `-1` (int32 from the server) and `"text"` (string) as comparable text.
fn key_direction(value: &Bson) -> String {
    match value {
        Bson::String(text) => text.clone(),
        Bson::Int32(number) => number.to_string(),
        Bson::Int64(number) => number.to_string(),
        other => format!("{other:?}"),
    }
}

fn temp_migrations_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "crm-migrations-{}-{}",
        std::process::id(),
        unique_suffix()
    ))
}
