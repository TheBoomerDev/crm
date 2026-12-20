//! Consultas de calendario y próximas acciones contra **MongoDB real**.
//!
//! Sin mocks: cada test arranca su propio `mongo:7` efímero (ver `tests/common`),
//! aplica los índices de producción (MODELO_DATOS §11) y escribe actividades con
//! el mismo [`ActivityService`] que usa la API, para que las invariantes
//! (`kind=task` con `due_at`, cancelada con motivo, interacción `done`) se
//! cumplan igual que en producción.
//!
//! El reloj del [`CalendarService`] se fija a `2026-11-26T12:00:00Z`, así que
//! «vencida», «hoy», «mañana» y «esta semana» son números exactos y no dependen
//! de cuándo se ejecute la suite.
//!
//! Se comprueba:
//!
//! 1. el mes con 3 tareas abiertas (vencida, hoy y futura), 2 interacciones, 1
//!    cancelada y 1 borrada: `days` y `counters` exactos, canceladas fuera salvo
//!    `include_cancelled=true`, borradas siempre fuera;
//! 2. `next-actions`: orden por `due_at` con `priority` como desempate,
//!    `overdue_days`, los cinco `bucket`, `horizon_days`/`include_overdue`,
//!    filtros de responsable y empresa, y empresa/contacto resumidos;
//! 3. mes inválido y `limit` fuera de rango → `400 validation_failed`.

use mongodb::Database;
use mongodb::bson::DateTime;

use crm::db::indexes::ensure_indexes;
use crm::db::mongo::connect_with;
use crm::domain::activities::calendar::{
    Bucket, CalendarParams, CalendarResponse, CalendarService, NextActionsParams, calendar_routes,
};
use crm::domain::activities::{
    ActivityService, ActivityStatus, ActivityType, ActorKind, CreateActivity, Kind, Priority,
};
use crm::domain::companies::{CompanyService, CreateCompany};
use crm::domain::contacts::{ContactService, CreateContact};

mod common;

use common::MongoContainer;

/// Base de datos dentro del servidor efímero.
const DATABASE: &str = "crm_test_calendar";

/// Reloj congelado de los tests: jueves 26 de noviembre de 2026, 12:00 UTC.
const NOW: &str = "2026-11-26T12:00:00Z";

struct Fixture {
    _container: MongoContainer,
    activities: ActivityService,
    calendar: CalendarService,
    companies: CompanyService,
    contacts: ContactService,
    db: Database,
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

        let now = DateTime::parse_rfc3339_str(NOW).expect("reloj de los tests");

