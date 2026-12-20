//! Integration tests for the `contacts` HTTP routes, against a **real**
//! MongoDB 7 (no mocks).
//!
//! Each test starts its own `mongo:7` container through [`common::MongoContainer`]
//! (ephemeral port, removed on `Drop`), applies the production indexes, creates
//! a real `users` document and signs a real access token — so `AuthUser` runs
//! its production code path, not a stub.
//!
//! The subrouter is mounted the way `F3-06` will mount it, with the same
//! `Extension<ApiKeys>` layer `router::build` puts on `/api`:
//!
//! ```text
//! Router::new().nest("/api/contacts", contacts_routes()).with_state(state)
//! ```
//!
//! Covered here (API.md §Contactos):
//!
//! 1. listado con todos los filtros y paginación por cursor (sin filas
//!    repetidas ni saltadas),
//! 2. rechazos de query (`invalid_sort`, `validation_failed`),
//! 3. detalle con la empresa resumida y fechas ISO-8601 (nunca Extended JSON),
//! 4. `404` en id inexistente y en contacto archivado,
//! 5. alta con email sucio que se responde ya normalizado,
//! 6. duplicado de email → `409` con el id existente,
//! 7. campos desconocidos y JSON roto → `400`,
//! 8. archivar / restaurar (y que archivar dos veces sea `404`),
//! 9. `PATCH` parcial, vacío o con campos prohibidos,
//! 10. timeline con las actividades del contacto, por fecha efectiva,
//! 11. `401` sin credenciales,
//! 12. `do_not_contact` persistido y la puerta `ensure_contactable`.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::{Extension, Router};
use common::MongoContainer;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use mongodb::{Client, Database};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::extractors::ApiKeys;
use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::routes::ensure_contactable;
use crm::domain::contacts::{
    Contact, ContactService, ContactStatus, CreateContact, RoleInCompany, contacts_routes,
};
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "contacts-routes-test-secret-0123456789abcdef";
const DATABASE: &str = "crm_contacts_routes_test";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Container, database, authenticated user and its access token.
struct Harness {
    _container: MongoContainer,
    db: Database,
    user_id: String,
    token: String,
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

        // El usuario existe de verdad: `AuthUser` lo busca en `users` y compara
        // `token_version`, así que sin este documento todo sería 401.
        let user_id = Uuid::now_v7().to_string();
        db.collection::<Document>("users")
            .insert_one(doc! {
                "_id": &user_id,
                "email": "routes@example.com",
                "name": "Routes Test",
                "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
                "role": "admin",
                "locale": "es",
                "active": true,
                "must_change_password": false,
                "token_version": 1,
                "created_at": BsonDateTime::now(),
                "updated_at": BsonDateTime::now(),
            })
            .await
            .expect("insertar el usuario de test");

        let token = TokenIssuer::with_secret(SECRET)
            .expect("el secreto de test mide más de 32 bytes")
            .issue(&user_id, "admin", 1)
            .expect("firmar el token de test");

        Self {
            _container: container,
            db,
            user_id,
            token,
        }
    }

    fn state(&self) -> AppState {
        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(self._container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        AppState::new(config, self.db.clone())
    }

    /// Router con el subrouter montado como lo hará `F3-06`.
    fn app(&self) -> Router {
        let state = self.state();

        Router::new()
            .nest("/api/contacts", contacts_routes())
            .with_state(state.clone())
            .layer(Extension(ApiKeys::mongo(state.db.clone())))
    }

    fn contacts(&self) -> ContactService {
        ContactService::from_db(&self.db)
    }

    fn companies(&self) -> CompanyService {
        CompanyService::from_db(&self.db)
    }

    /// Crea una empresa y devuelve su id.
    async fn company(&self, name: &str) -> String {
        self.companies()
            .create(
                CreateCompany {
                    name: name.to_owned(),
                    ..Default::default()
                },
                &self.user_id,
            )
            .await
            .expect("crear empresa")
            .id
    }

    /// Inserta un contacto por el servicio (semilla de los listados).
    async fn seed(&self, input: CreateContact) -> Contact {
        self.contacts()
            .create(input, &self.user_id)
            .await
            .expect("crear contacto de prueba")
    }
}

