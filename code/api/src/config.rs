//! Configuration loaded from the environment (`.env` in development).
//!
//! Validation happens once, at startup, and fails fast with a human readable
//! message. The process never panics because of a missing or weak value.

use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;

use crate::error::AppError;

/// Minimum accepted length, in bytes, for the JWT signing secret.
pub const MIN_JWT_SECRET_BYTES: usize = 32;

/// Where the built SPA lives when `CRM_STATIC_DIR` is not set: the sibling
/// `code/app/dist`, relative to the working directory the API starts in.
pub const DEFAULT_STATIC_DIR: &str = "../app/dist";

/// Zona horaria por defecto (`CRM_TIMEZONE`). El producto nace para un equipo
/// español; si se despliega en otro huso, se cambia la variable.
pub const DEFAULT_TIMEZONE: &str = "Europe/Madrid";

/// Billing boundary selected by `BILLING_MODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillingMode {
    SelfHosted,
    Managed,
}

impl BillingMode {
    fn parse(value: &str) -> Result<Self, AppError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "self_hosted" | "self-hosted" => Ok(Self::SelfHosted),
            "managed" => Ok(Self::Managed),
            other => Err(AppError::config(format!(
                "BILLING_MODE no es válido: {other:?}. Usa `self_hosted` o `managed`."
            ))),
        }
    }
}

/// Raw values as they come out of the environment. Every field is optional so
/// that validation — not `envy` — decides which message the operator sees.
///
/// Public on purpose: it is also the input of [`Config::from_input`], the
/// constructor that does **not** read the process environment. Integration
/// tests need it because the environment is global and the test harness runs
/// tests in parallel.
#[derive(Debug, Default, Deserialize)]
pub struct ConfigInput {
    pub crm_bind: Option<String>,
    pub mongodb_uri: Option<String>,
    pub mongodb_db: Option<String>,
    pub crm_jwt_secret: Option<String>,
    pub crm_admin_email: Option<String>,
    pub crm_admin_password: Option<String>,
    pub crm_admin_name: Option<String>,
    pub crm_default_locale: Option<String>,
    pub crm_cors_origins: Option<String>,
    pub crm_static_dir: Option<String>,
    pub crm_timezone: Option<String>,
    /// Hosts accepted by the MCP transport, separated by commas.
    pub crm_mcp_allowed_hosts: Option<String>,
    /// Base URL of the Twenty instance we import from (`CRM_TWENTY_BASE_URL`).
    pub crm_twenty_base_url: Option<String>,
    /// Twenty API key (`CRM_TWENTY_API_KEY`). Never logged, never persisted.
    pub crm_twenty_api_key: Option<String>,
    pub billing_mode: Option<String>,
    pub stripe_secret_key: Option<String>,
    pub stripe_webhook_secret: Option<String>,
    pub stripe_publishable_key: Option<String>,
    /// JSON map: pack_id -> {"price_id":"price_...","credits":N}.
    pub stripe_credit_packs: Option<String>,
    pub clerk_jwks_url: Option<String>,
    pub clerk_issuer: Option<String>,
    pub clerk_authorized_parties: Option<String>,
    pub clerk_secret_key: Option<String>,
}