        Self {
            activities: ActivityService::from_db(&connection.db),
            calendar: CalendarService::with_clock(&connection.db, now),
            companies: CompanyService::from_db(&connection.db),
            contacts: ContactService::from_db(&connection.db),
            db: connection.db,
            _container: container,
        }
    }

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

    async fn contact(&self, first_name: &str) -> String {
        self.contacts
            .create(
                CreateContact {
                    first_name: first_name.to_owned(),
                    last_name: "Ruiz".to_owned(),
                    email: Some(format!("{}@acme.es", first_name.to_lowercase())),
                    ..Default::default()
                },
                "user-1",
            )
            .await
            .expect("crear contacto")
            .id
    }

    /// Tarea abierta con empresa, prioridad, responsable y contactos opcionales.
    #[allow(clippy::too_many_arguments)]
    async fn task(
        &self,
        title: &str,
        due_at: &str,
        company_id: Option<&str>,
        priority: Priority,
        owner_id: Option<&str>,
        contact_id: Option<&str>,
    ) -> String {
        self.activities
            .create(
                CreateActivity {
                    kind: Kind::Task,
                    activity_type: ActivityType::Email,
                    title: title.to_owned(),
                    due_at: Some(due_at.to_owned()),
                    priority: Some(priority),
                    company_id: company_id.map(str::to_owned),
                    contact_ids: contact_id.map(|id| vec![id.to_owned()]),
                    owner_id: owner_id.map(str::to_owned),
                    ..Default::default()
                },
                "user-1",
                ActorKind::User,
            )
            .await
            .expect("crear tarea")
            .id
    }

    /// Interacción ya ocurrida (nace `done`).
    async fn interaction(&self, title: &str, occurred_at: &str, company_id: &str) -> String {
        self.activities
            .create(
                CreateActivity {
                    kind: Kind::Interaction,
                    activity_type: ActivityType::Call,
                    title: title.to_owned(),
                    occurred_at: Some(occurred_at.to_owned()),
                    company_id: Some(company_id.to_owned()),
                    ..Default::default()
                },
                "user-1",
                ActorKind::User,
            )
            .await
            .expect("crear interacción")
            .id
    }

    /// Tarea cancelada (exige motivo).
    async fn cancelled_task(&self, title: &str, due_at: &str, company_id: &str) -> String {
        self.activities
            .create(
                CreateActivity {
                    kind: Kind::Task,
                    activity_type: ActivityType::Visit,
                    title: title.to_owned(),
                    due_at: Some(due_at.to_owned()),
                    status: Some(ActivityStatus::Cancelled),
                    cancellation_reason: Some("el cliente canceló la visita".to_owned()),
                    company_id: Some(company_id.to_owned()),
                    ..Default::default()
                },
                "user-1",
                ActorKind::User,
            )
            .await
            .expect("crear tarea cancelada")
            .id
    }

    async fn delete(&self, id: &str) {
        self.activities
            .delete(id, "user-1", ActorKind::User)
            .await
            .expect("archivar actividad");
    }

    async fn count(&self, collection: &str) -> u64 {
        self.db
            .collection::<mongodb::bson::Document>(collection)
            .count_documents(mongodb::bson::doc! {})
            .await
            .expect("contar documentos")
    }
}

/// Ids de los días con eventos, en orden.
fn day_keys(response: &CalendarResponse) -> Vec<&str> {
    response.days.keys().map(String::as_str).collect()
}

// ---------------------------------------------------------------------------
// 1. Mes: días, orden dentro del día y contadores exactos
// ---------------------------------------------------------------------------