/// Cuerpo mínimo con email.
fn person(first_name: &str, last_name: &str, email: &str) -> CreateContact {
    CreateContact {
        first_name: first_name.to_owned(),
        last_name: last_name.to_owned(),
        email: Some(email.to_owned()),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// HTTP plumbing
// ---------------------------------------------------------------------------

/// Reply of one request: status and the JSON body (if any).
struct Reply {
    status: StatusCode,
    body: Option<Value>,
}

impl Reply {
    /// `code` del sobre de error (`not_found`, `conflict`, ...).
    fn code(&self) -> &str {
        self.body
            .as_ref()
            .and_then(|body| body.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn json(&self) -> &Value {
        self.body.as_ref().expect("la respuesta debe ser JSON")
    }

    /// Serializa el cuerpo otra vez para buscar claves prohibidas
    /// (`$date` de Extended JSON) en cualquier profundidad.
    fn contains_extended_json(&self) -> bool {
        self.body
            .as_ref()
            .map(|body| {
                serde_json::to_string(body)
                    .unwrap_or_default()
                    .contains("$date")
            })
            .unwrap_or(false)
    }
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> Reply {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(content_type) = content_type {
        builder = builder.header("content-type", content_type);
    }

    let request = builder
        .body(if body.is_empty() {
            Body::empty()
        } else {
            Body::from(body)
        })
        .expect("la petición de test debe construirse");

    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("el router de test debe responder");

    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1_048_576)
        .await
        .expect("el cuerpo debe leerse");

    Reply {
        status,
        body: serde_json::from_slice(&bytes).ok(),
    }
}

/// Request con cuerpo JSON.
async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Reply {
    let (content_type, bytes) = match body {
        Some(value) => (
            Some("application/json"),
            serde_json::to_vec(&value).expect("el cuerpo de test debe serializar"),
        ),
        None => (None, Vec::new()),
    };

    send(app, method, uri, token, content_type, bytes).await
}

/// Request con un cuerpo crudo (JSON roto a propósito).
async fn call_raw(app: &Router, method: Method, uri: &str, token: &str, body: &str) -> Reply {
    send(
        app,
        method,
        uri,
        Some(token),
        Some("application/json"),
        body.as_bytes().to_vec(),
    )
    .await
}

impl Harness {
    async fn list(&self, app: &Router, query: &str) -> Reply {
        let uri = if query.is_empty() {
            "/api/contacts".to_owned()
        } else {
            format!("/api/contacts?{query}")
        };

        call(app, Method::GET, &uri, Some(&self.token), None).await
    }

    async fn get(&self, app: &Router, path: &str) -> Reply {
        call(
            app,
            Method::GET,
            &format!("/api/contacts/{path}"),
            Some(&self.token),
            None,
        )
        .await
    }

    async fn delete(&self, app: &Router, id: &str) -> Reply {
        call(
            app,
            Method::DELETE,
            &format!("/api/contacts/{id}"),
            Some(&self.token),
            None,
        )
        .await
    }

    /// `POST /api/contacts` (con `path` vacío) o `POST /api/contacts/{path}`.
    ///
    /// El prefijo sin barra final es importante: `nest("/api/contacts", …)`
    /// sirve la ruta interna `/` en `/api/contacts` y **no** en
    /// `/api/contacts/` (docs de `Router::nest`).
    async fn post(&self, app: &Router, path: &str, body: Value) -> Reply {
        let uri = if path.is_empty() {
            "/api/contacts".to_owned()
        } else {
            format!("/api/contacts/{path}")
        };

        call(app, Method::POST, &uri, Some(&self.token), Some(body)).await
    }

    async fn patch(&self, app: &Router, id: &str, body: Value) -> Reply {
        call(
            app,
            Method::PATCH,
            &format!("/api/contacts/{id}"),
            Some(&self.token),
            Some(body),
        )
        .await
    }
}

/// Nombres de la página, en orden.
fn names(reply: &Reply) -> Vec<String> {
    reply.json()["items"]
        .as_array()
        .expect("items debe ser un array")
        .iter()
        .map(|item| item["full_name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

// ---------------------------------------------------------------------------
// Listado
// ---------------------------------------------------------------------------

/// Semilla del listado: cinco activos (orden alfabético claro) y uno archivado.
async fn seed_book(harness: &Harness) -> String {
    let acme = harness.company("Acme Iberia").await;

    let mut ana = person("Ana", "Soto", "ana@acme.es");
    ana.company_id = Some(acme.clone());
    ana.role_in_company = Some(RoleInCompany::DecisionMaker);
    ana.owner_id = Some("owner-a".to_owned());
    harness.seed(ana).await;

    let mut bea = person("Bea", "Lara", "bea@beta.es");
    bea.role_in_company = Some(RoleInCompany::Champion);
    bea.owner_id = Some("owner-b".to_owned());
    harness.seed(bea).await;

    let mut carla = person("Carla", "Vidal", "carla@acme.es");
    carla.company_id = Some(acme.clone());
    carla.role_in_company = Some(RoleInCompany::Champion);
    carla.owner_id = Some("owner-a".to_owned());
    harness.seed(carla).await;

    let mut dani = person("Dani", "Prats", "dani@gamma.es");
    dani.status = Some(ContactStatus::DoNotContact);
    harness.seed(dani).await;

    harness.seed(person("Eva", "Mora", "eva@delta.es")).await;

    let zoe = harness.seed(person("Zoe", "Puig", "zoe@zeta.es")).await;
    harness
        .contacts()
        .archive(&zoe.id, &harness.user_id)
        .await
        .expect("archivar a Zoe");

    acme
}

#[tokio::test]
async fn list_applies_every_filter_and_paginates_by_cursor() {
    let harness = Harness::start().await;
    let acme = seed_book(&harness).await;
    let app = harness.app();

    // Sin filtros: los cinco activos, Zoe (archivada) fuera.
    let all = harness.list(&app, "").await;
    assert_eq!(all.status, StatusCode::OK, "{:?}", all.body);
    assert_eq!(all.json()["total"], 5);
    assert_eq!(all.json()["items"].as_array().map(Vec::len), Some(5));
    assert_eq!(all.json()["next_cursor"], Value::Null);
    assert!(!names(&all).contains(&"Zoe Puig".to_owned()));

    // Paginación por cursor con orden estable (nombre): 2 + 2 + 1, sin repetir.
    let first = harness.list(&app, "sort=name&limit=2").await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_eq!(names(&first), ["Ana Soto", "Bea Lara"]);
    assert_eq!(first.json()["total"], 5);
    let cursor = first.json()["next_cursor"]
        .as_str()
        .expect("la primera página debe traer cursor")
        .to_owned();

    let second = harness
        .list(&app, &format!("sort=name&limit=2&cursor={cursor}"))
        .await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(names(&second), ["Carla Vidal", "Dani Prats"]);
    let cursor = second.json()["next_cursor"]
        .as_str()
        .expect("la segunda página debe traer cursor")
        .to_owned();

    let third = harness
        .list(&app, &format!("sort=name&limit=2&cursor={cursor}"))
        .await;
    assert_eq!(names(&third), ["Eva Mora"]);
    assert_eq!(third.json()["next_cursor"], Value::Null);

    // Ni repetidos ni saltados entre páginas.
    let mut seen: Vec<String> = Vec::new();
    for page in [&first, &second, &third] {
        for name in names(page) {
            assert!(!seen.contains(&name), "«{name}» se repite entre páginas");
            seen.push(name);
        }
    }
    assert_eq!(seen.len(), 5);

    // Filtro de texto: prefijo de `full_name`.
    let by_text = harness.list(&app, "q=Ana").await;
    assert_eq!(by_text.json()["total"], 1);
    assert_eq!(names(&by_text), ["Ana Soto"]);

    // Filtro por empresa.
    let by_company = harness
        .list(&app, &format!("company_id={acme}&sort=name"))
        .await;
    assert_eq!(names(&by_company), ["Ana Soto", "Carla Vidal"]);

    // El estado se puede ordenar desde el servidor; cursor estable por (status, _id).
    let by_status = harness.list(&app, "sort=status&limit=2").await;
    assert_eq!(by_status.status, StatusCode::OK, "{:?}", by_status.body);
    assert_eq!(
        by_status.json()["items"][0]["status"],
        "active",
        "los estados active preceden do_not_contact en ascendente"
    );
    let cursor = by_status.json()["next_cursor"]
        .as_str()
        .expect("cursor status");
    let next_status = harness
        .list(&app, &format!("sort=status&limit=2&cursor={cursor}"))
        .await;
    assert_eq!(next_status.status, StatusCode::OK, "{:?}", next_status.body);
    assert_eq!(next_status.json()["items"][0]["status"], "active");

    // Orden por un campo nullable y su cursor, incluyendo contactos sin título.
    let by_title = harness.list(&app, "sort=job_title&limit=2").await;
    assert_eq!(by_title.status, StatusCode::OK, "{:?}", by_title.body);
    assert_eq!(by_title.json()["items"][0]["job_title"], Value::Null);
    let title_cursor = by_title.json()["next_cursor"]
        .as_str()
        .expect("cursor título");
    let next_title = harness
        .list(
            &app,
            &format!("sort=job_title&limit=2&cursor={title_cursor}"),
        )
        .await;
    assert_eq!(next_title.status, StatusCode::OK, "{:?}", next_title.body);

    // Filtro por estado.
    let do_not_contact = harness.list(&app, "status=do_not_contact").await;
    assert_eq!(do_not_contact.json()["total"], 1);
    assert_eq!(
        do_not_contact.json()["items"][0]["status"],
        "do_not_contact"
    );

    // Filtro por papel en la empresa.
    let champions = harness
        .list(&app, "role_in_company=champion&sort=name")
        .await;
    assert_eq!(names(&champions), ["Bea Lara", "Carla Vidal"]);

    // Filtro por responsable.
    let owned = harness.list(&app, "owner_id=owner-a&sort=name").await;
    assert_eq!(names(&owned), ["Ana Soto", "Carla Vidal"]);

    // Archivados: fuera por defecto, dentro con `include_archived`.
    let with_archived = harness.list(&app, "include_archived=true&sort=name").await;
    assert_eq!(with_archived.json()["total"], 6);
    let archived = harness.list(&app, "include_archived=true&q=Zoe").await;
    assert_eq!(archived.json()["total"], 1);
    assert!(archived.json()["items"][0]["deleted_at"].is_string());

    // Las filas del listado no llevan fechas de BSON.
    assert!(!all.contains_extended_json());
}

#[tokio::test]
async fn list_rows_carry_the_company_name_and_search_is_substring() {
    let harness = Harness::start().await;
    let app = harness.app();

    // Empresa creada al efecto, con dominio sucio: la fila debe traer el nombre
    // y el dominio ya normalizado, sin que el cliente pida el directorio aparte.
    let transportes = harness
        .companies()
        .create(
            CreateCompany {
                name: "Transportes García".to_owned(),
                domain: Some("https://www.TransportesGarcia.es/contacto".to_owned()),
                ..Default::default()
            },
            &harness.user_id,
        )
        .await
        .expect("crear la empresa de la fila")
        .id;

    let mut marta = person("Marta", "Ruiz", "marta@transportesgarcia.es");
    marta.company_id = Some(transportes.clone());
    // Con espacios y prefijo internacional: se guarda como `+34622445190`.
    marta.phone = Some("+34 622 44 51 90".to_owned());
    harness.seed(marta).await;

    let mut ana = person("Ana", "Soto", "ana@acme.es");
    ana.mobile = Some("699112233".to_owned());
    harness.seed(ana).await;

    // Huérfano: sin empresa no hay nombre que inventar.
    harness.seed(person("Eva", "Mora", "eva@delta.es")).await;

    // Empresa que se archiva después de asignarle el contacto: la fila no
    // resucita empresas borradas, deja el campo a `null`.
    let vieja = harness.company("Vieja SL").await;
    let mut oscar = person("Oscar", "Pons", "oscar@vieja.es");
    oscar.company_id = Some(vieja.clone());
    harness.seed(oscar).await;
    harness
        .companies()
        .archive(&vieja, &harness.user_id)
        .await
        .expect("archivar la empresa vieja");

    // La fila de lista trae el nombre y el dominio de la empresa.
    let rows = harness.list(&app, "q=Marta").await;
    assert_eq!(rows.status, StatusCode::OK, "{:?}", rows.body);
    assert_eq!(rows.json()["total"], 1);
    assert_eq!(
        rows.json()["items"][0]["company_name"],
        "Transportes García",
        "la fila debe pintar el nombre, no solo el id: {:?}",
        rows.body
    );
    assert_eq!(
        rows.json()["items"][0]["company_domain"],
        "transportesgarcia.es"
    );
    assert_eq!(rows.json()["items"][0]["company_id"], transportes);

    // Un contacto huérfano no inventa empresa.
    let orphan = harness.list(&app, "q=Eva").await;
    assert!(orphan.json()["items"][0]["company_name"].is_null());

    // Empresa archivada: `company_id` sigue ahí, el nombre no.
    let archived = harness.list(&app, "q=Oscar").await;
    assert_eq!(archived.json()["total"], 1);
    assert_eq!(archived.json()["items"][0]["company_id"], vieja);
    assert!(archived.json()["items"][0]["company_name"].is_null());
    assert!(archived.json()["items"][0]["company_domain"].is_null());

    // Búsqueda a mitad de palabra: «portes» encuentra «Transportes García» y
    // también el dominio, sin anclar al principio.
    let mid_word_name = harness.list(&app, "q=portes").await;
    assert_eq!(
        mid_word_name.json()["total"],
        1,
        "«portes» debe encontrar la empresa: {:?}",
        mid_word_name.body
    );
    assert_eq!(names(&mid_word_name), ["Marta Ruiz"]);

    // Con acentos y mayúsculas, que es como se teclea de verdad.
    let with_accent = harness.list(&app, "q=Garc%C3%ADa").await;
    assert_eq!(with_accent.json()["total"], 1, "{:?}", with_accent.body);

    // Búsqueda por teléfono: el número se guarda como `+34622445190`, así que
    // «62244» solo aparece si la búsqueda no está anclada.
    let by_phone = harness.list(&app, "q=62244").await;
    assert_eq!(by_phone.status, StatusCode::OK, "{:?}", by_phone.body);
    assert_eq!(by_phone.json()["total"], 1);
    assert_eq!(names(&by_phone), ["Marta Ruiz"]);

    // Y por móvil.
    let by_mobile = harness.list(&app, "q=699112").await;
    assert_eq!(by_mobile.json()["total"], 1);
    assert_eq!(names(&by_mobile), ["Ana Soto"]);

    // Búsqueda por nombre de empresa: el contacto de «Transportes García» sale
    // aunque su propio nombre no contenga el término.
    let by_company = harness.list(&app, "q=transportes").await;
    assert_eq!(by_company.json()["total"], 1, "{:?}", by_company.body);
    assert_eq!(names(&by_company), ["Marta Ruiz"]);
}

#[tokio::test]
async fn list_rejects_bad_sort_bad_limit_and_unknown_params() {
    let harness = Harness::start().await;
    let app = harness.app();

    for (query, expected) in [
        ("sort=age", "invalid_sort"),
        ("sort=name&limit=0", "validation_failed"),
        ("limit=abc", "validation_failed"),
        ("status=bounced", "validation_failed"),
        ("role_in_company=boss", "validation_failed"),
        ("cursor=no-es-un-cursor", "invalid_cursor"),
        ("bogus=1", "validation_failed"),
    ] {
        let reply = harness.list(&app, query).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "«{query}» debería ser 400, fue {} ({:?})",
            reply.status,
            reply.body
        );
        assert_eq!(reply.code(), expected, "«{query}»");
    }
}

// ---------------------------------------------------------------------------
// Detalle
// ---------------------------------------------------------------------------

#[tokio::test]
async fn detail_includes_the_summarized_company_and_iso_dates() {
    let harness = Harness::start().await;
    let acme = harness.company("Acme Iberia SL").await;

    let mut input = person("Marta", "Ruiz", "Marta.Ruiz@Acme.es");
    input.company_id = Some(acme.clone());
    input.role_in_company = Some(RoleInCompany::DecisionMaker);
    input.job_title = Some("Directora de Operaciones".to_owned());
    input.notes = Some("Prefiere llamadas por la mañana.".to_owned());
    let contact = harness.seed(input).await;

    let app = harness.app();
    let reply = harness.get(&app, &contact.id).await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.body);

    let body = reply.json();
    assert_eq!(body["id"], contact.id.as_str());
    assert_eq!(body["full_name"], "Marta Ruiz");
    assert_eq!(body["email"], "marta.ruiz@acme.es");
    assert_eq!(body["email_raw"], "Marta.Ruiz@Acme.es");
    assert_eq!(body["job_title"], "Directora de Operaciones");
    assert_eq!(body["notes"], "Prefiere llamadas por la mañana.");
    assert_eq!(body["company_id"], acme.as_str());

    // La empresa va resumida (con id y nombre), no el documento entero.
    assert_eq!(body["company"]["id"], acme.as_str());
    assert_eq!(body["company"]["name"], "Acme Iberia SL");
    assert!(body["company"].get("notes").is_none());
    assert!(body["company"].get("external_ids").is_none());

    // Fechas ISO-8601, nunca Extended JSON.
    assert!(
        body["created_at"]
            .as_str()
            .is_some_and(|v| v.ends_with('Z'))
    );
    assert!(
        body["updated_at"]
            .as_str()
            .is_some_and(|v| v.ends_with('Z'))
    );
    assert!(body["deleted_at"].is_null());
    assert!(!reply.contains_extended_json());

    // Contacto huérfano: `company` es null y `company_id` no viaja.
    let orphan = harness.seed(person("Luis", "Paz", "luis@paz.es")).await;
    let orphan_reply = harness.get(&app, &orphan.id).await;
    assert_eq!(orphan_reply.status, StatusCode::OK);
    assert!(orphan_reply.json()["company"].is_null());
    assert!(orphan_reply.json().get("company_id").is_none());
}

#[tokio::test]
async fn detail_does_not_resurrect_an_archived_company() {
    let harness = Harness::start().await;
    let acme = harness.company("Acme Iberia").await;

    let mut input = person("Marta", "Ruiz", "marta@acme.es");
    input.company_id = Some(acme.clone());
    let contact = harness.seed(input).await;

    harness
        .companies()
        .archive(&acme, &harness.user_id)
        .await
        .expect("archivar la empresa");

    let app = harness.app();
    let reply = harness.get(&app, &contact.id).await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.body);
    assert_eq!(reply.json()["company_id"], acme.as_str());
    assert!(
        reply.json()["company"].is_null(),
        "una empresa archivada no se resume en la ficha"
    );
}

#[tokio::test]
async fn unknown_and_archived_contacts_are_404() {
    let harness = Harness::start().await;
    let contact = harness.seed(person("Marta", "Ruiz", "marta@acme.es")).await;
    let app = harness.app();

    let ghost = harness.get(&app, &Uuid::now_v7().to_string()).await;
    assert_eq!(ghost.status, StatusCode::NOT_FOUND);
    assert_eq!(ghost.code(), "not_found");

    let patch_ghost = harness
        .patch(
            &app,
            &Uuid::now_v7().to_string(),
            json!({ "job_title": "CTO" }),
        )
        .await;
    assert_eq!(patch_ghost.status, StatusCode::NOT_FOUND);
    assert_eq!(patch_ghost.code(), "not_found");

    let delete_ghost = harness.delete(&app, &Uuid::now_v7().to_string()).await;
    assert_eq!(delete_ghost.status, StatusCode::NOT_FOUND);

    // Archivado == invisible en el detalle (el 404 no distingue «no existe» de
    // «archivado», que es lo que evita enumerar ids).
    harness.delete(&app, &contact.id).await;
    let archived = harness.get(&app, &contact.id).await;
    assert_eq!(archived.status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Alta
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_normalizes_a_dirty_email_and_returns_the_stored_contact() {
    let harness = Harness::start().await;
    let acme = harness.company("Acme Iberia").await;
    let app = harness.app();

    let reply = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "  Marta \t",
                "last_name": " Ruiz  de  la Torre ",
                "email": "  Mayus@Example.COM  ",
                "company_id": acme,
                "role_in_company": "decision_maker",
                "job_title": " Directora  de  Operaciones ",
                "tags": [" Operaciones "],
            }),
        )
        .await;

    assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    let body = reply.json();

    // La respuesta ya viene normalizada: no hace falta volver a pedir la ficha.
    assert_eq!(body["first_name"], "Marta");
    assert_eq!(body["last_name"], "Ruiz de la Torre");
    assert_eq!(body["full_name"], "Marta Ruiz de la Torre");
    assert_eq!(body["email"], "mayus@example.com");
    assert_eq!(body["email_raw"], "Mayus@Example.COM");
    assert_eq!(body["job_title"], "Directora de Operaciones");
    assert_eq!(body["status"], "active");
    assert_eq!(body["source"], "manual");
    assert_eq!(body["tags"][0], "operaciones");
    assert_eq!(body["company"]["name"], "Acme Iberia");
    assert_eq!(body["created_by"], harness.user_id.as_str());

    // Y está persistido tal cual: el GET devuelve lo mismo.
    let id = body["id"].as_str().expect("la respuesta debe traer id");
    let detail = harness.get(&app, id).await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.json()["email"], "mayus@example.com");
    assert_eq!(detail.json()["full_name"], "Marta Ruiz de la Torre");

    // Un alta explícita de una baja (importación de opt-outs) es legítima.
    let opt_out = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "Pablo",
                "last_name": "Sanz",
                "email": "pablo@sanz.es",
                "status": "do_not_contact",
            }),
        )
        .await;
    assert_eq!(opt_out.status, StatusCode::CREATED, "{:?}", opt_out.body);
    assert_eq!(opt_out.json()["status"], "do_not_contact");
}