/// Validated runtime configuration. Secrets are never exposed through `Debug`.
#[derive(Clone)]
pub struct Config {
    /// Address the HTTP listener binds to (`CRM_BIND`).
    pub bind: SocketAddr,
    /// MongoDB connection string (`MONGODB_URI`).
    pub mongodb_uri: String,
    /// MongoDB database name (`MONGODB_DB`).
    pub mongodb_db: String,
    jwt_secret: String,
    /// Bootstrap admin email (`CRM_ADMIN_*`, optional until seeding exists).
    pub admin_email: Option<String>,
    /// Bootstrap admin password (`CRM_ADMIN_*`).
    pub admin_password: Option<String>,
    /// Bootstrap admin display name (`CRM_ADMIN_*`).
    pub admin_name: Option<String>,
    /// Default UI locale (`CRM_DEFAULT_LOCALE`).
    pub default_locale: String,
    /// Allowed browser origins for development CORS (`CRM_CORS_ORIGINS`).
    pub cors_origins: Vec<String>,
    /// Directory with the built SPA (`CRM_STATIC_DIR`, default `../app/dist`).
    pub static_dir: PathBuf,
    /// Zona horaria del equipo (`CRM_TIMEZONE`, por defecto `Europe/Madrid`).
    ///
    /// El calendario y las «próximas acciones» agrupan por **día local**, no por
    /// día UTC: en Madrid una tarea a las 23:30 UTC es del día siguiente, y
    /// agrupar en UTC la ponía en «Hoy» con fecha de mañana.
    pub timezone: chrono_tz::Tz,
    /// Whether managed billing integrations may be constructed.
    pub billing_mode: BillingMode,
    pub clerk_jwks_url: Option<String>,
    pub clerk_issuer: Option<String>,
    pub clerk_authorized_parties: Vec<String>,
    clerk_secret_key: Option<String>,
    stripe_secret_key: Option<String>,
    stripe_webhook_secret: Option<String>,
    stripe_publishable_key: Option<String>,
    stripe_credit_packs: BTreeMap<String, CreditPack>,
    /// Hosts accepted by the MCP transport (`CRM_MCP_ALLOWED_HOSTS`).
    ///
    /// rmcp rejects any `Host` header outside this list (DNS-rebinding guard).
    /// When it is not set, the hosts of `CRM_CORS_ORIGINS` are used plus the
    /// loopback names, so a local `npm run dev` works and a public deployment
    /// only has to declare its own domain.
    pub mcp_allowed_hosts: Vec<String>,
    /// Base URL of the Twenty instance used by the importer (`CRM_TWENTY_BASE_URL`).
    ///
    /// Optional: without it the import screen reports the source as not
    /// configured instead of failing at startup. A CRM that never imports from
    /// Twenty must not need the variable.
    pub twenty_base_url: Option<String>,
    /// Twenty API key (`CRM_TWENTY_API_KEY`).
    twenty_api_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CreditPack {
    pub price_id: String,
    pub credits: u64,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("mongodb_db", &self.mongodb_db)
            .field("mongodb_uri", &"<redacted>")
            .field("jwt_secret", &"<redacted>")
            .field("admin_email", &self.admin_email)
            .field(
                "admin_password",
                &self.admin_password.as_ref().map(|_| "<redacted>"),
            )
            .field("admin_name", &self.admin_name)
            .field("default_locale", &self.default_locale)
            .field("cors_origins", &self.cors_origins)
            .field("static_dir", &self.static_dir)
            .field("timezone", &self.timezone.name())
            .field("billing_mode", &self.billing_mode)
            .field("twenty_base_url", &self.twenty_base_url)
            .field(
                "twenty_api_key",
                &self.twenty_api_key.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl Config {
    /// Reads `.env` (ignored when absent, the real environment wins) and the
    /// process environment, then validates the result.
    pub fn load() -> Result<Self, AppError> {
        // A missing file is fine: in production the variables come from the
        // orchestrator. Existing values in the environment are never overridden.
        let _ = dotenvy::dotenv();

        let raw: ConfigInput = envy::from_env().map_err(|err| {
            AppError::config(format!(
                "no se pudieron leer las variables de entorno: {err}"
            ))
        })?;

        Self::from_input(raw)
    }

    /// Same validation as [`Config::load`] over already collected values.
    ///
    /// `main` always goes through `load`; integration tests use this one so
    /// they never mutate the process environment (global and shared by the
    /// harness' threads).
    pub fn from_input(raw: ConfigInput) -> Result<Self, AppError> {
        let mongodb_uri = raw
            .mongodb_uri
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                AppError::config(
                    "falta MONGODB_URI. Define la cadena de conexión, p. ej. \
                     MONGODB_URI=mongodb://127.0.0.1:27027 (ver code/api/.env.example).",
                )
            })?;

        let jwt_secret = raw
            .crm_jwt_secret
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                AppError::config(
                    "falta CRM_JWT_SECRET. Genera uno con \
                     `openssl rand -base64 48` y guárdalo en .env (nunca en git).",
                )
            })?;

        if jwt_secret.len() < MIN_JWT_SECRET_BYTES {
            return Err(AppError::config(format!(
                "CRM_JWT_SECRET es demasiado corto: {} bytes, mínimo {} bytes (HS256). \
                 Genera uno con `openssl rand -base64 48`.",
                jwt_secret.len(),
                MIN_JWT_SECRET_BYTES
            )));
        }

        let bind_raw = raw
            .crm_bind
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("0.0.0.0:8090");

        let bind: SocketAddr = bind_raw.parse().map_err(|_| {
            AppError::config(format!(
                "CRM_BIND no es una dirección válida: {bind_raw:?}. \
                 Usa el formato IP:PUERTO, p. ej. 0.0.0.0:8090."
            ))
        })?;

