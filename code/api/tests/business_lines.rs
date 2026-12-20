//! Integration tests for the `business_lines` HTTP surface (F5-01), against a
//! **real** MongoDB 7.
//!
//! No mocks: each test starts its own `mongo:7` container (see `tests/common`),
//! applies the production indexes (`business_lines_slug_unique` included),
//! inserts a live `member` user and mints a real JWT with the production issuer,
//! so the routes run with the same `AuthUser` extractor as production.
//!
//! The router is mounted the way `router::build` mounts it
//! (`nest("/api/business-lines", business_lines_routes())`), so the paths under
//! test are the paths the server serves.
//!
//! What is asserted, in order:
//!
//! 1. the catalogue is ordered by `position` then `name`, hides archived lines
//!    unless `include_archived=true`, and rejects unknown query parameters,
//! 2. `POST` derives the slug from the name (accents and spaces folded), applies
//!    the neutral colour, appends the position and stamps the author,
//! 3. a duplicated slug or name is `409 conflict` naming the existing line; an
//!    invalid colour or an unknown body field is `400`,
//! 4. `PATCH` is partial (`null` clears the description) and rejects unknown
//!    fields and empty bodies,
//! 5. `DELETE` on a line used by two companies is `422 rule_violation` with
//!    `details.in_use` carrying both ids, and the companies are left untouched;
//!    a free line is `204` and `POST …/restore` brings it back,
//! 6. restoring into a slug that was taken meanwhile is `409`,
//! 7. every route is `401` without a session.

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
use crm::domain::business_lines::business_lines_routes;
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "business-lines-routes-secret-0123456789";
const DATABASE: &str = "crm_business_lines_test";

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
            .expect("los índices del catálogo deben crearse");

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
            .nest("/api/business-lines", business_lines_routes())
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
        send(&self.app, request(method, uri, Some(&self.token), body)).await
    }

    /// Calls without credentials (every route must be `401`).
    async fn call_anonymous(&self, method: Method, uri: &str) -> Reply {
        send(&self.app, request(method, uri, None, None)).await
    }

    /// Router de producción (`router::build`) sobre la misma base de datos.
    ///
    /// Los tests del agregado montan el subrouter con `nest` para hablar de
    /// rutas, no del stack de middleware; este atajo comprueba que el `.nest` de
    /// `router.rs` deja el catálogo donde la API dice que está.
    fn production_app(&self) -> Router {
        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(self._container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        crm::router::build(AppState::new(config, self.db.clone()))
    }
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        // Como un navegador: `Host` y, en peticiones mutantes, un `Origin` del
        // mismo origen. El subrouter no monta el guard de CSRF, pero el router de
        // producción sí, y la prueba de montaje usa estas mismas peticiones.
        builder = builder
            .header("host", "127.0.0.1:8090")
            .header("origin", "http://127.0.0.1:8090")
            .header("cookie", format!("crm_access={token}"));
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

    fn slug(&self) -> &str {
        self.body
            .get("slug")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn total(&self) -> u64 {
        self.body
            .get("total")
            .and_then(Value::as_u64)
            .unwrap_or_default()
    }

    fn item_values(&self, key: &str) -> Vec<Value> {
        self.body["items"]
            .as_array()
            .expect("items debe ser un array")
            .iter()
            .map(|item| item[key].clone())
            .collect()
    }

    fn item_strings(&self, key: &str) -> Vec<String> {
        self.item_values(key)
            .into_iter()
            .map(|value| value.as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Ids listed in `details.in_use` of a `422 rule_violation`.
    fn in_use_ids(&self) -> Vec<String> {
        self.body["details"]["in_use"]
            .as_array()
            .unwrap_or_else(|| panic!("details.in_use debe ser un array: {}", self.raw))
            .iter()
            .map(|entry| {
                entry["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("in_use debe traer ids: {}", self.raw))
                    .to_owned()
            })
            .collect()
    }

    fn assert_iso_dates(&self, keys: &[&str]) {
        assert!(
            !self.raw.contains("$date"),
            "la respuesta no puede llevar Extended JSON: {}",
            self.raw
        );
        for key in keys {
            let mut current = &self.body;
            for segment in key.split('.') {
                current = match segment.parse::<usize>() {
                    Ok(index) => &current[index],
                    Err(_) => &current[segment],
                };
            }
            let value = current
                .as_str()
                .unwrap_or_else(|| panic!("{key} debe ser ISO-8601: {}", self.raw));
            assert!(
                value.ends_with('Z') && value.contains('T'),
                "{key} debe ser ISO-8601 UTC: {value}"
            );
        }
    }
}

/// Creates a business line through the API and returns the whole `201` body.
async fn create_line(harness: &Harness, body: Value) -> Value {
    let reply = harness
        .call(Method::POST, "/api/business-lines", Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    reply.body
}

/// Inserts a company that references `line_id`, as the companies domain stores it.
async fn insert_company(harness: &Harness, name: &str, line_id: &str) -> String {
    let id = Uuid::now_v7().to_string();
    let now = BsonDateTime::now();
    harness
        .db
        .collection::<Document>("companies")
        .insert_one(doc! {
            "_id": &id,
            "name": name,
            "business_line_ids": [line_id],
            "primary_business_line_id": line_id,
            "relationship": "prospect",
            "tags": Vec::<String>::new(),
            "external_ids": Document::new(),
            "created_at": now,
            "updated_at": now,
            "deleted_at": Bson::Null,
        })
        .await
        .expect("insertar empresa de test");
    id
}

async fn count_documents(harness: &Harness, collection: &str, filter: Document) -> u64 {
    harness
        .db
        .collection::<Document>(collection)
        .count_documents(filter)
        .await
        .expect("contar documentos")
}

// ---------------------------------------------------------------------------
// Listado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_orders_by_position_then_name_and_hides_archived_lines() {
    let harness = Harness::start().await;

    // Sin catálogo la respuesta es un array vacío, no un 404.
    let empty = harness.call(Method::GET, "/api/business-lines", None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.total(), 0);

    // Se crean fuera de orden a propósito: el orden lo fija `position`.
    let late = create_line(&harness, json!({"name": "Mantenimiento", "position": 30})).await;
    let first = create_line(&harness, json!({"name": "Software", "position": 10})).await;
    create_line(&harness, json!({"name": "Soporte", "position": 20})).await;
    let tie = create_line(&harness, json!({"name": "Auditoría", "position": 10})).await;

    let listed = harness.call(Method::GET, "/api/business-lines", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.total(), 4);
    // A igualdad de `position`, manda el nombre.
    assert_eq!(
        listed.item_strings("name"),
        vec!["Auditoría", "Software", "Soporte", "Mantenimiento"]
    );
    listed.assert_iso_dates(&["items.0.created_at", "items.0.updated_at"]);
    assert_eq!(
        listed.body["items"][0]["id"], tie["id"],
        "la posición 10 más el nombre más bajo va primero"
    );

    // Archivar una línea libre la saca del listado salvo que se pida.
    let archived = harness
        .call(
            Method::DELETE,
            &format!("/api/business-lines/{}", late["id"].as_str().expect("id")),
            None,
        )
        .await;
    assert_eq!(archived.status, StatusCode::NO_CONTENT);

    let live = harness.call(Method::GET, "/api/business-lines", None).await;
    assert_eq!(live.total(), 3);

    let all = harness
        .call(
            Method::GET,
            "/api/business-lines?include_archived=true",
            None,
        )
        .await;
    assert_eq!(all.total(), 4);
    assert!(
        all.body["items"][3]["deleted_at"].is_string(),
        "la archivada viaja con su fecha: {:?}",
        all.body
    );

    // `include_inactive` es el nombre que documenta API.md; ambos valen.
    let by_api_md = harness
        .call(
            Method::GET,
            "/api/business-lines?include_inactive=true",
            None,
        )
        .await;
    assert_eq!(by_api_md.total(), 4);

    // Un parámetro desconocido es un 400, no un listado silenciosamente distinto.
    let unknown = harness
        .call(Method::GET, "/api/business-lines?limit=5", None)
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");

    // La ficha de una línea viva responde con el mismo DTO.
    let detail = harness
        .call(
            Method::GET,
            &format!("/api/business-lines/{}", first["id"].as_str().expect("id")),
            None,
        )
        .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.slug(), "software");
    assert_eq!(detail.body["position"], 10);

    let missing = harness
        .call(
            Method::GET,
            &format!("/api/business-lines/{}", Uuid::now_v7()),
            None,
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.code(), "not_found");
}

// ---------------------------------------------------------------------------
// Alta
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_folds_accents_in_the_slug_and_fills_the_defaults() {
    let harness = Harness::start().await;

    let created = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "  Consultoría   TI "})),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(created.body["name"], "Consultoría TI");
    assert_eq!(
        created.slug(),
        "consultoria-ti",
        "el slug se deriva del nombre plegando acentos y espacios"
    );
    assert_eq!(created.body["color"], "#64748b", "color neutro por defecto");
    assert_eq!(created.body["position"], 10, "la primera línea va a 10");
    assert_eq!(created.body["active"], true);
    assert_eq!(created.body["deleted_at"], Value::Null);
    assert!(created.body.get("description").is_none());
    created.assert_iso_dates(&["created_at", "updated_at"]);
    assert!(
        created.body["created_by"].is_string(),
        "la autoría se toma de la sesión: {:?}",
        created.body
    );

    // La segunda sin posición se anexa después, no repite la 10.
    let second = create_line(&harness, json!({"name": "Software"})).await;
    assert_eq!(second["position"], 20);

    // Un color explícito se normaliza a minúsculas.
    let colored = create_line(
        &harness,
        json!({"name": "Soporte", "color": "#0EA5E9", "description": "  Guardias  "}),
    )
    .await;
    assert_eq!(colored["color"], "#0ea5e9");
    assert_eq!(colored["description"], "Guardias");

    // Un slug explícito también se normaliza.
    let explicit = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "Rutas", "slug": "Rutas y Optimización"})),
        )
        .await;
    assert_eq!(explicit.status, StatusCode::CREATED, "{:?}", explicit.body);
    assert_eq!(explicit.slug(), "rutas-y-optimizacion");

    // Guardado en Mongo con el `_id` como string y `active` booleano.
    let stored = count_documents(
        &harness,
        "business_lines",
        doc! {"slug": "consultoria-ti", "deleted_at": Bson::Null},
    )
    .await;
    assert_eq!(stored, 1);
}

