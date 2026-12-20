//! Rutas HTTP del agregado `contacts` (docs/API.md §Contactos).
//!
//! Esta capa **solo traduce**: convierte la query, el cuerpo y el `:id` en los
//! DTOs de [`super::dto`], llama a [`ContactService`] y serializa la respuesta.
//! Ninguna regla de negocio vive aquí (normalización de email, deduplicación,
//! validación de empresa y soft delete están en el servicio), porque las mismas
//! reglas las usan la importación y las herramientas MCP.
//!
//! Cuatro decisiones que no son obvias:
//!
//! 1. **Nunca se serializa [`Contact`]**. Su `_id` es `id` y sus fechas son
//!    `bson::DateTime`, que en JSON sale como Extended JSON (`{"$date":…}`).
//!    Todo lo que se responde pasa por [`ContactSummary`] (listas) o
//!    [`ContactDetail`] (ficha), que ya llevan ISO-8601.
//! 2. **Los rechazos de extractores también son [`AppError`]**. `Query<T>` y
//!    `Json<T>` fallan *antes* del handler y con un cuerpo de texto plano; se
//!    extraen como `Result<…, Rejection>` y se traducen al sobre uniforme
//!    (`{"code","status","message"}`) que documenta API.md §Convenciones, con
//!    `400 validation_failed`. Así un `?sortt=name` (typo) o un JSON roto nunca
//!    devuelven un 400 que el cliente no sepa interpretar.
//! 3. **La ficha incluye la empresa resumida** (`CompanySummary`), no el
//!    documento de la empresa: el cliente pinta la cabecera con un solo
//!    request y no recibe campos que no necesita.
//! 4. **`do_not_contact` todavía no bloquea nada duro**, porque lo único que
//!    «crea algo» sobre un contacto son las actividades y esas llegan en F4.
//!    [`ensure_contactable`] es la puerta ya escrita y testeada que F4 llamará
//!    desde `POST /api/activities`; mientras tanto, crear o editar un contacto
//!    deja un `warn` en el log si su estado es `do_not_contact`.

use std::collections::HashMap;

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mongodb::bson::DateTime;
use serde::Serialize;

use crate::auth::extractors::AuthUser;
use crate::domain::companies::repo::CompanyRepo;
use crate::domain::companies::timeline::{self, Scope, TimelineFilters, TimelineResponse};
use crate::domain::companies::{Company, CompanySummary};
use crate::error::AppError;
use crate::state::AppState;

use super::bad_request;
use super::dto::{ContactFilters, ContactSummary, CreateContact, UpdateContact};
use super::model::{Consent, Contact, ContactStatus};
use super::repo::Page;
use super::service::ContactService;

/// Monta el subrouter de contactos. `F3-06` lo cuelga de `/api/contacts`.
///
/// Dentro del subrouter las rutas van **sin** el prefijo (`/`, `/{id}`,
/// `/{id}/restore`, `/{id}/timeline`): el prefijo lo pone `Router::nest`, y un
/// `nest("/api/contacts", …)` sirve `GET /api/contacts` con la ruta `/`.
pub fn contacts_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_contacts).post(create_contact))
        .route(
            "/{id}",
            get(get_contact).patch(patch_contact).delete(delete_contact),
        )
        .route("/{id}/restore", post(restore_contact))
        .route("/{id}/timeline", get(contact_timeline))
}

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

/// Listado paginado de API.md §Convenciones (`items` / `next_cursor` / `total`).
///
/// [`Page`] es el tipo del repositorio y no es serializable por diseño (no
/// conoce JSON); esta es su forma de transporte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactListResponse {
    pub items: Vec<ContactSummary>,
    /// `null` cuando no quedan más filas.
    pub next_cursor: Option<String>,
    /// Total que cumple los filtros, ignorando el cursor.
    pub total: u64,
}

impl From<Page<ContactSummary>> for ContactListResponse {
    fn from(page: Page<ContactSummary>) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        }
    }
}

/// Consentimiento en su forma JSON: `at` como ISO-8601, no como
/// `bson::DateTime` (que serializa Extended JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsentView {
    pub marketing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

impl ConsentView {
    fn from_consent(consent: &Consent) -> Self {
        Self {
            marketing: consent.marketing,
            source: consent.source.clone(),
            at: consent.at.map(iso),
        }
    }
}

/// Ficha de `GET /api/contacts/:id`: el resumen de la lista (aplanado, mismo
/// nombre de campo) más lo que solo tiene sentido en el detalle, más la
/// empresa resumida.
///
/// `company` es `null` cuando el contacto es huérfano (MODELO_DATOS §2) o
/// cuando su empresa está archivada: la ficha no resucita empresas borradas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactDetail {
    #[serde(flatten)]
    pub contact: ContactSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emails_secondary: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linkedin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent: Option<ConsentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub external_ids: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<String>,
    pub company: Option<CompanySummary>,
}

