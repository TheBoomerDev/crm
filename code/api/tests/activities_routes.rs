//! Integration tests for the `activities` HTTP routes, against a **real**
//! MongoDB 7 and the **production** router (`crm::router::build`), not a
//! subrouter mounted by hand.
//!
//! Each test starts its own `mongo:7` container through [`common::MongoContainer`]
//! (ephemeral port, removed on `Drop`), applies the production indexes, creates
//! a real `users` document and signs a real access token — so `AuthUser` runs
//! its production code path. Requests carry the same `Host`, `Origin` and
//! `crm_access` cookie a browser sends, which is what makes the CSRF guard and
//! the `/api` middleware stack part of the test.
//!
//! Covered here (API.md §Actividades):
//!
//! 1. `401` without a session on every verb;
//! 2. full CRUD: `201` + `Location`, lectura, `PATCH`, `DELETE 204`, `404`
//!    después, `restore`;
//! 3. listado filtrado por `company_id` y por rango `from`/`to`, con paginación;
//! 4. completar una tarea (fija `completed_at`, deja evento) y encadenar la
//!    siguiente con `next_action`;
//! 5. reprogramar dos veces acumula `rescheduled_count=2`;
//! 6. cancelar: sin `reason` es `400`, con motivo en blanco `422` y con motivo
//!    `200`;
//! 7. ids inexistentes (`404`) y `?limit=0` (`400`);
//! 8. `do_not_contact` bloquea crear una tarea (`403`) pero no registrar una
//!    interacción ya ocurrida.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::MongoContainer;
use mongodb::Database;
use mongodb::bson::{DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::activities::{ActivityService, Event, actions};
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::{ContactService, ContactStatus, CreateContact, UpdateContact};
use crm::router;
use crm::state::AppState;

/// Long enough for HS256 and distinct from every other test secret.
const SECRET: &str = "activities-routes-test-secret-0123456789ab";
const DATABASE: &str = "crm_activities_routes_test";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Container, database, authenticated user, token and the real router.
struct Harness {
    _container: MongoContainer,
    db: Database,
    user_id: String,
    token: String,
    /// Router `main` builds, ready to be driven with `oneshot`.
    app: Router,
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

        // El usuario existe de verdad: `AuthUser` lo busca en `users` y compara
        // `token_version`, así que sin este documento todo sería 401.
        let user_id = Uuid::now_v7().to_string();
        connection
            .db
            .collection::<Document>("users")
            .insert_one(doc! {
                "_id": &user_id,
                "email": format!("{user_id}@example.com"),
                "name": "Activities Test",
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
            .expect("issuer de test")
            .issue(&user_id, "admin", 1)
            .expect("firmar el token de test");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe ser válida");

        let app = router::build(AppState::new(config, connection.db.clone()));

        Self {
            _container: container,
            db: connection.db,
            user_id,
            token,
            app,
        }
    }

    /// Request con sesión, como la manda el navegador.
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> Reply {
        self.send(request(method, uri, Some(&self.token), body))
            .await
    }

    /// Request sin credenciales.
    async fn anonymous(&self, method: Method, uri: &str) -> Reply {
        self.send(request(method, uri, None, None)).await
    }

    async fn send(&self, request: Request<Body>) -> Reply {
        let response = self
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("el router debe responder");

        let status = response.status();
        let header_of = |name: header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header_of(header::CONTENT_TYPE).unwrap_or_default();
        let location = header_of(header::LOCATION);
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1_048_576)
            .await
            .expect("el cuerpo debe leerse");

        Reply {
            status,
            content_type,
            location,
            body: serde_json::from_slice(&bytes).ok(),
        }
    }

    fn companies(&self) -> CompanyService {
        CompanyService::from_db(&self.db)
    }

    fn contacts(&self) -> ContactService {
        ContactService::from_db(&self.db)
    }

    /// Eventos de una actividad (ascendentes): lo que la ficha resume.
    async fn events(&self, id: &str) -> Vec<Event> {
        ActivityService::from_db(&self.db)
            .events_for(id)
            .await
            .expect("leer los eventos")
    }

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

    async fn contact(&self, first_name: &str) -> String {
        self.contacts()
            .create(
                CreateContact {
                    first_name: first_name.to_owned(),
                    last_name: "Ruiz".to_owned(),
                    email: Some(format!("{first_name}-{}@acme.es", Uuid::now_v7())),
                    ..Default::default()
                },
                &self.user_id,
            )
            .await
            .expect("crear contacto")
            .id
    }

    /// Cuerpo de una tarea mínima.
    fn task(&self, title: &str, due_at: &str) -> Value {
        json!({
            "kind": "task",
            "type": "email",
            "title": title,
            "due_at": due_at,
        })
    }

    /// Alta de una tarea y su id.
    async fn create_task(&self, title: &str, due_at: &str) -> String {
        let created = self
            .call(
                Method::POST,
                "/api/activities",
                Some(self.task(title, due_at)),
            )
            .await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "POST de tarea: {:?}",
            created.body
        );
        created.id()
    }
}

