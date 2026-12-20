//! Documento `contacts` de MODELO_DATOS §2.
//!
//! Igual que en [`super::super::companies::model`], los nombres de campo son los
//! de MongoDB y los de la API (`_id`, `snake_case`): el mismo struct serializa a
//! BSON para el driver y a JSON para quien lo pida. Las fechas son
//! `bson::DateTime` (UTC) porque así viajan con tipo `date`; los DTOs de
//! [`super::dto`] son los que las convierten a ISO-8601 en el JSON público.
//!
//! `full_name` se guarda derivado (`first_name` + `last_name`) porque es el campo
//! del índice de texto y de la ordenación por nombre; el servicio lo recalcula en
//! cada escritura para que no pueda quedar desincronizado.

use std::collections::HashMap;

use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;

/// Colección que guarda los contactos.
pub const COLLECTION: &str = "contacts";

/// Estado del contacto con la empresa (MODELO_DATOS §2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactStatus {
    /// En plantilla y localizable.
    #[default]
    Active,
    /// Ya no está en la empresa.
    Left,
    /// En la empresa pero no quiere que se le contacte.
    DoNotContact,
}

impl ContactStatus {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §2.
    pub const ALL: [Self; 3] = [Self::Active, Self::Left, Self::DoNotContact];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Left => "left",
            Self::DoNotContact => "do_not_contact",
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
    /// Acepta mayúsculas y espacios alrededor (`" Left "`), pero no sinónimos: un
    /// valor desconocido es un `400 validation_failed` con la lista válida.
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "status inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for ContactStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Papel del contacto dentro de su empresa (MODELO_DATOS §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleInCompany {
    /// Decide la compra.
    DecisionMaker,
    /// Defiende la propuesta dentro de la empresa.
    Champion,
    /// Influye sin decidir.
    Influencer,
    /// Filtra el acceso al que decide.
    Gatekeeper,
    /// Usa el producto.
    User,
    /// Ninguno de los anteriores.
    Other,
}

impl RoleInCompany {
    /// Todos los valores válidos, en el orden de MODELO_DATOS §2.
    pub const ALL: [Self; 6] = [
        Self::DecisionMaker,
        Self::Champion,
        Self::Influencer,
        Self::Gatekeeper,
        Self::User,
        Self::Other,
    ];

    /// Representación canónica: la que se guarda en Mongo y la que acepta la API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DecisionMaker => "decision_maker",
            Self::Champion => "champion",
            Self::Influencer => "influencer",
            Self::Gatekeeper => "gatekeeper",
            Self::User => "user",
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
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|value| value.as_str() == normalized)
            .ok_or_else(|| {
                bad_request(
                    "validation_failed",
                    format!(
                        "role_in_company inválido: «{raw}». Valores admitidos: {}",
                        Self::allowed()
                    ),
                )
            })
    }
}

impl std::fmt::Display for RoleInCompany {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Consentimiento de marketing (MODELO_DATOS §2: `null` o un objeto).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    /// `true` si el contacto acepta comunicaciones comerciales.
    pub marketing: bool,
    /// Sistema del que salió el consentimiento (`mailchimp`, `form`, ...).
    #[serde(default)]
    pub source: Option<String>,
    /// Fecha del consentimiento; `None` si se desconoce.
    #[serde(default)]
    pub at: Option<DateTime>,
}

/// Contacto tal y como vive en `contacts`.
///
/// `#[serde(default)]` en los opcionales y en las colecciones permite leer
/// documentos antiguos o importados a los que les falta un campo sin fallar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Nombre de pila, ya normalizado.
    pub first_name: String,
    /// Apellidos, ya normalizados.
    pub last_name: String,
    /// Derivado de `first_name` + `last_name`; campo del índice de texto.
    pub full_name: String,
    /// Email normalizado (trim + minúsculas) y único entre no borrados.
    #[serde(default)]
    pub email: Option<String>,
    /// Email tal y como lo dio el usuario, solo cuando difiere del normalizado.
    #[serde(default)]
    pub email_raw: Option<String>,
    /// Emails secundarios, normalizados y sin duplicados.
    #[serde(default)]
    pub emails_secondary: Vec<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub mobile: Option<String>,
    #[serde(default)]
    pub job_title: Option<String>,
    /// `None` en contactos huérfanos (típico de Mailchimp).
    #[serde(default)]
    pub company_id: Option<String>,
    /// `None` cuando no se conoce su papel.
    #[serde(default)]
    pub role_in_company: Option<RoleInCompany>,
    /// Contacto principal de la empresa.
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub linkedin: Option<String>,
    /// Código de idioma (`es`, `en`).
    #[serde(default)]
    pub locale: Option<String>,
    /// Estado; un documento antiguo sin el campo es `active`.
    #[serde(default)]
    pub status: ContactStatus,
    #[serde(default)]
    pub consent: Option<Consent>,
    /// Etiquetas normalizadas (minúsculas, sin duplicados).
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Origen del registro (`manual`, `twenty`, `mailchimp`, `csv`, ...).
    #[serde(default)]
    pub source: Option<String>,
    /// Identificadores en sistemas externos (`twenty`, `hubspot`, ...).
    #[serde(default)]
    pub external_ids: HashMap<String, String>,
    /// Usuario responsable del contacto (índice `owner_id, updated_at`).
    #[serde(default)]
    pub owner_id: Option<String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// `None` mientras el contacto está activo; fecha cuando se archiva.
    #[serde(default)]
    pub deleted_at: Option<DateTime>,
    /// Autoría: quién lo creó.
    #[serde(default)]
    pub created_by: Option<String>,
    /// Autoría: quién hizo el último cambio (incluye archivar y restaurar).
    #[serde(default)]
    pub updated_by: Option<String>,
}