impl ContactDetail {
    /// Proyecta el documento (y su empresa viva, si la hay) a la ficha.
    pub fn build(contact: &Contact, company: Option<&Company>) -> Self {
        Self {
            contact: ContactSummary::from_contact(contact),
            emails_secondary: contact.emails_secondary.clone(),
            linkedin: contact.linkedin.clone(),
            locale: contact.locale.clone(),
            consent: contact.consent.as_ref().map(ConsentView::from_consent),
            notes: contact.notes.clone(),
            source: contact.source.clone(),
            external_ids: contact.external_ids.clone(),
            created_by: contact.created_by.clone(),
            updated_by: contact.updated_by.clone(),
            company: company.map(CompanySummary::from_company),
        }
    }
}

// `GET /api/contacts/:id/timeline`.
//
// La forma es la misma que la timeline de empresas (`items`, `next_cursor`,
// `total`) porque la resuelve el mismo módulo
// `companies::timeline`: interacciones y acciones del contacto, ordenadas por
// fecha efectiva descendente y paginadas con el cursor del dominio de
// actividades. No queda ningún `pending`: si no hay filas es que el contacto no
// tiene actividad, no que falte una fase.

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/contacts` — filtros `q, company_id, status, role_in_company,
/// owner_id, include_archived, limit, cursor, sort`.
async fn list_contacts(
    State(state): State<AppState>,
    _user: AuthUser,
    params: Result<Query<ContactFilters>, QueryRejection>,
) -> Result<Json<ContactListResponse>, AppError> {
    let filters = query_or_validation(params)?;
    let page = service(&state).list_with_filters(filters).await?;
    Ok(Json(page.into()))
}

