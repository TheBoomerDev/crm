//! Documento `users` de MODELO_DATOS §6 y su proyección pública [`AdminUser`].
//!
//! El mismo struct serializa a BSON (driver) y a JSON (API), y los nombres de
//! campo son los de Mongo (`_id`, `snake_case`). [`User`] **nunca** se devuelve
//! por HTTP: lleva `password_hash` y `token_version`. La superficie pública es
//! [`AdminUser`], que proyecta el documento sin secretos y con fechas ISO-8601;
//! un test fija esa lista de campos para que un `Serialize` accidental del
//! documento no pueda filtrarlos.
//!
//! `role` es [`crate::auth::Role`], el mismo enum que usa el extractor
//! `RequireAdmin`: tener dos enums de rol permitiría que una ruta aceptara un
//! valor que la autenticación no reconoce. Los impls de `serde` viven aquí
//! porque JSON es una preocupación de esta capa; el parseo (`Role::parse`) sigue
//! siendo el único dueño de los valores válidos.

use std::fmt;

use mongodb::bson::DateTime;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use crate::auth::Role;

/// Colección que guarda los usuarios.
pub const COLLECTION: &str = "users";

/// Locale por defecto de un usuario nuevo.
pub const DEFAULT_LOCALE: &str = "es";

/// Tema por defecto: sigue la preferencia del sistema operativo.
pub const DEFAULT_THEME: &str = "system";

/// Naturaleza de la cuenta.
///
/// Una cuenta `human` inicia sesión con contraseña; una `agent` **no** tiene
/// contraseña y se autentica únicamente con su API key, de modo que un agente
/// se puede leer, atribuir y revocar como cualquier otro actor sin abrir una
/// puerta de login que nadie usa. El valor viaja en el documento como `human` /
/// `agent` y un documento antiguo sin el campo se lee como `human`: negar el
/// login a los usuarios ya existentes sería el peor default posible.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserKind {
    #[default]
    Human,
    Agent,
}

impl UserKind {
    /// Valor almacenado en Mongo y publicado por la API.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
        }
    }

    /// `true` para cuentas de agente (sin contraseña, con API key).
    pub fn is_agent(&self) -> bool {
        matches!(self, Self::Agent)
    }
}

impl fmt::Display for UserKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Usuario tal y como vive en `users` (MODELO_DATOS §6).
///
/// `active` ausente se lee como `false` (deny by default), igual que hace el
/// extractor de autenticación: un documento antiguo sin el campo no debe poder
/// iniciar sesión por accidente.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    /// UUIDv7 generado en la aplicación.
    #[serde(rename = "_id")]
    pub id: String,
    /// Email canónico (minúsculas, sin espacios): la clave de unicidad.
    pub email: String,
    /// Nombre visible.
    pub name: String,
    /// PHC de Argon2id. Solo se escribe; jamás se serializa hacia el cliente.
    #[serde(default)]
    pub password_hash: String,
    pub role: Role,
    /// `human` (login con contraseña) o `agent` (solo API key).
    #[serde(default)]
    pub kind: UserKind,
    #[serde(default = "default_locale")]
    pub locale: String,
    /// `system` | `light` | `dark`. Persistido para que la preferencia viaje
    /// entre dispositivos, no solo en el `localStorage` del navegador.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Un usuario desactivado conserva su histórico pero no puede autenticarse.
    #[serde(default)]
    pub active: bool,
    /// `true` tras un alta sin contraseña o un reset: la UI fuerza el cambio.
    #[serde(default)]
    pub must_change_password: bool,
    #[serde(default)]
    pub last_login_at: Option<DateTime>,
    /// Se incrementa al cambiar la contraseña o al desactivar: invalida todo
    /// access/refresh ya emitido sin mantener una lista de revocación.
    #[serde(default)]
    pub token_version: u32,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub updated_by: Option<String>,
}

fn default_locale() -> String {
    DEFAULT_LOCALE.to_owned()
}

fn default_theme() -> String {
    DEFAULT_THEME.to_owned()
}

impl User {
    /// `true` solo para administradores.
    pub fn is_admin(&self) -> bool {
        self.role.is_admin()
    }
}

/// `Debug` a mano: un `{:?}` del documento en un log no puede volcar el hash, y
/// el derivado lo haría. Se conservan los campos útiles para depurar.
impl fmt::Debug for User {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("User")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("role", &self.role.as_str())
            .field("kind", &self.kind.as_str())
            .field("locale", &self.locale)
            .field("active", &self.active)
            .field("must_change_password", &self.must_change_password)
            .field("token_version", &self.token_version)
            .field("password_hash", &"<redacted>")
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Serde de `Role`
// ---------------------------------------------------------------------------

impl Serialize for Role {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const VARIANTS: [&str; 2] = [Role::Admin.as_str(), Role::Member.as_str()];

        let raw = String::deserialize(deserializer)?;
        Role::parse(&raw).ok_or_else(|| serde::de::Error::unknown_variant(&raw, &VARIANTS))
    }
}

// ---------------------------------------------------------------------------
// AdminUser: la forma pública
// ---------------------------------------------------------------------------

