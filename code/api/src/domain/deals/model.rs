//! Documento `deals` de MODELO_DATOS §4 y los `events` que genera (§9).
//!
//! Los nombres de campo son los de Mongo y los de la API (`_id`, `snake_case`),
//! así que el mismo struct sirve para el driver y para el sobre JSON. Las fechas
//! son `bson::DateTime` (UTC) y se convierten a ISO-8601 en [`super::dto`];
//! `value` es `Decimal128` para no perder céntimos y se expone como string
//! decimal. `expected_close_date` es una fecha sin hora (`YYYY-MM-DD`): guardarla
//! como texto ISO la hace comparable y evita inventar una zona horaria.
//!
//! `events` es append-only y se escribe desde [`super::service`] con
//! `entity_type="deal"`; el tipo [`Event`] se reutiliza del dominio `activities`
//! para que la auditoría tenga una sola forma en toda la aplicación.

use std::collections::HashMap;

use mongodb::bson::{DateTime, Decimal128};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;

/// Colección que guarda las oportunidades.
pub const COLLECTION: &str = "deals";

/// Valor de `entity_type` con el que los deals firman sus eventos (§9).
pub const ENTITY_TYPE: &str = "deal";

/// Moneda por defecto cuando el cliente no la envía (PRD D4).
pub const DEFAULT_CURRENCY: &str = "EUR";

/// Etapa del embudo (MODELO_DATOS §4, PRD D3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Recién creada, sin contacto todavía.
    #[default]
    New,
    /// Ya se ha contactado con la empresa.
    Contacted,
    /// Necesidad y encaje confirmados.
    Qualified,
    /// Propuesta enviada.
    Proposal,
    /// Ganada; cierra la oportunidad.
    Won,
    /// Perdida; exige `lost_reason` y cierra la oportunidad.
    Lost,
}

impl Stage {
    /// Todos los valores válidos, en el orden en que se pintan las columnas.
    pub const ALL: [Self; 6] = [
        Self::New,
        Self::Contacted,
        Self::Qualified,
        Self::Proposal,
        Self::Won,
        Self::Lost,
    ];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Contacted => "contacted",
            Self::Qualified => "qualified",
            Self::Proposal => "proposal",
            Self::Won => "won",
            Self::Lost => "lost",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        Self::ALL.map(Self::as_str).join(", ")
    }

    /// Convierte un valor recibido por la API (trim + minúsculas).
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "stage inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }

    /// Probabilidad sugerida por etapa (MODELO_DATOS §4).
    ///
    /// Es una sugerencia: el cliente puede enviar otra y se respeta. En los
    /// cambios de etapa se adopta la de la etapa nueva solo si el cuerpo no
    /// trae `probability`, para que el arrastre del tablero no deje un `won` al
    /// 40 %.
    pub const fn probability(self) -> i32 {
        match self {
            Self::New => 20,
            Self::Contacted => 40,
            Self::Qualified => 60,
            Self::Proposal => 80,
            Self::Won => 100,
            Self::Lost => 0,
        }
    }

    /// `true` para `won` y `lost`: son las etapas que cierran la oportunidad.
    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Won | Self::Lost)
    }
}

impl std::fmt::Display for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Oportunidad tal y como vive en `deals` (MODELO_DATOS §4).
///
/// `#[serde(default)]` en los opcionales permite leer documentos importados a
/// los que les falta un campo sin fallar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deal {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Título corto; es lo que se ve en el tablero.
    pub title: String,
    /// Empresa a la que pertenece la oportunidad.
    pub company_id: String,
    /// Línea de negocio; agrupa el pipeline (PRD D7).
    pub business_line_id: String,
    /// Etapa; un documento antiguo sin el campo es `new`.
    #[serde(default)]
    pub stage: Stage,
    /// Importe en `Decimal128`; `None` cuando aún no hay cifra (PRD D4).
    #[serde(default)]
    pub value: Option<Decimal128>,
    /// Código ISO-4217 en mayúsculas.
    #[serde(default = "default_currency")]
    pub currency: String,
    /// 0–100; se sugiere por etapa y se puede editar (PRD D5).
    #[serde(default)]
    pub probability: i32,
    /// Fecha objetivo de cierre, `YYYY-MM-DD` (sin hora ni zona).
    #[serde(default)]
    pub expected_close_date: Option<String>,
    /// Responsable comercial.
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Persona de contacto principal.
    #[serde(default)]
    pub primary_contact_id: Option<String>,
    /// Origen (`referral`, `web`, `feria`...).
    #[serde(default)]
    pub source: Option<String>,
    /// Identificadores en sistemas externos (`twenty`, `hubspot`, ...).
    ///
    /// Es la clave de deduplicación de la importación: un deal importado de
    /// Twenty guarda `twenty -> id de la oportunidad` y una segunda pasada lo
    /// matchea en vez de duplicarlo. Un deal creado a mano lo deja vacío.
    #[serde(default)]
    pub external_ids: HashMap<String, String>,
    /// Motivo obligatorio en `lost`.
    #[serde(default)]
    pub lost_reason: Option<String>,
    /// Se fija al entrar en `won`/`lost` y se limpia al reabrir.
    #[serde(default)]
    pub closed_at: Option<DateTime>,
    /// Notas libres.
    #[serde(default)]
    pub notes: Option<String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// `None` mientras la oportunidad está viva.
    #[serde(default)]
    pub deleted_at: Option<DateTime>,
    /// Autoría: quién la creó.
    #[serde(default)]
    pub created_by: Option<String>,
    /// Autoría: quién hizo el último cambio.
    #[serde(default)]
    pub updated_by: Option<String>,
}

