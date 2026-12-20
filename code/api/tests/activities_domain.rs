//! Integration tests for the `activities` domain against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container on a free port (see
//! `tests/common`), applies the production indexes (`ensure_indexes`, MODELO_DATOS
//! §11) and drives the same `ActivityService` the routes will call. The container
//! is removed by `Drop` even when an assertion panics.
//!
//! What is covered here:
//!
//! 1. one test per broken invariant of MODELO_DATOS §5 (each must be `422
//!    rule_violation` **and** leave no document and no event);
//! 2. the happy transitions, checking the `events` rows (count and action);
//! 3. `reschedule` accumulating `rescheduled_count` and `previous_due_at`;
//! 4. `events` being append-only (a new event never rewrites an old one, and the
//!    event document has no mutable fields).

use mongodb::Database;
use mongodb::bson::{Bson, Document, doc};

use crm::db::indexes::ensure_indexes;
use crm::db::mongo::connect_with;
use crm::domain::activities::{
    ActivityFilters, ActivityService, ActivityStatus, ActivityType, ActorKind, CompleteActivity,
    CreateActivity, Event, InteractionOutcome, Kind, NextAction, Priority, RescheduleActivity,
    UpdateActivity, actions,
};
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::{ContactService, ContactStatus, CreateContact, UpdateContact};

mod common;

use common::MongoContainer;

/// Database created inside the ephemeral server.
const DATABASE: &str = "crm_test_activities";

struct Fixture {
    _container: MongoContainer,
    db: Database,
    service: ActivityService,
    contacts: ContactService,
    companies: CompanyService,
}

impl Fixture {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;
        let connection = connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        Self {
            _container: container,
            service: ActivityService::from_db(&connection.db),
            contacts: ContactService::from_db(&connection.db),
            companies: CompanyService::from_db(&connection.db),
            db: connection.db,
        }
    }

    /// Crea una empresa y devuelve su id.
    async fn company(&self, name: &str) -> String {
        self.companies
            .create(
                CreateCompany {
                    name: name.to_owned(),
                    ..Default::default()
                },
                "user-1",
            )
            .await
            .expect("crear empresa")
            .id
    }

    /// Crea un contacto y devuelve su id.
    async fn contact(&self, first_name: &str) -> String {
        self.contacts
            .create(
                CreateContact {
                    first_name: first_name.to_owned(),
                    last_name: "Ruiz".to_owned(),
                    email: Some(format!(
                        "{}@acme.es",
                        first_name.to_lowercase().replace(' ', "-")
                    )),
                    ..Default::default()
                },
                "user-1",
            )
            .await
            .expect("crear contacto")
            .id
    }

    /// Documentos de una colección, sin filtros (para comprobar que no se escribe).
    async fn count(&self, collection: &str) -> u64 {
        self.db
            .collection::<Document>(collection)
            .count_documents(doc! {})
            .await
            .expect("contar documentos")
    }

    async fn events(&self, id: &str) -> Vec<Event> {
        self.service.events_for(id).await.expect("leer eventos")
    }

    async fn actions(&self, id: &str) -> Vec<String> {
        self.events(id)
            .await
            .iter()
            .map(|event| event.action.clone())
            .collect()
    }
}

/// Cuerpo mínimo de una tarea.
fn task(title: &str, due_at: &str) -> CreateActivity {
    CreateActivity {
        kind: Kind::Task,
        activity_type: ActivityType::Email,
        title: title.to_owned(),
        due_at: Some(due_at.to_owned()),
        ..Default::default()
    }
}

/// Cuerpo mínimo de una interacción.
fn interaction(title: &str, occurred_at: &str) -> CreateActivity {
    CreateActivity {
        kind: Kind::Interaction,
        activity_type: ActivityType::Call,
        title: title.to_owned(),
        occurred_at: Some(occurred_at.to_owned()),
        ..Default::default()
    }
}

/// Invariante rota: `422 rule_violation` y ni documento ni evento.
async fn assert_rejected_without_writing(fixture: &Fixture, input: CreateActivity, needle: &str) {
    let error = fixture
        .service
        .create(input, "user-1", ActorKind::User)
        .await
        .expect_err("el documento debe rechazarse");
    assert_eq!(error.code, "rule_violation", "{}", error.message);
    assert_eq!(error.status, 422);
    assert!(
        error.message.contains(needle),
        "«{}» debe explicar «{needle}»",
        error.message
    );
    assert_eq!(
        fixture.count("activities").await,
        0,
        "un intento inválido no puede dejar documento"
    );
    assert_eq!(
        fixture.count("events").await,
        0,
        "un intento inválido no puede dejar evento"
    );
}

