//! Integration tests for the `contacts` domain against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container on a free port (see
//! `tests/common`), applies the production indexes and drives the same
//! `ContactService` the routes will call. The container is removed by `Drop`
//! even when an assertion panics.

use std::collections::{HashMap, HashSet};

use mongodb::Database;
use mongodb::bson::{Bson, Document, doc};
use uuid::Uuid;

use crm::db::indexes::ensure_indexes;
use crm::db::mongo::connect_with;
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::{
    ConsentInput, ContactFilters, ContactService, ContactStatus, CreateContact, RoleInCompany,
    UpdateContact,
};

mod common;

use common::MongoContainer;

/// Database created inside the ephemeral server.
const DATABASE: &str = "crm_test_contacts";

struct Fixture {
    _container: MongoContainer,
    db: Database,
    service: ContactService,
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
            service: ContactService::from_db(&connection.db),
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
}

/// Cuerpo mínimo de creación.
fn create(first_name: &str, last_name: &str) -> CreateContact {
    CreateContact {
        first_name: first_name.to_owned(),
        last_name: last_name.to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn create_normalizes_a_dirty_email_and_persists_a_canonical_document() {
    let fixture = Fixture::start().await;
    let company_id = fixture.company("Acme").await;

    let input = CreateContact {
        first_name: "  Marta \t".to_owned(),
        last_name: " Ruiz  de  la Torre ".to_owned(),
        email: Some("  Mayus@Example.COM  ".to_owned()),
        emails_secondary: Some(vec![
            " M.Ruiz@Acme.es ".to_owned(),
            "m.ruiz@acme.es".to_owned(),
            "MAYUS@example.com".to_owned(),
            String::new(),
        ]),
        phone: Some("+34 600 123 222".to_owned()),
        mobile: Some("600.98.76.54".to_owned()),
        job_title: Some("  Directora  de  Operaciones ".to_owned()),
        company_id: Some(company_id.clone()),
        role_in_company: Some(RoleInCompany::DecisionMaker),
        is_primary: Some(true),
        locale: Some("ES".to_owned()),
        consent: Some(ConsentInput {
            marketing: true,
            source: Some(" Mailchimp ".to_owned()),
            at: Some("2026-01-15T09:00:00Z".to_owned()),
        }),
        tags: Some(vec!["  Operaciones ".to_owned(), "operaciones".to_owned()]),
        notes: Some("  Prefiere llamadas por la mañana.  ".to_owned()),
        external_ids: Some(HashMap::from([(
            " Twenty ".to_owned(),
            " person-xyz ".to_owned(),
        )])),
        ..Default::default()
    };

    let contact = fixture
        .service
        .create(input, "user-1")
        .await
        .expect("crear contacto");

    assert_eq!(contact.first_name, "Marta");
    assert_eq!(contact.last_name, "Ruiz de la Torre");
    assert_eq!(contact.full_name, "Marta Ruiz de la Torre");
    assert_eq!(contact.email.as_deref(), Some("mayus@example.com"));
    assert_eq!(
        contact.email_raw.as_deref(),
        Some("Mayus@Example.COM"),
        "el original se conserva tal y como llegó (recortado)"
    );
    assert_eq!(
        contact.emails_secondary,
        vec!["m.ruiz@acme.es".to_owned()],
        "sin duplicados y sin repetir el principal"
    );
    assert_eq!(contact.phone.as_deref(), Some("+34600123222"));
    assert_eq!(contact.mobile.as_deref(), Some("600987654"));
    assert_eq!(
        contact.job_title.as_deref(),
        Some("Directora de Operaciones")
    );
    assert_eq!(contact.company_id.as_deref(), Some(company_id.as_str()));
    assert_eq!(contact.role_in_company, Some(RoleInCompany::DecisionMaker));
    assert!(contact.is_primary);
    assert_eq!(contact.locale.as_deref(), Some("es"));
    assert_eq!(contact.status, ContactStatus::Active);
    assert_eq!(contact.tags, vec!["operaciones".to_owned()]);
    assert_eq!(
        contact.notes.as_deref(),
        Some("Prefiere llamadas por la mañana.")
    );
    assert_eq!(contact.source.as_deref(), Some("manual"));
    assert_eq!(contact.created_by.as_deref(), Some("user-1"));
    assert_eq!(contact.updated_by.as_deref(), Some("user-1"));
    assert!(contact.deleted_at.is_none());
    assert_eq!(
        contact.external_ids.get("twenty").map(String::as_str),
        Some("person-xyz")
    );

    let consent = contact.consent.as_ref().expect("consent guardado");
    assert!(consent.marketing);
    assert_eq!(consent.source.as_deref(), Some("Mailchimp"));

    let uuid = Uuid::parse_str(&contact.id).expect("el _id debe ser UUID");
    assert_eq!(uuid.get_version_num(), 7, "los ids son UUIDv7");

    let raw = fixture
        .db
        .collection::<Document>("contacts")
        .find_one(doc! { "_id": &contact.id })
        .await
        .expect("leer documento")
        .expect("el documento existe");

    assert!(
        matches!(raw.get("created_at"), Some(Bson::DateTime(_))),
        "created_at se guarda como fecha BSON, no como string"
    );
    assert!(matches!(raw.get("updated_at"), Some(Bson::DateTime(_))));
    assert_eq!(raw.get("deleted_at"), Some(&Bson::Null));
    assert_eq!(
        raw.get("email").and_then(Bson::as_str),
        Some("mayus@example.com")
    );
    assert_eq!(
        raw.get("email_raw").and_then(Bson::as_str),
        Some("Mayus@Example.COM")
    );
    assert_eq!(
        raw.get("role_in_company").and_then(Bson::as_str),
        Some("decision_maker")
    );
    assert_eq!(raw.get("status").and_then(Bson::as_str), Some("active"));

    let stored_consent = raw
        .get_document("consent")
        .expect("consent es un subdocumento");
    assert_eq!(stored_consent.get_bool("marketing").ok(), Some(true));
    assert!(
        matches!(stored_consent.get("at"), Some(Bson::DateTime(_))),
        "consent.at viaja como fecha"
    );

    assert_eq!(
        raw.get_document("external_ids")
            .ok()
            .and_then(|ids| ids.get_str("twenty").ok()),
        Some("person-xyz")
    );
}

#[tokio::test]
async fn a_contact_without_email_keeps_email_raw_empty() {
    let fixture = Fixture::start().await;

    let contact = fixture
        .service
        .create(create("Ana", "Solo"), "user-1")
        .await
        .expect("crear sin email");
    assert!(contact.email.is_none());
    assert!(contact.email_raw.is_none());
    assert_eq!(contact.full_name, "Ana Solo");
    assert!(contact.role_in_company.is_none());
    assert!(!contact.is_primary);
}

#[tokio::test]
async fn duplicate_email_ignores_capitalization_and_names_the_existing_contact() {
    let fixture = Fixture::start().await;

    let first = fixture
        .service
        .create(
            CreateContact {
                email: Some("Marta.Ruiz@Acme.es".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "user-1",
        )
        .await
        .expect("primer contacto");

    let error = fixture
        .service
        .create(
            CreateContact {
                email: Some("  MARTA.RUIZ@ACME.ES ".to_owned()),
                ..create("Marta", "Ruiz bis")
            },
            "user-1",
        )
        .await
        .expect_err("el email ya existe");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.status, 409);
    assert!(
        error.message.contains(&first.id),
        "el mensaje 409 debe incluir el id existente: {}",
        error.message
    );

    // Archivar libera el email: el índice único es parcial sobre no borrados.
    fixture
        .service
        .archive(&first.id, "user-2")
        .await
        .expect("archivar");
    let replacement = fixture
        .service
        .create(
            CreateContact {
                email: Some("marta.ruiz@acme.es".to_owned()),
                ..create("Marta", "Nueva")
            },
            "user-3",
        )
        .await
        .expect("el email archivado se puede reutilizar");
    assert_eq!(replacement.email.as_deref(), Some("marta.ruiz@acme.es"));

    // Restaurar el original volvería a chocar: 409 con el id de quien lo tiene.
    let error = fixture
        .service
        .restore(&first.id, "user-4")
        .await
        .expect_err("restaurar choca con el email ocupado");
    assert_eq!(error.code, "conflict");
    assert!(error.message.contains(&replacement.id));
}

#[tokio::test]
async fn orphan_contacts_are_valid_but_unknown_or_archived_companies_are_not() {
    let fixture = Fixture::start().await;

    // Huérfano: típico de Mailchimp, MODELO_DATOS §2 lo permite.
    let orphan = fixture
        .service
        .create(create("Huérfano", "Sin Empresa"), "user-1")
        .await
        .expect("un contacto sin empresa es válido");
    assert!(orphan.company_id.is_none());

    // Empresa inexistente: 404, no un campo roto.
    let error = fixture
        .service
        .create(
            CreateContact {
                company_id: Some("0193f2a1-7c3e-7c9a-9b21-000000000000".to_owned()),
                ..create("Fantasma", "Empresa")
            },
            "user-1",
        )
        .await
        .expect_err("la empresa no existe");
    assert_eq!(error.code, "not_found");
    assert_eq!(error.status, 404);
    assert!(error.message.contains("empresa no encontrada"));

    // Empresa archivada: tampoco.
    let archived_company = fixture.company("Antigua").await;
    fixture
        .companies
        .archive(&archived_company, "user-1")
        .await
        .expect("archivar empresa");
    let error = fixture
        .service
        .create(
            CreateContact {
                company_id: Some(archived_company.clone()),
                ..create("Tarde", "Llegada")
            },
            "user-1",
        )
        .await
        .expect_err("la empresa está archivada");
    assert_eq!(error.code, "not_found");

    // Con una empresa viva, se guarda y aparece en su listado.
    let live = fixture.company("Viva").await;
    let contact = fixture
        .service
        .create(
            CreateContact {
                company_id: Some(live.clone()),
                ..create("Marta", "Ruiz")
            },
            "user-1",
        )
        .await
        .expect("empresa viva");
    assert_eq!(contact.company_id.as_deref(), Some(live.as_str()));

    let listed = fixture
        .service
        .list_by_company(&live, None, 50)
        .await
        .expect("contactos de la empresa");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, contact.id);

    // Un PATCH no puede mover el contacto a una empresa inexistente ni archivada.
    let error = fixture
        .service
        .update(
            &contact.id,
            UpdateContact {
                company_id: Some(Some("0193f2a1-7c3e-7c9a-9b21-111111111111".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect_err("empresa inexistente");
    assert_eq!(error.code, "not_found");

    let error = fixture
        .service
        .update(
            &contact.id,
            UpdateContact {
                company_id: Some(Some(archived_company)),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect_err("empresa archivada");
    assert_eq!(error.code, "not_found");

    // Y el contacto sigue en la empresa viva: el PATCH fallido no escribió nada.
    assert_eq!(
        fixture
            .service
            .get(&contact.id)
            .await
            .expect("leer")
            .company_id
            .as_deref(),
        Some(live.as_str())
    );

    // `null` lo devuelve a huérfano.
    let detached = fixture
        .service
        .update(
            &contact.id,
            UpdateContact {
                company_id: Some(None),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("desvincular empresa");
    assert!(detached.company_id.is_none());
}

#[tokio::test]
async fn list_filters_by_company_status_role_and_owner() {
    let fixture = Fixture::start().await;

    let acme = fixture.company("Acme").await;
    let beta = fixture.company("Beta").await;

    struct Seed<'a> {
        first: &'a str,
        last: &'a str,
        company: Option<&'a str>,
        status: ContactStatus,
        role: RoleInCompany,
        owner: &'a str,
    }

    let seed = [
        Seed {
            first: "Marta",
            last: "Ruiz",
            company: Some(acme.as_str()),
            status: ContactStatus::Active,
            role: RoleInCompany::DecisionMaker,
            owner: "user-a",
        },
        Seed {
            first: "Luis",
            last: "Pérez",
            company: Some(acme.as_str()),
            status: ContactStatus::Left,
            role: RoleInCompany::Champion,
            owner: "user-b",
        },
        Seed {
            first: "Ana",
            last: "Soler",
            company: Some(beta.as_str()),
            status: ContactStatus::Active,
            role: RoleInCompany::Champion,
            owner: "user-a",
        },
        Seed {
            first: "Pablo",
            last: "Gil",
            company: None,
            status: ContactStatus::DoNotContact,
            role: RoleInCompany::Other,
            owner: "user-b",
        },
        Seed {
            first: "Rosa",
            last: "Marín",
            company: Some(acme.as_str()),
            status: ContactStatus::Active,
            role: RoleInCompany::User,
            owner: "user-a",
        },
    ];

    let mut created = Vec::new();
    for seed in seed {
        let input = CreateContact {
            email: Some(format!("{}@acme.es", seed.first.to_lowercase())),
            company_id: seed.company.map(str::to_owned),
            status: Some(seed.status),
            role_in_company: Some(seed.role),
            owner_id: Some(seed.owner.to_owned()),
            ..create(seed.first, seed.last)
        };
        created.push(
            fixture
                .service
                .create(input, "user-a")
                .await
                .expect("sembrar contacto"),
        );
    }

    let all = fixture
        .service
        .list_with_filters(ContactFilters::default())
        .await
        .expect("listar todos");
    assert_eq!(all.total, 5);

    // Orden por nombre (`full_name`) para afirmar el orden con inserciones del
    // mismo milisegundo.
    let ordered = fixture
        .service
        .list_with_filters(ContactFilters {
            sort: Some("name".to_owned()),
            ..Default::default()
        })
        .await
        .expect("listar por nombre");
    let names: Vec<&str> = ordered
        .items
        .iter()
        .map(|item| item.full_name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "Ana Soler",
            "Luis Pérez",
            "Marta Ruiz",
            "Pablo Gil",
            "Rosa Marín"
        ]
    );

    let by_company = fixture
        .service
        .list_with_filters(ContactFilters {
            company_id: Some(acme.clone()),
            ..Default::default()
        })
        .await
        .expect("filtrar por empresa");
    assert_eq!(by_company.total, 3);

    let by_status = fixture
        .service
        .list_with_filters(ContactFilters {
            status: Some("active".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por estado");
    assert_eq!(by_status.total, 3);

    let by_role = fixture
        .service
        .list_with_filters(ContactFilters {
            role_in_company: Some("champion".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por papel");
    assert_eq!(by_role.total, 2);

    let by_owner = fixture
        .service
        .list_with_filters(ContactFilters {
            owner_id: Some("user-a".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por responsable");
    assert_eq!(by_owner.total, 3);

    let by_prefix = fixture
        .service
        .list_with_filters(ContactFilters {
            q: Some("marta".to_owned()),
            ..Default::default()
        })
        .await
        .expect("buscar por prefijo de nombre");
    assert_eq!(by_prefix.total, 1);

    let by_email_prefix = fixture
        .service
        .list_with_filters(ContactFilters {
            q: Some("luis@".to_owned()),
            ..Default::default()
        })
        .await
        .expect("buscar por prefijo de email");
    assert_eq!(by_email_prefix.total, 1);

    // Soft delete fuera de listas; `include_archived` lo devuelve.
    fixture
        .service
        .archive(&created[2].id, "user-z")
        .await
        .expect("archivar uno");
    let active = fixture
        .service
        .list_with_filters(ContactFilters::default())
        .await
        .expect("listar activos");
    assert_eq!(active.total, 4);
    assert!(active.items.iter().all(|item| item.id != created[2].id));

    let with_archived = fixture
        .service
        .list_with_filters(ContactFilters {
            include_archived: Some(true),
            ..Default::default()
        })
        .await
        .expect("listar con archivados");
    assert_eq!(with_archived.total, 5);
    assert!(
        with_archived
            .items
            .iter()
            .any(|item| item.id == created[2].id && item.deleted_at.is_some())
    );

    // Errores de validación de la query, con su código estable.
    for (filters, code) in [
        (
            ContactFilters {
                sort: Some("age".to_owned()),
                ..Default::default()
            },
            "invalid_sort",
        ),
        (
            ContactFilters {
                cursor: Some("basura".to_owned()),
                ..Default::default()
            },
            "invalid_cursor",
        ),
        (
            ContactFilters {
                status: Some("bounced".to_owned()),
                ..Default::default()
            },
            "validation_failed",
        ),
        (
            ContactFilters {
                role_in_company: Some("boss".to_owned()),
                ..Default::default()
            },
            "validation_failed",
        ),
        (
            ContactFilters {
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
async fn twenty_five_contacts_paginate_with_the_cursor_without_repeats() {
    let fixture = Fixture::start().await;
    let company = fixture.company("Acme").await;

    let mut expected: HashSet<String> = HashSet::new();
    for index in 0..25 {
        let contact = fixture
            .service
            .create(
                CreateContact {
                    email: Some(format!("persona{index:02}@acme.es")),
                    company_id: Some(company.clone()),
                    ..create(&format!("Nombre{index:02}"), "Apellido")
                },
                "user-1",
            )
            .await
            .expect("sembrar contacto");
        expected.insert(contact.id);
    }
    assert_eq!(expected.len(), 25);

    // Cuatro páginas de siete (7+7+7+4) por nombre.
    let mut seen: HashSet<String> = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let page = fixture
            .service
            .list_with_filters(ContactFilters {
                sort: Some("name".to_owned()),
                limit: Some(7),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .expect("página");
        assert_eq!(page.total, 25, "el total ignora el cursor");
        assert!(
            !page.items.is_empty(),
            "una página intermedia no puede venir vacía"
        );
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
    assert_eq!(seen, expected);

    // El orden por defecto (`-updated_at` + `_id`) también pagina sin repetir
    // aunque las 25 filas compartan milisegundo.
    let mut default_seen: HashSet<String> = HashSet::new();
    let mut default_cursor: Option<String> = None;
    loop {
        let page = fixture
            .service
            .list_with_filters(ContactFilters {
                limit: Some(9),
                cursor: default_cursor.clone(),
                ..Default::default()
            })
            .await
            .expect("página por defecto");
        for item in &page.items {
            assert!(default_seen.insert(item.id.clone()));
        }
        match page.next_cursor {
            Some(next) => default_cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(default_seen, expected);
}

#[tokio::test]
async fn soft_delete_and_restore_keep_the_author_of_creation() {
    let fixture = Fixture::start().await;

    let contact = fixture
        .service
        .create(
            CreateContact {
                email: Some("marta@acme.es".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "user-1",
        )
        .await
        .expect("crear");

    let archived = fixture
        .service
        .archive(&contact.id, "user-3")
        .await
        .expect("archivar");
    assert!(archived.deleted_at.is_some());
    assert_eq!(archived.created_by.as_deref(), Some("user-1"));
    assert_eq!(archived.updated_by.as_deref(), Some("user-3"));

    assert_eq!(
        fixture
            .service
            .get(&contact.id)
            .await
            .expect_err("archivado no se lee como activo")
            .code,
        "not_found"
    );
    assert!(
        fixture
            .service
            .find_by_email("MARTA@acme.es")
            .await
            .expect("buscar archivado")
            .is_none(),
        "el email archivado no bloquea la deduplicación"
    );
    assert!(
        fixture
            .service
            .get_including_deleted(&contact.id)
            .await
            .expect("leer archivado")
            .is_archived()
    );
    // Archivar dos veces no es un no-op silencioso.
    assert_eq!(
        fixture
            .service
            .archive(&contact.id, "user-5")
            .await
            .expect_err("ya archivado")
            .code,
        "not_found"
    );

    let restored = fixture
        .service
        .restore(&contact.id, "user-4")
        .await
        .expect("restaurar");
    assert!(restored.deleted_at.is_none());
    assert_eq!(restored.created_by.as_deref(), Some("user-1"));
    assert_eq!(restored.updated_by.as_deref(), Some("user-4"));
    assert_eq!(
        fixture
            .service
            .list_with_filters(ContactFilters::default())
            .await
            .expect("listar")
            .total,
        1
    );

    // Restaurar un contacto activo es un 404, no un no-op.
    assert_eq!(
        fixture
            .service
            .restore(&contact.id, "user-4")
            .await
            .expect_err("ya activo")
            .code,
        "not_found"
    );

    // La búsqueda por email normaliza la entrada del usuario.
    let found = fixture
        .service
        .find_by_email("  MARTA@Acme.ES ")
        .await
        .expect("buscar")
        .expect("existe");
    assert_eq!(found.id, contact.id);
}

#[tokio::test]
async fn update_is_partial_and_renormalizes_the_email() {
    let fixture = Fixture::start().await;

    let marta = fixture
        .service
        .create(
            CreateContact {
                email: Some("marta@acme.es".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "user-1",
        )
        .await
        .expect("marta");
    let luis = fixture
        .service
        .create(
            CreateContact {
                email: Some("luis@acme.es".to_owned()),
                ..create("Luis", "Pérez")
            },
            "user-1",
        )
        .await
        .expect("luis");

    // Renombrar recalcula `full_name` y no toca lo que no viene.
    let renamed = fixture
        .service
        .update(
            &marta.id,
            UpdateContact {
                last_name: Some("  Ruiz de la Torre  ".to_owned()),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("renombrar");
    assert_eq!(renamed.full_name, "Marta Ruiz de la Torre");
    assert_eq!(renamed.first_name, "Marta");
    assert_eq!(renamed.email.as_deref(), Some("marta@acme.es"));
    assert_eq!(renamed.created_by.as_deref(), Some("user-1"));
    assert_eq!(renamed.updated_by.as_deref(), Some("user-2"));

    // Renormalizar el propio email no choca consigo mismo y actualiza la forma.
    let same = fixture
        .service
        .update(
            &marta.id,
            UpdateContact {
                email: Some(Some("Marta@ACME.es".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("mismo email renormalizado");
    assert_eq!(same.email.as_deref(), Some("marta@acme.es"));
    assert_eq!(
        same.email_raw.as_deref(),
        Some("Marta@ACME.es"),
        "si cambia la forma, se conserva el original"
    );

    // El email de otro contacto activo es un 409 y no se escribe nada.
    let error = fixture
        .service
        .update(
            &marta.id,
            UpdateContact {
                email: Some(Some("  LUIS@acme.es ".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect_err("email de luis");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.status, 409);
    assert!(error.message.contains(&luis.id));
    assert_eq!(
        fixture
            .service
            .get(&marta.id)
            .await
            .expect("leer")
            .email
            .as_deref(),
        Some("marta@acme.es")
    );

    // Limpiar el email con `null` libera el valor para otro contacto.
    let cleared = fixture
        .service
        .update(
            &marta.id,
            UpdateContact {
                email: Some(None),
                status: Some(ContactStatus::Left),
                role_in_company: Some(Some(RoleInCompany::Influencer)),
                notes: Some(Some("  se fue a otra empresa  ".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("limpiar email");
    assert!(cleared.email.is_none());
    assert!(cleared.email_raw.is_none());
    assert_eq!(cleared.status, ContactStatus::Left);
    assert_eq!(cleared.role_in_company, Some(RoleInCompany::Influencer));
    assert_eq!(cleared.notes.as_deref(), Some("se fue a otra empresa"));

    fixture
        .service
        .create(
            CreateContact {
                email: Some("marta@acme.es".to_owned()),
                ..create("Otra", "Marta")
            },
            "user-3",
        )
        .await
        .expect("el email liberado se puede reutilizar");

    // Un PATCH vacío no es un no-op silencioso.
    assert_eq!(
        fixture
            .service
            .update(&luis.id, UpdateContact::default(), "user-2")
            .await
            .expect_err("patch vacío")
            .code,
        "validation_failed"
    );
}

#[tokio::test]
async fn create_rejects_invalid_names_emails_phones_and_duplicates_within_a_request() {
    let fixture = Fixture::start().await;

    for (input, expected_field) in [
        (create("   ", "Ruiz"), "first_name"),
        (create("Marta", "  "), "last_name"),
        (
            CreateContact {
                email: Some("sin arroba".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "email",
        ),
        (
            CreateContact {
                email: Some("marta@acme".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "email",
        ),
        (
            CreateContact {
                phone: Some("llamar".to_owned()),
                ..create("Marta", "Ruiz")
            },
            "teléfono",
        ),
        (
            CreateContact {
                consent: Some(ConsentInput {
                    marketing: true,
                    source: None,
                    at: Some("ayer".to_owned()),
                }),
                ..create("Marta", "Ruiz")
            },
            "consent.at",
        ),
    ] {
        let error = fixture
            .service
            .create(input, "user-1")
            .await
            .expect_err("entrada inválida");
        assert_eq!(error.code, "validation_failed", "campo: {expected_field}");
        assert_eq!(error.status, 400);
        assert!(
            error.message.contains(expected_field),
            "«{}» debe nombrar el campo «{expected_field}»",
            error.message
        );
    }

    // Ningún intento inválido debe haber dejado documento.
    assert_eq!(
        fixture
            .service
            .list_with_filters(ContactFilters::default())
            .await
            .expect("listar")
            .total,
        0
    );
}
