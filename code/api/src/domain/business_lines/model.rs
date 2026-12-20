//! Documento `business_lines` de MODELO_DATOS §3.
//!
//! Catálogo editable de líneas de negocio. Los nombres de campo son los de
//! MongoDB y los de la API (`_id`, `snake_case`): el mismo struct serializa a
//! BSON para el driver. Las fechas son `bson::DateTime` (UTC); convertirlas a
//! ISO-8601 es trabajo de [`super::dto`], porque un `bson::DateTime` serializado
//! a JSON viaja como Extended JSON (`{"$date": …}`).

use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};

/// Colección que guarda el catálogo.
pub const COLLECTION: &str = "business_lines";

/// Longitud máxima del nombre visible.
pub const MAX_NAME_CHARS: usize = 80;

/// Longitud máxima del slug (el mismo límite que un segmento de URL cómodo).
pub const MAX_SLUG_CHARS: usize = 80;

/// Longitud máxima de la descripción libre.
pub const MAX_DESCRIPTION_CHARS: usize = 500;

/// Salto entre posiciones consecutivas al anexar una línea al final.
///
/// El salto deja hueco para insertar entre dos líneas sin renumerar el resto,
/// que es lo que hace `position` útil como orden manual.
pub const POSITION_STEP: i64 = 10;

/// Línea de negocio tal y como vive en `business_lines`.
///
/// `#[serde(default)]` en los campos opcionales permite leer documentos
/// antiguos o sembrados a los que les falta un campo sin fallar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusinessLine {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Nombre visible (`Rutas y optimización`).
    pub name: String,
    /// Identificador estable para URLs y filtros (`rutas`), único entre vivas.
    pub slug: String,
    /// Color de la línea en formato `#rrggbb`, siempre en minúsculas.
    pub color: String,
    /// Orden manual dentro del catálogo; menor va antes.
    #[serde(default)]
    pub position: i64,
    #[serde(default)]
    pub description: Option<String>,
    /// `false` cuando la línea se desactiva pero se conserva (sigue en uso).
    #[serde(default = "default_active")]
    pub active: bool,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// `None` mientras la línea está viva; fecha cuando se archiva.
    #[serde(default)]
    pub deleted_at: Option<DateTime>,
    /// Autoría: quién la creó.
    #[serde(default)]
    pub created_by: Option<String>,
    /// Autoría: quién hizo el último cambio (incluye archivar y restaurar).
    #[serde(default)]
    pub updated_by: Option<String>,
}

/// Una línea sin el campo `active` se considera activa: el borrado lógico es
/// `deleted_at`, no un flag que pueda quedar desincronizado.
fn default_active() -> bool {
    true
}

impl BusinessLine {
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
    fn deserializes_a_document_missing_the_optional_fields() {
        let document = doc! {
            "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
            "name": "Software",
            "slug": "software",
            "color": "#64748b",
            "created_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
            "updated_at": Bson::DateTime(DateTime::from_millis(1_700_000_000_000)),
        };

        let line: BusinessLine =
            mongodb::bson::from_document(document).expect("documento mínimo válido");
        assert_eq!(line.position, 0);
        assert!(line.active, "sin `active` explícito la línea está activa");
        assert!(line.description.is_none());
        assert!(!line.is_archived());
    }

    #[test]
    fn serializes_dates_as_bson_datetimes_not_strings() {
        let line = BusinessLine {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            name: "Software".to_owned(),
            slug: "software".to_owned(),
            color: "#64748b".to_owned(),
            position: 10,
            description: None,
            active: true,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            deleted_at: None,
            created_by: None,
            updated_by: None,
        };

        let document = mongodb::bson::to_document(&line).expect("BusinessLine debe serializar");

        assert!(matches!(
            document.get("created_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("deleted_at"), Some(&Bson::Null));
        assert_eq!(
            document.get("_id").and_then(Bson::as_str),
            Some(line.id.as_str())
        );
    }
}