fn request(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        // El navegador manda `Host` y, en peticiones mutantes, un `Origin` de
        // mismo origen: el guard de CSRF rechaza una cookie sin él.
        builder = builder
            .header(header::HOST, "127.0.0.1:8090")
            .header(header::ORIGIN, "http://127.0.0.1:8090")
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

/// Reply of one request: status, headers we assert and the JSON body (if any).
#[derive(Debug)]
struct Reply {
    status: StatusCode,
    content_type: String,
    location: Option<String>,
    body: Option<Value>,
}

impl Reply {
    /// `code` del sobre de error (`not_found`, `rule_violation`, ...).
    fn code(&self) -> &str {
        self.json()
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn json(&self) -> &Value {
        self.body.as_ref().expect("la respuesta debe ser JSON")
    }

    fn id(&self) -> String {
        self.json()
            .get("id")
            .and_then(Value::as_str)
            .expect("la respuesta debe traer id")
            .to_owned()
    }

    fn is_json(&self) -> bool {
        self.content_type.starts_with("application/json")
    }

    /// `$date` en cualquier profundidad: Extended JSON que no debe salir.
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

// ---------------------------------------------------------------------------
// 1. Sin sesión
// ---------------------------------------------------------------------------

#[tokio::test]
async fn anonymous_requests_are_401_json_on_every_verb() {
    let harness = Harness::start().await;
    let id = Uuid::now_v7().to_string();

    let cases = [
        (Method::GET, "/api/activities".to_owned()),
        (Method::POST, "/api/activities".to_owned()),
        (Method::GET, format!("/api/activities/{id}")),
        (Method::PATCH, format!("/api/activities/{id}")),
        (Method::DELETE, format!("/api/activities/{id}")),
        (Method::POST, format!("/api/activities/{id}/complete")),
        (Method::POST, format!("/api/activities/{id}/restore")),
    ];

    for (method, uri) in cases {
        let reply = harness.anonymous(method.clone(), &uri).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert!(reply.is_json(), "{method} {uri} debe responder JSON");
        assert_eq!(
            reply.code(),
            "unauthenticated",
            "{method} {uri}: {:?}",
            reply.body
        );
    }
}

// ---------------------------------------------------------------------------
// 2. CRUD completo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn crud_round_trip_with_location_detail_and_soft_delete() {
    let harness = Harness::start().await;
    let company = harness.company("Acme Iberia SL").await;
    let contact = harness.contact("Marta").await;

    // ── Alta: 201 + Location ─────────────────────────────────────────────────
    let created = harness
        .call(
            Method::POST,
            "/api/activities",
            Some(json!({
                "kind": "interaction",
                "type": "call",
                "title": "Llamada con Marta",
                "summary": "Pide un descuento del 5 %",
                "occurred_at": "2026-11-25T10:30:00Z",
                "outcome": "positive",
                "duration_min": 18,
                "company_id": company,
                "contact_ids": [contact],
                "links": [{ "label": "Acta", "url": "https://acme.es/acta.pdf" }],
            })),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "POST /api/activities: {:?}",
        created.body
    );
    let id = created.id();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/activities/{id}").as_str()),
        "el 201 debe decir dónde está el recurso"
    );
    assert_eq!(created.json()["kind"], "interaction");
    assert_eq!(created.json()["type"], "call");
    assert_eq!(created.json()["status"], "done");
    assert_eq!(created.json()["outcome"], "positive");

    // ── Listado ─────────────────────────────────────────────────────────────
    let list = harness.call(Method::GET, "/api/activities", None).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.json()["total"], 1);
    assert_eq!(list.json()["items"][0]["id"], id.as_str());
    assert!(list.json()["next_cursor"].is_null());

    // ── Detalle: empresa y contacto resumidos + eventos ─────────────────────
    let detail = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(
        detail.status,
        StatusCode::OK,
        "GET detalle: {:?}",
        detail.body
    );
    assert_eq!(detail.json()["title"], "Llamada con Marta");
    assert_eq!(detail.json()["company"]["name"], "Acme Iberia SL");
    assert_eq!(detail.json()["company"]["id"], company.as_str());
    assert_eq!(detail.json()["contacts"][0]["full_name"], "Marta Ruiz");
    assert_eq!(detail.json()["contacts"][0]["id"], contact.as_str());
    assert_eq!(detail.json()["duration_min"], 18);
    assert_eq!(detail.json()["links"][0]["label"], "Acta");
    assert_eq!(detail.json()["created_by"], harness.user_id.as_str());
    assert_eq!(detail.json()["updated_by"], harness.user_id.as_str());
    assert!(
        !detail.contains_extended_json(),
        "las fechas van en ISO-8601, nunca en Extended JSON"
    );

    let events = detail.json()["events"]
        .as_array()
        .expect("la ficha trae eventos");
    assert_eq!(events.len(), 1, "una creación deja un evento");
    assert_eq!(events[0]["action"], actions::CREATED);
    assert_eq!(events[0]["actor_id"], harness.user_id.as_str());
    assert_eq!(events[0]["to"], "done");

    // ── PATCH parcial ───────────────────────────────────────────────────────
    let patched = harness
        .call(
            Method::PATCH,
            &format!("/api/activities/{id}"),
            Some(json!({ "title": "Llamada con Marta (seguimiento)" })),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "PATCH: {:?}", patched.body);
    assert_eq!(patched.json()["title"], "Llamada con Marta (seguimiento)");

    // `updated_by` solo viaja en la ficha, no en la fila del listado.
    let after_patch = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(after_patch.json()["updated_by"], harness.user_id.as_str());

    let empty = harness
        .call(
            Method::PATCH,
            &format!("/api/activities/{id}"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        empty.status,
        StatusCode::BAD_REQUEST,
        "un PATCH vacío no toca nada"
    );
    assert_eq!(empty.code(), "validation_failed");

    // ── DELETE 204 y 404 después ────────────────────────────────────────────
    let deleted = harness
        .call(Method::DELETE, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_none(), "204 no lleva cuerpo");

    let gone = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(gone.code(), "not_found");

    let listed = harness.call(Method::GET, "/api/activities", None).await;
    assert_eq!(listed.json()["total"], 0, "la lista excluye archivadas");

    // ── Restore ─────────────────────────────────────────────────────────────
    let restored = harness
        .call(Method::POST, &format!("/api/activities/{id}/restore"), None)
        .await;
    assert_eq!(
        restored.status,
        StatusCode::OK,
        "restore: {:?}",
        restored.body
    );
    assert!(restored.json()["deleted_at"].is_null());

    let again = harness
        .call(Method::POST, &format!("/api/activities/{id}/restore"), None)
        .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "ya estaba activa");
}

