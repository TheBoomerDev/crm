//! Servicio de `api_keys`: generación del secreto y reglas.
//!
//! Todo lo que una key puede o no puede ser pasa por aquí; las rutas son una
//! capa fina, y el extractor de autenticación solo lee. Las reglas, una a una:
//!
//! 1. **Formato** `crm_<env>_<prefix>_<secret>` (ARQUITECTURA §6). `env` es
//!    `live` en producción y `test` en cualquier otro caso —el mismo criterio
//!    que [`crate::auth::Environment`] usa para las cookies—. `secret` son 32
//!    bytes aleatorios en base64url (43 caracteres): el hash solo protege si el
//!    espacio de búsqueda es enorme.
//! 2. **En la base solo `prefix` y `key_hash`** (SHA-256 del token completo). El
//!    token en claro se devuelve una vez, en la respuesta del alta, y no se
//!    guarda en ningún sitio: no hay recuperación.
//! 3. **Scopes explícitos y no vacíos.** `admin` implica `read` y `write`;
//!    `write` **no** implica `read` (mínimo privilegio: una key creada para
//!    empujar datos no debe poder leer toda la cartera). Solo un administrador
//!    puede acuñar una key con scope `admin`.
//! 4. **Prefijo único.** El índice `api_keys_prefix_unique` decide; si choca se
//!    genera otro (tres intentos y error interno: la probabilidad es ínfima).
//! 5. **Revocar es idempotente** y solo puede hacerlo el dueño o un admin. La
//!    fila se conserva con `revoked_at`: el histórico de qué key existió no se
//!    pierde.
//!
//! `last_used_at` no se toca aquí: lo escribe el extractor de autenticación
//! (como máximo una vez por minuto) en el mismo camino que verifica la key.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mongodb::Database;
use mongodb::bson::DateTime;
use rand::RngCore;
use uuid::Uuid;

use crate::auth::{API_KEY_TOKEN_PREFIX, Environment, Scope, hash_api_key};
use crate::error::AppError;

use super::dto::{ApiKeyList, CreateApiKey};
use super::model::{ApiKey, MAX_NAME_CHARS};
use super::repo::{ApiKeyRepo, InsertOutcome};
use super::{bad_request, forbidden, not_found};
use crate::domain::users::rule_violation;

/// Entropía del secreto: 256 bits, el mismo orden que el refresh token.
pub const SECRET_BYTES: usize = 32;

/// Caracteres hex del identificador aleatorio del prefijo (4 bytes).
///
/// 8 hex = 4 300 millones de combinaciones por entorno; con el índice único y
/// el reintento del servicio, una colisión es un no-problema.
pub const PREFIX_RANDOM_HEX_CHARS: usize = 8;

/// Intentos de prefijo antes de rendirse con un error interno.
const PREFIX_ATTEMPTS: usize = 3;

/// Una key recién generada: lo que se guarda (`prefix`) y lo que se entrega una
/// sola vez (`token`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedKey {
    /// `crm_<env>_<random>`: va a `api_keys.prefix`.
    pub prefix: String,
    /// Key completa (`prefix_secret`); solo se entrega en el alta.
    pub token: String,
}

/// Genera una key para el entorno `env` (`live` o `test`).
pub fn generate_key(env: &str) -> GeneratedKey {
    let mut prefix_bytes = [0_u8; PREFIX_RANDOM_HEX_CHARS / 2];
    rand::rng().fill_bytes(&mut prefix_bytes);

    let mut secret_bytes = [0_u8; SECRET_BYTES];
    rand::rng().fill_bytes(&mut secret_bytes);

    let prefix = format!("{API_KEY_TOKEN_PREFIX}{env}_{}", hex::encode(prefix_bytes));
    let secret = URL_SAFE_NO_PAD.encode(secret_bytes);

    GeneratedKey {
        token: format!("{prefix}_{secret}"),
        prefix,
    }
}

/// Etiqueta de entorno del proceso: `live` solo con `CRM_ENV=prod`.
///
/// `Config` no expone un flag de entorno (el mismo caso que
/// `auth::routes::cookie_environment`), así que se lee la variable y se delega
/// en [`Environment::from_label`]: un valor desconocido —o ausente— es
/// desarrollo, nunca "producción" por accidente.
pub fn environment_label() -> &'static str {
    match std::env::var("CRM_ENV") {
        Ok(label) => environment_label_for(&label),
        Err(_) => "test",
    }
}

/// Traduce una etiqueta de entorno a la parte `<env>` de la key.
pub fn environment_label_for(label: &str) -> &'static str {
    if Environment::from_label(label).is_prod() {
        "live"
    } else {
        "test"
    }
}

/// Servicio del agregado `api_keys`.
#[derive(Debug, Clone)]
pub struct ApiKeyService {
    repo: ApiKeyRepo,
    db: Option<Database>,
}