#[tokio::test]
async fn calendar_month_groups_days_and_counters_exactly() {
    let fixture = Fixture::start().await;
    let acme = fixture.company("Acme Iberia").await;
    let nortec = fixture.company("Nortec").await;

    // 3 tareas abiertas: una vencida (20), una hoy (26) y una futura (diciembre).
    let overdue = fixture
        .task(
            "Llamada vencida",
            "2026-11-20T09:00:00Z",
            Some(&acme),
            Priority::High,
            None,
            None,
        )
        .await;
    let today = fixture
        .task(
            "Enviar propuesta hoy",
            "2026-11-26T18:00:00Z",
            Some(&acme),
            Priority::Normal,
            None,
            None,
        )
        .await;
    let _future = fixture
        .task(
            "Cierre futuro",
            "2026-12-05T09:00:00Z",
            Some(&nortec),
            Priority::Low,
            None,
            None,
        )
        .await;

    // 2 interacciones (una el 24 y otra hoy a las 08:00, antes de la tarea).
    fixture
        .interaction("Llamada con Marta", "2026-11-24T10:30:00Z", &acme)
        .await;
    let interaction_today = fixture
        .interaction("Email de seguimiento", "2026-11-26T08:00:00Z", &nortec)
        .await;

    // 1 cancelada (25) y 1 borrada (27): no cuentan ni aparecen por defecto.
    let cancelled = fixture
        .cancelled_task("Visita cancelada", "2026-11-25T09:00:00Z", &acme)
        .await;
    let deleted = fixture
        .task(
            "Reunión borrada",
            "2026-11-27T09:00:00Z",
            Some(&nortec),
            Priority::Normal,
            None,
            None,
        )
        .await;
    fixture.delete(&deleted).await;

    // Nada de esto debe haber escrito documentos de más: 3 tareas abiertas +
    // 1 futura + 2 interacciones + 1 cancelada + 1 borrada = 7.
    assert_eq!(fixture.count("activities").await, 7);

    let month = fixture
        .calendar
        .month(2026, 11)
        .await
        .expect("calendario de noviembre");

    assert_eq!(month.range.from, "2026-11-01");
    assert_eq!(month.range.to, "2026-11-30");

    // Días con eventos: 20 (vencida), 24 (interacción) y 26 (hoy). El 25 está
    // cancelado, el 27 borrado y el 5 de diciembre fuera del mes.
    assert_eq!(
        day_keys(&month),
        vec!["2026-11-20", "2026-11-24", "2026-11-26"],
        "los días sin eventos no aparecen"
    );

    let overdue_day = &month.days["2026-11-20"];
    assert_eq!(overdue_day.len(), 1);
    assert_eq!(overdue_day[0].id, overdue);
    assert_eq!(overdue_day[0].kind, Kind::Task);
    assert_eq!(overdue_day[0].activity_type, ActivityType::Email);
    assert_eq!(overdue_day[0].title, "Llamada vencida");
    assert_eq!(overdue_day[0].at, "2026-11-20T09:00:00Z");
    assert_eq!(overdue_day[0].status, ActivityStatus::Open);
    assert_eq!(overdue_day[0].priority, Priority::High);
    assert_eq!(
        overdue_day[0].company.as_ref().map(|c| c.id.as_str()),
        Some(acme.as_str())
    );
    assert_eq!(
        overdue_day[0].company.as_ref().map(|c| c.name.as_str()),
        Some("Acme Iberia"),
        "la empresa va resumida, con su nombre"
    );

    // El 26 mezcla interacción y tarea, ordenadas por hora dentro del día.
    let today_items = &month.days["2026-11-26"];
    assert_eq!(today_items.len(), 2);
    assert_eq!(today_items[0].id, interaction_today);
    assert_eq!(today_items[0].kind, Kind::Interaction);
    assert_eq!(today_items[0].at, "2026-11-26T08:00:00Z");
    assert_eq!(today_items[1].id, today);
    assert_eq!(today_items[1].kind, Kind::Task);
    assert_eq!(
        today_items[1].at, "2026-11-26T18:00:00Z",
        "en tareas `at` es `due_at`"
    );

    // Contadores: 2 tareas abiertas en el mes (vencida + hoy; la futura es de
    // diciembre), 1 vencida, 2 interacciones terminadas en el mes.
    assert_eq!(month.counters.open, 2);
    assert_eq!(month.counters.overdue, 1);
    assert_eq!(month.counters.done_this_month, 2);

    // La cancelada no está y la borrada tampoco.
    let ids: Vec<&str> = month
        .days
        .values()
        .flatten()
        .map(|item| item.id.as_str())
        .collect();
    assert!(
        !ids.contains(&cancelled.as_str()),
        "una cancelada no se pinta"
    );
    assert!(!ids.contains(&deleted.as_str()), "una borrada no se pinta");

    // `include_cancelled=true` la devuelve en su día, sin tocar los contadores.
    let with_cancelled = fixture
        .calendar
        .month_with(2026, 11, true)
        .await
        .expect("calendario con canceladas");
    assert_eq!(
        day_keys(&with_cancelled),
        vec!["2026-11-20", "2026-11-24", "2026-11-25", "2026-11-26"],
        "la cancelada aparece con include_cancelled=true"
    );
    assert_eq!(with_cancelled.days["2026-11-25"][0].id, cancelled);
    assert_eq!(
        with_cancelled.days["2026-11-25"][0].status,
        ActivityStatus::Cancelled
    );
    assert_eq!(with_cancelled.counters, month.counters);
    let all_ids: Vec<&str> = with_cancelled
        .days
        .values()
        .flatten()
        .map(|item| item.id.as_str())
        .collect();
    assert!(
        !all_ids.contains(&deleted.as_str()),
        "una borrada sigue fuera aunque se pidan canceladas"
    );

    // `range` sobre el mes natural coincide con `month`.
    let from = chrono::NaiveDate::from_ymd_opt(2026, 11, 1).expect("fecha");
    let to = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).expect("fecha");
    let ranged = fixture.calendar.range(from, to).await.expect("rango");
    assert_eq!(ranged.days, month.days);
    assert_eq!(ranged.counters, month.counters);
    assert_eq!(ranged.range, month.range);

    // Un rango de un solo día acota también los contadores.
    let just_today = fixture
        .calendar
        .range(
            chrono::NaiveDate::from_ymd_opt(2026, 11, 26).expect("fecha"),
            chrono::NaiveDate::from_ymd_opt(2026, 11, 26).expect("fecha"),
        )
        .await
        .expect("un solo día");
    assert_eq!(day_keys(&just_today), vec!["2026-11-26"]);
    assert_eq!(just_today.counters.open, 1);
    assert_eq!(just_today.counters.overdue, 0);
    assert_eq!(just_today.counters.done_this_month, 1);

    // Nada de Extended JSON: las fechas viajan como ISO-8601.
    let json = serde_json::to_value(&month).expect("el calendario debe serializar");
    assert!(!json.to_string().contains("$date"));
    assert_eq!(json["days"]["2026-11-26"][0]["at"], "2026-11-26T08:00:00Z");
    assert_eq!(json["days"]["2026-11-26"][0]["kind"], "interaction");
    assert_eq!(json["days"]["2026-11-26"][0]["type"], "call");
    assert_eq!(json["counters"]["overdue"], 1);
}

