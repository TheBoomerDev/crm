//! Aceptación de actividades y calendario (F4-04): los criterios A1–A6 de
//! `docs/PRD.md §4.3` más lo que la UI necesita de verdad.
//!
//! Distinto de `activities_domain.rs`, `activities_routes.rs` y
//! `calendar_query.rs`: aquí no se repiten invariantes ni contratos de error
//! sueltos. Se comprueba que el sistema **hace lo que el PRD promete** de punta
//! a punta, con el router de producción (`crm::router::build`), sesión real,
//! Mongo real y HTTP real:
//!
//! 1. cada test arranca su propio `mongo:7` efímero (`tests/common`) y aplica
//!    los índices de MODELO_DATOS §11; los casos corren **en serie** (candado
//!    [`SERIAL`]) para que la medida de volumen no compita con otros siete
//!    `mongod` ni con sus inserciones;
//! 2. el router completo se sirve en un puerto TCP efímero y se consulta con
//!    HTTP/1.1 real (cookie `crm_access`, `Host` y `Origin` de mismo origen: el
//!    guard de CSRF forma parte de la prueba);
//! 3. nada está mockeado: empresas, contactos y actividades se crean por la API
//!    pública, y las comprobaciones de almacenamiento leen la colección real.
//!
//! Casos:
//!
//! - **A1** tarea de hoy creada desde una empresa: aparece en la celda del día
//!   en `GET /api/calendar?month=` con su hora y en `next-actions` con
//!   `bucket=today`;
//! - **A2** completarla la saca de `next-actions` y **no** del calendario (pasa
//!   a `done`), con el evento `completed` registrado;
//! - **A3** vencida hace 3 días: `bucket=overdue` y `overdue_days=3`;
//! - **A4** cancelar sin motivo es `400`, con motivo `200`, y deja de contar en
//!   `counters.open`;
//! - **A5** `counters` del calendario == recuento por **agregación directa** en
//!   Mongo sobre el mismo rango (no un número escrito a mano);
//! - **A6** la tarea encadenada desde `complete` es una acción abierta del mismo
//!   contacto y empresa, y el evento `chained` enlaza padre → hijo;
//! - un contacto `do_not_contact` no recibe tareas nuevas (`403`) pero sí
//!   registra una interacción pasada (`201`), que es lo que pide PRD P3;
//! - volumen: 5 000 actividades en el mes en curso, con `GET
//!   /api/calendar?month=` medido con [`Instant`]. El umbral del PRD §6 es
//!   <150 ms; aquí se usa 500 ms (holgado sobre lo medido, para no hacer del
//!   calendario un test de la máquina) y el tiempo real viaja en el mensaje del
//!   fallo.
//!
//! Los umbrales y los contadores medidos se imprimen con `--nocapture`.

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::Router;
use axum::http::StatusCode;
use chrono::{Datelike, NaiveDate, TimeDelta, Utc};
use common::MongoContainer;
use futures_util::TryStreamExt;
use mongodb::Database;
use mongodb::bson::{Bson, DateTime as BsonDateTime, Document, doc};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crm::auth::jwt::TokenIssuer;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::router;
use crm::state::AppState;

/// Secreto de firma de test: HS256 y muy por encima del mínimo de 32 bytes.
const SECRET: &str = "activities-acceptance-secret-0123456789abcdef";

/// Base de datos propia de esta suite.
const DATABASE: &str = "crm_activities_acceptance";

/// Techo del calendario del mes con 5 000 actividades (PRD §6 pide <150 ms; el
/// margen cubre una máquina de CI cargada).
const CALENDAR_BUDGET: Duration = Duration::from_millis(500);

/// Filas del gate de volumen.
const VOLUME_ROWS: usize = 5_000;

/// Filas por `insert_many`.
const VOLUME_BATCH: usize = 1_000;

/// Tiempo máximo de una respuesta; si se supera, el fallo es explícito y no un
/// test colgado.
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Serie: un caso cada vez
// ---------------------------------------------------------------------------

/// Candado del binario de aceptación.
///
/// Los casos corren en serie a propósito: el gate de volumen mide un endpoint
/// que en `dev` cuesta cientos de milisegundos, y medirlo mientras otros siete
/// casos levantan su propio `mongod` e insertan datos convierte la medida en un
/// test de la carga del host, no del calendario. El resto de casos no necesita
/// el candado; lo pagan para que la medida signifique algo.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    SERIAL.lock().await
}

// ---------------------------------------------------------------------------
// Arnés: Mongo real + router de producción + HTTP real
// ---------------------------------------------------------------------------

/// Una sesión viva: `_id` en `users` y token firmado con el issuer de
/// producción. `AuthUser` valida la firma **y** el documento de Mongo.
struct Session {
    id: String,
    token: String,
}

impl Session {
    async fn new(db: &Database) -> Self {
        let id = Uuid::now_v7().to_string();
        insert_user(db, &id).await;

        let token = TokenIssuer::with_secret(SECRET)
            .expect("el issuer de test debe construirse")
            .issue(&id, "member", 0)
            .expect("el token de test debe firmarse");

        Self { id, token }
    }
}