#[tokio::test]
async fn create_rejects_duplicate_slugs_names_and_invalid_colors() {
    let harness = Harness::start().await;

    let original = create_line(&harness, json!({"name": "Consultoría TI"})).await;
    let original_id = original["id"].as_str().expect("id").to_owned();
    create_line(&harness, json!({"name": "Soporte"})).await;

    // Mismo nombre: mismo slug derivado → 409 que nombra la línea existente.
    let duplicate = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "Consultoría TI"})),
        )
        .await;
    assert_eq!(
        duplicate.status,
        StatusCode::CONFLICT,
        "{:?}",
        duplicate.body
    );
    assert_eq!(duplicate.code(), "conflict");
    assert!(
        duplicate.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&original_id),
        "el 409 debe nombrar la línea que ya tiene el slug: {:?}",
        duplicate.body
    );

    // Nombre distinto que pliega al mismo slug.
    let same_slug = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "Consultoria Ti"})),
        )
        .await;
    assert_eq!(same_slug.status, StatusCode::CONFLICT);
    assert_eq!(same_slug.code(), "conflict");

    // Nombre ya usado (sin distinguir mayúsculas) aunque el slug sea otro.
    let same_name = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "SOPORTE", "slug": "soporte-otra"})),
        )
        .await;
    assert_eq!(same_name.status, StatusCode::CONFLICT);
    assert_eq!(same_name.code(), "conflict");

    // Color inválido → 400 antes de escribir nada.
    for color in ["#fff", "0ea5e9", "#0ea5e99", "azul", "#zzzzzz"] {
        let invalid = harness
            .call(
                Method::POST,
                "/api/business-lines",
                Some(json!({"name": format!("Línea {color}"), "color": color})),
            )
            .await;
        assert_eq!(
            invalid.status,
            StatusCode::BAD_REQUEST,
            "«{color}» debe rechazarse: {:?}",
            invalid.body
        );
        assert_eq!(invalid.code(), "validation_failed");
    }

    // Campo desconocido, cuerpo sin nombre y nombre vacío → 400.
    let unknown_field = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "Otra", "deleted_at": null})),
        )
        .await;
    assert_eq!(unknown_field.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_field.code(), "validation_failed");

    let without_name = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"color": "#0ea5e9"})),
        )
        .await;
    assert_eq!(without_name.status, StatusCode::BAD_REQUEST);

    let blank_name = harness
        .call(
            Method::POST,
            "/api/business-lines",
            Some(json!({"name": "   "})),
        )
        .await;
    assert_eq!(blank_name.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank_name.code(), "validation_failed");

    // Nada de lo rechazado se guardó: solo las dos líneas válidas.
    assert_eq!(
        count_documents(&harness, "business_lines", doc! {}).await,
        2
    );
}