/// `POST /api/contacts` — `201` con la ficha del contacto creado (ya
/// normalizado: el cliente no tiene que volver a pedirlo para pintarlo).
async fn create_contact(
    State(state): State<AppState>,
    user: AuthUser,
    payload: Result<Json<CreateContact>, JsonRejection>,
) -> Result<(StatusCode, Json<ContactDetail>), AppError> {
    let input = body_or_validation(payload)?;
    let contact = service(&state).create(input, &user.id).await?;
    warn_if_do_not_contact(&contact, "created");
    let detail = detail_for(&state, &contact).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `GET /api/contacts/:id` — ficha con la empresa resumida si tiene
/// `company_id`.
async fn get_contact(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ContactDetail>, AppError> {
    let id = path_id(id)?;
    let contact = service(&state).get(&id).await?;
    Ok(Json(detail_for(&state, &contact).await?))
}

/// `PATCH /api/contacts/:id` — parcial; un campo desconocido es `400` (nunca se
/// ignora en silencio) y un cuerpo sin campos también.
async fn patch_contact(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdateContact>, JsonRejection>,
) -> Result<Json<ContactDetail>, AppError> {
    let id = path_id(id)?;
    let patch = body_or_validation(payload)?;
    let contact = service(&state).update(&id, patch, &user.id).await?;
    warn_if_do_not_contact(&contact, "updated");
    Ok(Json(detail_for(&state, &contact).await?))
}

/// `DELETE /api/contacts/:id` — soft delete. Devuelve la ficha ya archivada
/// (`deleted_at` con fecha) para que el cliente pueda deshacer sin adivinar.
async fn delete_contact(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ContactDetail>, AppError> {
    let id = path_id(id)?;
    let contact = service(&state).archive(&id, &user.id).await?;
    Ok(Json(detail_for(&state, &contact).await?))
}

/// `POST /api/contacts/:id/restore` — restaura un archivado. `404` si ya estaba
/// activo y `409` si otro contacto tomó su email mientras estaba archivado (el
/// mensaje lleva el id del que lo tiene).
async fn restore_contact(
    State(state): State<AppState>,
    user: AuthUser,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<ContactDetail>, AppError> {
    let id = path_id(id)?;
    let contact = service(&state).restore(&id, &user.id).await?;
    Ok(Json(detail_for(&state, &contact).await?))
}

/// `GET /api/contacts/:id/timeline` — `404` si el contacto no existe (o está
/// archivado); si existe, sus actividades por fecha efectiva descendente.
async fn contact_timeline(
    State(state): State<AppState>,
    _user: AuthUser,
    id: Result<Path<String>, PathRejection>,
    query: Result<Query<TimelineFilters>, QueryRejection>,
) -> Result<Json<TimelineResponse>, AppError> {
    let id = path_id(id)?;
    let (limit, cursor) = query_or_validation(query)?.into_query()?;

    // Existe y no está archivado: el timeline hereda la visibilidad del detalle.
    service(&state).get(&id).await?;

    let response =
        timeline::response(&state.db, &Scope::Contact(id), limit, cursor.as_ref()).await?;

    Ok(Json(response))
}

// ---------------------------------------------------------------------------
// `do_not_contact`
// ---------------------------------------------------------------------------

/// `true` si el contacto pidió que no se le contacte (MODELO_DATOS §2).
pub fn is_do_not_contact(contact: &Contact) -> bool {
    contact.status == ContactStatus::DoNotContact
}

/// Puerta que debe pasar **cualquier acción nueva** sobre un contacto
/// (llamada, email, reunión, tarea): `403 do_not_contact`, el código que fija
/// API.md §Convenciones.
///
/// Está aquí, y no en el servicio, por dos motivos: (a) es una regla de
/// *intención de contacto*, no del documento, y (b) quien la usa —hoy nadie,
/// en F4 `POST /api/activities` y el MCP— ya tiene el [`Contact`] cargado para
/// validar `contact_ids`, así que no cuesta una consulta extra.
///
/// Lo que **no** hace: impedir crear o editar el contacto. Importar una lista
/// de bajas o corregir un teléfono es legítimo; lo que se prohíbe es iniciar
/// una interacción nueva.
///
/// ```ignore
/// // F4 — POST /api/activities
/// for id in &input.contact_ids {
///     let contact = contacts.get(id).await?;
///     routes::ensure_contactable(&contact)?;   // 403 do_not_contact
/// }
/// ```
pub fn ensure_contactable(contact: &Contact) -> Result<(), AppError> {
    if !is_do_not_contact(contact) {
        return Ok(());
    }

    Err(AppError::new(
        "do_not_contact",
        StatusCode::FORBIDDEN,
        format!(
            "el contacto «{}» ({}) está en do_not_contact: no se puede iniciar una acción nueva",
            contact.full_name, contact.id
        ),
    ))
}

/// Aviso blando mientras la puerta dura no tiene llamadores: deja rastro en el
/// log de que el contacto no quiere ser contactado. F4 lo sustituye por el
/// `403` real de [`ensure_contactable`].
fn warn_if_do_not_contact(contact: &Contact, action: &str) {
    if is_do_not_contact(contact) {
        tracing::warn!(
            contact_id = %contact.id,
            action,
            "contacto en do_not_contact: cualquier acción nueva sobre él se rechazará con 403 \
             do_not_contact en cuanto existan las actividades (F4)"
        );
    }
}

// ---------------------------------------------------------------------------
// Traducción de errores y ayudantes
// ---------------------------------------------------------------------------

/// Servicio sobre la base del estado (los repositorios son *handles*, no
/// conexiones: construirlos por request es gratis).
fn service(state: &AppState) -> ContactService {
    ContactService::from_db(&state.db)
}

/// Ficha del contacto, cargando su empresa si `company_id` apunta a una viva.
async fn detail_for(state: &AppState, contact: &Contact) -> Result<ContactDetail, AppError> {
    let company = match contact.company_id.as_deref() {
        Some(id) => CompanyRepo::new(&state.db).get(id).await?,
        None => None,
    };

    Ok(ContactDetail::build(contact, company.as_ref()))
}

/// `Query<T>` rechazado (typo en un filtro, `limit=abc`, …) → `400` con el
/// sobre uniforme. Sin esto, axum responde `400 text/plain` y el cliente no
/// puede leer `code`.
fn query_or_validation<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, AppError> {
    query.map(|Query(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("parámetros de consulta inválidos: {rejection}"),
        )
    })
}

/// Cuerpo JSON inválido o con campos desconocidos → `400 validation_failed`.
fn body_or_validation<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("cuerpo de la petición inválido: {rejection}"),
        )
    })
}

/// `Path<String>` → `400 validation_failed` (un `:id` con bytes no UTF-8 puede
/// rechazarse antes del handler; el 400 va con el mismo sobre).
fn path_id(id: Result<Path<String>, PathRejection>) -> Result<String, AppError> {
    id.map(|Path(value)| value).map_err(|rejection| {
        bad_request(
            "validation_failed",
            format!("identificador inválido: {rejection}"),
        )
    })
}