#[tokio::test]
async fn create_with_a_duplicate_email_returns_409_with_the_existing_id() {
    let harness = Harness::start().await;
    let app = harness.app();

    let first = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "email": "marta@acme.es",
            }),
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    let existing_id = first.json()["id"]
        .as_str()
        .expect("id del primero")
        .to_owned();

    // Mismo email con espacios y mayúsculas: la clave de dedupe es la forma
    // normalizada (MODELO_DATOS §12).
    let duplicate = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "Marta",
                "last_name": "Ruiz Gómez",
                "email": "  MARTA@Acme.ES ",
            }),
        )
        .await;

    assert_eq!(
        duplicate.status,
        StatusCode::CONFLICT,
        "{:?}",
        duplicate.body
    );
    assert_eq!(duplicate.code(), "conflict");
    let message = duplicate.json()["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&existing_id),
        "el 409 debe llevar el id existente para que el cliente navegue: {message}"
    );
}

#[tokio::test]
async fn create_rejects_unknown_fields_missing_names_and_broken_json() {
    let harness = Harness::start().await;
    let app = harness.app();

    let unknown = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "full_name": "Marta Ruiz",
            }),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");
    assert!(
        unknown.json()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("full_name")
    );

    let missing = harness
        .post(&app, "", json!({ "first_name": "Marta" }))
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.code(), "validation_failed");

    let broken = call_raw(
        &app,
        Method::POST,
        "/api/contacts",
        &harness.token,
        "{\"first_name\":",
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    assert_eq!(broken.code(), "validation_failed");

    let bad_email = harness
        .post(
            &app,
            "",
            json!({
                "first_name": "Marta",
                "last_name": "Ruiz",
                "email": "no-es-un-email",
            }),
        )
        .await;
    assert_eq!(bad_email.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_email.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// PATCH, archivar y restaurar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn patch_is_partial_and_rejects_empty_or_forbidden_fields() {
    let harness = Harness::start().await;
    let contact = harness.seed(person("Marta", "Ruiz", "marta@acme.es")).await;
    let app = harness.app();

    let updated = harness
        .patch(
            &app,
            &contact.id,
            json!({ "job_title": "CTO", "notes": "Llamar por la tarde." }),
        )
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    assert_eq!(updated.json()["job_title"], "CTO");
    assert_eq!(updated.json()["notes"], "Llamar por la tarde.");
    assert_eq!(updated.json()["full_name"], "Marta Ruiz", "no se tocó");
    assert_eq!(updated.json()["email"], "marta@acme.es");

    // `null` limpia el campo (y el campo vacío no viaja).
    let cleared = harness
        .patch(&app, &contact.id, json!({ "notes": null }))
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{:?}", cleared.body);
    assert!(cleared.json().get("notes").is_none());

    // Cuerpo vacío y campo desconocido: 400, nunca un no-op silencioso.
    let empty = harness.patch(&app, &contact.id, json!({})).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.code(), "validation_failed");

    let forbidden = harness
        .patch(&app, &contact.id, json!({ "deleted_at": null }))
        .await;
    assert_eq!(forbidden.status, StatusCode::BAD_REQUEST);
    assert_eq!(forbidden.code(), "validation_failed");

    // Cambiar el email lo renormaliza y respeta la unicidad.
    let other = harness.seed(person("Luis", "Paz", "luis@paz.es")).await;
    let clash = harness
        .patch(&app, &contact.id, json!({ "email": " LUIS@Paz.es " }))
        .await;
    assert_eq!(clash.status, StatusCode::CONFLICT);
    assert_eq!(clash.code(), "conflict");
    assert!(
        clash.json()["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&other.id)
    );
}

#[tokio::test]
async fn archive_and_restore_round_trip() {
    let harness = Harness::start().await;
    let contact = harness.seed(person("Marta", "Ruiz", "marta@acme.es")).await;
    let app = harness.app();

    let archived = harness.delete(&app, &contact.id).await;
    assert_eq!(archived.status, StatusCode::OK, "{:?}", archived.body);
    assert!(
        archived.json()["deleted_at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z')),
        "el soft delete devuelve la fecha ISO de archivo"
    );

    // Fuera del listado por defecto; dentro con `include_archived`.
    let visible = harness.list(&app, "").await;
    assert_eq!(visible.json()["total"], 0);
    let all = harness.list(&app, "include_archived=true").await;
    assert_eq!(all.json()["total"], 1);
    assert!(all.json()["items"][0]["deleted_at"].is_string());

    // Archivar dos veces no es un 200 idempotente: el segundo DELETE no tiene
    // nada que archivar.
    let again = harness.delete(&app, &contact.id).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);

    let restored = harness
        .post(&app, &format!("{}/restore", contact.id), json!({}))
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{:?}", restored.body);
    assert!(restored.json()["deleted_at"].is_null());
    assert_eq!(restored.json()["full_name"], "Marta Ruiz");

    // Restaurar un contacto que ya está activo es 404, no un no-op.
    let redundant = harness
        .post(&app, &format!("{}/restore", contact.id), json!({}))
        .await;
    assert_eq!(redundant.status, StatusCode::NOT_FOUND);

    // …y vuelve al listado.
    let visible = harness.list(&app, "").await;
    assert_eq!(visible.json()["total"], 1);
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

#[tokio::test]
async fn timeline_lists_the_contact_activities_by_effective_date() {
    let harness = Harness::start().await;
    let contact = harness.seed(person("Marta", "Ruiz", "marta@acme.es")).await;
    let company = harness.company("Acme Iberia").await;
    let app = harness.app();

    // Sin actividades, el histórico es un vacío real: ni `pending` ni filas.
    let empty = harness.get(&app, &format!("{}/timeline", contact.id)).await;
    assert_eq!(empty.status, StatusCode::OK, "{:?}", empty.body);
    assert_eq!(empty.json()["items"], json!([]));
    assert_eq!(empty.json()["next_cursor"], Value::Null);
    assert_eq!(empty.json()["total"], 0);
    assert!(
        empty.json().get("pending").is_none(),
        "el contrato ya no declara huecos: {:?}",
        empty.body
    );

    let interaction = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a10";
    let task = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a11";
    let foreign = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4a12";
    let older = BsonDateTime::from_millis(1_795_000_000_000);
    let newer = BsonDateTime::from_millis(1_795_500_000_000);

    let activities = vec![
        doc! {
            "_id": interaction,
            "kind": "interaction",
            "type": "call",
            "title": "Llamada con Marta",
            "summary": "Pide descuento del 5 %",
            "status": "done",
            "priority": "normal",
            "company_id": &company,
            "contact_ids": [&contact.id],
            "occurred_at": older,
            "created_at": older,
            "updated_at": older,
            "deleted_at": Bson::Null,
        },
        doc! {
            "_id": task,
            "kind": "task",
            "type": "email",
            "title": "Enviar propuesta",
            "status": "open",
            "priority": "high",
            "company_id": &company,
            "contact_ids": [&contact.id],
            "due_at": newer,
            "created_at": newer,
            "updated_at": newer,
            "deleted_at": Bson::Null,
        },
        // De otro contacto: no puede aparecer en este histórico.
        doc! {
            "_id": foreign,
            "kind": "interaction",
            "type": "visit",
            "title": "Visita a otra persona",
            "status": "done",
            "contact_ids": ["0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c99"],
            "occurred_at": newer,
            "created_at": newer,
            "updated_at": newer,
            "deleted_at": Bson::Null,
        },
    ];
    harness
        .db
        .collection::<Document>("activities")
        .insert_many(activities)
        .await
        .expect("sembrar actividades del contacto");

    let timeline = harness.get(&app, &format!("{}/timeline", contact.id)).await;
    assert_eq!(timeline.status, StatusCode::OK, "{:?}", timeline.body);
    assert_eq!(timeline.json()["total"], 2);
    let items = timeline.json()["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0]["id"], task,
        "la fecha efectiva manda: vence después"
    );
    assert_eq!(items[1]["id"], interaction);
    assert_eq!(items[1]["company"]["name"], "Acme Iberia");
    assert_eq!(items[1]["contacts"][0]["full_name"], "Marta Ruiz");
    assert_eq!(items[0]["status"], "open");
    assert_eq!(items[1]["status"], "done");
    assert!(!timeline.contains_extended_json());

    // La query se valida siempre, con o sin filas.
    let bad_limit = harness
        .get(&app, &format!("{}/timeline?limit=0", contact.id))
        .await;
    assert_eq!(bad_limit.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_limit.code(), "validation_failed");

    let bad_cursor = harness
        .get(&app, &format!("{}/timeline?cursor=basura", contact.id))
        .await;
    assert_eq!(bad_cursor.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_cursor.code(), "invalid_cursor");

    let unknown_filter = harness
        .get(&app, &format!("{}/timeline?kind=call", contact.id))
        .await;
    assert_eq!(unknown_filter.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown_filter.code(), "validation_failed");

    // El timeline hereda la visibilidad del detalle.
    let ghost = harness
        .get(&app, &format!("{}/timeline", Uuid::now_v7()))
        .await;
    assert_eq!(ghost.status, StatusCode::NOT_FOUND);
    assert_eq!(ghost.code(), "not_found");
}

// ---------------------------------------------------------------------------
// Autenticación y `do_not_contact`
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_route_requires_authentication() {
    let harness = Harness::start().await;
    let contact = harness.seed(person("Marta", "Ruiz", "marta@acme.es")).await;
    let app = harness.app();

    let list = call(&app, Method::GET, "/api/contacts", None, None).await;
    assert_eq!(list.status, StatusCode::UNAUTHORIZED);
    assert_eq!(list.code(), "unauthenticated");

    let detail = call(
        &app,
        Method::GET,
        &format!("/api/contacts/{}", contact.id),
        None,
        None,
    )
    .await;
    assert_eq!(detail.status, StatusCode::UNAUTHORIZED);

    let create = call(
        &app,
        Method::POST,
        "/api/contacts",
        None,
        Some(json!({ "first_name": "X", "last_name": "Y" })),
    )
    .await;
    assert_eq!(create.status, StatusCode::UNAUTHORIZED);

    let delete = call(
        &app,
        Method::DELETE,
        &format!("/api/contacts/{}", contact.id),
        None,
        None,
    )
    .await;
    assert_eq!(delete.status, StatusCode::UNAUTHORIZED);

    // Token firmado con otro secreto: mismo 401 uniforme.
    let forged = TokenIssuer::with_secret("otro-secreto-de-test-0123456789abcdef")
        .expect("issuer ajeno")
        .issue(&harness.user_id, "admin", 1)
        .expect("firmar con otro secreto");
    let reply = call(&app, Method::GET, "/api/contacts", Some(&forged), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.code(), "unauthenticated");
}

#[tokio::test]
async fn do_not_contact_is_persisted_and_blocks_new_actions() {
    let harness = Harness::start().await;

    let mut input = person("Dani", "Prats", "dani@gamma.es");
    input.status = Some(ContactStatus::DoNotContact);
    let contact = harness.seed(input).await;

    // El estado sobrevive al viaje por Mongo y por el servicio.
    let stored = harness
        .contacts()
        .get(&contact.id)
        .await
        .expect("el contacto debe existir");
    assert_eq!(stored.status, ContactStatus::DoNotContact);

    // La puerta que F4 llamará desde `POST /api/activities`.
    let blocked = ensure_contactable(&stored).expect_err("do_not_contact debe bloquear");
    assert_eq!(blocked.code, "do_not_contact");
    assert_eq!(blocked.status, 403);
    assert!(blocked.message.contains(&contact.id));

    // Un contacto activo pasa la misma puerta.
    let active = harness.seed(person("Ana", "Soto", "ana@acme.es")).await;
    assert!(ensure_contactable(&active).is_ok());

    // Y el estado se puede fijar por PATCH (marcar una baja por teléfono es
    // parte del trabajo diario, no del flujo de actividades).
    let app = harness.app();
    let marked = harness
        .patch(&app, &active.id, json!({ "status": "do_not_contact" }))
        .await;
    assert_eq!(marked.status, StatusCode::OK, "{:?}", marked.body);
    assert_eq!(marked.json()["status"], "do_not_contact");
}