// ---------------------------------------------------------------------------
// 3. Filtros de listado
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_filters_by_company_and_by_date_range() {
    let harness = Harness::start().await;
    let acme = harness.company("Acme").await;
    let globex = harness.company("Globex").await;

    for (title, occurred_at, company) in [
        (
            "Acme noviembre",
            "2026-11-10T09:00:00Z",
            Some(acme.as_str()),
        ),
        (
            "Acme diciembre",
            "2026-12-05T09:00:00Z",
            Some(acme.as_str()),
        ),
        (
            "Globex noviembre",
            "2026-11-20T09:00:00Z",
            Some(globex.as_str()),
        ),
        ("Sin empresa", "2026-11-22T09:00:00Z", None),
    ] {
        let created = harness
            .call(
                Method::POST,
                "/api/activities",
                Some(json!({
                    "kind": "interaction",
                    "type": "meeting",
                    "title": title,
                    "occurred_at": occurred_at,
                    "company_id": company,
                })),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED, "{title}");
    }

    let all = harness.call(Method::GET, "/api/activities", None).await;
    assert_eq!(all.json()["total"], 4);

    // company_id
    let by_company = harness
        .call(
            Method::GET,
            &format!("/api/activities?company_id={acme}"),
            None,
        )
        .await;
    assert_eq!(by_company.status, StatusCode::OK);
    assert_eq!(by_company.json()["total"], 2);
    for item in by_company.json()["items"].as_array().expect("items").iter() {
        assert_eq!(item["company_id"], acme.as_str());
    }

    // Rango from/to sobre la fecha efectiva (occurred_at en interacciones).
    let november = harness
        .call(
            Method::GET,
            "/api/activities?from=2026-11-01T00:00:00Z&to=2026-11-30T23:59:59Z",
            None,
        )
        .await;
    assert_eq!(november.status, StatusCode::OK);
    assert_eq!(
        november.json()["total"],
        3,
        "noviembre deja fuera la de diciembre"
    );

    // Los dos filtros se combinan.
    let both = harness
        .call(
            Method::GET,
            &format!(
                "/api/activities?company_id={acme}&from=2026-11-01T00:00:00Z&to=2026-11-30T23:59:59Z"
            ),
            None,
        )
        .await;
    assert_eq!(both.json()["total"], 1);
    assert_eq!(both.json()["items"][0]["title"], "Acme noviembre");

    // kind=task no ve interacciones.
    let tasks = harness
        .call(Method::GET, "/api/activities?kind=task", None)
        .await;
    assert_eq!(tasks.json()["total"], 0);

    // Paginación: una fila y cursor opaco para seguir.
    let page = harness
        .call(Method::GET, "/api/activities?limit=1", None)
        .await;
    assert_eq!(page.json()["items"].as_array().expect("items").len(), 1);
    assert_eq!(page.json()["total"], 4);
    let cursor = page.json()["next_cursor"]
        .as_str()
        .expect("hay más filas")
        .to_owned();

    let second = harness
        .call(
            Method::GET,
            &format!("/api/activities?limit=1&cursor={cursor}"),
            None,
        )
        .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_ne!(
        second.json()["items"][0]["id"],
        page.json()["items"][0]["id"],
        "el cursor no repite filas"
    );

    // Rechazos de filtros.
    let inverted = harness
        .call(
            Method::GET,
            "/api/activities?from=2026-12-01T00:00:00Z&to=2026-11-01T00:00:00Z",
            None,
        )
        .await;
    assert_eq!(inverted.status, StatusCode::BAD_REQUEST);
    assert_eq!(inverted.code(), "validation_failed");

    let bad_sort = harness
        .call(Method::GET, "/api/activities?sort=title", None)
        .await;
    assert_eq!(bad_sort.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_sort.code(), "invalid_sort");
}

