//! Integración del seed de demostración (`src/demo_seed.rs`, `crm seed-demo`).
//!
//! Mongo **real**, contenedor efímero y los índices de producción: el seed debe
//! funcionar exactamente en la misma base que la API, incluidos los índices
//! únicos de dominio y de email (que son los que rechazarían datos duplicados).
//!
//! Cubierto:
//!
//! 1. Crea 10 empresas y 25 contactos, todos con `source = "demo"`.
//! 2. Es idempotente: la segunda ejecución no escribe nada y reporta lo que hay.
//! 3. Los 25 emails son únicos y están normalizados en minúsculas.
//! 4. Están representados los 3 estados de contacto y los 5 estados de relación,
//!    así que la UI y los filtros se pueden probar con datos reales.
//! 5. Cada empresa tiene exactamente un contacto `is_primary`.
//! 6. Los contactos quedan ligados a su empresa y `full_name` está derivado.

mod common;

use std::collections::BTreeSet;

use common::MongoContainer;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};

use crm::db::indexes::ensure_indexes;
use crm::demo_seed::{ACTIVITY_MARK, DemoOutcome, SOURCE, demo_size, seed_demo};

const DATABASE: &str = "crm_demo_seed_test";

struct Harness {
    container: MongoContainer,
    db: Database,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let client = Client::with_uri_str(container.uri())
            .await
            .expect("el cliente debe conectar al contenedor de test");
        let db = client.database(DATABASE);

        ensure_indexes(&db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        Self { container, db }
    }

    async fn count(&self, collection: &str, filter: Document) -> u64 {
        self.db
            .collection::<Document>(collection)
            .count_documents(filter)
            .await
            .expect("contar no puede fallar")
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.container.remove();
    }
}

#[tokio::test]
async fn seed_creates_the_declared_volume_and_is_idempotent() {
    let harness = Harness::start().await;
    let (expected_companies, expected_contacts, expected_activities, expected_lines) = demo_size();
    assert_eq!(expected_companies, 10, "el catálogo declara 10 empresas");
    assert_eq!(expected_contacts, 25, "el catálogo declara 25 contactos");
    assert_eq!(
        expected_activities, 17,
        "el catálogo declara 17 actividades"
    );
    assert_eq!(expected_lines, 3, "el catálogo declara 3 líneas de negocio");

    let first = seed_demo(&harness.db, Some("owner-1")).await.expect("seed");
    assert_eq!(
        first,
        DemoOutcome::Created {
            companies: 10,
            contacts: 25,
            activities: 17,
            lines: 3,
        }
    );

    assert_eq!(harness.count("companies", doc! {}).await, 10);
    assert_eq!(harness.count("contacts", doc! {}).await, 25);
    assert_eq!(harness.count("activities", doc! {}).await, 17);
    assert_eq!(harness.count("business_lines", doc! {}).await, 3);

    // El catálogo no basta: cada empresa demo apunta a una línea, o la ficha
    // enseñaría el módulo vacío.
    assert_eq!(
        harness
            .count(
                "companies",
                doc! { "primary_business_line_id": { "$ne": Bson::Null } }
            )
            .await,
        10,
        "las 10 empresas demo tienen línea principal"
    );
    assert_eq!(
        harness.count("companies", doc! { "source": SOURCE }).await,
        10
    );
    assert_eq!(
        harness.count("contacts", doc! { "source": SOURCE }).await,
        25
    );
    assert_eq!(
        harness
            .count("activities", doc! { "external_ids.demo": ACTIVITY_MARK })
            .await,
        17
    );

    // Segunda pasada: no duplica ni toca nada.
    let second = seed_demo(&harness.db, Some("owner-1"))
        .await
        .expect("segundo seed");
    assert_eq!(
        second,
        DemoOutcome::Skipped {
            companies: 10,
            contacts: 25,
            activities: 17,
            lines: 3,
        }
    );
    assert_eq!(harness.count("companies", doc! {}).await, 10);
    assert_eq!(harness.count("contacts", doc! {}).await, 25);
    assert_eq!(harness.count("activities", doc! {}).await, 17);
    assert_eq!(harness.count("business_lines", doc! {}).await, 3);

    // El catálogo no basta: cada empresa demo apunta a una línea, o la ficha
    // enseñaría el módulo vacío.
    assert_eq!(
        harness
            .count(
                "companies",
                doc! { "primary_business_line_id": { "$ne": Bson::Null } }
            )
            .await,
        10,
        "las 10 empresas demo tienen línea principal"
    );
}

