//! Documento `api_keys` de MODELO_DATOS §8 y su proyección pública
//! [`ApiKeySummary`].
//!
//! El mismo struct serializa a BSON (driver) y a JSON (API), con los nombres de
//! campo de Mongo. [`ApiKey`] **nunca** se devuelve por HTTP: lleva `key_hash`.
//! La superficie pública es [`ApiKeySummary`], que proyecta el documento sin el
//! hash y con fechas ISO-8601; un test fija esa lista de campos para que un
//! `Serialize` accidental del documento no pueda filtrarlo.
//!
//! La única copia del secreto en claro existe **fuera** de este módulo, en la
//! respuesta de `POST /api/api-keys`: aquí no hay ningún campo que lo guarde.
//!
//! `scopes` es `Vec<[crate::auth::Scope]>`, el mismo enum que usa el extractor
//! [`crate::auth::ApiKeyAuth`]: tener dos enums de scope permitiría que una
//! ruta aceptara un valor que la autenticación no reconoce. Los impls de `serde`
//! viven aquí porque JSON es una preocupación de esta capa; el parseo
//! (`Scope::parse`) sigue siendo el único dueño de los valores válidos.

use std::fmt;

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use crate::auth::Scope;

/// Colección que guarda las API keys (MODELO_DATOS §8).
pub const COLLECTION: &str = "api_keys";

/// Longitud máxima del nombre visible de una key. Un nombre es una etiqueta
/// humana (`Hermes agent`), no un texto libre: 100 caracteres sobran y evitan
/// filas absurdas en la UI.
pub const MAX_NAME_CHARS: usize = 100;

/// API key tal y como vive en `api_keys` (MODELO_DATOS §8).
///
/// Del secreto no queda nada: `prefix` es la parte buscable (índice único) y
/// `key_hash` el SHA-256 hex de la key completa. `revoked_at` es la revocación
/// lógica: no hay borrado físico, igual que en el resto del modelo.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiKey {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Nombre visible (`Hermes agent`, `n8n producción`).
    pub name: String,
    /// `crm_<env>_<random>`: la parte que se guarda en claro para poder buscar.
    pub prefix: String,
    /// SHA-256 hex de la key **completa** (prefijo incluido).
    pub key_hash: String,
    /// Scopes concedidos. `admin` implica `read` y `write`; `write` no implica
    /// `read`.
    pub scopes: Vec<Scope>,
    /// `_id` del usuario dueño: toda escritura de un agente se le atribuye.
    pub user_id: String,
    /// Quién la creó (`= user_id` hoy; se conserva por si un admin crea keys
    /// para otros).
    #[serde(default)]
    pub created_by: Option<String>,
    /// Último uso registrado, como máximo una vez por minuto (ver
    /// [`crate::auth::API_KEY_LAST_USED_INTERVAL_MS`]).
    #[serde(default)]
    pub last_used_at: Option<DateTime>,
    /// `null` mientras la key vale; fecha al revocarla.
    #[serde(default)]
    pub revoked_at: Option<DateTime>,
    pub created_at: DateTime,
}

impl ApiKey {
    /// `true` si la key fue revocada: no autentica, pero sigue en el listado
    /// para que su dueño la vea.
    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }
}

/// `Debug` a mano: un `{:?}` del documento en un log no puede volcar el hash
/// (que, junto al prefijo, bastaría para verificar candidatos de secreto). El
/// `Debug` derivado lo haría.
impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiKey")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("prefix", &self.prefix)
            .field("scopes", &self.scopes)
            .field("user_id", &self.user_id)
            .field("last_used_at", &self.last_used_at)
            .field("revoked_at", &self.revoked_at)
            .field("key_hash", &"<redacted>")
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Serde de `Scope`
// ---------------------------------------------------------------------------

impl Serialize for Scope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const VARIANTS: [&str; 3] = ["read", "write", "admin"];

        let raw = String::deserialize(deserializer)?;
        Scope::parse(&raw).ok_or_else(|| serde::de::Error::unknown_variant(&raw, &VARIANTS))
    }
}

// ---------------------------------------------------------------------------
// ApiKeySummary: la forma pública
// ---------------------------------------------------------------------------

/// API key tal y como la ve la API (`GET /api/api-keys` y la respuesta del
/// alta).
///
/// Deliberadamente **no** incluye `key_hash`: el hash es material de
/// verificación y, con el prefijo, permite probar candidatos de secreto. Un
/// test enumera las claves serializadas para que añadir un campo al documento
/// no lo exponga por inercia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeySummary {
    pub id: String,
    pub name: String,
    /// Prefijo en claro: identifica la key sin revelar el secreto.
    pub prefix: String,
    pub scopes: Vec<Scope>,
    pub user_id: String,
    pub created_by: Option<String>,
    /// ISO-8601 UTC; `null` si nunca se ha usado.
    pub last_used_at: Option<String>,
    /// ISO-8601 UTC; `null` mientras la key es válida.
    pub revoked_at: Option<String>,
    pub created_at: String,
}

