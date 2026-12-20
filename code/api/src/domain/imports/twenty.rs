//! Cliente de la API REST de Twenty (docs/IMPORTACION.md §4).
//!
//! Solo se consume por HTTP: Twenty es AGPL-3.0 y aquí no se copia ni se enlaza
//! su código, únicamente se leen sus endpoints.
//!
//! Detalles que ya costaron tiempo y están encapsulados aquí:
//!
//! - La respuesta viene envuelta **por nombre de objeto**: `{"data":{"companies":[…]}}`,
//!   no `{"data":[…]}`.
//! - La paginación es por cursor (`starting_after`), con lotes de 60 y
//!   `pageInfo.hasNextPage`/`endCursor`.
//! - Los importes llegan en **micros** (`amountMicros`): quien los use debe
//!   dividir por 1 000 000. Se hace aquí, una sola vez, para que nadie más
//!   tenga que acordarse.
//! - `limit` es el tamaño de página, no un tope de filas: el tope lo aplica el
//!   servicio que llama.

use std::time::Duration;

use serde::Deserialize;

use crate::error::AppError;

/// Tamaño de página máximo que admite Twenty v2 (200, no 60).
pub const PAGE_SIZE: u32 = 200;

/// Tope de seguridad: 200 páginas × 200 = 40 000 filas por entidad.
const MAX_PAGES: usize = 200;