/// La agenda tiene que servir para mirar el calendario el primer día: vencidas,
/// para hoy, futuras, una completada y una cancelada, todas con su evento.
#[tokio::test]
async fn activities_cover_the_calendar_cases() {
    let harness = Harness::start().await;
    seed_demo(&harness.db, Some("owner-1")).await.expect("seed");

    let tasks_open = harness
        .count(
            "activities",
            doc! { "kind": "task", "status": "open", "deleted_at": Bson::Null },
        )
        .await;
    assert!(
        tasks_open >= 8,
        "debe haber varias acciones abiertas, hay {tasks_open}"
    );

    let done = harness.count("activities", doc! { "status": "done" }).await;
    assert!(
        done >= 5,
        "hay interacciones y una tarea completada: {done}"
    );

    let cancelled = harness
        .count("activities", doc! { "status": "cancelled" })
        .await;
    assert_eq!(cancelled, 1, "una cancelada con motivo");

    let cancelled_doc = harness
        .db
        .collection::<Document>("activities")
        .find_one(doc! { "status": "cancelled" })
        .await
        .expect("buscar cancelada")
        .expect("hay una cancelada");
    assert!(
        cancelled_doc
            .get_str("cancellation_reason")
            .map(|reason| !reason.is_empty())
            .unwrap_or(false),
        "la cancelada lleva motivo"
    );

    // Todas cuelgan de una empresa demo y ninguna quedó huérfana.
    assert_eq!(
        harness
            .count(
                "activities",
                doc! { "company_id": { "$exists": true, "$ne": Bson::Null } }
            )
            .await,
        17
    );

    // Cada actividad tiene al menos su evento `created`; la completada y la
    // cancelada añaden el suyo (el seed usa las transiciones reales).
    let events = harness
        .count("events", doc! { "entity_type": "activity" })
        .await;
    assert!(
        events >= 19,
        "17 created + completed + cancelled = al menos 19 eventos, hay {events}"
    );
    assert_eq!(
        harness
            .count("events", doc! { "action": "completed" })
            .await,
        1
    );
    assert_eq!(
        harness
            .count("events", doc! { "action": "cancelled" })
            .await,
        1
    );
}

#[tokio::test]
async fn contacts_are_normalized_unique_and_cover_every_state() {
    let harness = Harness::start().await;
    seed_demo(&harness.db, None).await.expect("seed");

    let contacts: Vec<Document> = harness
        .db
        .collection::<Document>("contacts")
        .find(doc! {})
        .await
        .expect("listar contactos")
        .try_collect()
        .await
        .expect("recorrer contactos");

    assert_eq!(contacts.len(), 25);

    let mut emails = BTreeSet::new();
    let mut statuses = BTreeSet::new();
    let mut companies = BTreeSet::new();

    for contact in &contacts {
        let email = contact
            .get_str("email")
            .expect("todo contacto de demo tiene email");
        assert_eq!(
            email,
            email.to_lowercase(),
            "el email va normalizado: {email}"
        );
        assert!(emails.insert(email.to_owned()), "email duplicado: {email}");

        statuses.insert(contact.get_str("status").expect("status").to_owned());
        companies.insert(
            contact
                .get_str("company_id")
                .expect("company_id")
                .to_owned(),
        );

        let first = contact.get_str("first_name").expect("first_name");
        let last = contact.get_str("last_name").expect("last_name");
        let full = contact.get_str("full_name").expect("full_name");
        assert_eq!(full, format!("{first} {last}"), "full_name derivado");
    }

    // Los 3 estados del modelo (MODELO_DATOS §2) están representados.
    assert_eq!(
        statuses,
        BTreeSet::from([
            "active".to_owned(),
            "do_not_contact".to_owned(),
            "left".to_owned()
        ]),
        "el demo debe cubrir active, left y do_not_contact"
    );

    // Las 10 empresas tienen al menos un contacto y una sola primaria.
    assert_eq!(companies.len(), 10, "cada empresa tiene contactos");
    let primaries = harness.count("contacts", doc! { "is_primary": true }).await;
    assert_eq!(primaries, 10, "una primaria por empresa");

    let relationships: BTreeSet<String> = harness
        .db
        .collection::<Document>("companies")
        .find(doc! {})
        .await
        .expect("listar empresas")
        .try_collect::<Vec<Document>>()
        .await
        .expect("recorrer empresas")
        .iter()
        .map(|doc| {
            doc.get_str("relationship")
                .expect("relationship")
                .to_owned()
        })
        .collect();
    assert_eq!(relationships.len(), 5, "las 5 relaciones están cubiertas");

    // Los tags existen, que es lo que alimenta los filtros de la UI.
    assert!(
        harness
            .count("companies", doc! { "tags.0": { "$exists": true } })
            .await
            >= 8,
        "casi todas las empresas traen tags"
    );
}