// ---------------------------------------------------------------------------
// Una prueba por invariante rota
// ---------------------------------------------------------------------------

#[tokio::test]
async fn interaction_requires_occurred_at() {
    let fixture = Fixture::start().await;

    let input = CreateActivity {
        occurred_at: None,
        ..interaction("Llamada con Marta", "2026-11-25T10:30:00Z")
    };

    assert_rejected_without_writing(&fixture, input, "occurred_at").await;
}

#[tokio::test]
async fn interaction_forbids_due_at() {
    let fixture = Fixture::start().await;

    let input = CreateActivity {
        due_at: Some("2026-11-27T09:00:00Z".to_owned()),
        ..interaction("Llamada con Marta", "2026-11-25T10:30:00Z")
    };

    assert_rejected_without_writing(&fixture, input, "due_at").await;
}

#[tokio::test]
async fn interaction_cannot_be_born_open() {
    let fixture = Fixture::start().await;

    let input = CreateActivity {
        status: Some(ActivityStatus::Open),
        ..interaction("Llamada con Marta", "2026-11-25T10:30:00Z")
    };

    assert_rejected_without_writing(&fixture, input, "status=done").await;
}

#[tokio::test]
async fn task_requires_due_at() {
    let fixture = Fixture::start().await;

    let input = CreateActivity {
        due_at: None,
        ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
    };

    assert_rejected_without_writing(&fixture, input, "due_at").await;
}

#[tokio::test]
async fn task_forbids_occurred_at() {
    let fixture = Fixture::start().await;

    let input = CreateActivity {
        occurred_at: Some("2026-11-25T10:30:00Z".to_owned()),
        ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
    };

    assert_rejected_without_writing(&fixture, input, "occurred_at").await;
}

#[tokio::test]
async fn cancelled_requires_a_non_blank_reason() {
    let fixture = Fixture::start().await;

    // Sin motivo.
    assert_rejected_without_writing(
        &fixture,
        CreateActivity {
            status: Some(ActivityStatus::Cancelled),
            ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
        },
        "cancellation_reason",
    )
    .await;

    // Con un motivo que solo tiene espacios: no cuenta como motivo.
    assert_rejected_without_writing(
        &fixture,
        CreateActivity {
            status: Some(ActivityStatus::Cancelled),
            cancellation_reason: Some("   \t ".to_owned()),
            ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
        },
        "cancellation_reason",
    )
    .await;
}

#[tokio::test]
async fn contact_ids_must_exist_and_not_be_deleted() {
    let fixture = Fixture::start().await;
    let archived = fixture.contact("Marta").await;
    fixture
        .contacts
        .archive(&archived, "user-1")
        .await
        .expect("archivar contacto");

    for (contact_id, needle) in [
        (
            "0193f2a1-7c3e-7c9a-9b21-000000000000".to_owned(),
            "inexistente",
        ),
        (archived.clone(), "archivado"),
    ] {
        assert_rejected_without_writing(
            &fixture,
            CreateActivity {
                contact_ids: Some(vec![contact_id]),
                ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
            },
            needle,
        )
        .await;
    }
}

#[tokio::test]
async fn company_id_must_exist() {
    let fixture = Fixture::start().await;

    assert_rejected_without_writing(
        &fixture,
        CreateActivity {
            company_id: Some("0193f2a1-7c3e-7c9a-9b21-000000000000".to_owned()),
            ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
        },
        "company_id",
    )
    .await;
}

// ---------------------------------------------------------------------------
// Transiciones felices y auditoría
// ---------------------------------------------------------------------------