        let mongodb_db = raw
            .mongodb_db
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "crm".to_owned());

        let default_locale = raw
            .crm_default_locale
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "es".to_owned());

        let cors_origins = raw
            .crm_cors_origins
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();

        let static_dir = raw
            .crm_static_dir
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_STATIC_DIR.to_owned())
            .into();

        // Zona horaria del equipo: afecta a qué día pertenece una acción. Un
        // valor inválido no se ignora en silencio (seguiría agrupando en UTC y
        // nadie sabría por qué), se rechaza al arrancar.
        let timezone_raw = raw
            .crm_timezone
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_TIMEZONE.to_owned());
        let timezone: chrono_tz::Tz = timezone_raw.parse().map_err(|_| {
            AppError::config(format!(
                "CRM_TIMEZONE no es una zona IANA válida: {timezone_raw:?}. \
                 Usa un nombre de la base IANA, p. ej. Europe/Madrid."
            ))
        })?;

        let billing_mode = BillingMode::parse(
            raw.billing_mode
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("self_hosted"),
        )?;
        let stripe_secret_key = normalize_optional(raw.stripe_secret_key);
        let stripe_webhook_secret = normalize_optional(raw.stripe_webhook_secret);
        let stripe_publishable_key = normalize_optional(raw.stripe_publishable_key);
        let stripe_credit_packs = parse_credit_packs(raw.stripe_credit_packs)?;
        let clerk_jwks_url = normalize_optional(raw.clerk_jwks_url);
        let clerk_issuer = normalize_optional(raw.clerk_issuer);
        let clerk_authorized_parties = raw
            .clerk_authorized_parties
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let clerk_secret_key = normalize_optional(raw.clerk_secret_key);
        if billing_mode == BillingMode::Managed {
            let missing = [
                ("CLERK_SECRET_KEY", clerk_secret_key.is_none()),
                ("CLERK_JWKS_URL", clerk_jwks_url.is_none()),
                ("CLERK_ISSUER", clerk_issuer.is_none()),
                (
                    "CLERK_AUTHORIZED_PARTIES",
                    clerk_authorized_parties.is_empty(),
                ),
            ]
            .into_iter()
            .filter_map(|(name, missing)| missing.then_some(name))
            .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Err(AppError::config(format!(
                    "BILLING_MODE=managed requiere estas variables de Clerk: {}. Obtén CLERK_SECRET_KEY en Clerk Dashboard → API Keys → Secret keys; CLERK_JWKS_URL y CLERK_ISSUER en JWT Templates / configuración de la instancia; y CLERK_AUTHORIZED_PARTIES en la configuración de dominios autorizados. Inyecta los valores desde el proveedor de despliegue.",
                    missing.join(", ")
                )));
            }
            if !clerk_jwks_url
                .as_deref()
                .is_some_and(|url| url.starts_with("https://"))
            {
                return Err(AppError::config(
                    "CLERK_JWKS_URL debe ser una URL HTTPS de la instancia Clerk.",
                ));
            }
            if !clerk_issuer
                .as_deref()
                .is_some_and(|issuer| issuer.starts_with("https://"))
            {
                return Err(AppError::config(
                    "CLERK_ISSUER debe ser el issuer HTTPS exacto de la instancia Clerk.",
                ));
            }
        }

        let mcp_allowed_hosts = match raw.crm_mcp_allowed_hosts.as_deref() {
            Some(raw) => raw
                .split(',')
                .map(str::trim)
                .filter(|host| !host.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            None => {
                let mut hosts = vec![
                    "localhost".to_owned(),
                    "127.0.0.1".to_owned(),
                    "::1".to_owned(),
                ];
                for origin in &cors_origins {
                    let Some(host) = host_of_origin(origin) else {
                        continue;
                    };
                    if !hosts.contains(&host) {
                        hosts.push(host);
                    }
                }
                hosts
            }
        };

        Ok(Self {
            bind,
            mongodb_uri,
            mongodb_db,
            jwt_secret,
            admin_email: normalize_optional(raw.crm_admin_email),
            admin_password: normalize_optional(raw.crm_admin_password),
            admin_name: normalize_optional(raw.crm_admin_name),
            default_locale,
            cors_origins,
            static_dir,
            timezone,
            billing_mode,
            stripe_secret_key,
            stripe_webhook_secret,
            stripe_publishable_key,
            stripe_credit_packs,
            clerk_jwks_url,
            clerk_issuer,
            clerk_authorized_parties,
            clerk_secret_key,
            mcp_allowed_hosts,
            twenty_base_url: normalize_optional(raw.crm_twenty_base_url)
                .map(|url| url.trim_end_matches('/').to_owned()),
            twenty_api_key: normalize_optional(raw.crm_twenty_api_key),
        })
    }

    /// Twenty API key. Accessor (not a public field) so `Debug` and struct
    /// dumps cannot print it by accident.
    pub fn twenty_api_key(&self) -> Option<&str> {
        self.twenty_api_key.as_deref()
    }

    pub fn stripe_secret_key(&self) -> Option<&str> {
        self.stripe_secret_key.as_deref()
    }
    pub fn stripe_webhook_secret(&self) -> Option<&str> {
        self.stripe_webhook_secret.as_deref()
    }
    pub fn stripe_publishable_key(&self) -> Option<&str> {
        self.stripe_publishable_key.as_deref()
    }
    pub fn credit_pack(&self, pack_id: &str) -> Option<&CreditPack> {
        self.stripe_credit_packs.get(pack_id)
    }

    pub fn credit_pack_ids(&self) -> impl Iterator<Item = &str> {
        self.stripe_credit_packs.keys().map(String::as_str)
    }

    /// JWT signing secret. Kept behind an accessor so it cannot be logged by
    /// accident through `Debug` or a struct dump.
    pub fn jwt_secret(&self) -> &str {
        &self.jwt_secret
    }

    pub fn clerk_secret_key(&self) -> Option<&str> {
        self.clerk_secret_key.as_deref()
    }
}