// ---------------------------------------------------------------------------
// 4. Completar y encadenar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn completing_a_task_sets_completed_at_records_an_event_and_chains_next() {
    let harness = Harness::start().await;
    let company = harness.company("Acme").await;
    let contact = harness.contact("Marta").await;

    let created = harness
        .call(
            Method::POST,
            "/api/activities",
            Some(json!({
                "kind": "task",
                "type": "email",
                "title": "Enviar propuesta revisada",
                "due_at": "2026-11-27T09:00:00Z",
                "priority": "high",
                "company_id": company,
                "contact_ids": [contact],
            })),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let id = created.id();
    assert_eq!(created.json()["status"], "open");

    let completed = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/complete"),
            Some(json!({
                "outcome": "Enviada con el descuento del 5 %",
                "next_action": {
                    "title": "Llamar el lunes",
                    "type": "call",
                    "due_at": "2026-11-30T09:00:00Z",
                    "priority": "high",
                },
            })),
        )
        .await;
    assert_eq!(
        completed.status,
        StatusCode::OK,
        "complete: {:?}",
        completed.body
    );

    let activity = &completed.json()["activity"];
    assert_eq!(activity["status"], "done");
    let completed_at = activity["completed_at"]
        .as_str()
        .expect("completed_at debe venir como ISO-8601");
    assert!(completed_at.ends_with('Z'), "completed_at: {completed_at}");

    // El resultado de la tarea solo viaja en la ficha.
    let finished = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(
        finished.json()["completion_outcome"],
        "Enviada con el descuento del 5 %",
        "la ficha devuelve el resultado"
    );

    // La encadenada se devuelve resumida y hereda el contexto.
    let next = &completed.json()["next"];
    let next_id = next["id"].as_str().expect("next.id").to_owned();
    assert_ne!(next_id, id);
    assert_eq!(next["title"], "Llamar el lunes");
    assert_eq!(next["kind"], "task");
    assert_eq!(next["type"], "call");
    assert_eq!(next["status"], "open");
    assert_eq!(next["due_at"], "2026-11-30T09:00:00Z");
    assert_eq!(next["company_id"], company.as_str());
    assert_eq!(next["contact_ids"][0], contact.as_str());

    // Eventos: created → completed → chained, y la ficha los da al revés.
    let events = harness.events(&id).await;
    assert_eq!(
        events
            .iter()
            .map(|event| event.action.as_str())
            .collect::<Vec<_>>(),
        vec![actions::CREATED, actions::COMPLETED, actions::CHAINED]
    );
    assert_eq!(events[1].from.as_deref(), Some("open"));
    assert_eq!(events[1].to.as_deref(), Some("done"));
    assert_eq!(
        events[1].actor_id.as_deref(),
        Some(harness.user_id.as_str())
    );
    assert_eq!(events[2].to.as_deref(), Some(next_id.as_str()));

    let detail = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    let recent = detail.json()["events"].as_array().expect("eventos").clone();
    assert_eq!(recent.len(), 3);
    assert_eq!(
        recent[0]["action"],
        actions::CHAINED,
        "el más nuevo primero"
    );
    assert_eq!(recent[2]["action"], actions::CREATED);

    // La encadenada existe como recurso propio.
    let opened = harness
        .call(Method::GET, &format!("/api/activities/{next_id}"), None)
        .await;
    assert_eq!(opened.status, StatusCode::OK);
    assert_eq!(opened.json()["title"], "Llamar el lunes");

    // Completar dos veces no es un no-op silencioso.
    let twice = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/complete"),
            Some(json!({})),
        )
        .await;
    assert_eq!(twice.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(twice.code(), "rule_violation");
    assert_eq!(harness.events(&id).await.len(), 3, "sin evento nuevo");
}

