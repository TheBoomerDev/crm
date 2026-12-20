//! Integration tests for the `companies` HTTP surface (F3-02), against a **real**
//! MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (see `tests/common`),
//! applies the production indexes, inserts a live `member` user and mints a real
//! JWT with the production issuer — the routes run with the same `AuthUser`
//! extractor as production.
//!
//! The router is mounted the way F3-06 will mount it
//! (`nest("/api/companies", companies_routes())`), so the paths under test are
//! the paths the server serves.
//!
//! What is asserted, in order:
//!
//! 1. the list honours every filter, the keyset cursor and the `400`s of the
//!    query contract (unknown parameter, bad sort, `limit=0`),
//! 2. the detail carries `counts`, a `null` `next_action` and ISO-8601 dates —
//!    the raw body is searched for `"$date"` so Extended JSON cannot sneak in,
//! 3. create/update/archive/restore, including the `409` that names the existing
//!    company and the `400` of an unknown body field,
//! 4. merge moves contacts/deals/activities, archives the loser with
//!    `merged_into`, absorbs tags/notes/lines and is idempotent,
//! 5. la timeline devuelve las actividades de la empresa una sola vez por
//!    actividad (aunque tengan contactos distintos), en orden descendente por
//!    fecha efectiva y paginando con el cursor de `activities`.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::MongoContainer;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::companies::companies_routes;
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "companies-routes-test-secret-0123456789ab";
const DATABASE: &str = "crm_companies_routes_test";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    _container: MongoContainer,
    db: Database,
    app: Router,
    /// Bearer of a live `member` user: members may write (API.md §Convenciones).
    token: String,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let connection = crm::db::mongo::connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        let user_id = Uuid::now_v7().to_string();
        connection
            .db
            .collection::<Document>("users")
            .insert_one(doc! {
                "_id": &user_id,
                "email": format!("{user_id}@example.com"),
                "name": "Member",
                "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
                "role": "member",
                "locale": "es",
                "active": true,
                "must_change_password": false,
                "token_version": 0,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            })
            .await
            .expect("insertar el usuario de test");

        let token = TokenIssuer::with_secret(SECRET)
            .expect("issuer de test")
            .issue(&user_id, "member", 0)
            .expect("firmar el token de test");

        let state = AppState::new(config, connection.db.clone());
        let app = Router::new()
            .nest("/api/companies", companies_routes())
            .with_state(state);

        Self {
            _container: container,
            db: connection.db,
            app,
            token,
        }
    }

    /// Calls the subrouter with the session cookie of the test user.
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> Reply {
        let request = request(method, uri, Some(&self.token), body);
        send(&self.app, request).await
    }

    /// Calls without credentials (every route must be `401`).
    async fn call_anonymous(&self, method: Method, uri: &str) -> Reply {
        send(&self.app, request(method, uri, None, None)).await
    }
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        builder = builder.header("cookie", format!("crm_access={token}"));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };

    builder
        .body(body)
        .expect("la petición de test debe construirse")
}

async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router de test debe responder");

    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1_048_576)
        .await
        .expect("el cuerpo debe leerse");
    let raw = String::from_utf8_lossy(&bytes).into_owned();

    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        raw,
    }
}

#[derive(Debug)]
struct Reply {
    status: StatusCode,
    body: Value,
    /// Body as text: used to prove no Extended JSON (`"$date"`) leaked.
    raw: String,
}