impl Contact {
    /// `true` si está archivado (soft delete).
    pub fn is_archived(&self) -> bool {
        self.deleted_at.is_some()
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc};

    use super::*;

    #[test]
    fn status_round_trips_through_serde() {
        for value in ContactStatus::ALL {
            let json = serde_json::to_value(value).expect("ContactStatus debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            let parsed: ContactStatus =
                serde_json::from_value(json).expect("valor canónico debe deserializar");
            assert_eq!(parsed, value);
        }
    }

    #[test]
    fn role_round_trips_through_serde() {
        for value in RoleInCompany::ALL {
            let json = serde_json::to_value(value).expect("RoleInCompany debe serializar");
            assert_eq!(json.as_str(), Some(value.as_str()));
            let parsed: RoleInCompany =
                serde_json::from_value(json).expect("valor canónico debe deserializar");
            assert_eq!(parsed, value);
        }
    }

    #[test]
    fn status_parse_tolerates_case_and_spaces_and_lists_valid_values() {
        assert_eq!(
            ContactStatus::parse("  DO_NOT_CONTACT ").expect("valor válido"),
            ContactStatus::DoNotContact
        );

        let error = ContactStatus::parse("bounced").expect_err("bounced no es un estado");
        assert_eq!(error.code, "validation_failed");
        assert_eq!(error.status, 400);
        assert!(error.message.contains("active, left, do_not_contact"));
    }

    #[test]
    fn role_parse_rejects_unknown_values_with_the_valid_list() {
        let error = RoleInCompany::parse("boss").expect_err("boss no es un papel");
        assert_eq!(error.code, "validation_failed");
        assert!(
            error
                .message
                .contains("decision_maker, champion, influencer, gatekeeper, user, other")
        );
    }

    #[test]
    fn serde_rejects_capitalized_values() {
        assert!(serde_json::from_str::<ContactStatus>("\"Active\"").is_err());
        assert!(serde_json::from_str::<RoleInCompany>("\"Champion\"").is_err());
    }

    #[test]
    fn deserializes_a_document_missing_the_optional_fields() {
        let doc = doc! {
            "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
            "first_name": "Marta",
            "last_name": "Ruiz",
            "full_name": "Marta Ruiz",
            "created_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
            "updated_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
        };

        let contact: Contact = mongodb::bson::from_document(doc).expect("documento mínimo válido");
        assert_eq!(contact.status, ContactStatus::Active);
        assert!(!contact.is_primary);
        assert!(contact.email.is_none());
        assert!(contact.company_id.is_none());
        assert!(contact.role_in_company.is_none());
        assert!(contact.consent.is_none());
        assert!(contact.tags.is_empty());
        assert!(contact.emails_secondary.is_empty());
        assert!(contact.external_ids.is_empty());
        assert!(!contact.is_archived());
    }

    #[test]
    fn serializes_dates_as_bson_datetimes_and_consent_as_a_subdocument() {
        let contact = Contact {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            first_name: "Marta".to_owned(),
            last_name: "Ruiz".to_owned(),
            full_name: "Marta Ruiz".to_owned(),
            email: Some("marta.ruiz@acme.es".to_owned()),
            email_raw: Some("Marta.Ruiz@Acme.es".to_owned()),
            emails_secondary: vec!["m.ruiz@acme.es".to_owned()],
            phone: Some("+34600123456".to_owned()),
            mobile: None,
            job_title: Some("Directora de Operaciones".to_owned()),
            company_id: Some("0193".to_owned()),
            role_in_company: Some(RoleInCompany::DecisionMaker),
            is_primary: true,
            linkedin: None,
            locale: Some("es".to_owned()),
            status: ContactStatus::Active,
            consent: Some(Consent {
                marketing: true,
                source: Some("mailchimp".to_owned()),
                at: Some(DateTime::from_millis(1_700_000_000_000)),
            }),
            tags: vec!["operaciones".to_owned()],
            notes: None,
            source: Some("twenty".to_owned()),
            external_ids: HashMap::from([("twenty".to_owned(), "person-xyz".to_owned())]),
            owner_id: Some("user-1".to_owned()),
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        };

        let document =
            mongodb::bson::to_document(&contact).expect("Contact debe serializar a BSON");
        assert!(matches!(
            document.get("created_at"),
            Some(Bson::DateTime(_))
        ));
        assert!(matches!(
            document.get("updated_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
        assert_eq!(
            document.get("role_in_company").and_then(Bson::as_str),
            Some("decision_maker")
        );
        assert_eq!(
            document.get("status").and_then(Bson::as_str),
            Some("active")
        );
        assert_eq!(
            document.get("_id").and_then(Bson::as_str),
            Some(contact.id.as_str())
        );

        let consent = document
            .get_document("consent")
            .expect("consent es un subdocumento");
        assert_eq!(consent.get_bool("marketing").ok(), Some(true));
        assert!(matches!(consent.get("at"), Some(Bson::DateTime(_))));
    }
}