fn parse_credit_packs(raw: Option<String>) -> Result<BTreeMap<String, CreditPack>, AppError> {
    let Some(raw) = normalize_optional(raw) else {
        return Ok(BTreeMap::new());
    };
    let packs: BTreeMap<String, CreditPack> = serde_json::from_str(&raw)
        .map_err(|_| AppError::config("STRIPE_CREDIT_PACKS debe ser JSON válido."))?;
    if packs.is_empty()
        || packs.iter().any(|(id, pack)| {
            id.trim().is_empty() || !pack.price_id.starts_with("price_") || pack.credits == 0
        })
    {
        return Err(AppError::config(
            "STRIPE_CREDIT_PACKS contiene packs inválidos: id no vacío, price_id price_... y credits > 0.",
        ));
    }
    Ok(packs)
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Host of an origin (`https://crm.example.com:8443/x` → `crm.example.com:8443`).
///
/// Only used to build the MCP allow-list, so it stays deliberately simple: no
/// punycode, no IPv6 brackets beyond what the URL already carries.
fn host_of_origin(origin: &str) -> Option<String> {
    let without_scheme = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin);
    let host = without_scheme.split('/').next().unwrap_or_default().trim();
    if host.is_empty() {
        return None;
    }
    Some(host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> ConfigInput {
        ConfigInput {
            mongodb_uri: Some("mongodb://127.0.0.1:27027".into()),
            crm_jwt_secret: Some("a-secret-with-at-least-32-bytes-long".into()),
            ..ConfigInput::default()
        }
    }

    #[test]
    fn billing_defaults_to_self_hosted_without_wallet_configuration() {
        let config = Config::from_input(input()).unwrap();
        assert_eq!(config.billing_mode, BillingMode::SelfHosted);
    }

    #[test]
    fn billing_mode_selects_managed_explicitly() {
        let config = Config::from_input(ConfigInput {
            billing_mode: Some("managed".into()),
            stripe_secret_key: Some("sk_test_config_only".into()),
            stripe_webhook_secret: Some("whsec_config_only".into()),
            stripe_credit_packs: Some(
                r#"{"starter":{"price_id":"price_approved_test","credits":100}}"#.into(),
            ),
            clerk_secret_key: Some("sk_test_config_only".into()),
            clerk_jwks_url: Some("https://clerk.example/.well-known/jwks.json".into()),
            clerk_issuer: Some("https://clerk.example".into()),
            clerk_authorized_parties: Some("https://crm.example.com".into()),
            ..input()
        })
        .unwrap();
        assert_eq!(config.billing_mode, BillingMode::Managed);
    }

    #[test]
    fn invalid_billing_mode_fails_at_startup() {
        let error = Config::from_input(ConfigInput {
            billing_mode: Some("stripe".into()),
            ..input()
        })
        .unwrap_err();
        assert!(error.to_string().contains("BILLING_MODE"));
    }
}
