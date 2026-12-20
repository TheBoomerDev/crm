//! Integration tests for the `companies` domain against a **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container on a free port (see
//! `tests/common`), applies the production indexes and drives the same
//! `CompanyService` the routes will call. The container is removed by `Drop`
//! even when an assertion panics.

use std::collections::{HashMap, HashSet};

use mongodb::Database;
use mongodb::bson::{Bson, Document, doc};
use uuid::Uuid;

use crm::db::indexes::ensure_indexes;
use crm::db::mongo::connect_with;
use crm::domain::companies::{
    CompanyFilters, CompanyService, CreateCompany, Relationship, UpdateCompany,
};

mod common;

use common::MongoContainer;

/// Database created inside the ephemeral server.
const DATABASE: &str = "crm_test_companies";

struct Fixture {
    _container: MongoContainer,
    db: Database,
    service: CompanyService,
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
        let service = CompanyService::from_db(&connection.db);

        Self {
            _container: container,
            db: connection.db,
            service,
        }
    }
}

/// Cuerpo mínimo de creación.
fn create(name: &str, domain: Option<&str>) -> CreateCompany {
    CreateCompany {
        name: name.to_owned(),
        domain: domain.map(str::to_owned),
        ..Default::default()
    }
}

#[tokio::test]
async fn create_normalizes_and_persists_a_canonical_document() {
    let fixture = Fixture::start().await;

    let input = CreateCompany {
        name: "  Acme \t Iberia   SL ".to_owned(),
        domain: Some("HTTPS://WWW.Acme.ES/path?q=1".to_owned()),
        website: Some("https://acme.es".to_owned()),
        city: Some("  Valencia ".to_owned()),
        country: Some("es".to_owned()),
        tags: Some(vec![
            "  Feria-2026 ".to_owned(),
            "feria-2026".to_owned(),
            String::new(),
        ]),
        external_ids: Some(HashMap::from([(
            " Twenty ".to_owned(),
            " abc-123 ".to_owned(),
        )])),
        ..Default::default()
    };

    let company = fixture
        .service
        .create(input, "user-1")
        .await
        .expect("crear empresa");

    assert_eq!(company.name, "Acme Iberia SL");
    assert_eq!(company.domain.as_deref(), Some("acme.es"));
    assert_eq!(company.city.as_deref(), Some("Valencia"));
    assert_eq!(company.country.as_deref(), Some("ES"));
    assert_eq!(company.relationship, Relationship::Prospect);
    assert_eq!(company.tags, vec!["feria-2026".to_owned()]);
    assert_eq!(company.source.as_deref(), Some("manual"));
    assert_eq!(company.created_by.as_deref(), Some("user-1"));
    assert_eq!(company.updated_by.as_deref(), Some("user-1"));
    assert!(company.deleted_at.is_none());

    let uuid = Uuid::parse_str(&company.id).expect("el _id debe ser UUID");
    assert_eq!(uuid.get_version_num(), 7, "los ids son UUIDv7");

    let raw = fixture
        .db
        .collection::<Document>("companies")
        .find_one(doc! { "_id": &company.id })
        .await
        .expect("leer documento")
        .expect("el documento existe");

    assert!(
        matches!(raw.get("created_at"), Some(Bson::DateTime(_))),
        "created_at se guarda como fecha BSON, no como string"
    );
    assert!(matches!(raw.get("updated_at"), Some(Bson::DateTime(_))));
    assert_eq!(raw.get("deleted_at"), Some(&Bson::Null));
    assert_eq!(raw.get("domain").and_then(Bson::as_str), Some("acme.es"));
    assert_eq!(
        raw.get_document("external_ids")
            .ok()
            .and_then(|ids| ids.get_str("twenty").ok()),
        Some("abc-123")
    );
}