/// Usuario tal y como lo ve la API (`GET /api/users`, respuestas de alta y
/// edición).
///
/// Deliberadamente **no** incluye `password_hash` ni `token_version`: el hash es
/// material de verificación y la versión de token solo sirve para invalidar
/// sesiones en el servidor. Un test enumera las claves serializadas para que
/// añadir un campo al documento no lo exponga por inercia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    pub kind: UserKind,
    pub locale: String,
    pub theme: String,
    pub active: bool,
    pub must_change_password: bool,
    /// ISO-8601 UTC; `null` si nunca ha iniciado sesión.
    pub last_login_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl AdminUser {
    /// Proyecta el documento a la forma pública.
    pub fn from_user(user: &User) -> Self {
        Self {
            id: user.id.clone(),
            email: user.email.clone(),
            name: user.name.clone(),
            role: user.role,
            kind: user.kind,
            locale: user.locale.clone(),
            theme: user.theme.clone(),
            active: user.active,
            must_change_password: user.must_change_password,
            last_login_at: user.last_login_at.map(iso),
            created_at: iso(user.created_at),
            updated_at: iso(user.updated_at),
        }
    }
}

impl From<&User> for AdminUser {
    fn from(user: &User) -> Self {
        Self::from_user(user)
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

    fn user() -> User {
        User {
            id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10".to_owned(),
            email: "admin@example.com".to_owned(),
            name: "Admin".to_owned(),
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_owned(),
            role: Role::Admin,
            kind: UserKind::Human,
            locale: "es".to_owned(),
            theme: DEFAULT_THEME.to_owned(),
            active: true,
            must_change_password: false,
            last_login_at: None,
            token_version: 3,
            created_at: DateTime::from_millis(1_700_000_000_000),
            updated_at: DateTime::from_millis(1_700_000_000_000),
            created_by: Some("system".to_owned()),
            updated_by: None,
        }
    }

    #[test]
    fn role_serializes_with_the_database_spelling() {
        assert_eq!(serde_json::to_value(Role::Admin).unwrap(), "admin");
        assert_eq!(serde_json::to_value(Role::Member).unwrap(), "member");
    }

    #[test]
    fn role_deserializes_the_documented_values_and_rejects_others() {
        let parsed: Role = serde_json::from_str("\" ADMIN \"").expect("tolera mayúsculas");
        assert_eq!(parsed, Role::Admin);

        let error = serde_json::from_str::<Role>("\"root\"").expect_err("rol desconocido");
        assert!(error.to_string().contains("unknown variant"), "{error}");
    }

    #[test]
    fn the_document_round_trips_through_bson() {
        let document = mongodb::bson::to_document(&user()).expect("BSON");
        assert_eq!(document.get_str("role"), Ok("admin"));
        assert!(matches!(
            document.get("created_at"),
            Some(Bson::DateTime(_))
        ));
        assert_eq!(document.get("last_login_at"), Some(&Bson::Null));

        let back: User = mongodb::bson::from_document(document).expect("documento válido");
        assert_eq!(back, user());
    }

    #[test]
    fn a_legacy_document_missing_optional_fields_reads_as_inactive() {
        // Sin `active` el usuario no puede autenticarse (deny by default), y
        // `token_version` empieza en 0.
        let document = doc! {
            "_id": "0193",
            "email": "viejo@example.com",
            "name": "Viejo",
            "role": "member",
            "created_at": Bson::DateTime(DateTime::from_millis(0)),
            "updated_at": Bson::DateTime(DateTime::from_millis(0)),
        };

        let parsed: User = mongodb::bson::from_document(document).expect("documento mínimo");
        assert!(!parsed.active);
        assert_eq!(parsed.token_version, 0);
        assert_eq!(
            parsed.kind,
            UserKind::Human,
            "un documento sin `kind` es una persona: nunca se le quita el login"
        );
        assert_eq!(parsed.locale, DEFAULT_LOCALE);
        assert_eq!(parsed.theme, DEFAULT_THEME);
        assert!(!parsed.must_change_password);
    }

    #[test]
    fn admin_user_exposes_every_field_but_the_secrets() {
        let json = serde_json::to_value(AdminUser::from_user(&user())).expect("JSON");
        let object = json.as_object().expect("objeto");

        assert!(
            object.get("password_hash").is_none(),
            "el hash no se serializa"
        );
        assert!(
            object.get("token_version").is_none(),
            "la versión de token es asunto del servidor"
        );
        assert_eq!(object.len(), 12, "solo los campos de AdminUser");

        assert_eq!(json["id"], "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10");
        assert_eq!(json["role"], "admin");
        assert_eq!(json["kind"], "human");
        assert_eq!(json["locale"], "es");
        assert_eq!(json["theme"], "system");
        assert_eq!(json["active"], true);
        assert_eq!(json["must_change_password"], false);
        assert_eq!(json["last_login_at"], serde_json::Value::Null);
        assert_eq!(json["created_at"], "2023-11-14T22:13:20Z");
    }

    #[test]
    fn user_kind_serializes_with_the_database_spelling() {
        assert_eq!(serde_json::to_value(UserKind::Human).unwrap(), "human");
        assert_eq!(serde_json::to_value(UserKind::Agent).unwrap(), "agent");
        assert_eq!(UserKind::Agent.as_str(), "agent");
        assert!(UserKind::Agent.is_agent());
        assert!(!UserKind::Human.is_agent());

        let document = mongodb::bson::to_document(&user()).expect("BSON");
        assert_eq!(document.get_str("kind"), Ok("human"));
    }

    #[test]
    fn debug_redacts_the_password_hash() {
        let printed = format!("{:?}", user());
        assert!(printed.contains("<redacted>"));
        assert!(!printed.contains("argon2"), "{printed}");
        assert!(printed.contains("admin@example.com"));
    }
}