impl ApiKeyService {
    /// Servicio sobre un repositorio ya construido.
    pub fn new(repo: ApiKeyRepo) -> Self {
        Self { repo, db: None }
    }

    /// Servicio sobre una base de datos (atajo para las rutas y los tests).
    pub fn from_db(db: &Database) -> Self {
        let mut service = Self::new(ApiKeyRepo::new(db));
        service.db = Some(db.clone());
        service
    }

    /// Repositorio subyacente (lo usan los tests de `last_used_at`).
    pub fn repo(&self) -> &ApiKeyRepo {
        &self.repo
    }

    /// Crea una key para `owner_id` y devuelve `(documento, token completo)`.
    ///
    /// El token es la única copia en claro que existirá jamás: la respuesta del
    /// alta lo entrega y la base solo guarda `prefix` + `key_hash`.
    pub async fn create(
        &self,
        input: CreateApiKey,
        owner_id: &str,
        owner_is_admin: bool,
    ) -> Result<(ApiKey, String), AppError> {
        self.create_attributed(input, owner_id, owner_is_admin, owner_id)
            .await
    }

    /// Igual que [`Self::create`] pero dejando constancia de quién la emitió.
    ///
    /// Un administrador que emite la key de un agente no es el dueño: `user_id`
    /// atribuye las escrituras del agente y `created_by` responde a "¿quién dio
    /// esta credencial?", que es la pregunta de una auditoría.
    pub async fn create_attributed(
        &self,
        input: CreateApiKey,
        owner_id: &str,
        owner_is_admin: bool,
        created_by: &str,
    ) -> Result<(ApiKey, String), AppError> {
        let name = normalize_name(&input.name)?;
        let scopes = normalize_scopes(input.scopes, owner_is_admin)?;

        let env = environment_label();
        let now = DateTime::now();

        for attempt in 1..=PREFIX_ATTEMPTS {
            let generated = generate_key(env);
            let key = ApiKey {
                id: Uuid::now_v7().to_string(),
                name: name.clone(),
                prefix: generated.prefix.clone(),
                key_hash: hash_api_key(&generated.token),
                scopes: scopes.clone(),
                user_id: owner_id.to_owned(),
                created_by: actor_id(created_by),
                last_used_at: None,
                revoked_at: None,
                created_at: now,
            };

            match self.repo.insert(&key).await? {
                InsertOutcome::Inserted => return Ok((key, generated.token)),
                InsertOutcome::DuplicatePrefix => {
                    tracing::warn!(
                        attempt,
                        prefix = %generated.prefix,
                        "prefijo de API key ya existente; se genera otro"
                    );
                }
            }
        }

        Err(AppError::internal(
            "no se pudo generar un prefijo de API key libre; vuelve a intentarlo",
        ))
    }

    pub async fn create_for_agent(
        &self,
        mut input: CreateApiKey,
        owner_id: &str,
        actor_id: &str,
    ) -> Result<(ApiKey, String), AppError> {
        let db = self.db.as_ref().ok_or_else(|| {
            rule_violation("crear una API key de agente requiere el servicio con base de datos")
        })?;
        let owner = crate::domain::users::service::UserService::from_db(db)
            .get(owner_id)
            .await?;
        if !owner.kind.is_agent() {
            return Err(rule_violation(
                "las API keys de agentes requieren una cuenta de tipo agent",
            ));
        }
        if !owner.active {
            return Err(rule_violation(
                "no se puede emitir una API key para un agente desactivado",
            ));
        }
        input.name = format!("{} · {}", owner.name, input.name);
        self.create_attributed(input, owner_id, false, actor_id)
            .await
    }

    /// Keys visibles para `viewer_id`: las propias, o todas si es admin.
    pub async fn list(&self, viewer_id: &str, include_all: bool) -> Result<ApiKeyList, AppError> {
        let items = if include_all {
            self.repo.list_all().await?
        } else {
            self.repo.list_for_user(viewer_id).await?
        };

        Ok(ApiKeyList::from_items(items))
    }

    /// Revoca una key. `404` si no existe; `403` si no es del llamante y no es
    /// admin. Revocar dos veces devuelve la misma fila sin tocar `revoked_at`.
    pub async fn revoke(
        &self,
        id: &str,
        actor_id: &str,
        allow_any: bool,
    ) -> Result<ApiKey, AppError> {
        let key = self.repo.get(id).await?.ok_or_else(|| not_found(id))?;

        if !allow_any && key.user_id != actor_id {
            tracing::debug!(
                key_id = id,
                actor = actor_id,
                owner = %key.user_id,
                "intento de revocar una API key ajena"
            );
            return Err(forbidden("no puedes revocar una API key de otro usuario"));
        }

        self.repo
            .revoke(id, DateTime::now())
            .await?
            .ok_or_else(|| not_found(id))
    }
}

