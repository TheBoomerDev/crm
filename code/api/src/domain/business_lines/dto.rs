//! DTOs de `business_lines`: cuerpos de entrada y forma JSON de salida.
//!
//! [`BusinessLine`](super::model::BusinessLine) es el documento; estos tipos son
//! la frontera con el cliente. `CreateBusinessLine` y `UpdateBusinessLine`
//! prohíben campos desconocidos (`deny_unknown_fields`): un typo es un `400`, no
//! un cambio que se pierde en silencio.

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize};

use super::model::BusinessLine;

/// Cuerpo de `POST /api/business-lines`.
///
/// Solo `name` es obligatorio; el slug se deriva del nombre si no viene. La
/// autoría y las fechas no se aceptan del cliente: las fija el servidor.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBusinessLine {
    /// Nombre visible; obligatorio.
    pub name: String,
    /// Slug explícito; se normaliza y debe quedar único.
    #[serde(default)]
    pub slug: Option<String>,
    /// `#rrggbb`; sin color se usa el neutro del catálogo.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Orden manual; sin posición se anexa al final.
    #[serde(default)]
    pub position: Option<i64>,
    /// Se acepta en el alta para importar una línea desactivada.
    #[serde(default)]
    pub active: Option<bool>,
}

/// Cuerpo de `PATCH /api/business-lines/:id`: parcial y con
/// `deny_unknown_fields`.
///
/// `description` es `Option<Option<String>>` para distinguir tres casos:
/// ausente (no se toca), `null` (se limpia) y texto (se normaliza).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBusinessLine {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub color: Option<String>,
    pub position: Option<i64>,
    pub active: Option<bool>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub description: Option<Option<String>>,
}

impl UpdateBusinessLine {
    /// `true` si el cuerpo no incluye ningún campo (un `PATCH {}` es un error).
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.slug.is_none()
            && self.color.is_none()
            && self.position.is_none()
            && self.active.is_none()
            && self.description.is_none()
    }
}

/// Deserializa `null` como `Some(None)` en vez de `None`.
fn explicit_null<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Filtros de `GET /api/business-lines`.
///
/// Las líneas archivadas quedan fuera por defecto. API.md documenta el parámetro
/// como `include_inactive` y el contrato del agregado como `include_archived`:
/// se acepta cualquiera de los dos nombres para que ninguna de las dos lecturas
/// de la documentación se rompa.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BusinessLineFilters {
    #[serde(alias = "include_inactive")]
    pub include_archived: Option<bool>,
}

impl BusinessLineFilters {
    /// `true` si el listado debe incluir las líneas archivadas.
    pub fn include_archived(&self) -> bool {
        self.include_archived.unwrap_or(false)
    }
}

/// Línea en JSON público, con fechas ISO-8601.
///
/// El documento **nunca** se serializa directamente: sus `bson::DateTime`
/// viajarían como Extended JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessLineView {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub color: String,
    pub position: i64,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// `null` mientras la línea está viva.
    pub deleted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<String>,
}

impl BusinessLineView {
    /// Proyecta el documento con las fechas en ISO-8601 UTC.
    pub fn from_line(line: &BusinessLine) -> Self {
        Self {
            id: line.id.clone(),
            name: line.name.clone(),
            slug: line.slug.clone(),
            color: line.color.clone(),
            position: line.position,
            active: line.active,
            description: line.description.clone(),
            created_at: iso8601(line.created_at),
            updated_at: iso8601(line.updated_at),
            deleted_at: line.deleted_at.map(iso8601),
            created_by: line.created_by.clone(),
            updated_by: line.updated_by.clone(),
        }
    }
}

impl From<&BusinessLine> for BusinessLineView {
    fn from(line: &BusinessLine) -> Self {
        Self::from_line(line)
    }
}

/// `bson::DateTime` → ISO-8601 UTC.
fn iso8601(value: DateTime) -> String {
    value
        .try_to_rfc3339_string()
        .unwrap_or_else(|_| value.timestamp_millis().to_string())
}

#[cfg(test)]
mod tests {
    use mongodb::bson::DateTime;
    use serde_json::{Value, json};

    use super::*;

    fn line() -> BusinessLine {
        BusinessLine {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            name: "Rutas y optimización".to_owned(),
            slug: "rutas-y-optimizacion".to_owned(),
            color: "#0ea5e9".to_owned(),
            position: 10,
            description: Some("Software de planificación de rutas.".to_owned()),
            active: true,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: Some("user-1".to_owned()),
            updated_by: Some("user-1".to_owned()),
        }
    }

    #[test]
    fn create_accepts_name_only_and_rejects_unknown_fields() {
        let input: CreateBusinessLine =
            serde_json::from_str(r#"{"name":"Software"}"#).expect("name es el único obligatorio");
        assert_eq!(input.name, "Software");
        assert!(input.slug.is_none());
        assert!(input.color.is_none());

        let error = serde_json::from_str::<CreateBusinessLine>(r#"{"name":"Software","_id":"x"}"#)
            .expect_err("campo desconocido");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn update_distinguishes_absent_from_null_and_rejects_unknown_fields() {
        let empty: UpdateBusinessLine = serde_json::from_str("{}").expect("cuerpo vacío válido");
        assert!(empty.is_empty());

        let cleared: UpdateBusinessLine =
            serde_json::from_str(r#"{"description":null}"#).expect("null válido");
        assert_eq!(cleared.description, Some(None));
        assert!(!cleared.is_empty());

        let error = serde_json::from_str::<UpdateBusinessLine>(r#"{"deleted_at":null}"#)
            .expect_err("deleted_at no se edita por PATCH");
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn filters_accept_both_documented_names() {
        let archived: BusinessLineFilters =
            serde_json::from_str(r#"{"include_archived":true}"#).expect("incluye archivadas");
        assert!(archived.include_archived());

        let inactive: BusinessLineFilters =
            serde_json::from_str(r#"{"include_inactive":true}"#).expect("alias de API.md");
        assert!(inactive.include_archived());

        assert!(!BusinessLineFilters::default().include_archived());

        assert!(
            serde_json::from_str::<BusinessLineFilters>(r#"{"limit":5}"#).is_err(),
            "un parámetro desconocido es un 400, no se ignora"
        );
    }

    #[test]
    fn view_exposes_iso_dates_and_no_extended_json() {
        let json: Value = serde_json::to_value(BusinessLineView::from_line(&line()))
            .expect("la vista debe serializar");

        assert_eq!(json["id"], "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10");
        assert_eq!(json["slug"], "rutas-y-optimizacion");
        assert_eq!(json["updated_at"], "2023-11-14T22:13:20Z");
        assert_eq!(json["deleted_at"], Value::Null);
        assert!(!json.to_string().contains("$date"));
    }

    #[test]
    fn view_omits_empty_optional_fields() {
        let mut line = line();
        line.description = None;
        line.created_by = None;

        let json: Value =
            serde_json::to_value(BusinessLineView::from_line(&line)).expect("serializa");
        assert!(json.get("description").is_none());
        assert!(json.get("created_by").is_none());
        assert_eq!(json["active"], json!(true));
    }
}