// ---------------------------------------------------------------------------
// 2. Próximas acciones: orden, buckets, horizonte y resúmenes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn next_actions_orders_buckets_and_respects_the_horizon() {
    let fixture = Fixture::start().await;
    let acme = fixture.company("Acme Iberia").await;
    let nortec = fixture.company("Nortec").await;
    let marta = fixture.contact("Marta").await;

    // Vencida (6 días), con responsable: la primera de la lista.
    let overdue = fixture
        .task(
            "Llamada vencida",
            "2026-11-20T09:00:00Z",
            Some(&acme),
            Priority::High,
            Some("user-1"),
            None,
        )
        .await;
    // Dos para hoy a la misma hora: la de prioridad alta va primero.
    let today_normal = fixture
        .task(
            "Enviar propuesta (normal)",
            "2026-11-26T18:00:00Z",
            Some(&acme),
            Priority::Normal,
            None,
            Some(&marta),
        )
        .await;
    let today_high = fixture
        .task(
            "Enviar propuesta (alta)",
            "2026-11-26T18:00:00Z",
            Some(&acme),
            Priority::High,
            None,
            None,
        )
        .await;
    let tomorrow = fixture
        .task(
            "Visita mañana",
            "2026-11-27T09:00:00Z",
            Some(&nortec),
            Priority::Low,
            None,
            None,
        )
        .await;
    let this_week = fixture
        .task(
            "Cierre de semana",
            "2026-11-29T09:00:00Z",
            Some(&nortec),
            Priority::Normal,
            None,
            None,
        )
        .await;
    let later = fixture
        .task(
            "Cierre futuro",
            "2026-12-05T09:00:00Z",
            Some(&nortec),
            Priority::High,
            None,
            None,
        )
        .await;

    // Ni una cancelada ni una borrada pueden colarse en la lista.
    let cancelled = fixture
        .cancelled_task("Visita cancelada", "2026-11-27T10:00:00Z", &acme)
        .await;
    let deleted = fixture
        .task(
            "Reunión borrada",
            "2026-11-27T11:00:00Z",
            Some(&acme),
            Priority::High,
            None,
            None,
        )
        .await;
    fixture.delete(&deleted).await;

    let items = fixture
        .calendar
        .next_actions(50, 30, true, None, None)
        .await
        .expect("próximas acciones");

    let ids: Vec<&str> = items.iter().map(|item| item.activity.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            overdue.as_str(),
            today_high.as_str(),
            today_normal.as_str(),
            tomorrow.as_str(),
            this_week.as_str(),
            later.as_str(),
        ],
        "due_at ascendente y priority como desempate"
    );

    let buckets: Vec<Bucket> = items.iter().map(|item| item.bucket).collect();
    assert_eq!(
        buckets,
        vec![
            Bucket::Overdue,
            Bucket::Today,
            Bucket::Today,
            Bucket::Tomorrow,
            Bucket::ThisWeek,
            Bucket::Later,
        ]
    );

    let overdue_days: Vec<i64> = items.iter().map(|item| item.overdue_days).collect();
    assert_eq!(overdue_days, vec![6, 0, 0, 0, 0, 0]);

    // Empresa resumida en cada fila con empresa.
    assert_eq!(
        items[0].company.as_ref().map(|c| c.name.as_str()),
        Some("Acme Iberia")
    );
    assert_eq!(
        items[5].company.as_ref().map(|c| c.name.as_str()),
        Some("Nortec")
    );
    // Contacto resumido solo donde lo hay.
    assert_eq!(
        items[2].contact.as_ref().map(|c| c.full_name.as_str()),
        Some("Marta Ruiz")
    );
    assert!(items[0].contact.is_none());
    assert!(
        !ids.contains(&cancelled.as_str()) && !ids.contains(&deleted.as_str()),
        "canceladas y borradas no son próximas acciones"
    );

    // `horizon_days=1` deja fuera todo lo posterior a hoy (la futura).
    let horizon_one = fixture
        .calendar
        .next_actions(50, 1, true, None, None)
        .await
        .expect("horizonte de un día");
    let horizon_one_ids: Vec<&str> = horizon_one
        .iter()
        .map(|item| item.activity.id.as_str())
        .collect();
    assert_eq!(
        horizon_one_ids,
        vec![overdue.as_str(), today_high.as_str(), today_normal.as_str()],
        "un día de horizonte incluye lo de hoy y lo vencido, no lo de mañana"
    );

    // Sin vencidas, el horizonte de un día deja solo hoy.
    let no_overdue = fixture
        .calendar
        .next_actions(50, 1, false, None, None)
        .await
        .expect("sin vencidas");
    let no_overdue_ids: Vec<&str> = no_overdue
        .iter()
        .map(|item| item.activity.id.as_str())
        .collect();
    assert_eq!(
        no_overdue_ids,
        vec![today_high.as_str(), today_normal.as_str()]
    );

    // Filtros: responsable y empresa.
    let by_owner = fixture
        .calendar
        .next_actions(50, 30, true, Some("user-1"), None)
        .await
        .expect("filtro por responsable");
    assert_eq!(by_owner.len(), 1);
    assert_eq!(by_owner[0].activity.id, overdue);

    let by_company = fixture
        .calendar
        .next_actions(50, 30, true, None, Some(&acme))
        .await
        .expect("filtro por empresa");
    let by_company_ids: Vec<&str> = by_company
        .iter()
        .map(|item| item.activity.id.as_str())
        .collect();
    assert_eq!(
        by_company_ids,
        vec![overdue.as_str(), today_high.as_str(), today_normal.as_str()]
    );

    // `limit` recorta después de ordenar: las dos primeras.
    let limited = fixture
        .calendar
        .next_actions(2, 30, true, None, None)
        .await
        .expect("limit 2");
    let limited_ids: Vec<&str> = limited
        .iter()
        .map(|item| item.activity.id.as_str())
        .collect();
    assert_eq!(limited_ids, vec![overdue.as_str(), today_high.as_str()]);

    // La fila lleva la actividad resumida completa y fechas ISO.
    let json = serde_json::to_value(&items[0]).expect("la fila debe serializar");
    assert_eq!(json["kind"], "task");
    assert_eq!(json["type"], "email");
    assert_eq!(json["status"], "open");
    assert_eq!(json["priority"], "high");
    assert_eq!(json["due_at"], "2026-11-20T09:00:00Z");
    assert_eq!(json["overdue_days"], 6);
    assert_eq!(json["bucket"], "overdue");
    assert_eq!(json["company"]["name"], "Acme Iberia");
    assert!(json["contact"].is_null());
    assert!(!json.to_string().contains("$date"));
}