#[tokio::test]
async fn interaction_is_born_done_with_a_created_event() {
    let fixture = Fixture::start().await;
    let company = fixture.company("Acme").await;
    let contact = fixture.contact("Marta").await;

    let stored = fixture
        .service
        .create(
            CreateActivity {
                company_id: Some(company.clone()),
                contact_ids: Some(vec![contact.clone()]),
                summary: Some("  Pide descuento del 5 %.  ".to_owned()),
                outcome: Some(crm::domain::activities::model::InteractionOutcome::Positive),
                duration_min: Some(18),
                ..interaction("Llamada con Marta", "2026-11-25T10:30:00Z")
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("registrar interacción");

    assert_eq!(stored.status, ActivityStatus::Done);
    assert_eq!(stored.kind, Kind::Interaction);
    assert!(stored.due_at.is_none());
    assert!(stored.occurred_at.is_some());
    assert_eq!(stored.summary.as_deref(), Some("Pide descuento del 5 %."));
    assert_eq!(stored.company_id.as_deref(), Some(company.as_str()));
    assert_eq!(stored.contact_ids, vec![contact]);
    assert_eq!(stored.created_by.as_deref(), Some("user-1"));
    assert!(
        stored.completed_at.is_none(),
        "una interacción no se completa"
    );

    // El documento vive como fecha BSON, no como string.
    let raw = fixture
        .db
        .collection::<Document>("activities")
        .find_one(doc! { "_id": &stored.id })
        .await
        .expect("leer documento")
        .expect("el documento existe");
    assert!(matches!(raw.get("occurred_at"), Some(Bson::DateTime(_))));
    assert_eq!(raw.get("due_at"), Some(&Bson::Null));
    assert_eq!(raw.get("kind").and_then(Bson::as_str), Some("interaction"));
    assert_eq!(raw.get("status").and_then(Bson::as_str), Some("done"));

    let events = fixture.events(&stored.id).await;
    assert_eq!(events.len(), 1, "una creación deja un único evento");
    assert_eq!(events[0].action, actions::CREATED);
    assert_eq!(events[0].entity_type, "activity");
    assert_eq!(events[0].entity_id, stored.id);
    assert_eq!(events[0].actor_id.as_deref(), Some("user-1"));
    assert_eq!(events[0].actor_kind, "user");
    assert_eq!(events[0].from, None);
    assert_eq!(events[0].to.as_deref(), Some("done"));
}

#[tokio::test]
async fn task_is_born_open_and_complete_records_outcome_and_event() {
    let fixture = Fixture::start().await;

    let stored = fixture
        .service
        .create(
            task("Enviar propuesta revisada", "2026-11-27T09:00:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");
    assert_eq!(stored.status, ActivityStatus::Open);
    assert_eq!(stored.priority, Priority::Normal);
    assert!(stored.completed_at.is_none());
    assert_eq!(stored.rescheduled_count, 0);
    assert_eq!(fixture.actions(&stored.id).await, vec![actions::CREATED]);

    let completed = fixture
        .service
        .complete(
            &stored.id,
            CompleteActivity {
                outcome: Some("  Enviada con el descuento del 5 %.  ".to_owned()),
                next_action: None,
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect("completar tarea");

    assert_eq!(completed.status, ActivityStatus::Done);
    assert!(completed.completed_at.is_some());
    assert_eq!(
        completed.completion_outcome.as_deref(),
        Some("Enviada con el descuento del 5 %.")
    );
    assert_eq!(completed.updated_by.as_deref(), Some("user-2"));
    assert!(completed.due_at.is_some(), "la tarea conserva su due_at");

    let events = fixture.events(&stored.id).await;
    assert_eq!(
        events
            .iter()
            .map(|event| event.action.as_str())
            .collect::<Vec<_>>(),
        vec![actions::CREATED, actions::COMPLETED]
    );
    let last = events.last().expect("evento de completado");
    assert_eq!(last.from.as_deref(), Some("open"));
    assert_eq!(last.to.as_deref(), Some("done"));
    assert_eq!(last.actor_id.as_deref(), Some("user-2"));

    // Completar dos veces no es un no-op silencioso.
    let error = fixture
        .service
        .complete(
            &stored.id,
            CompleteActivity::default(),
            "user-2",
            ActorKind::User,
        )
        .await
        .expect_err("ya está completada");
    assert_eq!(error.code, "rule_violation");
    assert_eq!(
        fixture.events(&stored.id).await.len(),
        2,
        "sin evento nuevo"
    );
}

#[tokio::test]
async fn complete_can_chain_the_next_action() {
    let fixture = Fixture::start().await;
    let company = fixture.company("Acme").await;
    let contact = fixture.contact("Marta").await;

    let parent = fixture
        .service
        .create(
            CreateActivity {
                company_id: Some(company.clone()),
                contact_ids: Some(vec![contact.clone()]),
                owner_id: Some("user-1".to_owned()),
                deal_id: Some("0195".to_owned()),
                ..task("Enviar propuesta revisada", "2026-11-27T09:00:00Z")
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");

    let completed = fixture
        .service
        .complete(
            &parent.id,
            CompleteActivity {
                outcome: Some("Enviada".to_owned()),
                next_action: Some(NextAction {
                    title: "Llamar el lunes".to_owned(),
                    activity_type: ActivityType::Call,
                    due_at: "2026-11-30T09:00:00Z".to_owned(),
                    summary: None,
                    priority: Some(Priority::High),
                    owner_id: None,
                    remind_at: None,
                }),
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("completar y encadenar");

    assert_eq!(completed.status, ActivityStatus::Done);

    let actions_of_parent = fixture.actions(&parent.id).await;
    assert_eq!(
        actions_of_parent,
        vec![actions::CREATED, actions::COMPLETED, actions::CHAINED]
    );

    let events = fixture.events(&parent.id).await;
    let chained = events.last().expect("evento chained");
    let child_id = chained.to.clone().expect("el hijo va en `to`");
    assert_eq!(chained.from.as_deref(), Some(parent.id.as_str()));

    let child = fixture
        .service
        .get(&child_id)
        .await
        .expect("el hijo existe");
    assert_eq!(child.kind, Kind::Task);
    assert_eq!(child.status, ActivityStatus::Open);
    assert_eq!(child.title, "Llamar el lunes");
    assert_eq!(child.activity_type, ActivityType::Call);
    assert_eq!(child.priority, Priority::High);
    assert_eq!(child.company_id.as_deref(), Some(company.as_str()));
    assert_eq!(child.contact_ids, vec![contact]);
    assert_eq!(child.deal_id.as_deref(), Some("0195"));
    assert_eq!(
        child.owner_id.as_deref(),
        Some("user-1"),
        "hereda responsable"
    );
    assert_eq!(fixture.actions(&child.id).await, vec![actions::CREATED]);
}

#[tokio::test]
async fn reschedule_accumulates_count_and_previous_due_at() {
    let fixture = Fixture::start().await;

    let stored = fixture
        .service
        .create(
            task("Enviar propuesta", "2026-11-27T09:00:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");

    let first = fixture
        .service
        .reschedule(
            &stored.id,
            RescheduleActivity {
                due_at: "2026-11-28T09:00:00Z".to_owned(),
                reason: Some("  el cliente pidió más plazo  ".to_owned()),
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("primer movimiento");
    assert_eq!(first.rescheduled_count, 1);
    assert_eq!(
        first.previous_due_at,
        Some(mongodb::bson::DateTime::parse_rfc3339_str("2026-11-27T09:00:00Z").expect("fecha"))
    );
    assert_eq!(
        first.due_at,
        Some(mongodb::bson::DateTime::parse_rfc3339_str("2026-11-28T09:00:00Z").expect("fecha"))
    );

    let second = fixture
        .service
        .reschedule(
            &stored.id,
            RescheduleActivity {
                due_at: "2026-12-01T09:00:00Z".to_owned(),
                reason: None,
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("segundo movimiento");
    assert_eq!(second.rescheduled_count, 2);
    assert_eq!(
        second.previous_due_at,
        Some(mongodb::bson::DateTime::parse_rfc3339_str("2026-11-28T09:00:00Z").expect("fecha")),
        "previous_due_at es la última fecha anterior, no la original"
    );

    let events = fixture.events(&stored.id).await;
    assert_eq!(
        events
            .iter()
            .map(|event| event.action.as_str())
            .collect::<Vec<_>>(),
        vec![actions::CREATED, actions::RESCHEDULED, actions::RESCHEDULED]
    );
    assert_eq!(
        events[2].from.as_deref(),
        Some("2026-11-28T09:00:00Z"),
        "el evento guarda la fecha anterior y la nueva"
    );
    assert_eq!(events[2].to.as_deref(), Some("2026-12-01T09:00:00Z"));

    // Una tarea completada ya no se reprograma.
    fixture
        .service
        .complete(
            &stored.id,
            CompleteActivity::default(),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("completar");
    let error = fixture
        .service
        .reschedule(
            &stored.id,
            RescheduleActivity {
                due_at: "2026-12-03T09:00:00Z".to_owned(),
                reason: None,
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect_err("completada no se reprograma");
    assert_eq!(error.code, "rule_violation");
    assert_eq!(error.status, 422);
    assert!(error.message.contains("abierta"));
}

#[tokio::test]
async fn cancel_requires_a_reason_and_records_the_event() {
    let fixture = Fixture::start().await;

    let stored = fixture
        .service
        .create(
            task("Enviar propuesta", "2026-11-27T09:00:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");

    // Sin motivo no se cancela, ni por la puerta del servicio...
    let error = fixture
        .service
        .cancel(&stored.id, "   ", "user-1", ActorKind::User)
        .await
        .expect_err("motivo vacío");
    assert_eq!(error.code, "rule_violation");
    assert_eq!(error.status, 422);
    assert_eq!(
        fixture
            .service
            .get(&stored.id)
            .await
            .expect("sigue viva")
            .status,
        ActivityStatus::Open
    );
    assert_eq!(fixture.actions(&stored.id).await, vec![actions::CREATED]);

    // ...ni por PATCH (la invariante se aplica al documento resultante).
    let error = fixture
        .service
        .update(
            &stored.id,
            UpdateActivity {
                status: Some(ActivityStatus::Cancelled),
                ..Default::default()
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect_err("cancelar por PATCH sin motivo");
    assert_eq!(error.code, "rule_violation");

    let cancelled = fixture
        .service
        .cancel(
            &stored.id,
            "  Ya no lo necesitan  ",
            "user-2",
            ActorKind::User,
        )
        .await
        .expect("cancelar con motivo");
    assert_eq!(cancelled.status, ActivityStatus::Cancelled);
    assert_eq!(
        cancelled.cancellation_reason.as_deref(),
        Some("Ya no lo necesitan")
    );

    let events = fixture.events(&stored.id).await;
    assert_eq!(
        events
            .iter()
            .map(|event| event.action.as_str())
            .collect::<Vec<_>>(),
        vec![actions::CREATED, actions::CANCELLED]
    );
    let last = events.last().expect("evento cancelled");
    assert_eq!(last.from.as_deref(), Some("open"));
    assert_eq!(last.to.as_deref(), Some("cancelled"));

    // Cancelar dos veces es un error, no un no-op.
    assert_eq!(
        fixture
            .service
            .cancel(&stored.id, "otra vez", "user-2", ActorKind::User)
            .await
            .expect_err("ya cancelada")
            .code,
        "rule_violation"
    );
}

#[tokio::test]
async fn update_revalidates_the_resulting_document_and_audits_the_change() {
    let fixture = Fixture::start().await;
    let company = fixture.company("Acme").await;

    let stored = fixture
        .service
        .create(
            CreateActivity {
                company_id: Some(company.clone()),
                ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");

    // Una tarea sin due_at rompe la invariante aunque el parche sea "parcial".
    let error = fixture
        .service
        .update(
            &stored.id,
            UpdateActivity {
                due_at: Some(None),
                ..Default::default()
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect_err("tarea sin due_at");
    assert_eq!(error.code, "rule_violation");
    assert_eq!(error.status, 422);

    // Una tarea con occurred_at también.
    let error = fixture
        .service
        .update(
            &stored.id,
            UpdateActivity {
                occurred_at: Some(Some("2026-11-26T09:00:00Z".to_owned())),
                ..Default::default()
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect_err("tarea con occurred_at");
    assert_eq!(error.code, "rule_violation");

    // Y una interacción no se reabre.
    let call = fixture
        .service
        .create(
            interaction("Llamada con Marta", "2026-11-25T10:30:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear interacción");
    let error = fixture
        .service
        .update(
            &call.id,
            UpdateActivity {
                status: Some(ActivityStatus::Open),
                ..Default::default()
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect_err("interacción abierta");
    assert_eq!(error.code, "rule_violation");

    // Ningún intento fallido dejó rastro en el documento ni en la auditoría.
    let unchanged = fixture.service.get(&stored.id).await.expect("leer");
    assert_eq!(
        unchanged.due_at,
        Some(mongodb::bson::DateTime::parse_rfc3339_str("2026-11-27T09:00:00Z").expect("fecha"))
    );
    assert!(unchanged.occurred_at.is_none());
    assert_eq!(fixture.actions(&stored.id).await, vec![actions::CREATED]);
    assert_eq!(fixture.actions(&call.id).await, vec![actions::CREATED]);

    // Un PATCH válido reescribe solo lo que cambia y deja un evento `updated`.
    let renamed = fixture
        .service
        .update(
            &stored.id,
            UpdateActivity {
                title: Some("  Enviar propuesta v3  ".to_owned()),
                priority: Some(Priority::High),
                ..Default::default()
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect("parche válido");
    assert_eq!(renamed.title, "Enviar propuesta v3");
    assert_eq!(renamed.priority, Priority::High);
    assert_eq!(renamed.status, ActivityStatus::Open);
    assert_eq!(renamed.created_by.as_deref(), Some("user-1"));
    assert_eq!(renamed.updated_by.as_deref(), Some("user-2"));

    let events = fixture.events(&stored.id).await;
    assert_eq!(events.len(), 2);
    let last = events.last().expect("evento updated");
    assert_eq!(last.action, actions::UPDATED);
    assert_eq!(last.actor_id.as_deref(), Some("user-2"));
    let fields: Vec<&str> = last
        .meta
        .as_ref()
        .and_then(|meta| meta.get_array("fields").ok())
        .expect("el evento lista los campos cambiados")
        .iter()
        .filter_map(Bson::as_str)
        .collect();
    assert_eq!(fields, vec!["title", "priority"]);

    // Un PATCH vacío no es un no-op silencioso.
    assert_eq!(
        fixture
            .service
            .update(
                &stored.id,
                UpdateActivity::default(),
                "user-2",
                ActorKind::User
            )
            .await
            .expect_err("parche vacío")
            .code,
        "validation_failed"
    );

    // PATCH a `done` es la vía "editar el estado": fija completed_at y emite
    // `completed`, no `updated`.
    let done = fixture
        .service
        .update(
            &stored.id,
            UpdateActivity {
                status: Some(ActivityStatus::Done),
                ..Default::default()
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect("completar por PATCH");
    assert_eq!(done.status, ActivityStatus::Done);
    assert!(done.completed_at.is_some());
    assert_eq!(
        fixture.actions(&stored.id).await,
        vec![actions::CREATED, actions::UPDATED, actions::COMPLETED]
    );
}

#[tokio::test]
async fn list_filters_sorts_and_paginates_with_the_cursor() {
    let fixture = Fixture::start().await;
    let acme = fixture.company("Acme").await;
    let globex = fixture.company("Globex").await;
    let marta = fixture.contact("Marta").await;

    // 25 tareas con due_at creciente (minutos 0..24) para paginar por `due_at`.
    for minute in 0..25 {
        fixture
            .service
            .create(
                CreateActivity {
                    company_id: Some(acme.clone()),
                    contact_ids: Some(vec![marta.clone()]),
                    owner_id: Some("user-1".to_owned()),
                    priority: Some(if minute % 2 == 0 {
                        Priority::High
                    } else {
                        Priority::Normal
                    }),
                    ..task(
                        &format!("Tarea {minute:02}"),
                        &format!("2026-12-01T09:{minute:02}:00Z"),
                    )
                },
                "user-1",
                ActorKind::User,
            )
            .await
            .expect("sembrar tarea");
    }

    // Una interacción en otra empresa y otro responsable.
    let call = fixture
        .service
        .create(
            CreateActivity {
                company_id: Some(globex.clone()),
                owner_id: Some("user-2".to_owned()),
                ..interaction("Llamada Globex", "2026-11-25T10:30:00Z")
            },
            "user-2",
            ActorKind::User,
        )
        .await
        .expect("crear interacción");

    // Filtros por enum.
    let tasks = fixture
        .service
        .list_with_filters(ActivityFilters {
            kind: Some("task".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar tareas");
    assert_eq!(tasks.total, 25);
    assert!(tasks.items.iter().all(|item| item.kind == Kind::Task));

    let calls = fixture
        .service
        .list_with_filters(ActivityFilters {
            kind: Some("interaction".to_owned()),
            status: Some("done".to_owned()),
            activity_type: Some("call".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar interacciones");
    assert_eq!(calls.total, 1);
    assert_eq!(calls.items[0].id, call.id);

    let by_company = fixture
        .service
        .list_with_filters(ActivityFilters {
            company_id: Some(globex.clone()),
            ..Default::default()
        })
        .await
        .expect("filtrar por empresa");
    assert_eq!(by_company.total, 1);

    let by_contact = fixture
        .service
        .list_with_filters(ActivityFilters {
            contact_id: Some(marta.clone()),
            ..Default::default()
        })
        .await
        .expect("filtrar por contacto");
    assert_eq!(by_contact.total, 25);

    let by_owner = fixture
        .service
        .list_with_filters(ActivityFilters {
            owner_id: Some("user-2".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por responsable");
    assert_eq!(by_owner.total, 1);

    // Rango por fecha efectiva: coge la interacción (occurred_at) y las tareas
    // (due_at) que caen dentro.
    let in_range = fixture
        .service
        .list_with_filters(ActivityFilters {
            from: Some("2026-11-20T00:00:00Z".to_owned()),
            to: Some("2026-12-01T09:10:00Z".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por rango");
    assert_eq!(in_range.total, 1 + 11, "interacción + minutos 00..10");

    // Orden ascendente por due_at y paginación keyset: 4 páginas de 7 (7+7+7+4).
    let mut seen = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let page = fixture
            .service
            .list_with_filters(ActivityFilters {
                kind: Some("task".to_owned()),
                sort: Some("due_at".to_owned()),
                limit: Some(7),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .expect("página");
        assert_eq!(page.total, 25, "el total ignora el cursor");
        assert!(!page.items.is_empty());
        pages += 1;
        for item in &page.items {
            assert!(seen.insert(item.id.clone()), "una fila no puede repetirse");
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 4);
    assert_eq!(seen.len(), 25);

    // Errores de query con su código estable.
    for (filters, code) in [
        (
            ActivityFilters {
                sort: Some("title".to_owned()),
                ..Default::default()
            },
            "invalid_sort",
        ),
        (
            ActivityFilters {
                cursor: Some("basura".to_owned()),
                ..Default::default()
            },
            "invalid_cursor",
        ),
        (
            ActivityFilters {
                kind: Some("event".to_owned()),
                ..Default::default()
            },
            "validation_failed",
        ),
        (
            ActivityFilters {
                limit: Some(0),
                ..Default::default()
            },
            "validation_failed",
        ),
    ] {
        let error = fixture
            .service
            .list_with_filters(filters)
            .await
            .expect_err("filtro inválido");
        assert_eq!(error.code, code);
        assert_eq!(error.status, 400);
    }
}

#[tokio::test]
async fn soft_delete_and_restore_keep_the_creation_author() {
    let fixture = Fixture::start().await;

    let stored = fixture
        .service
        .create(
            task("Enviar propuesta", "2026-11-27T09:00:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear");

    let archived = fixture
        .service
        .delete(&stored.id, "user-3", ActorKind::User)
        .await
        .expect("archivar");
    assert!(archived.deleted_at.is_some());
    assert_eq!(archived.created_by.as_deref(), Some("user-1"));
    assert_eq!(archived.updated_by.as_deref(), Some("user-3"));

    assert_eq!(
        fixture
            .service
            .get(&stored.id)
            .await
            .expect_err("archivada no se lee como viva")
            .code,
        "not_found"
    );
    assert_eq!(
        fixture
            .service
            .list_with_filters(ActivityFilters::default())
            .await
            .expect("listar vivas")
            .total,
        0
    );
    assert_eq!(
        fixture
            .service
            .list_with_filters(ActivityFilters {
                include_archived: Some(true),
                ..Default::default()
            })
            .await
            .expect("listar con archivadas")
            .total,
        1
    );

    // Archivar dos veces es un 404, no un no-op.
    assert_eq!(
        fixture
            .service
            .delete(&stored.id, "user-3", ActorKind::User)
            .await
            .expect_err("ya archivada")
            .code,
        "not_found"
    );

    let restored = fixture
        .service
        .restore(&stored.id, "user-4", ActorKind::User)
        .await
        .expect("restaurar");
    assert!(restored.deleted_at.is_none());
    assert_eq!(restored.created_by.as_deref(), Some("user-1"));
    assert_eq!(restored.updated_by.as_deref(), Some("user-4"));

    // Restaurar una viva es un 404.
    assert_eq!(
        fixture
            .service
            .restore(&stored.id, "user-4", ActorKind::User)
            .await
            .expect_err("ya viva")
            .code,
        "not_found"
    );

    // El borrado lógico y la restauración también se auditan (`updated` con meta).
    assert_eq!(
        fixture.actions(&stored.id).await,
        vec![actions::CREATED, actions::UPDATED, actions::UPDATED]
    );
    let events = fixture.events(&stored.id).await;
    assert_eq!(
        events[1]
            .meta
            .as_ref()
            .and_then(|meta| meta.get_bool("deleted").ok()),
        Some(true)
    );
    assert_eq!(
        events[2]
            .meta
            .as_ref()
            .and_then(|meta| meta.get_bool("restored").ok()),
        Some(true)
    );
}

#[tokio::test]
async fn events_are_append_only_and_have_no_mutable_fields() {
    let fixture = Fixture::start().await;

    let first = fixture
        .service
        .create(
            task("Enviar propuesta", "2026-11-27T09:00:00Z"),
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("crear tarea");
    fixture
        .service
        .reschedule(
            &first.id,
            RescheduleActivity {
                due_at: "2026-11-28T09:00:00Z".to_owned(),
                reason: Some("más plazo".to_owned()),
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("reprogramar");
    fixture
        .service
        .cancel(&first.id, "se cayó la propuesta", "user-1", ActorKind::User)
        .await
        .expect("cancelar");

    let events = fixture
        .db
        .collection::<Document>("events")
        .find(doc! {})
        .await
        .expect("leer eventos");
    let before: Vec<Document> = futures_util::TryStreamExt::try_collect(events)
        .await
        .expect("colección de eventos");
    assert_eq!(before.len(), 3, "created + rescheduled + cancelled");

    // El documento de un evento no tiene campos mutables: si los tuviera, un
    // `$set` podría reescribirlo. `Event`/`EventRepo` no exponen `update`.
    for document in &before {
        assert!(document.contains_key("_id"));
        assert!(document.contains_key("entity_type"));
        assert!(document.contains_key("entity_id"));
        assert!(document.contains_key("action"));
        assert!(document.contains_key("at"));
        assert!(
            !document.contains_key("updated_at"),
            "un evento no se actualiza"
        );
        assert!(
            !document.contains_key("deleted_at"),
            "un evento no se borra"
        );
    }

    // Añadir eventos de otra actividad no reescribe los anteriores.
    let snapshot: std::collections::HashMap<String, Document> = before
        .iter()
        .map(|document| {
            (
                document
                    .get_str("_id")
                    .expect("todo evento tiene _id")
                    .to_owned(),
                document.clone(),
            )
        })
        .collect();

    let second = fixture
        .service
        .create(
            task("Otra tarea", "2026-12-02T09:00:00Z"),
            "user-2",
            ActorKind::Agent,
        )
        .await
        .expect("crear segunda tarea");

    let after: Vec<Document> = futures_util::TryStreamExt::try_collect(
        fixture
            .db
            .collection::<Document>("events")
            .find(doc! {})
            .await
            .expect("releer eventos"),
    )
    .await
    .expect("colección de eventos");
    assert_eq!(after.len(), 4, "solo se ha añadido un evento");
    for document in &after {
        let id = document.get_str("_id").expect("_id");
        if let Some(previous) = snapshot.get(id) {
            assert_eq!(previous, document, "un evento existente no puede cambiar");
        }
    }

    let created = fixture.events(&second.id).await;
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].actor_kind, "agent", "el MCP firma como agente");
}

#[tokio::test]
async fn do_not_contact_blocks_a_new_activity_with_403() {
    let fixture = Fixture::start().await;
    let contact = fixture.contact("Marta").await;

    fixture
        .contacts
        .update(
            &contact,
            UpdateContact {
                status: Some(ContactStatus::DoNotContact),
                ..Default::default()
            },
            "user-1",
        )
        .await
        .expect("marcar do_not_contact");

    let error = fixture
        .service
        .create(
            CreateActivity {
                contact_ids: Some(vec![contact]),
                ..task("Enviar propuesta", "2026-11-27T09:00:00Z")
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect_err("do_not_contact bloquea una acción nueva");
    assert_eq!(error.code, "do_not_contact");
    assert_eq!(error.status, 403);
    assert_eq!(fixture.count("activities").await, 0);
    assert_eq!(fixture.count("events").await, 0);
}

/// La puerta de `do_not_contact` frena acciones **nuevas**, no el registro de
/// hechos pasados. Si alguien pidió no ser contactado y aun así hubo una llamada
/// (o el usuario la hizo antes de marcarlo), el histórico tiene que poder
/// guardarla: si no, el registro miente y el aviso se convierte en pérdida de
/// datos.
#[tokio::test]
async fn do_not_contact_does_not_block_recording_a_past_interaction() {
    let fixture = Fixture::start().await;
    let contact = fixture.contact("Marta").await;

    fixture
        .contacts
        .update(
            &contact,
            UpdateContact {
                status: Some(ContactStatus::DoNotContact),
                ..Default::default()
            },
            "user-1",
        )
        .await
        .expect("marcar do_not_contact");

    let interaction_recorded = fixture
        .service
        .create(
            CreateActivity {
                kind: Kind::Interaction,
                activity_type: ActivityType::Call,
                title: "Llamada recibida".to_owned(),
                occurred_at: Some("2026-11-25T10:00:00Z".to_owned()),
                contact_ids: Some(vec![contact.clone()]),
                outcome: Some(InteractionOutcome::NoAnswer),
                ..Default::default()
            },
            "user-1",
            ActorKind::User,
        )
        .await
        .expect("una interacción pasada se registra aunque el contacto pida no ser contactado");

    assert_eq!(interaction_recorded.kind, Kind::Interaction);
    assert_eq!(interaction_recorded.contact_ids, vec![contact]);
    assert_eq!(fixture.count("activities").await, 1);
    assert_eq!(fixture.count("events").await, 1, "el registro se audita");
}