/// Cliente autenticado contra una instancia de Twenty.
#[derive(Clone)]
pub struct TwentyClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for TwentyClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwentyClient")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl TwentyClient {
    /// Construye el cliente. El token nunca aparece en errores ni en `Debug`.
    pub fn new(base_url: &str, token: &str) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("crm-importer/0.1")
            .build()
            .map_err(|err| AppError::internal(format!("cliente HTTP no disponible: {err}")))?;

        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http,
        })
    }

    /// Host del origen, para guardarlo en el job sin el token.
    pub fn host(&self) -> String {
        Self::host_of(&self.base_url)
    }

    /// Host de una URL base (`https://crm.example.com/x` → `crm.example.com`).
    ///
    /// Público para que el estado pueda publicar el origen sin construir un
    /// cliente HTTP ni tocar la credencial.
    pub fn host_of(base_url: &str) -> String {
        base_url
            .split("://")
            .last()
            .unwrap_or(base_url)
            .split('/')
            .next()
            .unwrap_or(base_url)
            .to_owned()
    }

    /// Comprueba credenciales y conectividad pidiendo una fila.
    pub async fn probe(&self) -> Result<(), AppError> {
        let url = format!("{}/rest/companies?limit=1", self.base_url);
        let response = self.get(&url).await?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        Err(status_error(status, &self.host()))
    }

    /// Empresas, paginando hasta `limit` filas (`None` = todas).
    pub async fn companies(&self, limit: Option<u32>) -> Result<Vec<TwentyCompany>, AppError> {
        let rows = self
            .paginate::<CompaniesData, TwentyCompany>("companies", limit, |data| data.companies)
            .await?;
        Ok(rows)
    }

    /// Personas, paginando hasta `limit` filas.
    pub async fn people(&self, limit: Option<u32>) -> Result<Vec<TwentyPerson>, AppError> {
        let rows = self
            .paginate::<PeopleData, TwentyPerson>("people", limit, |data| data.people)
            .await?;
        Ok(rows)
    }

    /// Oportunidades, paginando hasta `limit` filas.
    pub async fn opportunities(
        &self,
        limit: Option<u32>,
    ) -> Result<Vec<TwentyOpportunity>, AppError> {
        let rows = self
            .paginate::<OpportunitiesData, TwentyOpportunity>("opportunities", limit, |data| {
                data.opportunities
            })
            .await?;
        Ok(rows)
    }

    /// Tareas, paginando hasta `limit` filas.
    pub async fn tasks(&self, limit: Option<u32>) -> Result<Vec<TwentyTask>, AppError> {
        self.paginate::<TasksData, TwentyTask>("tasks", limit, |data| data.tasks)
            .await
    }

    /// Notas, paginando hasta `limit` filas.
    pub async fn notes(&self, limit: Option<u32>) -> Result<Vec<TwentyNote>, AppError> {
        self.paginate::<NotesData, TwentyNote>("notes", limit, |data| data.notes)
            .await
    }

    /// Actividades de timeline (histórico), paginando hasta `limit` filas.
    pub async fn timeline_activities(
        &self,
        limit: Option<u32>,
    ) -> Result<Vec<TwentyTimelineActivity>, AppError> {
        self.paginate::<TimelineData, TwentyTimelineActivity>("timelineActivities", limit, |data| {
            data.timeline_activities
        })
        .await
    }

    /// Vínculos tarea → empresa/persona/oportunidad (`taskTargets`).
    ///
    /// Es una tabla de relación aparte: `tasks` no trae la empresa, así que sin
    /// esto no hay forma de resolver `activities.company_id` sin adivinar.
    pub async fn task_targets(&self) -> Result<Vec<TwentyTaskTarget>, AppError> {
        self.paginate::<TaskTargetsData, TwentyTaskTarget>("taskTargets", None, |data| {
            data.task_targets
        })
        .await
    }

    /// Vínculos nota → empresa/persona/oportunidad (`noteTargets`).
    pub async fn note_targets(&self) -> Result<Vec<TwentyNoteTarget>, AppError> {
        self.paginate::<NoteTargetsData, TwentyNoteTarget>("noteTargets", None, |data| {
            data.note_targets
        })
        .await
    }

    /// Bucle de paginación compartido por todas las entidades.
    ///
    /// Twenty devuelve `totalCount` con el total que casa con la consulta. Se
    /// usa como **verificación de completitud**: si lo leído no coincide con lo
    /// esperado (`totalCount`, recortado por `limit`), se devuelve un error
    /// explícito en vez de un import silenciosamente truncado.
    async fn paginate<D, T>(
        &self,
        object: &str,
        limit: Option<u32>,
        pick: impl Fn(D) -> Vec<T>,
    ) -> Result<Vec<T>, AppError>
    where
        D: for<'de> Deserialize<'de>,
    {
        let mut out: Vec<T> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut total_count: Option<u64> = None;

        for _ in 0..MAX_PAGES {
            let take = limit.unwrap_or(u32::MAX);
            if out.len() as u32 >= take {
                break;
            }
            let page_size = PAGE_SIZE.min(take - out.len() as u32).max(1);
            let mut url = format!(
                "{}/rest/{}?limit={page_size}&order_by=createdAt",
                self.base_url, object
            );
            if let Some(cursor) = cursor.as_deref() {
                url.push_str("&starting_after=");
                url.push_str(&urlencode(cursor));
            }

            let response = self.get(&url).await?;
            let status = response.status();
            if !status.is_success() {
                return Err(status_error(status, &self.host()));
            }

            let envelope: Envelope<D> = response.json().await.map_err(|err| {
                AppError::internal(format!(
                    "respuesta de Twenty ilegible en /rest/{object}: {err}"
                ))
            })?;

            if total_count.is_none() {
                total_count = envelope.total_count;
            }

            let rows = pick(envelope.data);
            let count = rows.len();
            for row in rows {
                if out.len() as u32 >= take {
                    break;
                }
                out.push(row);
            }

            let has_next = envelope
                .page_info
                .as_ref()
                .map(|info| info.has_next_page)
                .unwrap_or(false);
            cursor = envelope.page_info.and_then(|info| info.end_cursor);

            if !has_next || count == 0 || cursor.is_none() {
                break;
            }
        }

        // Completitud: totalCount manda. Sin él no se puede comprobar y se
        // acepta lo leído (instancias antiguas que no lo devolvían).
        if let Some(total) = total_count {
            let expected = limit.map_or(total, |limit| total.min(u64::from(limit)));
            if out.len() as u64 != expected {
                return Err(AppError::service(format!(
                    "lectura incompleta de /rest/{object}: {} de {expected} filas (totalCount={total}). \
                     Se aborta para no importar un subconjunto silencioso.",
                    out.len()
                )));
            }
        }

        Ok(out)
    }

    /// GET autenticado con un reintento ante `429` respetando `Retry-After`.
    async fn get(&self, url: &str) -> Result<reqwest::Response, AppError> {
        let mut attempt = 0u8;
        loop {
            attempt += 1;
            let response = self
                .http
                .get(url)
                .bearer_auth(&self.token)
                .header("Accept", "application/json")
                .send()
                .await
                .map_err(|err| {
                    AppError::service(format!(
                        "no se pudo contactar con Twenty ({}): {err}",
                        self.host()
                    ))
                })?;

            if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(2)
                    .min(30);
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            return Ok(response);
        }
    }
}

fn status_error(status: reqwest::StatusCode, host: &str) -> AppError {
    match status.as_u16() {
        401 | 403 => AppError::new(
            "unauthorized",
            axum::http::StatusCode::UNAUTHORIZED,
            format!(
                "Twenty rechazó la credencial en {host} ({status}). Revisa \
                 CRM_TWENTY_API_KEY o el API key del panel de Twenty."
            ),
        ),
        404 => AppError::new(
            "invalid_config",
            axum::http::StatusCode::BAD_REQUEST,
            format!(
                "Twenty respondió 404 en {host}: la URL base debe ser el host del \
                 workspace (por ejemplo http://localhost:9999)."
            ),
        ),
        _ => AppError::service(format!("Twenty respondió {status} en {host}")),
    }
}