impl ApiKeySummary {
    /// Proyecta el documento a la forma pública.
    pub fn from_api_key(key: &ApiKey) -> Self {
        Self {
            id: key.id.clone(),
            name: key.name.clone(),
            prefix: key.prefix.clone(),
            scopes: key.scopes.clone(),
            user_id: key.user_id.clone(),
            created_by: key.created_by.clone(),
            last_used_at: key.last_used_at.map(iso),
            revoked_at: key.revoked_at.map(iso),
            created_at: iso(key.created_at),
        }
    }

    /// Proyecta una lista conservando el orden.
    pub fn from_api_keys(keys: &[ApiKey]) -> Vec<Self> {
        keys.iter().map(Self::from_api_key).collect()
    }
}

impl From<&ApiKey> for ApiKeySummary {
    fn from(key: &ApiKey) -> Self {
        Self::from_api_key(key)
    }
}

/// `bson::DateTime` → ISO-8601 UTC. El fallback solo cubre fechas fuera del
/// rango de RFC 3339, que no pueden venir de un reloj real.
fn iso(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc};

    use super::*;

    fn key() -> ApiKey {
        ApiKey {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            name: "Hermes agent".to_owned(),
            prefix: "crm_live_a1b2c3d4".to_owned(),
            key_hash: "a".repeat(64),
            scopes: vec![Scope::Read, Scope::Write],
            user_id: "0193-user".to_owned(),
            created_by: Some("0193-user".to_owned()),
            last_used_at: None,
            revoked_at: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
        }
    }

    #[test]
    fn scopes_serialize_with_the_documented_spelling() {
        assert_eq!(serde_json::to_value(Scope::Read).unwrap(), "read");
        assert_eq!(serde_json::to_value(Scope::Write).unwrap(), "write");
        assert_eq!(serde_json::to_value(Scope::Admin).unwrap(), "admin");

        let parsed: Vec<Scope> =
            serde_json::from_str(r#"["read"," ADMIN ","admin"]"#).expect("tolera mayúsculas");
        assert_eq!(parsed, vec![Scope::Read, Scope::Admin, Scope::Admin]);
    }

    #[test]
    fn an_unknown_scope_is_rejected_instead_of_ignored() {
        let error = serde_json::from_str::<Vec<Scope>>(r#"["read","delete"]"#)
            .expect_err("scopes desconocidos no se aceptan");
        assert!(error.to_string().contains("unknown variant"), "{error}");
    }

    #[test]
    fn the_document_round_trips_through_bson() {
        let document = mongodb::bson::to_document(&key()).expect("BSON");

        assert_eq!(document.get_str("prefix"), Ok("crm_live_a1b2c3d4"));
        assert!(matches!(
            document.get("created_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("last_used_at"), Some(&Bson::Null));
        assert_eq!(document.get("revoked_at"), Some(&Bson::Null));
        let scopes = document.get_array("scopes").expect("scopes");
        assert_eq!(scopes.len(), 2);

        let back: ApiKey = mongodb::bson::from_document(document).expect("documento válido");
        assert_eq!(back, key());
    }

    #[test]
    fn the_summary_exposes_every_field_but_the_hash() {
        let json = serde_json::to_value(ApiKeySummary::from_api_key(&key())).expect("JSON");
        let object = json.as_object().expect("objeto");

        assert!(object.get("key_hash").is_none(), "el hash no se serializa");
        assert_eq!(object.len(), 9, "solo los campos de ApiKeySummary");
        assert_eq!(json["id"], "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10");
        assert_eq!(json["prefix"], "crm_live_a1b2c3d4");
        assert_eq!(json["scopes"], serde_json::json!(["read", "write"]));
        assert_eq!(json["last_used_at"], serde_json::Value::Null);
        assert_eq!(json["revoked_at"], serde_json::Value::Null);
        assert_eq!(json["created_at"], "2023-11-14T22:13:20Z");
    }

    #[test]
    fn a_revoked_key_reports_its_revocation_date() {
        let mut revoked = key();
        revoked.revoked_at = Some(DateTime::from_millis(1_700_000_060_000));

        assert!(revoked.is_revoked());
        let json = serde_json::to_value(ApiKeySummary::from_api_key(&revoked)).expect("JSON");
        assert_eq!(json["revoked_at"], "2023-11-14T22:14:20Z");
    }

    #[test]
    fn debug_redacts_the_key_hash() {
        let printed = format!("{:?}", key());

        assert!(printed.contains("<redacted>"));
        assert!(!printed.contains(&"a".repeat(64)), "{printed}");
        assert!(printed.contains("crm_live_a1b2c3d4"));
    }

    #[test]
    fn a_legacy_row_without_optional_fields_still_reads() {
        let document = doc! {
            "_id": "0193",
            "name": "vieja",
            "prefix": "crm_test_vieja",
            "key_hash": "b".repeat(64),
            "scopes": ["read"],
            "user_id": "0193-user",
            "created_at": Bson::DateTime(DateTime::from_millis(0)),
        };

        let parsed: ApiKey = mongodb::bson::from_document(document).expect("documento mínimo");
        assert!(parsed.last_used_at.is_none());
        assert!(!parsed.is_revoked());
        assert_eq!(parsed.scopes, vec![Scope::Read]);
    }
}