// ---------------------------------------------------------------------------
// 3. Validación de la query (sin Mongo: se rechaza antes de consultar)
// ---------------------------------------------------------------------------

#[test]
fn invalid_month_and_out_of_range_limit_are_400() {
    // La ruta construye el router; si el módulo deja de exportarlo, no compila.
    let _router = calendar_routes();

    for month in ["2026-13", "2026-00", "2026-1", "noviembre", "2026-11-01"] {
        let error = CalendarParams {
            month: Some(month.to_owned()),
            ..Default::default()
        }
        .resolve(chrono_tz::Europe::Madrid)
        .expect_err("un mes inválido es un 400");
        assert_eq!(error.code, "validation_failed", "«{month}»");
        assert_eq!(error.status, 400, "«{month}»");
    }

    for limit in [0_u32, 201, 10_000] {
        let error = NextActionsParams {
            limit: Some(limit),
            ..Default::default()
        }
        .into_query()
        .expect_err("un limit fuera de 1..200 es un 400");
        assert_eq!(error.code, "validation_failed", "{limit}");
        assert_eq!(error.status, 400, "{limit}");
    }

    let ok = NextActionsParams {
        limit: Some(200),
        horizon_days: Some(0),
        ..Default::default()
    }
    .into_query()
    .expect("los bordes del rango son válidos");
    assert_eq!(ok.limit, 200);
    assert_eq!(ok.horizon_days, 0);

    // Un rango invertido tampoco llega a Mongo.
    let error = CalendarParams {
        from: Some("2026-12-01".to_owned()),
        to: Some("2026-11-01".to_owned()),
        ..Default::default()
    }
    .resolve(chrono_tz::Europe::Madrid)
    .expect_err("from > to es un 400");
    assert_eq!(error.code, "validation_failed");
    assert_eq!(error.status, 400);
}