// ---------------------------------------------------------------------------
// 5. Reprogramar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn rescheduling_twice_accumulates_the_counter() {
    let harness = Harness::start().await;
    let id = harness
        .create_task("Enviar propuesta", "2026-11-27T09:00:00Z")
        .await;

    let first = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/reschedule"),
            Some(json!({
                "due_at": "2026-11-28T09:00:00Z",
                "reason": "el cliente pidió más plazo",
            })),
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_eq!(first.json()["rescheduled_count"], 1);
    assert_eq!(first.json()["due_at"], "2026-11-28T09:00:00Z");

    let second = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/reschedule"),
            Some(json!({ "due_at": "2026-12-01T09:00:00Z" })),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(second.json()["rescheduled_count"], 2);
    assert_eq!(second.json()["due_at"], "2026-12-01T09:00:00Z");

    let detail = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(
        detail.json()["previous_due_at"],
        "2026-11-28T09:00:00Z",
        "previous_due_at es la última fecha anterior"
    );
    let actions_of = detail.json()["events"]
        .as_array()
        .expect("eventos")
        .iter()
        .map(|event| event["action"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        actions_of,
        vec![actions::RESCHEDULED, actions::RESCHEDULED, actions::CREATED]
    );

    // Sin fecha no hay reprogramación, y el sobre es el documentado.
    let missing = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/reschedule"),
            Some(json!({})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// 6. Cancelar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancelling_requires_a_reason() {
    let harness = Harness::start().await;
    let id = harness
        .create_task("Enviar propuesta", "2026-11-27T09:00:00Z")
        .await;

    // Sin `reason` el cuerpo no es válido (400 de forma).
    let missing = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/cancel"),
            Some(json!({})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.code(), "validation_failed");

    // Un campo desconocido tampoco se ignora.
    let unknown = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/cancel"),
            Some(json!({ "motivo": "x" })),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.code(), "validation_failed");

    // Un motivo en blanco rompe la invariante (422, no 400).
    let blank = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/cancel"),
            Some(json!({ "reason": "   " })),
        )
        .await;
    assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(blank.code(), "rule_violation");

    // La actividad sigue abierta tras los intentos fallidos.
    let still = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(still.json()["status"], "open");

    // Con motivo: 200 y el motivo en la ficha.
    let cancelled = harness
        .call(
            Method::POST,
            &format!("/api/activities/{id}/cancel"),
            Some(json!({ "reason": "Ya no lo necesitan" })),
        )
        .await;
    assert_eq!(
        cancelled.status,
        StatusCode::OK,
        "cancel: {:?}",
        cancelled.body
    );
    assert_eq!(cancelled.json()["status"], "cancelled");

    let detail = harness
        .call(Method::GET, &format!("/api/activities/{id}"), None)
        .await;
    assert_eq!(detail.json()["cancellation_reason"], "Ya no lo necesitan");
    assert_eq!(detail.json()["events"][0]["action"], actions::CANCELLED);
}

