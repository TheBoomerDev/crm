//! Datos de demostración (`crm seed-demo`, docs/PLAN_FASES.md §F3).
//!
//! Objetivo: que un CRM recién instalado no arranque vacío. Sirve para probar
//! filtros, la tabla, las fichas y (cuando exista F4) el calendario con volumen
//! realista: 10 empresas con relaciones distintas y 25 contactos con todos los
//! estados y roles del modelo.
//!
//! Reglas:
//!
//! 1. **Pasa por los servicios, no por el driver.** Cada fila se crea con
//!    [`CompanyService::create`] / [`ContactService::create`], así que las
//!    validaciones, la normalización y los índices son los de producción. Un
//!    seed que escribe documentos a mano acaba produciendo datos que la API
//!    rechazaría.
//! 2. **Idempotente por marca.** Las filas llevan `source = "demo"`; si ya hay
//!    alguna, no se escribe nada. Se puede ejecutar en cada arranque.
//! 3. **Nada de datos reales.** Nombres y dominios son inventados; si coinciden
//!    con una empresa real es casualidad.

use std::collections::HashMap;

use chrono::{Duration, SecondsFormat, Utc};
use futures_util::TryStreamExt;
use mongodb::Database;
use mongodb::bson::{Bson, Document, doc};

use crate::domain::activities::{
    ActivityService, ActivityType, ActorKind, CompleteActivity, CreateActivity, InteractionOutcome,
    Kind, Priority,
};
use crate::domain::business_lines::{BusinessLineService, CreateBusinessLine, DEFAULT_COLOR};
use crate::domain::companies::{CompanyService, CreateCompany, Relationship, UpdateCompany};
use crate::domain::contacts::{ContactService, ContactStatus, CreateContact, RoleInCompany};
use crate::error::AppError;

/// Marca que distingue las filas de demostración.
pub const SOURCE: &str = "demo";

/// Valor de `external_ids.demo` en las actividades.
///
/// Las actividades no tienen campo `source` (MODELO_DATOS §5 no lo define), así
/// que la marca de demo va por `external_ids`, que es la clave de dedupe que el
/// modelo ya usa para las importaciones.
pub const ACTIVITY_MARK: &str = "seed";

/// Qué hizo el seed, para el log y para los tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemoOutcome {
    /// Se creó al menos una fila; los ceros son las colecciones que ya estaban.
    Created {
        companies: usize,
        contacts: usize,
        activities: usize,
        lines: usize,
    },
    /// Ya había datos de demo en las cuatro colecciones; no se tocó nada.
    Skipped {
        companies: i64,
        contacts: i64,
        activities: i64,
        lines: i64,
    },
}

/// Una empresa de demostración con sus contactos.
struct DemoCompany {
    name: &'static str,
    domain: &'static str,
    industry: &'static str,
    size: &'static str,
    city: &'static str,
    relationship: Relationship,
    tags: &'static [&'static str],
    contacts: &'static [DemoContact],
}

struct DemoContact {
    first_name: &'static str,
    last_name: &'static str,
    email: &'static str,
    job_title: &'static str,
    role: RoleInCompany,
    status: ContactStatus,
    primary: bool,
}

const fn contact(
    first_name: &'static str,
    last_name: &'static str,
    email: &'static str,
    job_title: &'static str,
    role: RoleInCompany,
    status: ContactStatus,
    primary: bool,
) -> DemoContact {
    DemoContact {
        first_name,
        last_name,
        email,
        job_title,
        role,
        status,
        primary,
    }
}