/// Codificación mínima para el cursor base64 que devuelve Twenty.
fn urlencode(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => ch.to_string(),
            other => {
                let mut buffer = [0u8; 4];
                other
                    .encode_utf8(&mut buffer)
                    .bytes()
                    .map(|byte| format!("%{byte:02X}"))
                    .collect()
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Formas de la API REST de Twenty (solo los campos que usamos)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Envelope<D> {
    data: D,
    /// Total de filas que casan con la consulta (verificación de completitud).
    #[serde(default, rename = "totalCount")]
    total_count: Option<u64>,
    #[serde(default, rename = "pageInfo")]
    page_info: Option<PageInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    #[serde(default)]
    end_cursor: Option<String>,
    #[serde(default)]
    has_next_page: bool,
}

#[derive(Debug, Deserialize)]
struct CompaniesData {
    #[serde(default)]
    companies: Vec<TwentyCompany>,
}

#[derive(Debug, Deserialize)]
struct PeopleData {
    #[serde(default)]
    people: Vec<TwentyPerson>,
}

#[derive(Debug, Deserialize)]
struct OpportunitiesData {
    #[serde(default)]
    opportunities: Vec<TwentyOpportunity>,
}

#[derive(Debug, Deserialize)]
struct TasksData {
    #[serde(default)]
    tasks: Vec<TwentyTask>,
}

#[derive(Debug, Deserialize)]
struct NotesData {
    #[serde(default)]
    notes: Vec<TwentyNote>,
}

#[derive(Debug, Deserialize)]
struct TimelineData {
    #[serde(default, rename = "timelineActivities")]
    timeline_activities: Vec<TwentyTimelineActivity>,
}

#[derive(Debug, Deserialize)]
struct TaskTargetsData {
    #[serde(default, rename = "taskTargets")]
    task_targets: Vec<TwentyTaskTarget>,
}

#[derive(Debug, Deserialize)]
struct NoteTargetsData {
    #[serde(default, rename = "noteTargets")]
    note_targets: Vec<TwentyNoteTarget>,
}

/// Enlace compuesto de Twenty (`domainName`, `linkedinLink`…).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    #[serde(default)]
    pub primary_link_url: Option<String>,
    #[serde(default)]
    pub primary_link_label: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    #[serde(default)]
    pub address_street1: Option<String>,
    #[serde(default)]
    pub address_city: Option<String>,
    #[serde(default)]
    pub address_postcode: Option<String>,
    #[serde(default)]
    pub address_country: Option<String>,
}

/// Importe en micros: la unidad que **obliga** a dividir por 1 000 000.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Money {
    #[serde(default)]
    pub amount_micros: Option<serde_json::Value>,
    #[serde(default)]
    pub currency_code: Option<String>,
}

impl Money {
    /// Importe decimal listo para `deals.value` (micros ÷ 1 000 000).
    pub fn amount(&self) -> Option<String> {
        let micros = self.amount_micros.as_ref()?;
        let micros = match micros {
            serde_json::Value::Number(number) => number.as_i64()?,
            serde_json::Value::String(raw) => raw.trim().parse::<i64>().ok()?,
            _ => return None,
        };
        Some(micros_to_decimal(micros))
    }

    /// Moneda ISO-4217, si Twenty la trae.
    pub fn currency(&self) -> Option<String> {
        self.currency_code
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_owned)
    }
}