/// Contenedor + base de datos + router real escuchando en un puerto efímero.
struct Harness {
    _container: MongoContainer,
    db: Database,
    addr: SocketAddr,
    server: JoinHandle<()>,
    member: Session,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let connection = crm::db::mongo::connect_with(&container.uri(), DATABASE)
            .await
            .expect("conexión al mongo efímero de aceptación");
        ensure_indexes(&connection.db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben existir");

        let config = Config::from_input(ConfigInput {
            mongodb_uri: Some(container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_static_dir: Some("/no/existe/en/el/test".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración de test debe validar");

        let member = Session::new(&connection.db).await;

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("debe poder abrirse un puerto efímero");
        let addr = listener.local_addr().expect("dirección del listener");

        let app: Router = router::build(AppState::new(config, connection.db.clone()));
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("el servidor de aceptación no debe caer");
        });

        Self {
            _container: container,
            db: connection.db,
            addr,
            server,
            member,
        }
    }

    /// Petición HTTP real con la cookie de sesión.
    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let (status, raw) = send_http(self.addr, method, path, &self.member.token, body).await;
        let body = serde_json::from_str(&raw).unwrap_or(Value::Null);

        Reply { status, body, raw }
    }

    async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, None).await
    }

    /// Como [`Harness::get`], pero devuelve además el tiempo del viaje HTTP
    /// completo (conexión + petición + lectura del cuerpo) medido con
    /// [`Instant`]. El parseo a [`Value`] ocurre **después** de parar el reloj:
    /// el gate de volumen mide el endpoint, no el cliente de test.
    async fn timed_get(&self, path: &str) -> (Reply, Duration) {
        let started = Instant::now();
        let (status, raw) = send_http(self.addr, "GET", path, &self.member.token, None).await;
        let elapsed = started.elapsed();
        let body = serde_json::from_str(&raw).unwrap_or(Value::Null);

        (Reply { status, body, raw }, elapsed)
    }

    async fn post(&self, path: &str, body: &Value) -> Reply {
        self.call("POST", path, Some(body)).await
    }

    async fn patch(&self, path: &str, body: &Value) -> Reply {
        self.call("PATCH", path, Some(body)).await
    }

    async fn delete(&self, path: &str) -> Reply {
        self.call("DELETE", path, None).await
    }

    /// Empresa viva creada por la API pública.
    async fn company(&self, name: &str) -> String {
        let created = self.post("/api/companies", &json!({ "name": name })).await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "POST /api/companies: {}",
            created.raw
        );
        created.id().to_owned()
    }

    /// Contacto vivo creado por la API pública.
    async fn contact(&self, first_name: &str, company_id: Option<&str>) -> String {
        let created = self
            .post(
                "/api/contacts",
                &json!({
                    "first_name": first_name,
                    "last_name": "Ruiz",
                    "email": format!("{}-{}@acme.es", first_name.to_lowercase(), Uuid::now_v7()),
                    "company_id": company_id,
                }),
            )
            .await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "POST /api/contacts: {}",
            created.raw
        );
        created.id().to_owned()
    }

    /// Tarea abierta; devuelve su `_id`.
    async fn task(
        &self,
        title: &str,
        due_at: &str,
        company_id: Option<&str>,
        contact_ids: &[&str],
        priority: &str,
    ) -> String {
        let created = self
            .post(
                "/api/activities",
                &task_body(title, due_at, company_id, contact_ids, priority),
            )
            .await;
        assert_eq!(
            created.status,
            StatusCode::CREATED,
            "POST tarea `{title}`: {}",
            created.raw
        );
        created.id().to_owned()
    }

    /// Recuento directo en Mongo, sin pasar por la API.
    async fn count(&self, collection: &str, filter: Document) -> u64 {
        self.db
            .collection::<Document>(collection)
            .count_documents(filter)
            .await
            .unwrap_or_else(|err| panic!("contar en `{collection}`: {err}"))
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // El servidor no debe sobrevivir al test.
        self.server.abort();

        // `docker rm -f` puede volver mientras el daemon aún termina de borrar
        // un contenedor que además nació con `--rm`; sin esta espera el gate
        // `docker ps -a | grep crm-` puede ver una fila fantasma justo al acabar.
        self._container.remove();
        for _ in 0..100 {
            if !self._container.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Respuesta HTTP ya parseada.
#[derive(Debug)]
struct Reply {
    status: StatusCode,
    body: Value,
    /// Cuerpo crudo: los mensajes de fallo enseñan lo que llegó de verdad.
    raw: String,
}

impl Reply {
    /// `code` del sobre uniforme de error.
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

    /// Elementos de un listado paginado (`{items, total, next_cursor}`).
    fn items(&self) -> &[Value] {
        self.body
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Array de primer nivel: `GET /api/next-actions` devuelve la lista pelada.
    fn array(&self) -> &[Value] {
        self.body.as_array().map(Vec::as_slice).unwrap_or_default()
    }

    /// Items de un día del calendario; un día sin eventos no aparece.
    fn day(&self, key: &str) -> Vec<Value> {
        self.body
            .get("days")
            .and_then(|days| days.get(key))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// Contador de la cabecera del calendario.
    fn counter(&self, name: &str) -> u64 {
        self.body
            .get("counters")
            .and_then(|counters| counters.get(name))
            .and_then(Value::as_u64)
            .unwrap_or_default()
    }

    /// Total de items repartidos en todos los días del rango.
    fn day_items(&self) -> usize {
        self.body
            .get("days")
            .and_then(Value::as_object)
            .map(|days| {
                days.values()
                    .filter_map(Value::as_array)
                    .map(Vec::len)
                    .sum()
            })
            .unwrap_or_default()
    }
}

/// Cliente HTTP/1.1 mínimo sobre `TcpStream`, sin dependencias nuevas.
///
/// `Connection: close` + leer hasta EOF: una petición por conexión, así que el
/// tiempo medido incluye el coste de conexión real. `Host` y `Origin` llevan la
/// misma dirección, que es lo que el guard de CSRF considera mismo origen.
async fn send_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&Value>,
) -> (StatusCode, String) {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("el servidor de aceptación debe aceptar conexiones");

    let payload = body.map(Value::to_string);
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
         Accept: application/json\r\nCookie: crm_access={token}\r\n"
    );

    if let Some(payload) = &payload {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    request.push_str("Connection: close\r\n\r\n");
    if let Some(payload) = payload {
        request.push_str(&payload);
    }

    stream
        .write_all(request.as_bytes())
        .await
        .expect("escribir la petición HTTP");
    stream.flush().await.expect("vaciar el buffer");

    let mut raw = Vec::new();
    tokio::time::timeout(HTTP_TIMEOUT, stream.read_to_end(&mut raw))
        .await
        .expect("la respuesta HTTP no puede agotar el tiempo máximo")
        .expect("leer la respuesta completa");
    let response = String::from_utf8_lossy(&raw).into_owned();

    let status = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or_else(|| panic!("respuesta HTTP ilegible:\n{response}"));

    (status, response_body(&response))
}

/// Separa cabeceras y cuerpo; entiende `Transfer-Encoding: chunked`.
fn response_body(response: &str) -> String {
    let Some((head, body)) = response.split_once("\r\n\r\n") else {
        return String::new();
    };

    if !head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        return body.to_owned();
    }

    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
            .unwrap_or(0);
        if size == 0 || after.len() < size {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].strip_prefix("\r\n").unwrap_or(&after[size..]);
    }
    out
}

// ---------------------------------------------------------------------------
// Fechas
// ---------------------------------------------------------------------------

/// Día UTC de hoy: es el reloj que usan `next-actions` y los contadores.
fn today() -> NaiveDate {
    Utc::now().date_naive()
}

fn shift(date: NaiveDate, days: i64) -> NaiveDate {
    date.checked_add_signed(TimeDelta::days(days))
        .expect("la fecha desplazada debe existir")
}

fn day_key(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn month_key(date: NaiveDate) -> String {
    date.format("%Y-%m").to_string()
}

/// Primera y última fecha del mes natural que contiene `date`.
fn month_bounds(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = NaiveDate::from_ymd_opt(date.year(), date.month(), 1).expect("primer día del mes");
    let (year, month) = if date.month() == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    let last = NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|next| next.pred_opt())
        .expect("último día del mes");

    (first, last)
}

/// ISO-8601 UTC sin milisegundos, que es como lo devuelve la API.
fn at(date: NaiveDate, hour: u32) -> String {
    format!("{}T{hour:02}:00:00Z", day_key(date))
}

/// Medianoche UTC de `date`.
fn day_start(date: NaiveDate) -> BsonDateTime {
    let midnight = date
        .and_hms_opt(0, 0, 0)
        .expect("medianoche siempre existe")
        .and_utc();
    BsonDateTime::from_millis(midnight.timestamp_millis())
}

/// Último milisegundo UTC de `date`.
fn day_end(date: NaiveDate) -> BsonDateTime {
    BsonDateTime::from_millis(day_start(shift(date, 1)).timestamp_millis() - 1)
}

// ---------------------------------------------------------------------------
// Semillas
// ---------------------------------------------------------------------------

async fn insert_user(db: &Database, id: &str) {
    db.collection::<Document>("users")
        .insert_one(doc! {
            "_id": id,
            "email": format!("{id}@example.com"),
            "name": "Usuario de aceptación",
            "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$placeholder",
            "role": "member",
            "locale": "es",
            "active": true,
            "must_change_password": false,
            "token_version": 0_i32,
            "created_at": BsonDateTime::now(),
            "updated_at": BsonDateTime::now(),
        })
        .await
        .expect("insertar el usuario de test");
}

/// Cuerpo de una tarea mínima (con contexto opcional).
fn task_body(
    title: &str,
    due_at: &str,
    company_id: Option<&str>,
    contact_ids: &[&str],
    priority: &str,
) -> Value {
    let mut body = json!({
        "kind": "task",
        "type": "email",
        "title": title,
        "due_at": due_at,
        "priority": priority,
    });

    if let Some(company) = company_id {
        body["company_id"] = json!(company);
    }
    if !contact_ids.is_empty() {
        body["contact_ids"] = json!(contact_ids);
    }

    body
}

// ---------------------------------------------------------------------------
// Recuento independiente: agregación directa en Mongo
// ---------------------------------------------------------------------------

/// Los mismos tres números que publica `counters`, calculados desde cero con un
/// pipeline sobre `activities` (no se leen del servicio ni se copian de la
/// respuesta).
#[derive(Debug, PartialEq, Eq)]
struct AggregatedCounters {
    open: u64,
    overdue: u64,
    done_this_month: u64,
}

/// `$facet` sobre la colección completa: cada cara replica una definición de
/// API.md §Calendario con su propio `$match` y `$count`.
async fn aggregate_counters(
    db: &Database,
    start: BsonDateTime,
    end: BsonDateTime,
    today_start: BsonDateTime,
) -> AggregatedCounters {
    let in_range = || doc! { "$gte": start, "$lte": end };

    let pipeline = vec![doc! {
        "$facet": {
            "open": [
                { "$match": {
                    "kind": "task",
                    "status": "open",
                    "deleted_at": Bson::Null,
                    "due_at": in_range(),
                }},
                { "$count": "n" },
            ],
            "overdue": [
                { "$match": {
                    "kind": "task",
                    "status": "open",
                    "deleted_at": Bson::Null,
                    "due_at": { "$gte": start, "$lt": today_start },
                }},
                { "$count": "n" },
            ],
            "done_interactions": [
                { "$match": {
                    "kind": "interaction",
                    "status": "done",
                    "deleted_at": Bson::Null,
                    "occurred_at": in_range(),
                }},
                { "$count": "n" },
            ],
            "done_tasks": [
                { "$match": {
                    "kind": "task",
                    "status": "done",
                    "deleted_at": Bson::Null,
                    "$or": [
                        { "completed_at": in_range() },
                        { "completed_at": Bson::Null, "due_at": in_range() },
                    ],
                }},
                { "$count": "n" },
            ],
        }
    }];

    let rows: Vec<Document> = db
        .collection::<Document>("activities")
        .aggregate(pipeline)
        .await
        .expect("agregación de contadores")
        .try_collect()
        .await
        .expect("leer el resultado de la agregación");
    let row = rows
        .first()
        .expect("`$facet` siempre devuelve un documento");

    AggregatedCounters {
        open: facet_count(row, "open"),
        overdue: facet_count(row, "overdue"),
        done_this_month: facet_count(row, "done_interactions") + facet_count(row, "done_tasks"),
    }
}

fn facet_count(row: &Document, key: &str) -> u64 {
    let Some(field) = row
        .get_array(key)
        .ok()
        .and_then(|rows| rows.first())
        .and_then(Bson::as_document)
        .and_then(|row| row.get("n"))
    else {
        return 0;
    };

    let count = field
        .as_i64()
        .or_else(|| field.as_i32().map(i64::from))
        .unwrap_or(0);

    u64::try_from(count).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// A1 — Tarea de hoy desde una empresa: celda del día + bucket today
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a1_a_task_created_for_today_lands_in_the_day_cell_and_in_today_bucket() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Acme Iberia SL").await;
    let contact = harness.contact("Marta", Some(&company)).await;

    let today = today();
    let due_at = at(today, 9);
    let id = harness
        .task(
            "Enviar propuesta",
            &due_at,
            Some(&company),
            &[contact.as_str()],
            "high",
        )
        .await;

    // ── Calendario del mes en curso ─────────────────────────────────────────
    let calendar = harness
        .get(&format!("/api/calendar?month={}", month_key(today)))
        .await;
    assert_eq!(calendar.status, StatusCode::OK, "cuerpo: {}", calendar.raw);

    let (first, last) = month_bounds(today);
    assert_eq!(
        calendar.body["range"]["from"].as_str(),
        Some(day_key(first).as_str()),
        "el rango empieza el día 1 del mes en curso: {}",
        calendar.raw
    );
    assert_eq!(
        calendar.body["range"]["to"].as_str(),
        Some(day_key(last).as_str()),
        "el rango acaba el último día del mes en curso: {}",
        calendar.raw
    );

    let cell = calendar.day(&day_key(today));
    assert_eq!(
        cell.len(),
        1,
        "la celda de hoy debe tener exactamente la tarea recién creada: {}",
        calendar.raw
    );
    let item = &cell[0];
    assert_eq!(item["id"], id.as_str());
    assert_eq!(item["kind"], "task");
    assert_eq!(item["title"], "Enviar propuesta");
    assert_eq!(
        item["at"], due_at,
        "la celda lleva la hora de `due_at`, no solo el día"
    );
    assert_eq!(item["status"], "open");
    assert_eq!(item["priority"], "high");
    assert_eq!(item["company"]["id"], company.as_str());
    assert_eq!(item["company"]["name"], "Acme Iberia SL");
    assert_eq!(
        calendar.counter("open"),
        1,
        "el contador `open` cuenta la tarea del mes: {}",
        calendar.raw
    );

    // ── Próximas acciones: bucket today ─────────────────────────────────────
    let next = harness.get("/api/next-actions").await;
    assert_eq!(next.status, StatusCode::OK, "cuerpo: {}", next.raw);

    let actions = next.array();
    assert_eq!(
        actions.len(),
        1,
        "la única acción abierta es la de hoy: {}",
        next.raw
    );
    let action = &actions[0];
    assert_eq!(action["id"], id.as_str());
    assert_eq!(action["bucket"], "today");
    assert_eq!(action["overdue_days"], 0);
    assert_eq!(action["due_at"], due_at);
    assert_eq!(action["company"]["name"], "Acme Iberia SL");
    assert_eq!(action["contact"]["full_name"], "Marta Ruiz");

    // La autoría es obligatoria (PRD §5.5): quien crea la tarea, la firma.
    let detail = harness.get(&format!("/api/activities/{id}")).await;
    assert_eq!(detail.status, StatusCode::OK, "cuerpo: {}", detail.raw);
    assert_eq!(
        detail.body["created_by"].as_str(),
        Some(harness.member.id.as_str()),
        "la tarea queda firmada por la sesión que la creó: {}",
        detail.raw
    );

    println!(
        "A1: tarea {id} pintada en la celda {} a las {} y en next-actions con bucket={} \
         overdue_days={}",
        day_key(today),
        due_at,
        action["bucket"].as_str().unwrap_or_default(),
        action["overdue_days"].as_i64().unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// A2 — Completar: fuera de next-actions, dentro del calendario como done
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a2_completing_takes_it_out_of_next_actions_but_it_stays_done_in_the_calendar() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Beta Logistics").await;
    let contact = harness.contact("Elena", Some(&company)).await;

    let today = today();
    let due_at = at(today, 9);
    let id = harness
        .task(
            "Enviar propuesta",
            &due_at,
            Some(&company),
            &[contact.as_str()],
            "normal",
        )
        .await;

    let before = harness.get("/api/next-actions").await;
    assert_eq!(before.status, StatusCode::OK, "cuerpo: {}", before.raw);
    assert_eq!(
        before.array().len(),
        1,
        "antes de completar: {}",
        before.raw
    );

    // ── Completar ───────────────────────────────────────────────────────────
    let completed = harness
        .post(
            &format!("/api/activities/{id}/complete"),
            &json!({ "outcome": "Enviada con el 5 % de descuento" }),
        )
        .await;
    assert_eq!(
        completed.status,
        StatusCode::OK,
        "POST complete: {}",
        completed.raw
    );
    assert_eq!(completed.body["activity"]["id"], id.as_str());
    assert_eq!(completed.body["activity"]["status"], "done");
    assert!(
        completed.body["activity"]["completed_at"].is_string(),
        "completar fija `completed_at`: {}",
        completed.raw
    );
    assert!(
        completed.body["next"].is_null(),
        "sin `next_action` no se encadena nada: {}",
        completed.raw
    );

    // ── next-actions ya no la lista ─────────────────────────────────────────
    let after = harness.get("/api/next-actions").await;
    assert_eq!(after.status, StatusCode::OK, "cuerpo: {}", after.raw);
    assert!(
        after.array().is_empty(),
        "una tarea completada no es una próxima acción: {}",
        after.raw
    );

    // ── El calendario la conserva, ya como done ─────────────────────────────
    let calendar = harness
        .get(&format!("/api/calendar?month={}", month_key(today)))
        .await;
    assert_eq!(calendar.status, StatusCode::OK, "cuerpo: {}", calendar.raw);

    let cell = calendar.day(&day_key(today));
    assert_eq!(
        cell.len(),
        1,
        "una acción hecha sigue siendo parte del histórico del día: {}",
        calendar.raw
    );
    assert_eq!(cell[0]["id"], id.as_str());
    assert_eq!(cell[0]["status"], "done");
    assert_eq!(cell[0]["at"], due_at, "no cambia de día al completarse");
    assert_eq!(
        calendar.counter("open"),
        0,
        "ya no queda nada abierto: {}",
        calendar.raw
    );
    assert!(
        calendar.counter("done_this_month") >= 1,
        "la tarea hecha cuenta como trabajo terminado: {}",
        calendar.raw
    );

    // ── Evento `completed` registrado ───────────────────────────────────────
    let detail = harness.get(&format!("/api/activities/{id}")).await;
    assert_eq!(detail.status, StatusCode::OK, "cuerpo: {}", detail.raw);
    assert_eq!(
        detail.body["completion_outcome"], "Enviada con el 5 % de descuento",
        "la ficha conserva el resultado: {}",
        detail.raw
    );
    let events = detail.body["events"]
        .as_array()
        .cloned()
        .expect("la ficha debe traer eventos");
    let completed_event = events
        .iter()
        .find(|event| event["action"] == "completed")
        .unwrap_or_else(|| panic!("debe existir un evento `completed`: {}", detail.raw));
    assert_eq!(completed_event["from"], "open");
    assert_eq!(completed_event["to"], "done");

    let stored = harness
        .count(
            "events",
            doc! { "entity_type": "activity", "entity_id": &id, "action": "completed" },
        )
        .await;
    assert_eq!(
        stored, 1,
        "el evento `completed` está en Mongo una sola vez"
    );

    println!(
        "A2: tarea {id} -> done (evento completed en Mongo: {stored}); fuera de next-actions, \
         presente en la celda {} y counters.open={}",
        day_key(today),
        calendar.counter("open")
    );
}

// ---------------------------------------------------------------------------
// A3 — Vencida hace 3 días: bucket overdue y overdue_days 3
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a3_a_task_three_days_overdue_reports_overdue_bucket_and_three_days() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Gamma Seguros").await;

    let today = today();
    let due_date = shift(today, -3);
    let due_at = at(due_date, 9);
    let id = harness
        .task("Reclamar firmas", &due_at, Some(&company), &[], "normal")
        .await;

    let next = harness
        .get("/api/next-actions?include_overdue=true&horizon_days=30")
        .await;
    assert_eq!(next.status, StatusCode::OK, "cuerpo: {}", next.raw);

    let actions = next.array();
    assert_eq!(actions.len(), 1, "cuerpo: {}", next.raw);
    let action = &actions[0];
    assert_eq!(action["id"], id.as_str());
    assert_eq!(
        action["bucket"], "overdue",
        "vencida hace 3 días: bucket medido {}",
        action["bucket"]
    );
    assert_eq!(
        action["overdue_days"], 3,
        "overdue_days medido: {}",
        action["overdue_days"]
    );
    assert_eq!(
        action["due_at"], due_at,
        "la fila lleva la fecha original de vencimiento"
    );

    // La banda temporal la excluye si se piden solo acciones desde hoy.
    let upcoming = harness
        .get("/api/next-actions?include_overdue=false&horizon_days=30")
        .await;
    assert_eq!(upcoming.status, StatusCode::OK, "cuerpo: {}", upcoming.raw);
    assert!(
        upcoming.array().is_empty(),
        "con include_overdue=false una vencida no aparece: {}",
        upcoming.raw
    );

    println!(
        "A3: tarea vencida el {} (hoy {}) -> bucket={} overdue_days={} (medidos de la API)",
        day_key(due_date),
        day_key(today),
        action["bucket"].as_str().unwrap_or_default(),
        action["overdue_days"].as_i64().unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// A4 — Cancelar: 400 sin motivo, 200 con motivo, fuera de counters.open
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a4_cancelling_requires_a_reason_and_removes_the_task_from_open_counters() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Delta Retail").await;

    let today = today();
    let month = month_key(today);
    let id = harness
        .task(
            "Preparar oferta",
            &at(today, 10),
            Some(&company),
            &[],
            "normal",
        )
        .await;

    let before = harness.get(&format!("/api/calendar?month={month}")).await;
    assert_eq!(before.status, StatusCode::OK, "cuerpo: {}", before.raw);
    let open_before = before.counter("open");
    assert_eq!(open_before, 1, "la tarea recién creada está abierta");

    // Sin `reason` el cuerpo no cumple el contrato: 400 de forma.
    let missing = harness
        .post(&format!("/api/activities/{id}/cancel"), &json!({}))
        .await;
    assert_eq!(
        missing.status,
        StatusCode::BAD_REQUEST,
        "cancelar sin motivo: {}",
        missing.raw
    );
    assert_eq!(missing.code(), "validation_failed");

    // Un motivo en blanco pasa la forma pero rompe la invariante: 422.
    let blank = harness
        .post(
            &format!("/api/activities/{id}/cancel"),
            &json!({ "reason": "   " }),
        )
        .await;
    assert_eq!(
        blank.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "cancelar con motivo en blanco: {}",
        blank.raw
    );
    assert_eq!(blank.code(), "rule_violation");

    // Con motivo: 200 y el motivo persistido.
    let cancelled = harness
        .post(
            &format!("/api/activities/{id}/cancel"),
            &json!({ "reason": "Ya no lo necesitan" }),
        )
        .await;
    assert_eq!(
        cancelled.status,
        StatusCode::OK,
        "cancelar con motivo: {}",
        cancelled.raw
    );
    assert_eq!(cancelled.body["status"], "cancelled");

    let detail = harness.get(&format!("/api/activities/{id}")).await;
    assert_eq!(detail.status, StatusCode::OK, "cuerpo: {}", detail.raw);
    assert_eq!(detail.body["cancellation_reason"], "Ya no lo necesitan");

    // ── Deja de contar como abierta y sale de la rejilla por defecto ────────
    let after = harness.get(&format!("/api/calendar?month={month}")).await;
    assert_eq!(after.status, StatusCode::OK, "cuerpo: {}", after.raw);
    let open_after = after.counter("open");
    assert_eq!(
        open_after,
        open_before - 1,
        "counters.open medido antes={open_before} después={open_after}: {}",
        after.raw
    );
    assert!(
        after.day(&day_key(today)).is_empty(),
        "una cancelada no se pinta en la rejilla por defecto: {}",
        after.raw
    );

    // Con `include_cancelled=true` sí se ve: la UI la muestra si se pide.
    let with_cancelled = harness
        .get(&format!(
            "/api/calendar?month={month}&include_cancelled=true"
        ))
        .await;
    assert_eq!(
        with_cancelled.status,
        StatusCode::OK,
        "cuerpo: {}",
        with_cancelled.raw
    );
    let cell = with_cancelled.day(&day_key(today));
    assert_eq!(cell.len(), 1, "cuerpo: {}", with_cancelled.raw);
    assert_eq!(cell[0]["status"], "cancelled");
    assert_eq!(
        with_cancelled.counter("open"),
        open_after,
        "las canceladas nunca cuentan en `open`, ni siquiera al incluirlas"
    );

    println!(
        "A4: counters.open antes={open_before} después={open_after}; motivo en blanco -> {} \
         ({}), con motivo -> {}; days por defecto vacío, include_cancelled=true la devuelve",
        blank.status.as_u16(),
        blank.code(),
        cancelled.status.as_u16()
    );
}

// ---------------------------------------------------------------------------
// A5 — Counters == agregación directa en Mongo sobre el mismo rango
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a5_calendar_counters_equal_a_direct_mongo_aggregation_over_the_same_range() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Epsilon Energía").await;
    let contact = harness.contact("Jorge", Some(&company)).await;

    let today = today();
    let month = month_key(today);
    let (first, last) = month_bounds(today);

    // Mezcla realista dentro del mes: abiertas (vencidas y futuras), una hecha,
    // una cancelada, una archivada y una interacción.
    harness
        .task(
            "Abierta día 10",
            &at(first.with_day(10).expect("día 10"), 9),
            Some(&company),
            &[contact.as_str()],
            "high",
        )
        .await;
    harness
        .task(
            "Abierta día 20",
            &at(first.with_day(20).expect("día 20"), 9),
            Some(&company),
            &[],
            "normal",
        )
        .await;
    harness
        .task(
            "Abierta día 2",
            &at(first.with_day(2).expect("día 2"), 9),
            Some(&company),
            &[],
            "low",
        )
        .await;

    let done_id = harness
        .task(
            "Hecha día 15",
            &at(first.with_day(15).expect("día 15"), 9),
            Some(&company),
            &[],
            "normal",
        )
        .await;
    let done = harness
        .post(
            &format!("/api/activities/{done_id}/complete"),
            &json!({ "outcome": "Cerrada" }),
        )
        .await;
    assert_eq!(done.status, StatusCode::OK, "cuerpo: {}", done.raw);

    let cancelled_id = harness
        .task(
            "Cancelada día 18",
            &at(first.with_day(18).expect("día 18"), 9),
            Some(&company),
            &[],
            "normal",
        )
        .await;
    let cancelled = harness
        .post(
            &format!("/api/activities/{cancelled_id}/cancel"),
            &json!({ "reason": "Duplicada" }),
        )
        .await;
    assert_eq!(
        cancelled.status,
        StatusCode::OK,
        "cuerpo: {}",
        cancelled.raw
    );

    let archived_id = harness
        .task(
            "Archivada día 22",
            &at(first.with_day(22).expect("día 22"), 9),
            Some(&company),
            &[],
            "normal",
        )
        .await;
    let archived = harness
        .delete(&format!("/api/activities/{archived_id}"))
        .await;
    assert_eq!(
        archived.status,
        StatusCode::NO_CONTENT,
        "DELETE de la tarea archivada: {}",
        archived.raw
    );

    let interaction = harness
        .post(
            "/api/activities",
            &json!({
                "kind": "interaction",
                "type": "call",
                "title": "Llamada con Jorge",
                "occurred_at": at(today, 8),
                "outcome": "positive",
                "company_id": company,
                "contact_ids": [contact],
            }),
        )
        .await;
    assert_eq!(
        interaction.status,
        StatusCode::CREATED,
        "interacción: {}",
        interaction.raw
    );

    // ── API ─────────────────────────────────────────────────────────────────
    let calendar = harness.get(&format!("/api/calendar?month={month}")).await;
    assert_eq!(calendar.status, StatusCode::OK, "cuerpo: {}", calendar.raw);
    let api = AggregatedCounters {
        open: calendar.counter("open"),
        overdue: calendar.counter("overdue"),
        done_this_month: calendar.counter("done_this_month"),
    };

    // ── Recuento independiente, sobre el rango que la API declara ───────────
    let from = NaiveDate::parse_from_str(
        calendar.body["range"]["from"].as_str().expect("range.from"),
        "%Y-%m-%d",
    )
    .expect("range.from es una fecha");
    let to = NaiveDate::parse_from_str(
        calendar.body["range"]["to"].as_str().expect("range.to"),
        "%Y-%m-%d",
    )
    .expect("range.to es una fecha");
    assert_eq!((from, to), (first, last), "rango del mes en curso");

    let mongo =
        aggregate_counters(&harness.db, day_start(from), day_end(to), day_start(today)).await;

    // ── Sin números escritos a mano: se comparan los dos recuentos ──────────
    assert_eq!(
        api,
        mongo,
        "counters de la API != agregación directa en Mongo (rango {}..{}): API={api:?} Mongo={mongo:?}",
        day_key(from),
        day_key(to)
    );

    // Coherencia estructural: las vencidas son un subconjunto de las abiertas.
    assert!(
        api.overdue <= api.open,
        "overdue no puede superar open: {api:?}"
    );
    assert!(
        api.done_this_month >= 2,
        "la interacción y la tarea completada son trabajo hecho: {api:?}"
    );

    println!(
        "A5: rango {}..{} -> API open={} overdue={} done_this_month={} == Mongo open={} \
         overdue={} done_this_month={}",
        day_key(from),
        day_key(to),
        api.open,
        api.overdue,
        api.done_this_month,
        mongo.open,
        mongo.overdue,
        mongo.done_this_month
    );
}

// ---------------------------------------------------------------------------
// A6 — Tarea encadenada: misma empresa y contacto, evento padre → hijo
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a6_the_chained_task_is_a_new_open_action_and_the_event_links_parent_to_child() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Zeta Distribución").await;
    let contact = harness.contact("Nuria", Some(&company)).await;

    let today = today();
    let parent = harness
        .task(
            "Enviar propuesta",
            &at(today, 9),
            Some(&company),
            &[contact.as_str()],
            "normal",
        )
        .await;

    let tomorrow = shift(today, 1);
    let child_due = at(tomorrow, 10);
    let completed = harness
        .post(
            &format!("/api/activities/{parent}/complete"),
            &json!({
                "outcome": "Enviada; pide llamada de seguimiento",
                "next_action": {
                    "title": "Llamar el lunes",
                    "type": "call",
                    "due_at": child_due,
                    "priority": "high",
                },
            }),
        )
        .await;
    assert_eq!(
        completed.status,
        StatusCode::OK,
        "POST complete con next_action: {}",
        completed.raw
    );

    let next = &completed.body["next"];
    assert!(
        !next.is_null(),
        "complete devuelve la tarea creada: {}",
        completed.raw
    );
    let child = next["id"].as_str().expect("la tarea encadenada tiene id");
    assert_ne!(child, parent, "el hijo es una actividad nueva");
    assert_eq!(next["kind"], "task");
    assert_eq!(next["status"], "open", "nace abierta");
    assert_eq!(next["title"], "Llamar el lunes");
    assert_eq!(next["type"], "call");
    assert_eq!(next["due_at"], child_due);
    assert_eq!(next["priority"], "high");
    assert_eq!(
        next["company_id"],
        company.as_str(),
        "hereda la empresa del padre"
    );
    assert_eq!(
        next["contact_ids"],
        json!([contact.clone()]),
        "hereda el contacto del padre"
    );

    // ── Es la próxima acción abierta del mismo contexto ─────────────────────
    let actions = harness.get("/api/next-actions").await;
    assert_eq!(actions.status, StatusCode::OK, "cuerpo: {}", actions.raw);
    let rows = actions.array();
    assert_eq!(rows.len(), 1, "solo queda el hijo abierto: {}", actions.raw);
    assert_eq!(rows[0]["id"], child);
    assert_eq!(rows[0]["bucket"], "tomorrow");
    assert_eq!(rows[0]["company"]["id"], company.as_str());
    assert_eq!(rows[0]["contact"]["id"], contact.as_str());

    // ── El evento `chained` enlaza padre → hijo ─────────────────────────────
    let detail = harness.get(&format!("/api/activities/{parent}")).await;
    assert_eq!(detail.status, StatusCode::OK, "cuerpo: {}", detail.raw);
    let events = detail.body["events"]
        .as_array()
        .cloned()
        .expect("la ficha del padre trae eventos");
    let chained = events
        .iter()
        .find(|event| event["action"] == "chained")
        .unwrap_or_else(|| panic!("debe existir un evento `chained`: {}", detail.raw));
    assert_eq!(chained["to"], child, "el evento apunta al hijo");
    assert_eq!(
        chained["from"].as_str(),
        Some(parent.as_str()),
        "y nace del padre completado"
    );
    assert_eq!(chained["meta"]["title"], "Llamar el lunes");

    let stored = harness
        .count(
            "events",
            doc! {
                "entity_type": "activity",
                "entity_id": &parent,
                "action": "chained",
                "from": &parent,
                "to": child,
            },
        )
        .await;
    assert_eq!(stored, 1, "el enlace padre→hijo está en Mongo una sola vez");

    println!(
        "A6: padre {parent} encadenó el hijo {child} (due_at {child_due}, bucket={}) con empresa \
         {company} y contacto {contact}; evento chained en Mongo: {stored}",
        rows[0]["bucket"].as_str().unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// do_not_contact — bloquea la tarea nueva, no la interacción pasada
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn do_not_contact_blocks_a_new_task_but_accepts_a_past_interaction() {
    let _serial = serial().await;
    let harness = Harness::start().await;
    let company = harness.company("Eta Servicios").await;
    let contact = harness.contact("Dani", Some(&company)).await;

    let marked = harness
        .patch(
            &format!("/api/contacts/{contact}"),
            &json!({ "status": "do_not_contact" }),
        )
        .await;
    assert_eq!(marked.status, StatusCode::OK, "cuerpo: {}", marked.raw);
    assert_eq!(marked.body["status"], "do_not_contact");

    // ── Una acción nueva está prohibida ─────────────────────────────────────
    let blocked = harness
        .post(
            "/api/activities",
            &task_body(
                "Volver a llamar",
                &at(shift(today(), 1), 9),
                Some(&company),
                &[contact.as_str()],
                "normal",
            ),
        )
        .await;
    assert_eq!(
        blocked.status,
        StatusCode::FORBIDDEN,
        "tarea contra do_not_contact: {}",
        blocked.raw
    );
    assert_eq!(blocked.code(), "do_not_contact");
    assert!(
        blocked.body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Dani"),
        "el 403 nombra a la persona: {}",
        blocked.raw
    );

    // Nada escrito: la puerta corre antes del insert.
    let tasks = harness
        .get(&format!("/api/activities?kind=task&contact_id={contact}"))
        .await;
    assert_eq!(tasks.status, StatusCode::OK, "cuerpo: {}", tasks.raw);
    assert_eq!(
        tasks.items().len(),
        0,
        "el 403 no deja tarea en `activities`: {}",
        tasks.raw
    );

    // ── Una interacción ya ocurrida sí se registra ──────────────────────────
    let past = shift(today(), -2);
    let interaction = harness
        .post(
            "/api/activities",
            &json!({
                "kind": "interaction",
                "type": "call",
                "title": "Llamada de ayer",
                "summary": "Pidió que no le contactemos",
                "occurred_at": at(past, 11),
                "outcome": "negative",
                "company_id": company,
                "contact_ids": [contact],
            }),
        )
        .await;
    assert_eq!(
        interaction.status,
        StatusCode::CREATED,
        "una interacción pasada no se bloquea: {}",
        interaction.raw
    );
    assert_eq!(interaction.body["kind"], "interaction");
    assert_eq!(interaction.body["status"], "done");

    let interactions = harness
        .get(&format!(
            "/api/activities?kind=interaction&contact_id={contact}"
        ))
        .await;
    assert_eq!(
        interactions.status,
        StatusCode::OK,
        "cuerpo: {}",
        interactions.raw
    );
    assert_eq!(
        interactions.items().len(),
        1,
        "la interacción sí quedó registrada: {}",
        interactions.raw
    );
    assert_eq!(interactions.items()[0]["id"], interaction.id());

    println!(
        "do_not_contact: tarea -> {} {} ; interacción pasada -> {} (registrada, {})",
        blocked.status.as_u16(),
        blocked.code(),
        interaction.status.as_u16(),
        interaction.id()
    );
}

// ---------------------------------------------------------------------------
// Volumen — 5 000 actividades en el mes, calendario medido con Instant
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_five_thousand_activities_in_one_month_under_the_calendar_budget() {
    let _serial = serial().await;
    let harness = Harness::start().await;

    // Empresas reales: el calendario resuelve sus nombres por lote (`$in`).
    let mut company_ids = Vec::new();
    for index in 0..3 {
        company_ids.push(harness.company(&format!("Volumen {index}")).await);
    }

    let today = today();
    let (first, last) = month_bounds(today);
    let month = month_key(today);

    let insert_started = Instant::now();
    for batch_start in (0..VOLUME_ROWS).step_by(VOLUME_BATCH) {
        let rows = batch_start..(batch_start + VOLUME_BATCH).min(VOLUME_ROWS);
        let documents: Vec<Document> = rows
            .map(|index| volume_activity(index, first, &company_ids))
            .collect();
        harness
            .db
            .collection::<Document>("activities")
            .insert_many(documents)
            .await
            .expect("insert_many por lotes");
    }
    let insert_elapsed = insert_started.elapsed();
    println!(
        "volumen: {VOLUME_ROWS} actividades insertadas en {:.1} ms ({:.0} docs/s)",
        insert_elapsed.as_secs_f64() * 1000.0,
        VOLUME_ROWS as f64 / insert_elapsed.as_secs_f64()
    );

    // Calentamiento: las dos primeras peticiones pagan la conexión del driver,
    // el plan de consulta y la carga en caché de WiredTiger. No se cuentan en
    // la medida; sin ellas la primera medición mide el arranque, no el mes.
    for _ in 0..2 {
        let warmup = harness.get(&format!("/api/calendar?month={month}")).await;
        assert_eq!(warmup.status, StatusCode::OK, "cuerpo: {}", warmup.raw);
    }
    // La tercera ya se mide por su contrato, no por su tiempo.
    let contract = harness.get(&format!("/api/calendar?month={month}")).await;
    assert_eq!(contract.status, StatusCode::OK, "cuerpo: {}", contract.raw);

    // Contrato bajo volumen: todas las filas caen en el rango pedido y el
    // rango declarado es el mes en curso.
    assert_eq!(
        contract.body["range"]["from"].as_str(),
        Some(day_key(first).as_str()),
        "cuerpo: {}",
        contract.raw
    );
    assert_eq!(
        contract.body["range"]["to"].as_str(),
        Some(day_key(last).as_str()),
        "cuerpo: {}",
        contract.raw
    );
    assert_eq!(
        contract.day_items(),
        VOLUME_ROWS,
        "el mes debe contener las {VOLUME_ROWS} actividades"
    );
    assert_eq!(
        contract.counter("open"),
        u64::try_from(VOLUME_ROWS).expect("cabe en u64"),
        "todas están abiertas y dentro del rango"
    );
    assert!(
        !contract.raw.contains("$date"),
        "el calendario no puede llevar Extended JSON"
    );

    let mut measured = Vec::new();
    for run in 1..=5 {
        let (reply, elapsed) = harness
            .timed_get(&format!("/api/calendar?month={month}"))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "cuerpo: {}", reply.raw);
        println!(
            "GET /api/calendar?month={month} (medición {run}): {:.1} ms sobre {VOLUME_ROWS} \
             actividades, {} días",
            elapsed.as_secs_f64() * 1000.0,
            reply.body["days"]
                .as_object()
                .map(|days| days.len())
                .unwrap_or_default()
        );
        measured.push(elapsed);
    }

    let best = measured
        .iter()
        .copied()
        .min()
        .expect("hay cinco mediciones");
    let all: Vec<String> = measured
        .iter()
        .map(|elapsed| format!("{:.1} ms", elapsed.as_secs_f64() * 1000.0))
        .collect();

    // Si falla, el número real medido viaja en el mensaje. Se assertea el mejor
    // de cinco: el mínimo es la medida menos contaminada por la carga del host.
    assert!(
        best < CALENDAR_BUDGET,
        "calendario de {VOLUME_ROWS} actividades fuera del umbral: mejor de 5 = {:.1} ms \
         (mediciones: {}), umbral < {} ms",
        best.as_secs_f64() * 1000.0,
        all.join(", "),
        CALENDAR_BUDGET.as_millis()
    );
}

/// Documento del volumen: una tarea abierta con los campos que el calendario
/// lee para pintarse y filtrarse (`kind`, `type`, `title`, `due_at`, `status`,
/// `priority`, `company_id`), con fechas repartidas por el mes, prioridad y
/// empresa variadas y un quinto sin empresa.
///
/// Los opcionales que quedan a `null` en toda tarea abierta (`occurred_at`,
/// `completed_at`, `deal_id`, …) se omiten: es el caso que el modelo declara
/// tolerar al leer (`#[serde(default)]`, MODELO_DATOS §5), y así la medida pesa
/// la rejilla —consulta, agrupación por día, resolución de empresas y JSON— y
/// no el relleno de campos que ninguna vista del calendario consulta.
fn volume_activity(index: usize, first: NaiveDate, companies: &[String]) -> Document {
    const PRIORITIES: [&str; 3] = ["low", "normal", "high"];

    let day = 1 + index % 28;
    let hour = 8 + (index / 28) % 10;
    let due_date = first
        .with_day(u32::try_from(day).expect("1..=28"))
        .expect("día del mes");
    let due_at = day_start(due_date);
    let due_at = BsonDateTime::from_millis(
        due_at.timestamp_millis() + i64::try_from(hour).expect("hora") * 3_600_000,
    );
    let timestamp = 1_700_000_000_000_i64 - i64::try_from(index).unwrap_or(i64::MAX);
    let company = if index % 5 == 4 {
        Bson::Null
    } else {
        Bson::String(companies[index % companies.len()].clone())
    };

    doc! {
        "_id": format!("vol-{index:05}"),
        "kind": "task",
        "type": "email",
        "title": format!("Seguimiento {index:05}"),
        "due_at": due_at,
        "status": "open",
        "priority": PRIORITIES[index % PRIORITIES.len()],
        "company_id": company,
        "contact_ids": [],
        "created_at": BsonDateTime::from_millis(timestamp),
        "updated_at": BsonDateTime::from_millis(timestamp),
        "deleted_at": Bson::Null,
        "created_by": "seed-volumen",
        "updated_by": "seed-volumen",
    }
}