// ---------------------------------------------------------------------------
// Edición
// ---------------------------------------------------------------------------

#[tokio::test]
async fn patch_is_partial_and_rejects_unknown_or_empty_bodies() {
    let harness = Harness::start().await;

    let line = create_line(
        &harness,
        json!({"name": "Software", "color": "#0ea5e9", "description": "Producto"}),
    )
    .await;
    let id = line["id"].as_str().expect("id").to_owned();

    // Parcial: renombra y limpia la descripción; el resto se conserva.
    let patched = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"name": "Software y rutas", "description": null, "position": 5, "active": false})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    assert_eq!(patched.body["name"], "Software y rutas");
    assert!(
        patched.body.get("description").is_none(),
        "la descripción limpiada no viaja: {:?}",
        patched.body
    );
    assert_eq!(patched.body["position"], 5);
    assert_eq!(patched.body["active"], false);
    assert_eq!(patched.body["color"], "#0ea5e9", "el color no se toca");

    // El nombre cambió pero el slug se mantiene: es la clave estable.
    assert_eq!(patched.slug(), "software");

    // Recolorear y escribir descripción nueva.
    let recolored = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"color": "#F97316", "description": "  Con rutas  "})),
        )
        .await;
    assert_eq!(recolored.status, StatusCode::OK, "{:?}", recolored.body);
    assert_eq!(recolored.body["color"], "#f97316");
    assert_eq!(recolored.body["description"], "Con rutas");

    // Color inválido en PATCH también es 400.
    let bad_color = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"color": "naranja"})),
        )
        .await;
    assert_eq!(bad_color.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_color.code(), "validation_failed");

    // Campo desconocido, cuerpo vacío y posición negativa.
    let unknown = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"deleted_at": "2026-01-01T00:00:00Z"})),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");

    let empty = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({})),
        )
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.code(), "validation_failed");

    let negative = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"position": -1})),
        )
        .await;
    assert_eq!(negative.status, StatusCode::BAD_REQUEST);
    assert_eq!(negative.code(), "validation_failed");

    // Cambiar el slug a uno ocupado y editar una línea inexistente.
    create_line(&harness, json!({"name": "Soporte"})).await;
    let taken = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{id}"),
            Some(json!({"slug": "soporte"})),
        )
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(taken.code(), "conflict");

    let missing = harness
        .call(
            Method::PATCH,
            &format!("/api/business-lines/{}", Uuid::now_v7()),
            Some(json!({"name": "Fantasma"})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.code(), "not_found");
}