impl Reply {
    /// `code` of the uniform error envelope.
    fn code(&self) -> &str {
        self.body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn id(&self) -> &str {
        self.body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn total(&self) -> u64 {
        self.body
            .get("total")
            .and_then(Value::as_u64)
            .unwrap_or_default()
    }

    fn item_names(&self) -> Vec<String> {
        self.body["items"]
            .as_array()
            .expect("items debe ser un array")
            .iter()
            .map(|item| item["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn item_ids(&self) -> Vec<String> {
        self.body["items"]
            .as_array()
            .expect("items debe ser un array")
            .iter()
            .map(|item| item["id"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn next_cursor(&self) -> Option<String> {
        self.body
            .get("next_cursor")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn assert_iso_dates(&self, keys: &[&str]) {
        assert!(
            !self.raw.contains("$date"),
            "la respuesta no puede llevar Extended JSON: {}",
            self.raw
        );
        for key in keys {
            let value = resolve(&self.body, key)
                .as_str()
                .unwrap_or_else(|| panic!("{key} debe ser un string ISO-8601: {}", self.raw));
            assert!(
                value.ends_with('Z') && value.contains('T'),
                "{key} debe ser ISO-8601 UTC: {value}"
            );
        }
    }
}

/// Resolves `items.0.updated_at` inside a JSON value (test helper).
fn resolve<'a>(value: &'a Value, path: &str) -> &'a Value {
    let mut current = value;
    for segment in path.split('.') {
        current = match segment.parse::<usize>() {
            Ok(index) => &current[index],
            Err(_) => &current[segment],
        };
    }
    current
}

/// Creates a company through the API and returns its `_id`.
async fn create(harness: &Harness, body: Value) -> String {
    let reply = harness
        .call(Method::POST, "/api/companies", Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    reply.id().to_owned()
}

async fn count_documents(harness: &Harness, collection: &str, filter: Document) -> u64 {
    harness
        .db
        .collection::<Document>(collection)
        .count_documents(filter)
        .await
        .expect("contar documentos")
}

async fn read_document(harness: &Harness, collection: &str, id: &str) -> Document {
    harness
        .db
        .collection::<Document>(collection)
        .find_one(doc! { "_id": id })
        .await
        .expect("leer documento")
        .unwrap_or_else(|| panic!("el documento {id} de `{collection}` debe existir"))
}

/// Documento hijo mínimo (`contact`, `deal`, `activity`) colgado de una empresa.
fn child(collection: &str, company_id: &str) -> Document {
    let now = BsonDateTime::now();
    let mut document = doc! {
        "_id": Uuid::now_v7().to_string(),
        "company_id": company_id,
        "created_at": now,
        "updated_at": now,
        "deleted_at": Bson::Null,
    };
    match collection {
        "contacts" => {
            document.insert("first_name", "Marta");
            document.insert("last_name", "Ruiz");
            document.insert("status", "active");
        }
        "deals" => {
            document.insert("title", "Implantación rutas");
            document.insert("stage", "qualified");
        }
        _ => {
            document.insert("kind", "interaction");
            document.insert("type", "call");
            document.insert("status", "done");
            document.insert("occurred_at", now);
        }
    }
    document
}

// ---------------------------------------------------------------------------
// Listado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_filters_paginates_and_rejects_invalid_queries() {
    let harness = Harness::start().await;

    // Sin sesión no hay listado.
    let anonymous = harness.call_anonymous(Method::GET, "/api/companies").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    let seed = [
        ("Acme Uno", "client", "user-a", "bl-1", true),
        ("Acme Dos", "prospect", "user-b", "bl-1", false),
        ("Beta Tres", "client", "user-a", "bl-2", false),
        ("Delta Cinco", "partner", "user-b", "bl-2", false),
        ("Gamma Cuatro", "prospect", "user-a", "bl-2", false),
    ];

    for (index, (name, relationship, owner, line, tagged)) in seed.iter().enumerate() {
        let mut body = json!({
            "name": name,
            "domain": format!("empresa-{index}.es"),
            "relationship": relationship,
            "owner_id": owner,
            "business_line_ids": [line],
        });
        if *tagged {
            body["tags"] = json!(["inbound"]);
        }
        create(&harness, body).await;
    }

    // Orden por nombre: determinista aunque las cinco filas compartan milisegundo.
    let ordered = harness
        .call(Method::GET, "/api/companies?sort=name", None)
        .await;
    assert_eq!(ordered.status, StatusCode::OK);
    assert_eq!(ordered.total(), 5);
    assert_eq!(
        ordered.item_names(),
        vec![
            "Acme Dos",
            "Acme Uno",
            "Beta Tres",
            "Delta Cinco",
            "Gamma Cuatro"
        ]
    );
    ordered.assert_iso_dates(&["items.0.updated_at"]);

    // Paginación keyset: tres páginas de dos, sin repetir ni perder filas.
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let uri = match &cursor {
            Some(cursor) => format!("/api/companies?sort=name&limit=2&cursor={cursor}"),
            None => "/api/companies?sort=name&limit=2".to_owned(),
        };
        let page = harness.call(Method::GET, &uri, None).await;
        assert_eq!(page.status, StatusCode::OK, "{:?}", page.body);
        assert_eq!(page.total(), 5, "el total ignora el cursor");
        pages += 1;
        seen.extend(page.item_ids());
        match page.next_cursor() {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);
    let unique: std::collections::HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), 5, "una fila no puede repetirse entre páginas");

    // Filtros de API.md §Empresas.
    let by_relationship = harness
        .call(Method::GET, "/api/companies?relationship=client", None)
        .await;
    assert_eq!(by_relationship.total(), 2);

    let by_prefix = harness
        .call(Method::GET, "/api/companies?q=acme", None)
        .await;
    assert_eq!(by_prefix.total(), 2);

    let by_line = harness
        .call(Method::GET, "/api/companies?business_line_id=bl-1", None)
        .await;
    assert_eq!(by_line.total(), 2);

    let by_owner = harness
        .call(Method::GET, "/api/companies?owner_id=user-a", None)
        .await;
    assert_eq!(by_owner.total(), 3);

    let by_tag = harness
        .call(Method::GET, "/api/companies?tag=INBOUND", None)
        .await;
    assert_eq!(by_tag.total(), 1);

    // Errores de la query, con el código estable y el sobre uniforme.
    let bad_sort = harness
        .call(Method::GET, "/api/companies?sort=age", None)
        .await;
    assert_eq!(bad_sort.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_sort.code(), "invalid_sort");

    let bad_cursor = harness
        .call(Method::GET, "/api/companies?cursor=basura", None)
        .await;
    assert_eq!(bad_cursor.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_cursor.code(), "invalid_cursor");

    let bad_relationship = harness
        .call(Method::GET, "/api/companies?relationship=customer", None)
        .await;
    assert_eq!(bad_relationship.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_relationship.code(), "validation_failed");

    let unknown_parameter = harness
        .call(Method::GET, "/api/companies?limt=2", None)
        .await;
    assert_eq!(unknown_parameter.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_parameter.code(), "validation_failed");

    let zero_limit = harness
        .call(Method::GET, "/api/companies?limit=0", None)
        .await;
    assert_eq!(zero_limit.status, StatusCode::BAD_REQUEST);
    assert_eq!(zero_limit.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// Ficha
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_search_q_matches_mid_word_on_name_and_domain() {
    let harness = Harness::start().await;

    for (name, domain) in [
        ("Transportes García", "transportesgarcia.es"),
        ("Acme Iberia", "acme.es"),
    ] {
        create(&harness, json!({ "name": name, "domain": domain })).await;
    }

    // «portes» está en medio de «Transportes García»: con el `^` antiguo esta
    // búsqueda devolvía cero, que es el fallo que reportó producción.
    let mid_word = harness
        .call(Method::GET, "/api/companies?q=portes", None)
        .await;
    assert_eq!(mid_word.status, StatusCode::OK, "{:?}", mid_word.body);
    assert_eq!(mid_word.total(), 1, "{:?}", mid_word.body);
    assert_eq!(mid_word.item_names(), vec!["Transportes García"]);

    // Con acentos y mayúsculas, que es como se teclea.
    let with_accent = harness
        .call(Method::GET, "/api/companies?q=Garc%C3%ADa", None)
        .await;
    assert_eq!(with_accent.total(), 1, "{:?}", with_accent.body);

    // Y en medio del dominio, no solo al principio.
    let by_domain = harness
        .call(Method::GET, "/api/companies?q=garcia.es", None)
        .await;
    assert_eq!(by_domain.total(), 1, "{:?}", by_domain.body);
    assert_eq!(by_domain.item_names(), vec!["Transportes García"]);

    // El prefijo sigue funcionando: no se ha cambiado el contrato, solo el ancla.
    let by_prefix = harness
        .call(Method::GET, "/api/companies?q=acme", None)
        .await;
    assert_eq!(by_prefix.total(), 1);
}

#[tokio::test]
async fn list_sorts_by_optional_domain_and_relationship() {
    let harness = Harness::start().await;

    for (name, relationship, domain) in [
        ("Zeta", "client", Some("zeta.es")),
        ("Alpha", "prospect", None),
        ("Mu", "partner", Some("mu.es")),
    ] {
        let mut body = json!({
            "name": name,
            "relationship": relationship,
            "owner_id": "user-a",
            "business_line_ids": ["bl-1"],
        });
        if let Some(domain) = domain {
            body["domain"] = json!(domain);
        }
        if name == "Zeta" {
            body["tags"] = json!(["zulu"]);
        } else if name == "Mu" {
            body["tags"] = json!(["mango"]);
        }
        create(&harness, body).await;
    }

    // Mongo ordena los null antes que los valores de texto en ascendente.
    let asc = harness
        .call(Method::GET, "/api/companies?sort=domain", None)
        .await;
    assert_eq!(asc.status, StatusCode::OK, "{:?}", asc.body);
    assert_eq!(asc.total(), 3);
    assert_eq!(
        asc.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap_or("<missing>"))
            .collect::<Vec<_>>(),
        vec!["Alpha", "Mu", "Zeta"]
    );

    // El cursor nullable debe cruzar la frontera null → texto sin perder filas.
    let first = harness
        .call(Method::GET, "/api/companies?sort=domain&limit=1", None)
        .await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let mut cursor = first.next_cursor().expect("segunda página");
    let mut seen = first.item_ids();
    for _ in 0..2 {
        let page = harness
            .call(
                Method::GET,
                &format!("/api/companies?sort=domain&limit=1&cursor={cursor}"),
                None,
            )
            .await;
        assert_eq!(page.status, StatusCode::OK, "{:?}", page.body);
        seen.extend(page.item_ids());
        match page.next_cursor() {
            Some(next) => cursor = next,
            None => break,
        }
    }
    assert_eq!(seen.len(), 3);
    assert_eq!(
        seen.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );

    let by_relationship = harness
        .call(Method::GET, "/api/companies?sort=relationship", None)
        .await;
    assert_eq!(
        by_relationship.status,
        StatusCode::OK,
        "{:?}",
        by_relationship.body
    );
    assert_eq!(by_relationship.total(), 3);
    assert_eq!(
        by_relationship.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["relationship"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["client", "partner", "prospect"]
    );

    // Tags sort by first tag; missing tags behave as null and remain pageable.
    let by_tag = harness
        .call(Method::GET, "/api/companies?sort=tags", None)
        .await;
    assert_eq!(by_tag.status, StatusCode::OK, "{:?}", by_tag.body);
    assert_eq!(
        by_tag.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["Alpha", "Mu", "Zeta"]
    );
}

#[tokio::test]
async fn detail_carries_counts_null_next_action_and_iso_dates() {
    let harness = Harness::start().await;

    let id = create(
        &harness,
        json!({
            "name": "Acme Iberia",
            "domain": "https://WWW.Acme.ES/clientes",
            "city": "Valencia",
            "country": "es",
        }),
    )
    .await;

    let detail = harness
        .call(Method::GET, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(detail.status, StatusCode::OK, "{:?}", detail.body);
    assert_eq!(detail.id(), id);
    assert_eq!(detail.body["name"], "Acme Iberia");
    assert_eq!(detail.body["domain"], "acme.es");
    assert_eq!(detail.body["deleted_at"], Value::Null);
    assert!(
        detail.body["next_action"].is_null(),
        "next_action todavía no se calcula (F4)"
    );
    assert_eq!(detail.body["counts"]["contacts"], 0);
    assert_eq!(detail.body["counts"]["deals"], 0);
    assert_eq!(detail.body["counts"]["open_deals"], 0);
    assert_eq!(detail.body["counts"]["open_tasks"], 0);
    detail.assert_iso_dates(&["created_at", "updated_at"]);

    // Los contadores se derivan de lo que hay en las colecciones.
    for (collection, docs) in [("contacts", 2), ("deals", 2)] {
        for _ in 0..docs {
            harness
                .db
                .collection::<Document>(collection)
                .insert_one(child(collection, &id))
                .await
                .expect("sembrar hijo");
        }
    }
    // Un deal cerrado no cuenta como abierto.
    harness
        .db
        .collection::<Document>("deals")
        .insert_one(doc! {
            "_id": Uuid::now_v7().to_string(),
            "company_id": &id,
            "title": "Cerrado",
            "stage": "won",
            "deleted_at": Bson::Null,
        })
        .await
        .expect("sembrar deal ganado");

    let with_children = harness
        .call(Method::GET, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(with_children.body["counts"]["contacts"], 2);
    assert_eq!(with_children.body["counts"]["deals"], 3);
    assert_eq!(with_children.body["counts"]["open_deals"], 2);

    // 404 uniforme para un id que no existe.
    let missing = harness
        .call(
            Method::GET,
            &format!("/api/companies/{}", Uuid::now_v7()),
            None,
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.code(), "not_found");
}

// ---------------------------------------------------------------------------
// Crear, actualizar, archivar y restaurar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_update_archive_and_restore_follow_the_contract() {
    let harness = Harness::start().await;

    let id = create(
        &harness,
        json!({"name": "  Acme  Iberia  ", "domain": "acme.es", "tags": [" Feria-2026 "]}),
    )
    .await;

    let created = harness
        .call(Method::GET, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(created.body["name"], "Acme Iberia");
    assert_eq!(created.body["tags"], json!(["feria-2026"]));
    created.assert_iso_dates(&["created_at", "updated_at"]);

    // Dominio duplicado: 409 con el id existente en el mensaje.
    let duplicate = harness
        .call(
            Method::POST,
            "/api/companies",
            Some(json!({"name": "Acme bis", "domain": "www.ACME.es"})),
        )
        .await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);
    assert_eq!(duplicate.code(), "conflict");
    assert!(
        duplicate.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&id),
        "el 409 debe nombrar la empresa que ya tiene el dominio: {}",
        duplicate.body
    );

    // Campo desconocido y cuerpo sin `name`: 400, nunca se ignora en silencio.
    let unknown_field = harness
        .call(
            Method::POST,
            "/api/companies",
            Some(json!({"name": "Otra", "owner": "x"})),
        )
        .await;
    assert_eq!(unknown_field.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_field.code(), "validation_failed");

    let without_name = harness
        .call(
            Method::POST,
            "/api/companies",
            Some(json!({"domain": "x.es"})),
        )
        .await;
    assert_eq!(without_name.status, StatusCode::BAD_REQUEST);
    assert_eq!(without_name.code(), "validation_failed");

    // PATCH parcial: renombra y anexa notas; el resto se conserva.
    let patched = harness
        .call(
            Method::PATCH,
            &format!("/api/companies/{id}"),
            Some(json!({"name": "Acme Iberia SL", "notes": "  cliente estratégico  "})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    assert_eq!(patched.body["name"], "Acme Iberia SL");
    assert_eq!(patched.body["notes"], "cliente estratégico");
    assert_eq!(patched.body["domain"], "acme.es");

    let bad_patch = harness
        .call(
            Method::PATCH,
            &format!("/api/companies/{id}"),
            Some(json!({"deleted_at": "2026-01-01T00:00:00Z"})),
        )
        .await;
    assert_eq!(bad_patch.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_patch.code(), "validation_failed");

    let empty_patch = harness
        .call(
            Method::PATCH,
            &format!("/api/companies/{id}"),
            Some(json!({})),
        )
        .await;
    assert_eq!(empty_patch.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty_patch.code(), "validation_failed");

    let missing_patch = harness
        .call(
            Method::PATCH,
            &format!("/api/companies/{}", Uuid::now_v7()),
            Some(json!({"name": "Fantasma"})),
        )
        .await;
    assert_eq!(missing_patch.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_patch.code(), "not_found");

    // DELETE es soft: la ficha vuelve con `deleted_at` en ISO-8601.
    let archived = harness
        .call(Method::DELETE, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(archived.status, StatusCode::OK, "{:?}", archived.body);
    assert!(
        archived.body["deleted_at"].is_string(),
        "{:?}",
        archived.body
    );
    archived.assert_iso_dates(&["deleted_at"]);

    let after_archive = harness
        .call(Method::GET, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(after_archive.status, StatusCode::NOT_FOUND);

    let active_list = harness.call(Method::GET, "/api/companies", None).await;
    assert_eq!(active_list.total(), 0);

    let all_list = harness
        .call(Method::GET, "/api/companies?include_archived=true", None)
        .await;
    assert_eq!(all_list.total(), 1);
    assert!(all_list.body["items"][0]["deleted_at"].is_string());

    // Restaurar la devuelve a la vida; restaurar dos veces es un 404.
    let restored = harness
        .call(Method::POST, &format!("/api/companies/{id}/restore"), None)
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{:?}", restored.body);
    assert_eq!(restored.body["deleted_at"], Value::Null);
    assert_eq!(restored.body["name"], "Acme Iberia SL");

    let restored_twice = harness
        .call(Method::POST, &format!("/api/companies/{id}/restore"), None)
        .await;
    assert_eq!(restored_twice.status, StatusCode::NOT_FOUND);
    assert_eq!(restored_twice.code(), "not_found");

    // Un borrado repetido tampoco es un no-op silencioso.
    harness
        .call(Method::DELETE, &format!("/api/companies/{id}"), None)
        .await;
    let double_delete = harness
        .call(Method::DELETE, &format!("/api/companies/{id}"), None)
        .await;
    assert_eq!(double_delete.status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

#[tokio::test]
async fn merge_moves_children_archives_the_loser_and_is_idempotent() {
    let harness = Harness::start().await;

    let winner = create(
        &harness,
        json!({
            "name": "Acme Iberia",
            "business_line_ids": ["bl-1"],
            "tags": ["inbound"],
            "notes": "notas del ganador",
        }),
    )
    .await;
    let loser = create(
        &harness,
        json!({
            "name": "Acme Levante",
            "domain": "acme-levante.es",
            "business_line_ids": ["bl-2"],
            "tags": ["feria-2026"],
            "owner_id": "user-9",
            "notes": "notas del perdedor",
        }),
    )
    .await;

    // Hijos del perdedor y uno del ganador que no debe moverse.
    for collection in ["contacts", "contacts", "deals", "activities"] {
        harness
            .db
            .collection::<Document>(collection)
            .insert_one(child(collection, &loser))
            .await
            .expect("sembrar hijo del perdedor");
    }
    harness
        .db
        .collection::<Document>("contacts")
        .insert_one(child("contacts", &winner))
        .await
        .expect("sembrar hijo del ganador");

    let merged = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": winner, "loser_id": loser})),
        )
        .await;
    assert_eq!(merged.status, StatusCode::OK, "{:?}", merged.body);
    assert_eq!(merged.body["already_merged"], false);
    assert_eq!(merged.body["winner_id"], winner.as_str());
    assert_eq!(merged.body["loser_id"], loser.as_str());
    assert_eq!(merged.body["moved"]["contacts"], 2);
    assert_eq!(merged.body["moved"]["deals"], 1);
    assert_eq!(merged.body["moved"]["activities"], 1);

    // El ganador absorbe tags, líneas, notas y el dominio que le faltaba.
    let winner_doc = read_document(&harness, "companies", &winner).await;
    let tags: Vec<&str> = winner_doc
        .get_array("tags")
        .expect("tags")
        .iter()
        .filter_map(Bson::as_str)
        .collect();
    assert!(
        tags.contains(&"inbound") && tags.contains(&"feria-2026"),
        "{tags:?}"
    );
    let lines: Vec<&str> = winner_doc
        .get_array("business_line_ids")
        .expect("líneas")
        .iter()
        .filter_map(Bson::as_str)
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(winner_doc.get_str("owner_id").ok(), Some("user-9"));
    assert_eq!(winner_doc.get_str("domain").ok(), Some("acme-levante.es"));
    let notes = winner_doc.get_str("notes").expect("notas");
    assert!(notes.contains("notas del ganador") && notes.contains("notas del perdedor"));

    // El perdedor queda archivado y apuntando al ganador.
    let loser_doc = read_document(&harness, "companies", &loser).await;
    assert!(matches!(
        loser_doc.get("deleted_at"),
        Some(Bson::DateTime(_))
    ));
    assert_eq!(loser_doc.get_str("merged_into").ok(), Some(winner.as_str()));

    // Los hijos cuelgan ya del ganador.
    for collection in ["contacts", "deals", "activities"] {
        assert_eq!(
            count_documents(&harness, collection, doc! { "company_id": &loser }).await,
            0,
            "{collection} no puede seguir apuntando al perdedor"
        );
    }
    assert_eq!(
        count_documents(&harness, "contacts", doc! { "company_id": &winner }).await,
        3
    );

    // La ficha del ganador ya cuenta lo movido.
    let detail = harness
        .call(Method::GET, &format!("/api/companies/{winner}"), None)
        .await;
    assert_eq!(detail.body["counts"]["contacts"], 3);
    assert_eq!(detail.body["counts"]["deals"], 1);

    // Idempotencia: mismo par, mismo resultado, sin mover ni duplicar nada.
    let again = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": winner, "loser_id": loser})),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK, "{:?}", again.body);
    assert_eq!(again.body["already_merged"], true);
    assert_eq!(again.body["moved"]["contacts"], 0);

    let winner_again = read_document(&harness, "companies", &winner).await;
    assert_eq!(
        winner_again.get_array("tags").expect("tags").len(),
        2,
        "repetir el merge no duplica etiquetas"
    );
    assert_eq!(
        count_documents(&harness, "companies", doc! { "merged_into": &winner }).await,
        1,
        "el perdedor se archiva una sola vez"
    );

    // `keep_notes: false` deja las notas del ganador intactas.
    let quiet_winner = create(
        &harness,
        json!({"name": "Sin notas del perdedor", "notes": "solo ganador"}),
    )
    .await;
    let quiet_loser = create(
        &harness,
        json!({"name": "Notas descartadas", "notes": "no viajan"}),
    )
    .await;
    let without_notes = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({
                "winner_id": quiet_winner,
                "loser_id": quiet_loser,
                "keep_notes": false,
            })),
        )
        .await;
    assert_eq!(
        without_notes.status,
        StatusCode::OK,
        "{:?}",
        without_notes.body
    );
    let quiet_doc = read_document(&harness, "companies", &quiet_winner).await;
    assert_eq!(quiet_doc.get_str("notes").ok(), Some("solo ganador"));

    // Validaciones.
    let same = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": winner, "loser_id": winner})),
        )
        .await;
    assert_eq!(same.status, StatusCode::BAD_REQUEST);
    assert_eq!(same.code(), "validation_failed");

    let unknown = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": winner, "loser_id": Uuid::now_v7()})),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.code(), "not_found");

    let unknown_field = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": winner, "loser_id": loser, "keep_note": true})),
        )
        .await;
    assert_eq!(unknown_field.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_field.code(), "validation_failed");

    // Un perdedor ya fusionado en otra empresa es un 409, no una segunda fusión.
    let third = create(&harness, json!({"name": "Otra empresa"})).await;
    let conflict = harness
        .call(
            Method::POST,
            "/api/companies/merge",
            Some(json!({"winner_id": third, "loser_id": loser})),
        )
        .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert_eq!(conflict.code(), "conflict");
    assert!(
        conflict.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&winner),
        "el 409 debe nombrar al ganador original: {}",
        conflict.body
    );
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

/// Actividad mínima pero realista: lo que la timeline necesita leer.
async fn seed_activity(
    db: &Database,
    id: &str,
    kind: &str,
    company_id: &str,
    contact_ids: &[&str],
    effective: BsonDateTime,
    status: &str,
) {
    let mut document = doc! {
        "_id": id,
        "kind": kind,
        "type": if kind == "task" { "email" } else { "call" },
        "title": format!("Actividad {id}"),
        "summary": "Resumen de la actividad",
        "status": status,
        "priority": "high",
        "company_id": company_id,
        "contact_ids": Bson::Array(contact_ids.iter().map(|id| Bson::String((*id).to_owned())).collect::<Vec<_>>()),
        "created_at": effective,
        "updated_at": effective,
        "deleted_at": Bson::Null,
    };
    // La fecha efectiva vive en una columna distinta según la naturaleza.
    if kind == "task" {
        document.insert("due_at", effective);
    } else {
        document.insert("occurred_at", effective);
    }

    db.collection::<Document>("activities")
        .insert_one(document)
        .await
        .expect("sembrar la actividad");
}

async fn seed_contact(db: &Database, id: &str, full_name: &str) {
    db.collection::<Document>("contacts")
        .insert_one(doc! {
            "_id": id,
            "full_name": full_name,
            "deleted_at": Bson::Null,
        })
        .await
        .expect("sembrar el contacto");
}

#[tokio::test]
async fn timeline_is_empty_until_the_company_has_activities() {
    let harness = Harness::start().await;

    let company = create(&harness, json!({"name": "Acme Iberia"})).await;

    // Sin actividades: lista vacía, total 0 y ningún `pending` que anunciar.
    let empty = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline"),
            None,
        )
        .await;
    assert_eq!(empty.status, StatusCode::OK, "{:?}", empty.body);
    assert_eq!(empty.body["items"], json!([]));
    assert_eq!(empty.body["total"], 0);
    assert_eq!(empty.body["next_cursor"], Value::Null);
    assert!(
        empty.body.get("pending").is_none(),
        "el contrato ya no declara huecos: {}",
        empty.raw
    );
    assert!(!empty.raw.contains("$date"));

    // Validaciones de la timeline (mismas reglas que el listado).
    let bad_cursor = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline?cursor=basura"),
            None,
        )
        .await;
    assert_eq!(bad_cursor.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_cursor.code(), "invalid_cursor");

    let unknown_filter = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline?sort=name"),
            None,
        )
        .await;
    assert_eq!(unknown_filter.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_filter.code(), "validation_failed");

    let zero_limit = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline?limit=0"),
            None,
        )
        .await;
    assert_eq!(zero_limit.status, StatusCode::BAD_REQUEST);

    let missing_company = harness
        .call(
            Method::GET,
            &format!("/api/companies/{}/timeline", Uuid::now_v7()),
            None,
        )
        .await;
    assert_eq!(missing_company.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_company.code(), "not_found");
}

#[tokio::test]
async fn timeline_shows_each_activity_once_and_paginates_by_effective_date() {
    let harness = Harness::start().await;

    let company = create(&harness, json!({"name": "Acme Iberia"})).await;
    let other = create(&harness, json!({"name": "Otra empresa"})).await;

    // Dos contactos distintos de la misma empresa: la actividad se enlaza a
    // ambos, y la timeline no debe repetirla una vez por contacto.
    let marta = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01";
    let diego = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c02";
    seed_contact(&harness.db, marta, "Marta Ruiz").await;
    seed_contact(&harness.db, diego, "Diego Ferrán").await;

    let older = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a01";
    let newer = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a02";
    let foreign = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a03";

    // La interacción es más antigua que la tarea: la fecha efectiva mezcla
    // `occurred_at` y `due_at`, no el campo `updated_at`.
    seed_activity(
        &harness.db,
        older,
        "interaction",
        &company,
        &[marta, diego],
        BsonDateTime::from_millis(1_795_000_000_000), // 2026-11-18
        "done",
    )
    .await;
    seed_activity(
        &harness.db,
        newer,
        "task",
        &company,
        &[diego],
        BsonDateTime::from_millis(1_795_500_000_000), // 2026-11-24
        "open",
    )
    .await;
    // De otra empresa: no puede colarse en esta timeline.
    seed_activity(
        &harness.db,
        foreign,
        "interaction",
        &other,
        &[marta],
        BsonDateTime::from_millis(1_795_600_000_000),
        "done",
    )
    .await;

    let timeline = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline"),
            None,
        )
        .await;
    assert_eq!(timeline.status, StatusCode::OK, "{:?}", timeline.body);
    assert_eq!(timeline.body["total"], 2, "la otra empresa no cuenta");

    let items = timeline.body["items"].as_array().expect("items");
    assert_eq!(
        items.len(),
        2,
        "una actividad con dos contactos es una fila, no dos: {timeline:?}"
    );
    assert_eq!(items[0]["id"], newer, "lo más reciente primero");
    assert_eq!(items[1]["id"], older);
    assert_eq!(items[0]["kind"], "task");
    assert_eq!(items[0]["status"], "open");
    assert_eq!(items[0]["priority"], "high");
    assert_eq!(items[1]["kind"], "interaction");
    assert_eq!(items[1]["status"], "done");
    assert_eq!(items[0]["type"], "email");
    assert_eq!(items[1]["type"], "call");
    assert_eq!(items[1]["company"]["id"], company);
    assert_eq!(items[1]["company"]["name"], "Acme Iberia");
    assert_eq!(
        items[1]["contacts"].as_array().expect("contactos").len(),
        2,
        "los dos contactos de la interacción se resuelven en lote"
    );
    assert_eq!(items[1]["contacts"][0]["full_name"], "Marta Ruiz");
    assert_eq!(items[1]["contacts"][1]["full_name"], "Diego Ferrán");
    assert!(
        items
            .iter()
            .all(|item| item["at"].as_str().is_some_and(|at| at.ends_with('Z'))),
        "todas las fechas son ISO-8601: {timeline:?}"
    );
    assert!(!timeline.raw.contains("$date"));

    // Cursor estable: dos páginas de uno, sin repetir ni saltar filas.
    let first_page = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline?limit=1"),
            None,
        )
        .await;
    assert_eq!(first_page.status, StatusCode::OK, "{:?}", first_page.body);
    assert_eq!(first_page.body["items"].as_array().expect("items").len(), 1);
    assert_eq!(first_page.body["total"], 2, "el total ignora el cursor");
    assert_eq!(first_page.body["items"][0]["id"], newer);
    let cursor = first_page.next_cursor().expect("hay segunda página");

    let second_page = harness
        .call(
            Method::GET,
            &format!("/api/companies/{company}/timeline?limit=1&cursor={cursor}"),
            None,
        )
        .await;
    assert_eq!(second_page.status, StatusCode::OK, "{:?}", second_page.body);
    let rows = second_page.body["items"].as_array().expect("items");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["id"], older,
        "el cursor continúa por fecha efectiva"
    );
    assert!(second_page.next_cursor().is_none());
}