impl Deal {
    /// `true` si está archivada (soft delete).
    pub fn is_archived(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// `true` si la etapa cierra la oportunidad.
    pub fn is_closed(&self) -> bool {
        self.stage.is_closed()
    }
}

/// Nombres canónicos de `events.action` que escribe este dominio (§9).
pub mod actions {
    /// Alta de la oportunidad.
    pub const CREATED: &str = "created";
    /// Cambio de campos sin mover la etapa.
    pub const UPDATED: &str = "updated";
    /// Movimiento de etapa, incluido el cierre `won`/`lost`.
    pub const STAGE_CHANGED: &str = "stage_changed";
}

/// Moneda por defecto de un documento antiguo sin `currency`.
fn default_currency() -> String {
    DEFAULT_CURRENCY.to_owned()
}

/// UUIDv7 generado en la aplicación (ordenable por tiempo).
pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc};

    use super::*;

    #[test]
    fn stages_map_to_their_document_values_and_suggested_probability() {
        assert_eq!(Stage::default(), Stage::New);
        assert_eq!(
            Stage::ALL.map(Stage::as_str),
            ["new", "contacted", "qualified", "proposal", "won", "lost"]
        );
        assert_eq!(Stage::ALL.map(Stage::probability), [20, 40, 60, 80, 100, 0]);
        assert!(Stage::Won.is_closed());
        assert!(Stage::Lost.is_closed());
        assert!(!Stage::New.is_closed());
        assert_eq!(
            Stage::parse(" Qualified ").expect("válida"),
            Stage::Qualified
        );
        assert_eq!(
            Stage::parse("closed").expect_err("inválida").code,
            "validation_failed"
        );
        assert!(Stage::allowed().contains("proposal"));
    }

    #[test]
    fn a_minimal_document_deserializes_as_new_with_euros_and_no_value() {
        let document = doc! {
            "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
            "title": "Implantación rutas",
            "company_id": "0193-company",
            "business_line_id": "0193-line",
            "created_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
            "updated_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
        };

        let deal: Deal = mongodb::bson::from_document(document).expect("documento mínimo válido");
        assert_eq!(deal.stage, Stage::New);
        assert_eq!(deal.currency, DEFAULT_CURRENCY);
        assert!(deal.value.is_none());
        assert_eq!(deal.probability, 0);
        assert!(!deal.is_closed());
        assert!(!deal.is_archived());
    }

    #[test]
    fn value_round_trips_as_decimal128_and_keeps_the_cents() {
        let value: Decimal128 = "14500.00".parse().expect("decimal válido");
        let deal = Deal {
            id: "0193".to_owned(),
            title: "Implantación rutas".to_owned(),
            company_id: "0193-company".to_owned(),
            business_line_id: "0193-line".to_owned(),
            stage: Stage::Qualified,
            value: Some(value),
            currency: "EUR".to_owned(),
            probability: 60,
            expected_close_date: Some("2026-12-20".to_owned()),
            owner_id: None,
            primary_contact_id: None,
            source: None,
            external_ids: HashMap::new(),
            lost_reason: None,
            closed_at: None,
            notes: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let document = mongodb::bson::to_document(&deal).expect("BSON válido");
        assert!(
            matches!(document.get("value"), Some(Bson::Decimal128(_))),
            "el importe debe viajar como Decimal128, no como double"
        );
        assert_eq!(document.get_str("stage"), Ok("qualified"));
        assert_eq!(document.get_str("expected_close_date"), Ok("2026-12-20"));

        let round_tripped: Deal = mongodb::bson::from_document(document).expect("BSON → Deal");
        assert_eq!(
            round_tripped.value.map(|value| value.to_string()),
            Some("14500.00".to_owned())
        );
    }
}