// ---------------------------------------------------------------------------
// 7. Ids inexistentes y `limit=0`
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unknown_ids_are_404_and_limit_zero_is_400() {
    let harness = Harness::start().await;
    let id = Uuid::now_v7().to_string();

    let cases = [
        (Method::GET, format!("/api/activities/{id}"), None),
        (
            Method::PATCH,
            format!("/api/activities/{id}"),
            Some(json!({ "title": "x" })),
        ),
        (Method::DELETE, format!("/api/activities/{id}"), None),
        (
            Method::POST,
            format!("/api/activities/{id}/complete"),
            Some(json!({})),
        ),
        (
            Method::POST,
            format!("/api/activities/{id}/reschedule"),
            Some(json!({ "due_at": "2026-11-30T09:00:00Z" })),
        ),
        (
            Method::POST,
            format!("/api/activities/{id}/cancel"),
            Some(json!({ "reason": "x" })),
        ),
        (Method::POST, format!("/api/activities/{id}/restore"), None),
    ];

    for (method, uri, body) in cases {
        let reply = harness.call(method.clone(), &uri, body).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {uri}");
        assert_eq!(reply.code(), "not_found", "{method} {uri}");
    }

    let zero = harness
        .call(Method::GET, "/api/activities?limit=0", None)
        .await;
    assert_eq!(zero.status, StatusCode::BAD_REQUEST);
    assert_eq!(zero.code(), "validation_failed");
    assert!(
        zero.json()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("limit"),
        "el mensaje debe nombrar el parámetro: {:?}",
        zero.body
    );

    let not_a_number = harness
        .call(Method::GET, "/api/activities?limit=abc", None)
        .await;
    assert_eq!(not_a_number.status, StatusCode::BAD_REQUEST);
    assert_eq!(not_a_number.code(), "validation_failed");
}

// ---------------------------------------------------------------------------
// 8. `do_not_contact`
// ---------------------------------------------------------------------------

#[tokio::test]
async fn do_not_contact_blocks_a_new_task_but_not_a_past_interaction() {
    let harness = Harness::start().await;
    let contact = harness.contact("Marta").await;
    harness
        .contacts()
        .update(
            &contact,
            UpdateContact {
                status: Some(ContactStatus::DoNotContact),
                ..Default::default()
            },
            &harness.user_id,
        )
        .await
        .expect("marcar do_not_contact");

    let blocked = harness
        .call(
            Method::POST,
            "/api/activities",
            Some(json!({
                "kind": "task",
                "type": "email",
                "title": "Enviar propuesta",
                "due_at": "2026-11-27T09:00:00Z",
                "contact_ids": [contact],
            })),
        )
        .await;
    assert_eq!(
        blocked.status,
        StatusCode::FORBIDDEN,
        "POST de tarea: {:?}",
        blocked.body
    );
    assert_eq!(blocked.code(), "do_not_contact");

    // Nada se escribió.
    let list = harness.call(Method::GET, "/api/activities", None).await;
    assert_eq!(list.json()["total"], 0);

    // Registrar una llamada que ya ocurrió sí se permite: el histórico no
    // puede ocultar hechos pasados.
    let recorded = harness
        .call(
            Method::POST,
            "/api/activities",
            Some(json!({
                "kind": "interaction",
                "type": "call",
                "title": "Llamada recibida",
                "occurred_at": "2026-11-25T10:30:00Z",
                "contact_ids": [contact],
            })),
        )
        .await;
    assert_eq!(
        recorded.status,
        StatusCode::CREATED,
        "interacción pasada: {:?}",
        recorded.body
    );
}
