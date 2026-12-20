//! Rutas de gestión de API keys (docs/API.md §Usuarios).
//!
//! | Método | Ruta | Efecto |
//! |---|---|---|
//! | `GET`    | `/api/api-keys`      | Propias; un admin ve todas |
//! | `POST`   | `/api/api-keys`      | `{name, scopes}` → `201` con la key completa **una vez** |
//! | `DELETE` | `/api/api-keys/:id`  | Revoca (`revoked_at`); idempotente |
//!
//! **Todas exigen [`AuthUser`]**: son operaciones de una persona sobre sus
//! credenciales, no de un agente. Una API key no puede gestionar API keys —ni
//! las suyas— porque entonces una key robada podría acuñar reemplazos y
//! sobrevivir a la revocación. La autorización fina (¿es mía?, ¿soy admin?) la
//! decide el servicio, que es donde también vive la regla del scope `admin`.
//!
//! El router declara rutas relativas (`/api-keys`, `/api-keys/{id}`) y se monta
//! bajo `/api` en [`crate::router::build`], igual que `users`.
//!
//! Los rechazos de `Json` (campo desconocido, scope inválido, JSON roto) se
//! traducen al cuerpo de error uniforme de API.md en vez de dejar el texto plano
//! de axum.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};

use crate::auth::{AuthUser, RequireAdmin};
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{ApiKeyList, CreateApiKey, CreatedApiKey};
use super::model::ApiKeySummary;
use super::service::ApiKeyService;

/// Router del agregado, pensado para montarse bajo `/api`.
///
/// `/users/{id}/api-keys` es la puerta de los **agentes IA**: solo un admin
/// emite y lista las credenciales de una cuenta `kind=agent`, y el dueño de la
/// key es el agente (no el admin que pulsa el botón).
pub fn api_keys_routes() -> Router<AppState> {
    Router::new()
        .route("/api-keys", get(list_api_keys).post(create_api_key))
        .route("/api-keys/{id}", delete(revoke_api_key))
        .route(
            "/users/{id}/api-keys",
            get(list_agent_keys).post(create_agent_key),
        )
}

/// `GET /api/api-keys` — las propias; un admin ve todas.
async fn list_api_keys(
    user: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<ApiKeyList>, AppError> {
    let list = ApiKeyService::from_db(&state.db)
        .list(&user.id, user.is_admin())
        .await?;

    Ok(Json(list))
}

/// `POST /api/api-keys` — alta. El `key` completo solo viaja aquí.
async fn create_api_key(
    user: AuthUser,
    State(state): State<AppState>,
    payload: Result<Json<CreateApiKey>, JsonRejection>,
) -> Result<(StatusCode, Json<CreatedApiKey>), AppError> {
    let Json(input) = payload.map_err(json_rejection)?;

    let (api_key, token) = ApiKeyService::from_db(&state.db)
        .create(input, &user.id, user.is_admin())
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedApiKey::new(&api_key, token)),
    ))
}

/// `DELETE /api/api-keys/:id` — revocación lógica.
///
/// Devuelve la ficha con `revoked_at` puesto: el cliente ve el estado nuevo sin
/// tener que volver a listar. Revocar dos veces es `200` con la primera fecha.
async fn revoke_api_key(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ApiKeySummary>, AppError> {
    let revoked = ApiKeyService::from_db(&state.db)
        .revoke(&id, &user.id, user.is_admin())
        .await?;

    Ok(Json(ApiKeySummary::from_api_key(&revoked)))
}

/// `GET /api/users/:id/api-keys` — credenciales de un agente (vista admin).
///
/// `404` si el usuario no existe: un id inventado no debe parecer un agente sin
/// claves.
async fn list_agent_keys(
    RequireAdmin(_admin): RequireAdmin,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ApiKeyList>, AppError> {
    crate::domain::users::UserService::from_db(&state.db)
        .get(&id)
        .await?;

    // `include_all = false` con `viewer_id = id` lista las del agente.
    let list = ApiKeyService::from_db(&state.db).list(&id, false).await?;

    Ok(Json(list))
}

/// `POST /api/users/:id/api-keys` — emite una API key para un agente IA.
///
/// El secreto viaja **una sola vez** en la respuesta; el listado posterior solo
/// muestra `prefix` y metadatos.
async fn create_agent_key(
    RequireAdmin(admin): RequireAdmin,
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<CreateApiKey>, JsonRejection>,
) -> Result<(StatusCode, Json<CreatedApiKey>), AppError> {
    let Json(input) = payload.map_err(json_rejection)?;

    let (api_key, token) = ApiKeyService::from_db(&state.db)
        .create_for_agent(input, &id, &admin.id)
        .await?;

    let body = CreatedApiKey {
        api_key: super::model::ApiKeySummary::from_api_key(&api_key),
        key: token,
    };

    Ok((StatusCode::CREATED, Json(body)))
}

/// Cuerpo JSON inválido → `400 validation_failed` con el motivo de serde.
fn json_rejection(rejection: JsonRejection) -> AppError {
    super::bad_request(
        "validation_failed",
        format!("cuerpo JSON inválido: {}", rejection.body_text()),
    )
}