/// Nombre visible: sin espacios de sobra, no vacío y acotado.
fn normalize_name(raw: &str) -> Result<String, AppError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");

    if name.is_empty() {
        return Err(bad_request(
            "validation_failed",
            "el nombre de la API key no puede estar vacío",
        ));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("el nombre de la API key no puede pasar de {MAX_NAME_CHARS} caracteres"),
        ));
    }

    Ok(name)
}

/// Scopes pedidos: sin duplicados, sin lista vacía y `admin` solo para admins.
///
/// No se reescriben: si el cliente pide solo `write`, la key tiene solo
/// `write` —`write` no implica `read`—, y si pide `admin` el extractor ya lo
/// interpreta como ambos.
fn normalize_scopes(raw: Vec<Scope>, owner_is_admin: bool) -> Result<Vec<Scope>, AppError> {
    let mut scopes: Vec<Scope> = Vec::new();
    for scope in raw {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }

    if scopes.is_empty() {
        return Err(bad_request(
            "validation_failed",
            "`scopes` no puede estar vacío: elige al menos `read` o `write`",
        ));
    }

    if scopes.contains(&Scope::Admin) && !owner_is_admin {
        return Err(forbidden(
            "solo un administrador puede crear una API key con scope `admin`",
        ));
    }

    Ok(scopes)
}

/// Autoría: `None` cuando no hay actor (no debería ocurrir por HTTP).
fn actor_id(actor: &str) -> Option<String> {
    let actor = actor.trim();
    if actor.is_empty() {
        None
    } else {
        Some(actor.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::extractors::{API_KEY_MIN_SECRET_CHARS, parse_api_key};

    #[test]
    fn a_generated_key_matches_the_documented_format() {
        let generated = generate_key("live");

        assert!(
            generated.token.starts_with("crm_live_"),
            "{}",
            generated.token
        );
        assert!(
            generated
                .token
                .starts_with(&format!("{}_", generated.prefix)),
            "{}",
            generated.token
        );
        assert_eq!(
            generated.prefix.len(),
            "crm_live_".len() + PREFIX_RANDOM_HEX_CHARS
        );

        // El extractor de autenticación lo acepta: formato y umbral de secreto.
        let parts = parse_api_key(&generated.token).expect("key bien formada");
        assert_eq!(parts.prefix, generated.prefix);
        assert!(parts.secret.len() >= API_KEY_MIN_SECRET_CHARS);
        assert_eq!(parts.secret.len(), 43, "32 bytes en base64url sin relleno");
    }

    #[test]
    fn two_generated_keys_never_repeat() {
        let first = generate_key("test");
        let second = generate_key("test");

        assert_ne!(first.prefix, second.prefix);
        assert_ne!(first.token, second.token);
    }

    #[test]
    fn the_environment_label_only_says_live_in_production() {
        assert_eq!(environment_label_for("prod"), "live");
        assert_eq!(environment_label_for("PRODUCTION"), "live");
        assert_eq!(environment_label_for("dev"), "test");
        assert_eq!(environment_label_for("prod-ish"), "test");
        assert_eq!(environment_label_for(""), "test");
    }

    #[test]
    fn the_hash_covers_the_whole_key_so_the_prefix_cannot_be_recombined() {
        let generated = generate_key("test");
        let hash = hash_api_key(&generated.token);

        assert_eq!(hash.len(), 64);
        assert!(!hash.contains(&generated.token));
        assert_ne!(
            hash,
            hash_api_key(&generated.prefix),
            "el prefijo solo no basta"
        );
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(normalize_name("  Hermes   agent ").unwrap(), "Hermes agent");

        let empty = normalize_name("   ").expect_err("vacío");
        assert_eq!(empty.code, "validation_failed");

        let too_long = normalize_name(&"a".repeat(MAX_NAME_CHARS + 1)).expect_err("largo");
        assert_eq!(too_long.code, "validation_failed");
        assert_eq!(
            normalize_name(&"a".repeat(MAX_NAME_CHARS)).unwrap().len(),
            100
        );
    }

    #[test]
    fn scopes_are_deduplicated_and_kept_as_requested() {
        let scopes = normalize_scopes(vec![Scope::Write, Scope::Write], false).expect("válido");
        assert_eq!(scopes, vec![Scope::Write], "write no implica read");

        let scopes =
            normalize_scopes(vec![Scope::Read, Scope::Write, Scope::Read], false).expect("válido");
        assert_eq!(scopes, vec![Scope::Read, Scope::Write]);
    }

    #[test]
    fn an_empty_scope_list_is_a_validation_error() {
        let error = normalize_scopes(Vec::new(), true).expect_err("sin scopes");
        assert_eq!(error.status, 400);
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn only_an_admin_can_mint_an_admin_scoped_key() {
        let error = normalize_scopes(vec![Scope::Admin], false).expect_err("member");
        assert_eq!(error.status, 403);
        assert_eq!(error.code, "forbidden");

        let scopes = normalize_scopes(vec![Scope::Admin], true).expect("admin");
        assert_eq!(scopes, vec![Scope::Admin]);
    }
}