// ---------------------------------------------------------------------------
// Borrado lógico y restauración
// ---------------------------------------------------------------------------

#[tokio::test]
async fn delete_refuses_a_line_used_by_two_companies_and_leaves_them_untouched() {
    let harness = Harness::start().await;

    let line = create_line(&harness, json!({"name": "Rutas y optimización"})).await;
    let id = line["id"].as_str().expect("id").to_owned();

    let acme = insert_company(&harness, "Acme", &id).await;
    let beta = insert_company(&harness, "Beta", &id).await;

    let refused = harness
        .call(Method::DELETE, &format!("/api/business-lines/{id}"), None)
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{:?}",
        refused.body
    );
    assert_eq!(
        refused.code(),
        "rule_violation",
        "un 409 genérico no dice qué empresas la usan: {:?}",
        refused.body
    );

    let mut in_use = refused.in_use_ids();
    in_use.sort();
    let mut expected = vec![acme.clone(), beta.clone()];
    expected.sort();
    assert_eq!(
        in_use, expected,
        "details.in_use debe listar las dos empresas"
    );
    assert!(
        refused.body["details"]["in_use"][0]["name"].is_string(),
        "el uso lleva el nombre para que lo entienda una persona: {:?}",
        refused.body
    );

    // Las empresas no se tocan: siguen apuntando a la línea y siguen vivas.
    assert_eq!(
        count_documents(&harness, "companies", doc! {"business_line_ids": &id}).await,
        2
    );
    assert_eq!(
        count_documents(&harness, "companies", doc! {"deleted_at": Bson::Null}).await,
        2
    );

    // La línea sigue viva tras el rechazo.
    let still_there = harness
        .call(Method::GET, &format!("/api/business-lines/{id}"), None)
        .await;
    assert_eq!(still_there.status, StatusCode::OK);

    // Una línea que nadie usa sí se archiva, con `204` y sin cuerpo.
    let free = create_line(&harness, json!({"name": "Mantenimiento"})).await;
    let free_id = free["id"].as_str().expect("id").to_owned();

    let archived = harness
        .call(
            Method::DELETE,
            &format!("/api/business-lines/{free_id}"),
            None,
        )
        .await;
    assert_eq!(
        archived.status,
        StatusCode::NO_CONTENT,
        "{:?}",
        archived.body
    );
    assert!(
        archived.raw.is_empty(),
        "204 no lleva cuerpo: {}",
        archived.raw
    );

    // El soft delete conserva el documento: solo se marca `deleted_at`.
    assert_eq!(
        count_documents(&harness, "business_lines", doc! {"_id": &free_id}).await,
        1
    );
    let stored = count_documents(
        &harness,
        "business_lines",
        doc! {"_id": &free_id, "deleted_at": {"$ne": Bson::Null}},
    )
    .await;
    assert_eq!(stored, 1);

    // Y ya no está en el catálogo vivo.
    let live = harness.call(Method::GET, "/api/business-lines", None).await;
    assert_eq!(live.total(), 1);

    let gone = harness
        .call(Method::GET, &format!("/api/business-lines/{free_id}"), None)
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Restaurar la devuelve a la vida (200 con la línea) y restaurar dos veces
    // es un 404.
    let restored = harness
        .call(
            Method::POST,
            &format!("/api/business-lines/{free_id}/restore"),
            None,
        )
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{:?}", restored.body);
    assert_eq!(restored.id(), free_id);
    assert_eq!(restored.body["deleted_at"], Value::Null);

    let twice = harness
        .call(
            Method::POST,
            &format!("/api/business-lines/{free_id}/restore"),
            None,
        )
        .await;
    assert_eq!(twice.status, StatusCode::NOT_FOUND);
    assert_eq!(twice.code(), "not_found");

    // Un borrado repetido tampoco es un no-op silencioso.
    harness
        .call(
            Method::DELETE,
            &format!("/api/business-lines/{free_id}"),
            None,
        )
        .await;
    let double_delete = harness
        .call(
            Method::DELETE,
            &format!("/api/business-lines/{free_id}"),
            None,
        )
        .await;
    assert_eq!(double_delete.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn restore_conflicts_when_another_line_took_the_slug_meanwhile() {
    let harness = Harness::start().await;

    let original = create_line(&harness, json!({"name": "Software"})).await;
    let id = original["id"].as_str().expect("id").to_owned();

    let archived = harness
        .call(Method::DELETE, &format!("/api/business-lines/{id}"), None)
        .await;
    assert_eq!(archived.status, StatusCode::NO_CONTENT);

    // El índice es parcial: con la primera archivada, el slug queda libre.
    let replacement = create_line(&harness, json!({"name": "Software"})).await;
    assert_eq!(replacement["slug"], "software");

    let refused = harness
        .call(
            Method::POST,
            &format!("/api/business-lines/{id}/restore"),
            None,
        )
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{:?}", refused.body);
    assert_eq!(refused.code(), "conflict");
    assert!(
        refused.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains(replacement["id"].as_str().expect("id")),
        "el 409 debe nombrar la línea que ahora tiene el slug: {:?}",
        refused.body
    );
}

// ---------------------------------------------------------------------------
// Autenticación
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_route_is_unauthorized_without_a_session() {
    let harness = Harness::start().await;
    let id = Uuid::now_v7().to_string();

    let cases = [
        (Method::GET, "/api/business-lines".to_owned()),
        (Method::POST, "/api/business-lines".to_owned()),
        (Method::GET, format!("/api/business-lines/{id}")),
        (Method::PATCH, format!("/api/business-lines/{id}")),
        (Method::DELETE, format!("/api/business-lines/{id}")),
        (Method::POST, format!("/api/business-lines/{id}/restore")),
    ];

    for (method, uri) in cases {
        let reply = harness.call_anonymous(method.clone(), &uri).await;
        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} debe exigir sesión: {:?}",
            reply.body
        );
        assert_eq!(reply.code(), "unauthenticated");
    }

    // El rechazo no escribió nada.
    assert_eq!(
        count_documents(&harness, "business_lines", doc! {}).await,
        0
    );
}

// ---------------------------------------------------------------------------
// Montaje en el router de producción
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_production_router_mounts_the_catalogue_under_api() {
    let harness = Harness::start().await;
    let app = harness.production_app();

    // Sin sesión: 401 JSON, no el HTML de la SPA ni el 404 de `/api`.
    let anonymous = send(
        &app,
        request(Method::GET, "/api/business-lines", None, None),
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.code(), "unauthenticated");

    // Con sesión: el sobre del catálogo.
    let listed = send(
        &app,
        request(
            Method::GET,
            "/api/business-lines",
            Some(&harness.token),
            None,
        ),
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{:?}", listed.body);
    assert_eq!(listed.total(), 0);
    assert_eq!(listed.body["items"], json!([]));

    // Y se puede escribir: el alta responde `201` con la línea.
    let created = send(
        &app,
        request(
            Method::POST,
            "/api/business-lines",
            Some(&harness.token),
            Some(json!({"name": "Consultoría TI"})),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(created.slug(), "consultoria-ti");
}