#[tokio::test]
async fn domain_falls_back_to_the_website_and_rejects_garbage() {
    let fixture = Fixture::start().await;

    let from_website = fixture
        .service
        .create(
            CreateCompany {
                name: "Solo Web".to_owned(),
                website: Some("http://WWW.Solo-Web.COM:8443/x".to_owned()),
                ..Default::default()
            },
            "user-1",
        )
        .await
        .expect("el dominio se deduce de la web");
    assert_eq!(from_website.domain.as_deref(), Some("solo-web.com"));

    let empty_name = fixture
        .service
        .create(create("   ", None), "user-1")
        .await
        .expect_err("name vacío");
    assert_eq!(empty_name.code, "validation_failed");
    assert_eq!(empty_name.status, 400);

    let bad_domain = fixture
        .service
        .create(create("Rara", Some("no es un dominio")), "user-1")
        .await
        .expect_err("dominio inválido");
    assert_eq!(bad_domain.code, "validation_failed");

    let primary_outside = fixture
        .service
        .create(
            CreateCompany {
                name: "Líneas".to_owned(),
                business_line_ids: Some(vec!["bl-1".to_owned()]),
                primary_business_line_id: Some("bl-2".to_owned()),
                ..Default::default()
            },
            "user-1",
        )
        .await
        .expect_err("la línea principal debe estar en la lista");
    assert_eq!(primary_outside.code, "validation_failed");
}

#[tokio::test]
async fn duplicate_domain_is_a_conflict_that_names_the_existing_company() {
    let fixture = Fixture::start().await;

    let first = fixture
        .service
        .create(create("Acme", Some("acme.es")), "user-1")
        .await
        .expect("primera empresa");

    let error = fixture
        .service
        .create(
            create("Acme bis", Some("https://www.ACME.es/otra")),
            "user-1",
        )
        .await
        .expect_err("el dominio ya existe");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.status, 409);
    assert!(
        error.message.contains(&first.id),
        "el mensaje 409 debe incluir el id existente: {}",
        error.message
    );

    // Archivar libera el dominio: el índice único es parcial sobre no borrados.
    fixture
        .service
        .archive(&first.id, "user-2")
        .await
        .expect("archivar");
    let replacement = fixture
        .service
        .create(create("Acme nueva", Some("www.acme.es")), "user-3")
        .await
        .expect("el dominio archivado se puede reutilizar");
    assert_eq!(replacement.domain.as_deref(), Some("acme.es"));

    // Restaurar la original volvería a chocar: 409 con el id de la que lo tiene.
    let error = fixture
        .service
        .restore(&first.id, "user-4")
        .await
        .expect_err("restaurar choca con el dominio ocupado");
    assert_eq!(error.code, "conflict");
    assert!(error.message.contains(&replacement.id));
}