/// El calendario agrupa por **día local**, no por día UTC.
///
/// Con el reloj congelado a las 12:00 UTC del 26, una tarea a las 23:30 UTC del
/// 27 sigue siendo «mañana» (bucket `tomorrow`), pero una a las 23:30 UTC del 26
/// cae ya en el **27 local** en Madrid: si el servicio agrupara en UTC la
/// pondría en la celda del 26 y en «Hoy» con fecha de mañana, que es
/// exactamente la incoherencia que se corrigió. Este test fija el contrato.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_calendar_groups_by_local_day_not_utc() {
    let fixture = Fixture::start().await;
    let company = fixture.company("Acme Iberia").await;

    // 23:30 UTC del 26 = 00:30 del 27 en Madrid (CET, UTC+1).
    fixture
        .task(
            "Tarea que cruza la medianoche",
            "2026-11-26T23:30:00Z",
            Some(&company),
            Priority::Normal,
            None,
            None,
        )
        .await;

    let month = fixture
        .calendar
        .month_with(2026, 11, false)
        .await
        .expect("mes de noviembre");

    assert!(
        month.days.contains_key("2026-11-27"),
        "la tarea de las 23:30 UTC pertenece al 27 local: {:?}",
        month.days.keys().collect::<Vec<_>>()
    );
    assert!(
        !month.days.contains_key("2026-11-26"),
        "y no al 26: {:?}",
        month.days.keys().collect::<Vec<_>>()
    );

    // En «próximas acciones» la misma tarea es de mañana, no de hoy.
    let next = fixture
        .calendar
        .next_actions(10, 30, true, None, None)
        .await
        .expect("próximas acciones");
    let item = next
        .iter()
        .find(|item| item.activity.title == "Tarea que cruza la medianoche")
        .expect("la tarea aparece en próximas acciones");
    assert_eq!(item.bucket, Bucket::Tomorrow, "23:30 UTC del 26 es mañana");
    assert_eq!(item.overdue_days, 0);
}