/// `bson::DateTime` → ISO-8601 UTC, igual que en [`super::dto`].
fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::companies::model::Relationship;

    fn contact(status: ContactStatus) -> Contact {
        Contact {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            first_name: "Marta".to_owned(),
            last_name: "Ruiz".to_owned(),
            full_name: "Marta Ruiz".to_owned(),
            email: Some("marta.ruiz@acme.es".to_owned()),
            email_raw: Some("Marta.Ruiz@Acme.es".to_owned()),
            emails_secondary: vec!["m.ruiz@acme.es".to_owned()],
            phone: None,
            mobile: None,
            job_title: Some("Directora de Operaciones".to_owned()),
            company_id: Some("company-1".to_owned()),
            role_in_company: None,
            is_primary: true,
            linkedin: None,
            locale: Some("es".to_owned()),
            status,
            consent: Some(Consent {
                marketing: true,
                source: Some("mailchimp".to_owned()),
                at: Some(DateTime::from_millis(1_700_000_000_000)),
            }),
            tags: Vec::new(),
            notes: Some("Prefiere llamadas por la mañana.".to_owned()),
            source: Some("manual".to_owned()),
            external_ids: HashMap::from([("twenty".to_owned(), "person-xyz".to_owned())]),
            owner_id: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        }
    }

    fn company() -> Company {
        Company {
            id: "company-1".to_owned(),
            name: "Acme Iberia SL".to_owned(),
            legal_name: None,
            domain: Some("acme.es".to_owned()),
            website: None,
            industry: None,
            size: None,
            country: Some("ES".to_owned()),
            city: Some("Valencia".to_owned()),
            address: None,
            postal_code: None,
            phone: None,
            relationship: Relationship::Prospect,
            business_line_ids: Vec::new(),
            primary_business_line_id: None,
            owner_id: None,
            source: None,
            tags: Vec::new(),
            notes: None,
            external_ids: HashMap::new(),
            merged_into: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn detail_flattens_the_summary_and_carries_iso_dates_and_the_company() {
        let company = company();
        let detail = ContactDetail::build(&contact(ContactStatus::Active), Some(&company));

        let json = serde_json::to_value(&detail).expect("la ficha debe serializar");
        // Campos del resumen, aplanados al mismo nivel.
        assert_eq!(json["id"], "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10");
        assert_eq!(json["full_name"], "Marta Ruiz");
        assert_eq!(json["status"], "active");
        assert_eq!(json["updated_at"], "2023-11-14T22:13:20Z");
        assert_eq!(json["email"], "marta.ruiz@acme.es");
        assert_eq!(json["email_raw"], "Marta.Ruiz@Acme.es");
        // Campos propios del detalle.
        assert_eq!(json["emails_secondary"][0], "m.ruiz@acme.es");
        assert_eq!(json["consent"]["marketing"], true);
        assert_eq!(json["consent"]["at"], "2023-11-14T22:13:20Z");
        assert_eq!(json["external_ids"]["twenty"], "person-xyz");
        // La empresa va resumida, no como documento.
        assert_eq!(json["company"]["id"], "company-1");
        assert_eq!(json["company"]["name"], "Acme Iberia SL");
        assert!(json["company"].get("notes").is_none());
        // Sin fechas de BSON: nada de Extended JSON.
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn detail_without_company_serializes_the_field_as_null() {
        let orphan = Contact {
            company_id: None,
            ..contact(ContactStatus::Active)
        };
        let json =
            serde_json::to_value(ContactDetail::build(&orphan, None)).expect("ficha huérfana");
        assert!(json["company"].is_null());
        assert!(json.get("company_id").is_none());
    }

    #[test]
    fn list_response_keeps_the_documented_envelope() {
        let page = Page {
            items: vec![ContactSummary::from_contact(&contact(
                ContactStatus::Active,
            ))],
            next_cursor: Some("cursor".to_owned()),
            total: 7,
        };
        let json = serde_json::to_value(ContactListResponse::from(page)).expect("listado");
        assert_eq!(json["total"], 7);
        assert_eq!(json["next_cursor"], "cursor");
        assert_eq!(json["items"][0]["full_name"], "Marta Ruiz");
    }

    #[test]
    fn ensure_contactable_rejects_do_not_contact_with_403_and_lets_the_rest_pass() {
        assert!(ensure_contactable(&contact(ContactStatus::Active)).is_ok());
        assert!(ensure_contactable(&contact(ContactStatus::Left)).is_ok());

        let blocked = contact(ContactStatus::DoNotContact);
        let error = ensure_contactable(&blocked).expect_err("do_not_contact debe bloquear");
        assert_eq!(error.code, "do_not_contact");
        assert_eq!(error.status, 403);
        assert!(error.message.contains(&blocked.id));
        assert!(error.message.contains(&blocked.full_name));
    }
}