#[tokio::test]
async fn list_filters_and_paginates_with_the_cursor() {
    let fixture = Fixture::start().await;

    let seed: [(&str, Relationship); 5] = [
        ("Acme Uno", Relationship::Client),
        ("Acme Dos", Relationship::Prospect),
        ("Beta Tres", Relationship::Client),
        ("Delta Cinco", Relationship::Partner),
        ("Gamma Cuatro", Relationship::Prospect),
    ];

    let mut created = Vec::new();
    for (index, (name, relationship)) in seed.iter().enumerate() {
        let input = CreateCompany {
            name: (*name).to_owned(),
            owner_id: Some(if index % 2 == 0 { "user-a" } else { "user-b" }.to_owned()),
            business_line_ids: Some(vec![if index < 3 { "bl-1" } else { "bl-2" }.to_owned()]),
            tags: Some(if index == 0 {
                vec!["inbound".to_owned()]
            } else {
                Vec::new()
            }),
            relationship: Some(*relationship),
            ..Default::default()
        };
        created.push(
            fixture
                .service
                .create(input, "user-a")
                .await
                .expect("sembrar empresa"),
        );
    }

    // Orden por nombre: la única forma determinista de afirmar el orden con
    // cinco inserciones en el mismo milisegundo.
    let ordered = fixture
        .service
        .list_with_filters(CompanyFilters {
            sort: Some("name".to_owned()),
            ..Default::default()
        })
        .await
        .expect("listar ordenado por nombre");
    let names: Vec<&str> = ordered
        .items
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "Acme Dos",
            "Acme Uno",
            "Beta Tres",
            "Delta Cinco",
            "Gamma Cuatro"
        ]
    );
    assert_eq!(ordered.total, 5);

    // Paginación keyset: tres páginas de dos, sin repetir ni perder filas.
    let mut seen: HashSet<String> = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let page = fixture
            .service
            .list_with_filters(CompanyFilters {
                sort: Some("name".to_owned()),
                limit: Some(2),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .expect("página");
        assert_eq!(page.total, 5, "el total ignora el cursor");
        pages += 1;
        for item in &page.items {
            assert!(seen.insert(item.id.clone()), "una fila no puede repetirse");
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);

    // El orden por defecto (`-updated_at` + `_id`) también pagina sin repetir,
    // incluso cuando las cinco filas comparten milisegundo.
    let mut default_seen: HashSet<String> = HashSet::new();
    let mut default_cursor: Option<String> = None;
    loop {
        let page = fixture
            .service
            .list_with_filters(CompanyFilters {
                limit: Some(2),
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
    assert_eq!(default_seen.len(), 5);

    // Filtros de la API.md §Empresas.
    let by_relationship = fixture
        .service
        .list_with_filters(CompanyFilters {
            relationship: Some("client".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por relación");
    assert_eq!(by_relationship.total, 2);

    let by_business_line = fixture
        .service
        .list_with_filters(CompanyFilters {
            business_line_id: Some("bl-1".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por línea");
    assert_eq!(by_business_line.total, 3);

    let by_owner = fixture
        .service
        .list_with_filters(CompanyFilters {
            owner_id: Some("user-a".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por responsable");
    assert_eq!(by_owner.total, 3);

    let by_tag = fixture
        .service
        .list_with_filters(CompanyFilters {
            tag: Some("INBOUND".to_owned()),
            ..Default::default()
        })
        .await
        .expect("filtrar por etiqueta");
    assert_eq!(by_tag.total, 1);

    let by_prefix = fixture
        .service
        .list_with_filters(CompanyFilters {
            q: Some("acme".to_owned()),
            ..Default::default()
        })
        .await
        .expect("buscar por prefijo");
    assert_eq!(by_prefix.total, 2);

    // Soft delete fuera de listas; `include_archived` lo devuelve.
    fixture
        .service
        .archive(&created[2].id, "user-z")
        .await
        .expect("archivar una");
    let active = fixture
        .service
        .list_with_filters(CompanyFilters::default())
        .await
        .expect("listar activas");
    assert_eq!(active.total, 4);
    assert!(active.items.iter().all(|item| item.id != created[2].id));

    let all = fixture
        .service
        .list_with_filters(CompanyFilters {
            include_archived: Some(true),
            ..Default::default()
        })
        .await
        .expect("listar con archivadas");
    assert_eq!(all.total, 5);
    assert!(
        all.items
            .iter()
            .any(|item| item.id == created[2].id && item.deleted_at.is_some())
    );

    // Errores de validación de la query, con su código estable.
    assert_eq!(
        fixture
            .service
            .list_with_filters(CompanyFilters {
                sort: Some("age".to_owned()),
                ..Default::default()
            })
            .await
            .expect_err("sort inválido")
            .code,
        "invalid_sort"
    );
    assert_eq!(
        fixture
            .service
            .list_with_filters(CompanyFilters {
                cursor: Some("basura".to_owned()),
                ..Default::default()
            })
            .await
            .expect_err("cursor inválido")
            .code,
        "invalid_cursor"
    );
    assert_eq!(
        fixture
            .service
            .list_with_filters(CompanyFilters {
                relationship: Some("customer".to_owned()),
                ..Default::default()
            })
            .await
            .expect_err("relación inválida")
            .code,
        "validation_failed"
    );
}

#[tokio::test]
async fn soft_delete_and_restore_keep_the_author_of_creation() {
    let fixture = Fixture::start().await;

    let company = fixture
        .service
        .create(create("Acme", Some("acme.es")), "user-1")
        .await
        .expect("crear");

    let updated = fixture
        .service
        .update(
            &company.id,
            UpdateCompany {
                name: Some("Acme Iberia".to_owned()),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("renombrar");
    assert_eq!(updated.name, "Acme Iberia");
    assert_eq!(updated.created_by.as_deref(), Some("user-1"));
    assert_eq!(updated.updated_by.as_deref(), Some("user-2"));

    let archived = fixture
        .service
        .archive(&company.id, "user-3")
        .await
        .expect("archivar");
    assert!(archived.deleted_at.is_some());
    assert_eq!(archived.created_by.as_deref(), Some("user-1"));
    assert_eq!(archived.updated_by.as_deref(), Some("user-3"));

    assert_eq!(
        fixture
            .service
            .get(&company.id)
            .await
            .expect_err("archivada no se lee como activa")
            .code,
        "not_found"
    );
    assert_eq!(
        fixture
            .service
            .list_with_filters(CompanyFilters::default())
            .await
            .expect("listar")
            .total,
        0
    );
    assert!(
        fixture
            .service
            .get_including_deleted(&company.id)
            .await
            .expect("leer archivada")
            .is_archived()
    );
    // Archivar dos veces no es un no-op silencioso.
    assert_eq!(
        fixture
            .service
            .archive(&company.id, "user-5")
            .await
            .expect_err("ya archivada")
            .code,
        "not_found"
    );

    let restored = fixture
        .service
        .restore(&company.id, "user-4")
        .await
        .expect("restaurar");
    assert!(restored.deleted_at.is_none());
    assert_eq!(restored.created_by.as_deref(), Some("user-1"));
    assert_eq!(restored.updated_by.as_deref(), Some("user-4"));
    assert_eq!(
        fixture
            .service
            .list_with_filters(CompanyFilters::default())
            .await
            .expect("listar")
            .total,
        1
    );

    // Restaurar una empresa activa es un 404, no un no-op.
    assert_eq!(
        fixture
            .service
            .restore(&company.id, "user-4")
            .await
            .expect_err("ya activa")
            .code,
        "not_found"
    );
}

#[tokio::test]
async fn update_is_partial_and_renormalizes_the_domain() {
    let fixture = Fixture::start().await;

    let acme = fixture
        .service
        .create(create("Acme", Some("acme.es")), "user-1")
        .await
        .expect("acme");
    let beta = fixture
        .service
        .create(create("Beta", Some("beta.es")), "user-1")
        .await
        .expect("beta");

    // Renormalizar el propio dominio no choca consigo mismo.
    let same = fixture
        .service
        .update(
            &beta.id,
            UpdateCompany {
                domain: Some(Some("https://WWW.Beta.ES/clientes".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("mismo dominio renormalizado");
    assert_eq!(same.domain.as_deref(), Some("beta.es"));

    // El dominio de otra empresa activa es un 409 y no se escribe nada.
    let error = fixture
        .service
        .update(
            &acme.id,
            UpdateCompany {
                domain: Some(Some("HTTPS://WWW.BETA.ES/contacto".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect_err("dominio de beta");
    assert_eq!(error.code, "conflict");
    assert!(error.message.contains(&beta.id));
    assert_eq!(
        fixture
            .service
            .get(&acme.id)
            .await
            .expect("leer")
            .domain
            .as_deref(),
        Some("acme.es")
    );

    // Limpiar el dominio con `null` lo libera para otra empresa.
    let cleared = fixture
        .service
        .update(
            &acme.id,
            UpdateCompany {
                domain: Some(None),
                notes: Some(Some("  sin web todavía  ".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("limpiar dominio");
    assert!(cleared.domain.is_none());
    assert_eq!(cleared.notes.as_deref(), Some("sin web todavía"));
    assert_eq!(cleared.updated_by.as_deref(), Some("user-2"));

    fixture
        .service
        .create(create("Acme tercera", Some("acme.es")), "user-3")
        .await
        .expect("el dominio liberado se puede reutilizar");

    // Un PATCH vacío no es un no-op silencioso.
    assert_eq!(
        fixture
            .service
            .update(&beta.id, UpdateCompany::default(), "user-2")
            .await
            .expect_err("patch vacío")
            .code,
        "validation_failed"
    );

    // Cambiar las líneas sin actualizar la principal deja una referencia colgando.
    fixture
        .service
        .update(
            &beta.id,
            UpdateCompany {
                business_line_ids: Some(vec!["bl-1".to_owned(), "bl-2".to_owned()]),
                primary_business_line_id: Some(Some("bl-2".to_owned())),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect("líneas y principal juntas");
    let error = fixture
        .service
        .update(
            &beta.id,
            UpdateCompany {
                business_line_ids: Some(vec!["bl-1".to_owned()]),
                ..Default::default()
            },
            "user-2",
        )
        .await
        .expect_err("la principal quedaría fuera de la lista");
    assert_eq!(error.code, "validation_failed");
}
