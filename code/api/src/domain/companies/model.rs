//! Documento `companies` de MODELO_DATOS §1.
//!
//! Los nombres de campo son los de MongoDB y los de la API (`_id`, `snake_case`):
//! el mismo struct serializa a BSON para el driver y a JSON para quien lo pida.
//! Las fechas son `bson::DateTime` (UTC) porque así viajan al servidor con tipo
//! `date`, no como string; los DTOs de [`super::dto`] son los que las convierten
//! a ISO-8601 para el JSON público.

use std::collections::HashMap;

use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;

/// Colección que guarda las empresas.
pub const COLLECTION: &str = "companies";

/// Estado relacional de una empresa (MODELO_DATOS §1).
///
/// Es el estado de la *relación*; el detalle comercial vive en `deals.stage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Relationship {
    /// Empresa con la que aún no hay negocio cerrado.
    #[default]
    Prospect,
    /// Cliente con negocio vivo.
    Client,
    /// Fue cliente y ya no lo es.
    Past,
    /// Socio, distribuidor o integrador.
    Partner,
    /// Ninguna de las anteriores (proveedor, competencia, prensa...).
    Other,
}

impl Relationship {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §1.
    pub const ALL: [Self; 5] = [
        Self::Prospect,
        Self::Client,
        Self::Past,
        Self::Partner,
        Self::Other,
    ];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prospect => "prospect",
            Self::Client => "client",
            Self::Past => "past",
            Self::Partner => "partner",
            Self::Other => "other",
        }
    }

    /// Valores admitidos, para el mensaje de error y la documentación.
    pub fn allowed() -> String {
        Self::ALL
            .iter()
            .map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Convierte el valor de un filtro o de un import.
    ///
    /// Acepta mayúsculas y espacios alrededor (`" Client "`), pero no sinónimos:
    /// un valor desconocido es un `400 validation_failed` con la lista válida.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "relationship inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for Relationship {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Empresa tal y como vive en `companies`.
///
/// `#[serde(default)]` en los opcionales y en las colecciones permite leer
/// documentos antiguos o importados a los que les falta un campo sin fallar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Company {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Nombre comercial, tal y como se muestra en la UI.
    pub name: String,
    /// Razón social, si difiere del nombre comercial.
    #[serde(default)]
    pub legal_name: Option<String>,
    /// Host normalizado (`acme.es`), único entre empresas no archivadas.
    #[serde(default)]
    pub domain: Option<String>,
    /// URL completa de la web, tal y como la dio el usuario.
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub industry: Option<String>,
    /// Tramo de plantilla (`1-10`, `51-200`, ...), no un número.
    #[serde(default)]
    pub size: Option<String>,
    /// Código ISO-3166-1 alfa-2 (`ES`).
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    /// Estado relacional; un documento antiguo sin el campo es `prospect`.
    #[serde(default)]
    pub relationship: Relationship,
    /// Líneas de negocio con interés declarado.
    #[serde(default)]
    pub business_line_ids: Vec<String>,
    /// Línea principal, siempre contenida en `business_line_ids` cuando existe.
    #[serde(default)]
    pub primary_business_line_id: Option<String>,
    /// Usuario responsable de la cuenta.
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Origen del registro (`manual`, `twenty`, `hubspot`, `csv`, ...).
    #[serde(default)]
    pub source: Option<String>,
    /// Etiquetas normalizadas (minúsculas, sin duplicados).
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Identificadores en sistemas externos (`twenty`, `hubspot`, ...).
    #[serde(default)]
    pub external_ids: HashMap<String, String>,
    /// `_id` de la empresa ganadora cuando esta fue absorbida por un merge.
    #[serde(default)]
    pub merged_into: Option<String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// `None` mientras la empresa está activa; fecha cuando se archiva.
    #[serde(default)]
    pub deleted_at: Option<DateTime>,
    /// Autoría: quién la creó.
    #[serde(default)]
    pub created_by: Option<String>,
    /// Autoría: quién hizo el último cambio (incluye archivar y restaurar).
    #[serde(default)]
    pub updated_by: Option<String>,
}

impl Company {
    /// `true` si está archivada (soft delete).
    pub fn is_archived(&self) -> bool {
        self.deleted_at.is_some()
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc};

    use super::*;

    #[test]
    fn relationship_round_trips_through_serde() {
        for value in Relationship::ALL {
            let json = serde_json::to_value(value).expect("Relationship debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            let parsed: Relationship =
                serde_json::from_value(json).expect("valor canónico debe deserializar");
            assert_eq!(parsed, value);
        }
    }

    #[test]
    fn relationship_rejects_unknown_values_with_the_valid_list() {
        let error = Relationship::parse("customer").expect_err("customer no es un valor válido");
        assert_eq!(error.code, "validation_failed");
        assert_eq!(error.status, 400);
        assert!(
            error
                .message
                .contains("prospect, client, past, partner, other")
        );
    }

    #[test]
    fn relationship_parse_tolerates_case_and_spaces() {
        assert_eq!(
            Relationship::parse("  CLIENT ").expect("client en mayúsculas"),
            Relationship::Client
        );
    }

    #[test]
    fn relationship_serde_rejects_capitalized_values() {
        // El JSON público usa el valor canónico en minúsculas; `Client` es un
        // error de cliente, no un sinónimo silencioso.
        assert!(serde_json::from_str::<Relationship>("\"Client\"").is_err());
    }

    #[test]
    fn deserializes_a_document_missing_the_optional_fields() {
        let doc = doc! {
            "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
            "name": "Acme",
            "created_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
            "updated_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
        };

        let company: Company = mongodb::bson::from_document(doc).expect("documento mínimo válido");
        assert_eq!(company.relationship, Relationship::Prospect);
        assert!(company.domain.is_none());
        assert!(company.tags.is_empty());
        assert!(company.external_ids.is_empty());
        assert!(!company.is_archived());
    }

    #[test]
    fn serializes_dates_as_bson_datetimes_not_strings() {
        let company = Company {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            name: "Acme".to_owned(),
            legal_name: None,
            domain: Some("acme.es".to_owned()),
            website: None,
            industry: None,
            size: None,
            country: None,
            city: None,
            address: None,
            postal_code: None,
            phone: None,
            relationship: Relationship::Prospect,
            business_line_ids: Vec::new(),
            primary_business_line_id: None,
            owner_id: None,
            source: Some("manual".to_owned()),
            tags: Vec::new(),
            notes: None,
            external_ids: HashMap::new(),
            merged_into: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let document =
            mongodb::bson::to_document(&company).expect("Company debe serializar a BSON");
        assert!(matches!(
            document.get("created_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
        assert_eq!(
            document.get("_id").and_then(Bson::as_str),
            Some(company.id.as_str())
        );
    }
}