/// `12345678` micros → `"12.34"`. Sin coma flotante: se parte el entero.
pub fn micros_to_decimal(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let abs = micros.unsigned_abs();
    let units = abs / 1_000_000;
    let cents = (abs % 1_000_000) / 10_000;
    format!("{sign}{units}.{cents:02}")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyCompany {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub domain_name: Option<Link>,
    #[serde(default)]
    pub address: Option<Address>,
    #[serde(default)]
    pub annual_revenue: Option<Money>,
    #[serde(default)]
    pub linkedin_link: Option<Link>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonName {
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Emails {
    #[serde(default)]
    pub primary_email: Option<String>,
    #[serde(default)]
    pub additional_emails: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phones {
    #[serde(default)]
    pub primary_phone_number: Option<String>,
    #[serde(default)]
    pub primary_phone_calling_code: Option<String>,
    #[serde(default)]
    pub primary_phone_country_code: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyPerson {
    pub id: String,
    #[serde(default)]
    pub name: Option<PersonName>,
    #[serde(default)]
    pub emails: Option<Emails>,
    #[serde(default)]
    pub phones: Option<Phones>,
    #[serde(default)]
    pub job_title: Option<String>,
    #[serde(default)]
    pub company_id: Option<String>,
    #[serde(default)]
    pub linkedin_link: Option<Link>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyOpportunity {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub amount: Option<Money>,
    #[serde(default)]
    pub close_date: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub company_id: Option<String>,
    #[serde(default)]
    pub point_of_contact_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// Cuerpo enriquecido de Twenty (`bodyV2`): el markdown es el texto legible.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyV2 {
    #[serde(default)]
    pub markdown: Option<String>,
    #[serde(default)]
    pub blocknote: Option<String>,
}

/// Tarea de Twenty (`tasks`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyTask {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body_v2: Option<BodyV2>,
    /// `TODO` o `DONE` en v2.38.1; otro valor no se adivina.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub due_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// Nota de Twenty (`notes`): contexto, no una interacción con el cliente.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyNote {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body_v2: Option<BodyV2>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// Instantánea del tipo de evento de timeline dentro de la fila.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSnapshot {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
}

/// Actividad de timeline de Twenty (`timelineActivities`), ya histórica.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyTimelineActivity {
    pub id: String,
    /// Cuándo ocurrió el evento; es la fecha que debe viajar a `occurred_at`.
    #[serde(default)]
    pub happens_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub timeline_activity_type_snapshot: Option<TimelineSnapshot>,
    #[serde(default)]
    pub linked_record_cached_name: Option<String>,
    #[serde(default)]
    pub target_company_id: Option<String>,
    #[serde(default)]
    pub target_person_id: Option<String>,
    #[serde(default)]
    pub target_opportunity_id: Option<String>,
    #[serde(default)]
    pub target_task_id: Option<String>,
    #[serde(default)]
    pub target_note_id: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// Vínculo tarea → registro (`taskTargets`). `tasks` no trae la empresa.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyTaskTarget {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub target_company_id: Option<String>,
    #[serde(default)]
    pub target_person_id: Option<String>,
    #[serde(default)]
    pub target_opportunity_id: Option<String>,
}

/// Vínculo nota → registro (`noteTargets`), misma forma que el de tareas.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwentyNoteTarget {
    #[serde(default)]
    pub note_id: Option<String>,
    #[serde(default)]
    pub target_company_id: Option<String>,
    #[serde(default)]
    pub target_person_id: Option<String>,
    #[serde(default)]
    pub target_opportunity_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn micros_are_divided_by_a_million() {
        assert_eq!(micros_to_decimal(14_500_000_000), "14500.00");
        assert_eq!(micros_to_decimal(1_234_567), "1.23");
        assert_eq!(micros_to_decimal(0), "0.00");
        assert_eq!(micros_to_decimal(-2_500_000), "-2.50");
        assert_eq!(micros_to_decimal(999_999), "0.99");
    }

    #[test]
    fn the_rest_envelope_is_keyed_by_object_name() {
        let raw = r#"{
            "data": {"companies": [{"id": "c1", "name": "Acme",
              "domainName": {"primaryLinkUrl": "acme.es"},
              "address": {"addressCity": "Valencia", "addressCountry": "ES"}}]},
            "totalCount": 1,
            "pageInfo": {"endCursor": "abc", "hasNextPage": false}
        }"#;
        let envelope: Envelope<CompaniesData> = serde_json::from_str(raw).expect("json");
        assert_eq!(envelope.data.companies.len(), 1);
        assert_eq!(envelope.data.companies[0].name.as_deref(), Some("Acme"));
        assert!(!envelope.page_info.expect("page info").has_next_page);
    }

    #[test]
    fn money_reads_micros_from_number_or_string() {
        let from_number: Money = serde_json::from_str(r#"{"amountMicros": 1500000}"#).unwrap();
        assert_eq!(from_number.amount().as_deref(), Some("1.50"));

        let from_string: Money =
            serde_json::from_str(r#"{"amountMicros": "2500000", "currencyCode": "EUR"}"#).unwrap();
        assert_eq!(from_string.amount().as_deref(), Some("2.50"));
        assert_eq!(from_string.currency().as_deref(), Some("EUR"));

        let empty: Money = serde_json::from_str(r#"{"amountMicros": null}"#).unwrap();
        assert!(empty.amount().is_none());
    }

    #[test]
    fn the_host_never_contains_the_tag() {
        let client = TwentyClient::new("http://localhost:9999/", "secret-token").expect("client");
        assert_eq!(client.host(), "localhost:9999");
        assert!(!format!("{client:?}").contains("secret-token"));
    }

    #[test]
    fn cursors_are_percent_encoded() {
        assert_eq!(urlencode("abc-123_."), "abc-123_.");
        assert_eq!(urlencode("a+b/c="), "a%2Bb%2Fc%3D");
    }
}