/// Catálogo de demostración: 10 empresas, 25 contactos.
///
/// Se declara como constante para que el volumen sea revisable de un vistazo y
/// para que los tests puedan afirmar los conteos sin duplicarlos.
const DEMO: &[DemoCompany] = &[
    DemoCompany {
        name: "Acme Iberia",
        domain: "acme-iberia.es",
        industry: "Industria",
        size: "51-200",
        city: "Bilbao",
        relationship: Relationship::Client,
        tags: &["renovacion-2027", "clave"],
        contacts: &[
            contact(
                "Marta",
                "Ruiz",
                "marta.ruiz@acme-iberia.es",
                "Directora de Compras",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Javier",
                "Ortiz",
                "javier.ortiz@acme-iberia.es",
                "Responsable de Producción",
                RoleInCompany::Champion,
                ContactStatus::Active,
                false,
            ),
            contact(
                "Lucía",
                "Pérez",
                "lucia.perez@acme-iberia.es",
                "Administración",
                RoleInCompany::Gatekeeper,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Nordés Logística",
        domain: "nordes-logistica.es",
        industry: "Transporte",
        size: "201-500",
        city: "A Coruña",
        relationship: Relationship::Client,
        tags: &["flota"],
        contacts: &[
            contact(
                "Carmen",
                "Vidal",
                "carmen.vidal@nordes-logistica.es",
                "CFO",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Diego",
                "Fernández",
                "diego.fernandez@nordes-logistica.es",
                "Jefe de Tráfico",
                RoleInCompany::User,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Talleres Vela",
        domain: "talleresvela.es",
        industry: "Automoción",
        size: "11-50",
        city: "Valencia",
        relationship: Relationship::Client,
        tags: &["mantenimiento"],
        contacts: &[
            contact(
                "Rocío",
                "Ballester",
                "rocio.ballester@talleresvela.es",
                "Gerente",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Hugo",
                "Sanchis",
                "hugo.sanchis@talleresvela.es",
                "Jefe de Taller",
                RoleInCompany::Influencer,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Grupo Aneto",
        domain: "grupoaneto.es",
        industry: "Alimentación",
        size: "501-1000",
        city: "Zaragoza",
        relationship: Relationship::Prospect,
        tags: &["frio", "entrada-fria"],
        contacts: &[
            contact(
                "Pilar",
                "Aguirre",
                "pilar.aguirre@grupoaneto.es",
                "Directora General",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Andrés",
                "Lorente",
                "andres.lorente@grupoaneto.es",
                "Responsable de Compras",
                RoleInCompany::Champion,
                ContactStatus::Active,
                false,
            ),
            contact(
                "Nerea",
                "Sáez",
                "nerea.saez@grupoaneto.es",
                "Asistente de Dirección",
                RoleInCompany::Gatekeeper,
                ContactStatus::Active,
                false,
            ),
            contact(
                "Fernando",
                "Lacruz",
                "fernando.lacruz@grupoaneto.es",
                "Jefe de Planta",
                RoleInCompany::User,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Lumia Retail",
        domain: "lumiaretail.es",
        industry: "Retail",
        size: "51-200",
        city: "Madrid",
        relationship: Relationship::Prospect,
        tags: &["ecommerce"],
        contacts: &[
            contact(
                "Elena",
                "Moreno",
                "elena.moreno@lumiaretail.es",
                "COO",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Iván",
                "Castillo",
                "ivan.castillo@lumiaretail.es",
                "Responsable de Tienda Online",
                RoleInCompany::Influencer,
                ContactStatus::Active,
                false,
            ),
            contact(
                "Teresa",
                "Gallardo",
                "teresa.gallardo@lumiaretail.es",
                "Marketing",
                RoleInCompany::Other,
                ContactStatus::DoNotContact,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Proteo Salud",
        domain: "proteosalud.es",
        industry: "Sanidad",
        size: "11-50",
        city: "Sevilla",
        relationship: Relationship::Prospect,
        tags: &["rrhh"],
        contacts: &[
            contact(
                "Beatriz",
                "Núñez",
                "beatriz.nunez@proteosalud.es",
                "Directora de Personas",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Sergio",
                "Pardo",
                "sergio.pardo@proteosalud.es",
                "Coordinador",
                RoleInCompany::User,
                ContactStatus::DoNotContact,
                false,
            ),
            contact(
                "Mónica",
                "Arjona",
                "monica.arjona@proteosalud.es",
                "Adjunta a Dirección",
                RoleInCompany::Influencer,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Cabo Norte Energía",
        domain: "cabonorte-energia.es",
        industry: "Energía",
        size: "201-500",
        city: "Santander",
        relationship: Relationship::Partner,
        tags: &["partner-tecnologico"],
        contacts: &[
            contact(
                "Álvaro",
                "Ibáñez",
                "alvaro.ibanez@cabonorte-energia.es",
                "Responsable de Alianzas",
                RoleInCompany::Champion,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Sara",
                "Quintana",
                "sara.quintana@cabonorte-energia.es",
                "Project Manager",
                RoleInCompany::Influencer,
                ContactStatus::Active,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Miravet Legal",
        domain: "miravetlegal.es",
        industry: "Servicios profesionales",
        size: "1-10",
        city: "Barcelona",
        relationship: Relationship::Past,
        tags: &["churn"],
        contacts: &[
            contact(
                "Tomás",
                "Miravet",
                "tomas@miravetlegal.es",
                "Socio Director",
                RoleInCompany::DecisionMaker,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Clara",
                "Bosch",
                "clara.bosch@miravetlegal.es",
                "Abogada",
                RoleInCompany::User,
                ContactStatus::Left,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Silo Foods",
        domain: "silofoods.es",
        industry: "Alimentación",
        size: "51-200",
        city: "Murcia",
        relationship: Relationship::Other,
        tags: &["proveedor"],
        contacts: &[
            contact(
                "Raúl",
                "Méndez",
                "raul.mendez@silofoods.es",
                "Key Account",
                RoleInCompany::Other,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Noelia",
                "Cano",
                "noelia.cano@silofoods.es",
                "Logística",
                RoleInCompany::User,
                ContactStatus::Left,
                false,
            ),
        ],
    },
    DemoCompany {
        name: "Ría Digital",
        domain: "riadigital.es",
        industry: "Tecnología",
        size: "11-50",
        city: "Vigo",
        relationship: Relationship::Other,
        tags: &["competencia"],
        contacts: &[
            contact(
                "Uxío",
                "Paz",
                "uxio.paz@riadigital.es",
                "CTO",
                RoleInCompany::Other,
                ContactStatus::Active,
                true,
            ),
            contact(
                "Alba",
                "Casal",
                "alba.casal@riadigital.es",
                "Responsable de Producto",
                RoleInCompany::Other,
                ContactStatus::Left,
                false,
            ),
        ],
    },
];

/// Catálogo de líneas de negocio del demo: (nombre, color, descripción).
///
/// Son genéricas y editables: el CRM arranca con algo que enseñar en el
/// catálogo y en las fichas de empresa, no con una lista vacía.
const DEMO_LINES: [(&str, &str, &str); 3] = [
    (
        "Consultoría",
        "#0ea5e9",
        "Proyectos de análisis y acompañamiento.",
    ),
    (
        "Implantación",
        "#22c55e",
        "Puesta en marcha e integración en cliente.",
    ),
    ("Soporte", DEFAULT_COLOR, "Mantenimiento y bolsa de horas."),
];

/// Slug canónico de una línea, con la misma normalización que el dominio.
fn slug_of(name: &str) -> String {
    crate::domain::business_lines::normalize::slug(name).unwrap_or_default()
}

/// Cuántas empresas, contactos, actividades y líneas crea el seed.
pub const fn demo_size() -> (usize, usize, usize, usize) {
    let mut contacts = 0;
    let mut index = 0;
    while index < DEMO.len() {
        contacts += DEMO[index].contacts.len();
        index += 1;
    }
    (
        DEMO.len(),
        contacts,
        DEMO_ACTIVITIES.len(),
        DEMO_LINES.len(),
    )
}

/// Qué hacer con una actividad después de crearla: nada, completarla o
/// cancelarla.
///
/// El seed pasa por las transiciones reales del servicio en lugar de escribir
/// `status` a mano: así genera los mismos `events` que produciría un usuario.
enum DemoAfter {
    Nothing,
    Complete(&'static str),
    Cancel(&'static str),
}

struct DemoActivity {
    /// Dominio de la empresa a la que pertenece (clave del catálogo de empresas).
    domain: &'static str,
    /// Email del contacto implicado, si lo hay.
    contact: Option<&'static str>,
    kind: Kind,
    activity_type: ActivityType,
    title: &'static str,
    summary: Option<&'static str>,
    /// Horas respecto a **ahora**: negativo es pasado.
    hours: i64,
    priority: Priority,
    outcome: Option<InteractionOutcome>,
    duration_min: Option<i32>,
    after: DemoAfter,
}

// Fixture de demo: los ocho argumentos son literales de una tabla de datos y
// agruparlos en un struct solo añadiría ruido a cada fila.
#[allow(clippy::too_many_arguments)]
const fn interaction(
    domain: &'static str,
    contact: Option<&'static str>,
    activity_type: ActivityType,
    title: &'static str,
    summary: &'static str,
    hours: i64,
    outcome: InteractionOutcome,
    duration_min: i32,
) -> DemoActivity {
    DemoActivity {
        domain,
        contact,
        kind: Kind::Interaction,
        activity_type,
        title,
        summary: Some(summary),
        hours,
        priority: Priority::Normal,
        outcome: Some(outcome),
        duration_min: Some(duration_min),
        after: DemoAfter::Nothing,
    }
}

#[allow(clippy::too_many_arguments)]
const fn task(
    domain: &'static str,
    contact: Option<&'static str>,
    activity_type: ActivityType,
    title: &'static str,
    summary: &'static str,
    hours: i64,
    priority: Priority,
    after: DemoAfter,
) -> DemoActivity {
    DemoActivity {
        domain,
        contact,
        kind: Kind::Task,
        activity_type,
        title,
        summary: Some(summary),
        hours,
        priority,
        outcome: None,
        duration_min: None,
        after,
    }
}

/// Agenda de demostración: 17 actividades que cubren todos los casos del
/// calendario —vencida, hoy, mañana, esta semana, más adelante, interacción
/// pasada, completada y cancelada—, para que el panel y la lista de próximas
/// acciones tengan algo real que enseñar el primer día.
const DEMO_ACTIVITIES: &[DemoActivity] = &[
    interaction(
        "acme-iberia.es",
        Some("marta.ruiz@acme-iberia.es"),
        ActivityType::Call,
        "Llamada con Marta: estado de la propuesta",
        "Pide descuento del 5 % y facturación trimestral.",
        -48,
        InteractionOutcome::Positive,
        18,
    ),
    task(
        "acme-iberia.es",
        Some("marta.ruiz@acme-iberia.es"),
        ActivityType::Email,
        "Enviar propuesta revisada",
        "Incluir descuento del 5 % y pago trimestral.",
        2,
        Priority::High,
        DemoAfter::Nothing,
    ),
    task(
        "acme-iberia.es",
        Some("marta.ruiz@acme-iberia.es"),
        ActivityType::Call,
        "Llamar para cerrar condiciones",
        "Si la propuesta está aceptada, pasar a firma.",
        72,
        Priority::Normal,
        DemoAfter::Nothing,
    ),
    task(
        "nordes-logistica.es",
        Some("carmen.vidal@nordes-logistica.es"),
        ActivityType::Visit,
        "Visita a la nave de A Coruña",
        "Revisar la flota y el estado del mantenimiento.",
        26,
        Priority::High,
        DemoAfter::Nothing,
    ),
    interaction(
        "nordes-logistica.es",
        Some("carmen.vidal@nordes-logistica.es"),
        ActivityType::Meeting,
        "Reunión de seguimiento trimestral",
        "Sin incidencias; renuevan el contrato anual.",
        -120,
        InteractionOutcome::Neutral,
        45,
    ),
    task(
        "grupoaneto.es",
        Some("pilar.aguirre@grupoaneto.es"),
        ActivityType::Email,
        "Enviar dossier de frío industrial",
        "Quedó pendiente tras la feria; lleva doce días sin respuesta.",
        -26,
        Priority::High,
        DemoAfter::Nothing,
    ),
    task(
        "grupoaneto.es",
        Some("andres.lorente@grupoaneto.es"),
        ActivityType::Call,
        "Confirmar volumen anual",
        "Necesitan cifras para cerrar el presupuesto.",
        -72,
        Priority::Normal,
        DemoAfter::Nothing,
    ),
    task(
        "lumiaretail.es",
        Some("elena.moreno@lumiaretail.es"),
        ActivityType::Email,
        "Mandar comparativa de ecommerce",
        "Con precios por tramo de pedidos.",
        5,
        Priority::Normal,
        DemoAfter::Nothing,
    ),
    interaction(
        "lumiaretail.es",
        Some("elena.moreno@lumiaretail.es"),
        ActivityType::Email,
        "Primer contacto desde la feria",
        "Pidió información tras la demo en el stand.",
        -240,
        InteractionOutcome::Positive,
        0,
    ),
    task(
        "proteosalud.es",
        Some("beatriz.nunez@proteosalud.es"),
        ActivityType::Meeting,
        "Demo de módulo de RRHH",
        "Con el equipo de personas; 45 minutos.",
        96,
        Priority::High,
        DemoAfter::Nothing,
    ),
    task(
        "proteosalud.es",
        Some("beatriz.nunez@proteosalud.es"),
        ActivityType::Call,
        "Llamar para agendar la demo",
        "Confirmar asistentes y día.",
        30,
        Priority::Normal,
        DemoAfter::Nothing,
    ),
    interaction(
        "cabonorte-energia.es",
        Some("alvaro.ibanez@cabonorte-energia.es"),
        ActivityType::Meeting,
        "Revisión de alianza",
        "Interés en integrar el catálogo en su portal.",
        -300,
        InteractionOutcome::Positive,
        60,
    ),
    task(
        "cabonorte-energia.es",
        Some("alvaro.ibanez@cabonorte-energia.es"),
        ActivityType::Email,
        "Compartir roadmap conjunto",
        "Borrador de integración para el próximo trimestre.",
        360,
        Priority::Low,
        DemoAfter::Nothing,
    ),
    task(
        "miravetlegal.es",
        Some("tomas@miravetlegal.es"),
        ActivityType::Email,
        "Reactivar cuenta",
        "Cliente que se fue hace seis meses.",
        48,
        Priority::Low,
        DemoAfter::Cancel("El cliente cambió a un proveedor interno"),
    ),
    task(
        "silofoods.es",
        Some("raul.mendez@silofoods.es"),
        ActivityType::Call,
        "Revisar acuerdo de proveedor",
        "Renovación anual de condiciones.",
        720,
        Priority::Low,
        DemoAfter::Nothing,
    ),
    task(
        "talleresvela.es",
        Some("rocio.ballester@talleresvela.es"),
        ActivityType::Visit,
        "Visita al taller y revisión de incidencias",
        "Llevar el parte de las dos últimas semanas.",
        4,
        Priority::High,
        DemoAfter::Nothing,
    ),
    task(
        "talleresvela.es",
        Some("rocio.ballester@talleresvela.es"),
        ActivityType::Email,
        "Enviar presupuesto de mantenimiento",
        "Pendiente de respuesta desde ayer.",
        2,
        Priority::Normal,
        DemoAfter::Complete("Enviado el 25/11, pendiente de respuesta"),
    ),
];

/// Crea los datos de demostración que falten.
///
/// Idempotente **por colección**: si ya hay empresas demo se reutilizan y solo se
/// crean las actividades que falten (así un CRM sembrado antes de que existiera
/// la agenda no se queda sin calendario ni se duplica).
pub async fn seed_demo(db: &Database, owner_id: Option<&str>) -> Result<DemoOutcome, AppError> {
    let count = |collection: &'static str| async move {
        db.collection::<Document>(collection)
            .count_documents(doc! { "source": SOURCE })
            .await
            .map_err(|err| AppError::internal(format!("no se pudo contar {collection}: {err}")))
    };

    let existing_companies = count("companies").await? as i64;
    let existing_contacts = count("contacts").await? as i64;
    let existing_activities = db
        .collection::<Document>("activities")
        .count_documents(doc! { "external_ids.demo": ACTIVITY_MARK })
        .await
        .map_err(|err| AppError::internal(format!("no se pudieron contar actividades: {err}")))?
        as i64;

    // Las líneas de negocio no tienen columna `source`; se reconocen por su
    // slug, que es estable y único.
    let line_slugs: Vec<String> = DEMO_LINES
        .iter()
        .map(|(name, _, _)| slug_of(name))
        .collect();
    let existing_lines = db
        .collection::<Document>("business_lines")
        .count_documents(doc! { "slug": { "$in": &line_slugs } })
        .await
        .map_err(|err| AppError::internal(format!("no se pudieron contar líneas: {err}")))?
        as i64;

    if existing_companies > 0 && existing_activities > 0 && existing_lines > 0 {
        return Ok(DemoOutcome::Skipped {
            companies: existing_companies,
            contacts: existing_contacts,
            activities: existing_activities,
            lines: existing_lines,
        });
    }

    let companies = CompanyService::from_db(db);
    let contacts = ContactService::from_db(db);
    let activities = ActivityService::from_db(db);
    let actor = owner_id.unwrap_or("crm seed-demo");

    let mut company_by_domain: HashMap<String, String> = HashMap::new();
    let mut contact_by_email: HashMap<String, String> = HashMap::new();
    let mut line_ids: Vec<String> = Vec::new();

    let mut created_companies = 0;
    let mut created_contacts = 0;
    let mut created_lines = 0;

    if existing_lines == 0 {
        let lines = BusinessLineService::from_db(db);
        for (index, (name, color, description)) in DEMO_LINES.iter().enumerate() {
            let line = lines
                .create(
                    CreateBusinessLine {
                        name: (*name).to_owned(),
                        slug: None,
                        color: Some((*color).to_owned()),
                        description: Some((*description).to_owned()),
                        position: Some((index as i64 + 1) * 10),
                        active: None,
                    },
                    actor,
                )
                .await?;
            line_ids.push(line.id);
            created_lines += 1;
        }
    } else {
        // Ya existían: se recuperan por slug para poder asignarlas igualmente.
        for document in db
            .collection::<Document>("business_lines")
            .find(doc! { "slug": { "$in": &line_slugs }, "deleted_at": Bson::Null })
            .await
            .map_err(|err| AppError::internal(format!("no se pudieron leer las líneas: {err}")))?
            .try_collect::<Vec<Document>>()
            .await
            .map_err(|err| AppError::internal(format!("no se pudieron leer las líneas: {err}")))?
        {
            if let Ok(id) = document.get_str("_id") {
                line_ids.push(id.to_owned());
            }
        }
    }

    if existing_companies == 0 {
        for spec in DEMO {
            let company = companies
                .create(
                    CreateCompany {
                        name: spec.name.to_owned(),
                        domain: Some(spec.domain.to_owned()),
                        website: Some(format!("https://{}", spec.domain)),
                        industry: Some(spec.industry.to_owned()),
                        size: Some(spec.size.to_owned()),
                        country: Some("ES".to_owned()),
                        city: Some(spec.city.to_owned()),
                        relationship: Some(spec.relationship),
                        tags: Some(spec.tags.iter().map(|tag| (*tag).to_owned()).collect()),
                        source: Some(SOURCE.to_owned()),
                        owner_id: owner_id.map(str::to_owned),
                        ..CreateCompany::default()
                    },
                    actor,
                )
                .await?;
            created_companies += 1;
            company_by_domain.insert(spec.domain.to_owned(), company.id.clone());

            // Una línea principal por empresa, repartida en orden. Sin esto el
            // catálogo existiría pero ninguna ficha lo usaría.
            if !line_ids.is_empty() {
                let line = line_ids[created_companies % line_ids.len()].clone();
                companies
                    .update(
                        &company.id,
                        UpdateCompany {
                            business_line_ids: Some(vec![line.clone()]),
                            primary_business_line_id: Some(Some(line)),
                            ..UpdateCompany::default()
                        },
                        actor,
                    )
                    .await?;
            }

            for person in spec.contacts {
                let contact = contacts
                    .create(
                        CreateContact {
                            first_name: person.first_name.to_owned(),
                            last_name: person.last_name.to_owned(),
                            email: Some(person.email.to_owned()),
                            job_title: Some(person.job_title.to_owned()),
                            company_id: Some(company.id.clone()),
                            role_in_company: Some(person.role),
                            is_primary: Some(person.primary),
                            status: Some(person.status),
                            locale: Some("es".to_owned()),
                            source: Some(SOURCE.to_owned()),
                            owner_id: owner_id.map(str::to_owned),
                            ..CreateContact::default()
                        },
                        actor,
                    )
                    .await?;
                created_contacts += 1;
                if let Some(email) = &contact.email {
                    contact_by_email.insert(email.clone(), contact.id.clone());
                }
            }
        }
    } else {
        // Ya había empresas: se reutilizan para no duplicar dominios ni emails.
        for document in db
            .collection::<Document>("companies")
            .find(doc! { "source": SOURCE })
            .await
            .map_err(|err| AppError::internal(format!("no se pudieron leer las empresas: {err}")))?
            .try_collect::<Vec<Document>>()
            .await
            .map_err(|err| AppError::internal(format!("no se pudieron leer las empresas: {err}")))?
        {
            if let (Ok(id), Ok(domain)) = (document.get_str("_id"), document.get_str("domain")) {
                company_by_domain.insert(domain.to_owned(), id.to_owned());
            }
        }
        for document in db
            .collection::<Document>("contacts")
            .find(doc! { "source": SOURCE })
            .await
            .map_err(|err| AppError::internal(format!("no se pudieron leer los contactos: {err}")))?
            .try_collect::<Vec<Document>>()
            .await
            .map_err(|err| {
                AppError::internal(format!("no se pudieron leer los contactos: {err}"))
            })?
        {
            if let (Ok(id), Ok(email)) = (document.get_str("_id"), document.get_str("email")) {
                contact_by_email.insert(email.to_owned(), id.to_owned());
            }
        }
    }

    let mut created_activities = 0;

    if existing_activities == 0 {
        for spec in DEMO_ACTIVITIES {
            let Some(company_id) = company_by_domain.get(spec.domain) else {
                // La empresa no está (catálogo cambiado): la actividad se omite
                // en lugar de crearse huérfana.
                continue;
            };
            let contact_ids = spec
                .contact
                .and_then(|email| contact_by_email.get(email).cloned())
                .map(|id| vec![id]);

            let at = (Utc::now() + Duration::hours(spec.hours))
                .to_rfc3339_opts(SecondsFormat::Secs, true);

            let created = activities
                .create(
                    CreateActivity {
                        kind: spec.kind,
                        activity_type: spec.activity_type,
                        title: spec.title.to_owned(),
                        summary: spec.summary.map(str::to_owned),
                        outcome: spec.outcome,
                        occurred_at: (spec.kind == Kind::Interaction).then(|| at.clone()),
                        due_at: (spec.kind == Kind::Task).then(|| at.clone()),
                        status: None,
                        priority: Some(spec.priority),
                        company_id: Some(company_id.clone()),
                        contact_ids,
                        owner_id: owner_id.map(str::to_owned),
                        duration_min: spec.duration_min,
                        external_ids: Some(HashMap::from([(
                            SOURCE.to_owned(),
                            ACTIVITY_MARK.to_owned(),
                        )])),
                        ..CreateActivity::default()
                    },
                    actor,
                    ActorKind::User,
                )
                .await?;
            created_activities += 1;

            match spec.after {
                DemoAfter::Nothing => {}
                DemoAfter::Complete(outcome) => {
                    activities
                        .complete(
                            &created.id,
                            CompleteActivity {
                                outcome: Some(outcome.to_owned()),
                                next_action: None,
                            },
                            actor,
                            ActorKind::User,
                        )
                        .await?;
                }
                DemoAfter::Cancel(reason) => {
                    activities
                        .cancel(&created.id, reason, actor, ActorKind::User)
                        .await?;
                }
            }
        }
    }

    if created_companies == 0
        && created_contacts == 0
        && created_activities == 0
        && created_lines == 0
    {
        return Ok(DemoOutcome::Skipped {
            companies: existing_companies,
            contacts: existing_contacts,
            activities: existing_activities,
            lines: existing_lines,
        });
    }

    Ok(DemoOutcome::Created {
        companies: created_companies,
        contacts: created_contacts,
        activities: created_activities,
        lines: created_lines,
    })
}
