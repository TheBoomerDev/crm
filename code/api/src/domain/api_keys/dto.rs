//! DTOs de `api_keys`: lo que entra por la API y lo que sale.
//!
//! [`ApiKey`](super::model::ApiKey) es el documento; estos tipos son la frontera
//! con el cliente. El cuerpo del alta prohíbe campos desconocidos
//! (`deny_unknown_fields`): un `key_hash`, un `prefix` o un `user_id` colado en
//! el JSON es un `400`, no un campo que se ignora o, peor, se escribe. En
//! particular, **el dueño de la key es siempre quien la crea**: no se puede
//! acuñar una key a nombre de otro.
//!
//! Contrato: docs/API.md §Usuarios (filas `/api/api-keys`).

use serde::{Deserialize, Serialize};

use super::model::{ApiKey, ApiKeySummary, Scope};

/// Cuerpo de `POST /api/api-keys`.
///
/// `scopes` es obligatorio y no vacío: una key sin scopes no sirve para nada y
/// aceptarla silenciosamente haría que un agente fallara más tarde con un `403`
/// difícil de explicar. Los valores válidos son `read`, `write` y `admin`; un
/// valor desconocido es `400` (serde → `unknown variant`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateApiKey {
    /// Etiqueta humana (`Hermes agent`).
    pub name: String,
    /// Scopes concedidos. `admin` implica `read` y `write`; `write` no implica
    /// `read`.
    pub scopes: Vec<Scope>,
}

/// Respuesta de `POST /api/api-keys` (`201`).
///
/// `key` es la key **completa** (`crm_live_…`) y es la única vez que viaja: en
/// la base solo quedan `prefix` y `key_hash`, así que no se puede recuperar.
#[derive(Debug, Clone, Serialize)]
pub struct CreatedApiKey {
    /// Ficha pública de la key recién creada (sin hash, sin secreto).
    pub api_key: ApiKeySummary,
    /// Secreto completo. Única entrega.
    pub key: String,
}

impl CreatedApiKey {
    /// Empaqueta el documento y el secreto que el servicio acaba de generar.
    pub fn new(api_key: &ApiKey, key: String) -> Self {
        Self {
            api_key: ApiKeySummary::from_api_key(api_key),
            key,
        }
    }
}

/// Respuesta de `GET /api/api-keys`: lista sin paginación.
///
/// Una persona tiene un puñado de keys (una por agente), así que paginar sería
/// ceremonia sin uso: se devuelven todas, ordenadas de la más reciente a la más
/// antigua, con el total para que la UI pueda decir "3 de 3".
#[derive(Debug, Clone, Serialize)]
pub struct ApiKeyList {
    pub items: Vec<ApiKeySummary>,
    pub total: u64,
}

impl ApiKeyList {
    /// Construye la respuesta a partir de los documentos.
    pub fn from_items(items: Vec<ApiKey>) -> Self {
        let total = items.len() as u64;
        Self {
            items: ApiKeySummary::from_api_keys(&items),
            total,
        }
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::DateTime;

    use super::*;

    #[test]
    fn create_requires_a_name_and_a_scope_list() {
        let input: CreateApiKey =
            serde_json::from_str(r#"{"name":"Hermes","scopes":["read"]}"#).expect("mínimo válido");
        assert_eq!(input.name, "Hermes");
        assert_eq!(input.scopes, vec![Scope::Read]);

        for body in [
            r#"{"scopes":["read"]}"#,
            r#"{"name":"Hermes"}"#,
            r#"{"name":"Hermes","scopes":[]}"#,
            r#"{"name":"Hermes","scopes":["read"],"key_hash":"x"}"#,
            r#"{"name":"Hermes","scopes":["read"],"prefix":"crm_live_x"}"#,
            r#"{"name":"Hermes","scopes":["read"],"user_id":"otro"}"#,
            r#"{"name":"Hermes","scopes":["read"],"last_used_at":null}"#,
        ] {
            let parsed = serde_json::from_str::<CreateApiKey>(body);
            // `scopes: []` sí parsea (la lista vacía es válida para serde); el
            // servicio la rechaza con `400`. El resto no debe parsear.
            if body.contains(r#""scopes":[]"#) {
                assert!(parsed.is_ok(), "{body}");
            } else {
                assert!(parsed.is_err(), "{body} debe rechazarse");
            }
        }
    }

    #[test]
    fn create_rejects_an_unknown_scope() {
        let error = serde_json::from_str::<CreateApiKey>(r#"{"name":"H","scopes":["root"]}"#)
            .expect_err("scope desconocido");
        assert!(error.to_string().contains("unknown variant"), "{error}");
    }

    #[test]
    fn created_response_carries_the_key_once_and_no_hash() {
        let api_key = ApiKey {
            id: "0193".to_owned(),
            name: "Hermes".to_owned(),
            prefix: "crm_live_a1b2c3d4".to_owned(),
            key_hash: "c".repeat(64),
            scopes: vec![Scope::Read, Scope::Write],
            user_id: "0193-user".to_owned(),
            created_by: Some("0193-user".to_owned()),
            last_used_at: None,
            revoked_at: None,
            created_at: DateTime::from_millis(1_700_000_000_000),
        };

        let response = CreatedApiKey::new(&api_key, "crm_live_a1b2c3d4_secreto".to_owned());
        let json = serde_json::to_value(&response).expect("JSON");

        assert_eq!(json["key"], "crm_live_a1b2c3d4_secreto");
        assert_eq!(json["api_key"]["prefix"], "crm_live_a1b2c3d4");
        assert_eq!(
            json["api_key"]["scopes"],
            serde_json::json!(["read", "write"])
        );
        assert!(
            json["api_key"].get("key_hash").is_none(),
            "la ficha pública no lleva hash"
        );
    }

    #[test]
    fn the_list_sets_total_from_the_item_count() {
        let list = ApiKeyList::from_items(Vec::new());
        let json = serde_json::to_value(&list).expect("JSON");

        assert_eq!(json["items"], serde_json::json!([]));
        assert_eq!(json["total"], 0);
    }
}
