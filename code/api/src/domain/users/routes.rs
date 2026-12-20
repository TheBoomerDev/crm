//! Rutas de administración de usuarios (docs/API.md §Usuarios).
//!
//! | Método | Ruta | Efecto |
//! |---|---|---|
//! | `GET`    | `/api/users`                   | Lista con `?q=&active=&cursor=&limit=` |
//! | `POST`   | `/api/users`                   | Alta; sin contraseña genera temporal (`201`) |
//! | `PATCH`  | `/api/users/:id`               | `name`, `role`, `locale`, `active` |
//! | `POST`   | `/api/users/:id/reset-password`| Temporal nueva, una sola vez |
//!
//! **Todas exigen [`RequireAdmin`]**: el extractor es el argumento del handler,
//! así que una ruta nueva no puede olvidarse de la comprobación. Un `member`
//! recibe `403 forbidden` antes de que el handler se ejecute.
//!
//! No hay `DELETE`: desactivar es `PATCH {"active": false}`, conserva autoría e
//! histórico y sube `token_version`.
//!
//! Los rechazos de `Json`/`Query` (campo desconocido, JSON roto, query
//! malformada) se traducen al cuerpo de error uniforme de API.md en vez de
//! dejar el texto plano de axum.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};

use crate::auth::RequireAdmin;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{
    CreateUser, CreatedUser, ResetPassword, ResetPasswordResult, UpdateUser, UserFilters, UserList,
};
use super::model::AdminUser;
use super::service::UserService;

/// Router del agregado, pensado para montarse bajo `/api` (deja `/api/users`).
pub fn users_routes() -> Router<AppState> {
    Router::new()
        .route("/users", get(list_users).post(create_user))
        .route("/users/{id}", patch(update_user))
        .route("/users/{id}/reset-password", post(reset_user_password))
}

/// `GET /api/users` — listado paginado, sin secretos.
async fn list_users(
    RequireAdmin(_admin): RequireAdmin,
    State(state): State<AppState>,
    query: Result<Query<UserFilters>, QueryRejection>,
) -> Result<Json<UserList>, AppError> {
    let Query(filters) = query.map_err(query_rejection)?;
    let page = UserService::from_db(&state.db)
        .list_with_filters(filters)
        .await?;

    Ok(Json(page))
}

/// `POST /api/users` — alta. Devuelve `temporary_password` solo si no vino una
/// contraseña.
async fn create_user(
    RequireAdmin(admin): RequireAdmin,
    State(state): State<AppState>,
    payload: Result<Json<CreateUser>, JsonRejection>,
) -> Result<(StatusCode, Json<CreatedUser>), AppError> {
    let Json(input) = payload.map_err(json_rejection)?;

    let (user, temporary_password) = UserService::from_db(&state.db)
        .create(input, &admin.id)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedUser {
            user: AdminUser::from_user(&user),
            temporary_password,
        }),
    ))
}

/// `PATCH /api/users/:id` — edición parcial y desactivación.
async fn update_user(
    RequireAdmin(admin): RequireAdmin,
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<UpdateUser>, JsonRejection>,
) -> Result<Json<AdminUser>, AppError> {
    let Json(patch) = payload.map_err(json_rejection)?;

    let user = UserService::from_db(&state.db)
        .update(&id, patch, &admin.id)
        .await?;

    Ok(Json(AdminUser::from_user(&user)))
}

/// `POST /api/users/:id/reset-password` — temporal nueva, una sola entrega.
///
/// El cuerpo es opcional (`{}` o ausente). Si viene con campos se rechaza: la
/// contraseña la elige el servidor, no el cliente.
async fn reset_user_password(
    RequireAdmin(admin): RequireAdmin,
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Option<Json<ResetPassword>>, JsonRejection>,
) -> Result<Json<ResetPasswordResult>, AppError> {
    // El cuerpo es opcional; si viene, solo `{}` es válido.
    let _body = payload.map_err(json_rejection)?;

    let (user, temporary_password) = UserService::from_db(&state.db)
        .reset_password(&id, &admin.id)
        .await?;

    Ok(Json(ResetPasswordResult {
        user: AdminUser::from_user(&user),
        temporary_password,
    }))
}

/// Cuerpo JSON inválido → `400 validation_failed` con el motivo de serde.
fn json_rejection(rejection: JsonRejection) -> AppError {
    super::bad_request(
        "validation_failed",
        format!("cuerpo JSON inválido: {}", rejection.body_text()),
    )
}

/// Query inválida (campo desconocido, `limit` no numérico...) → `400`.
fn query_rejection(rejection: QueryRejection) -> AppError {
    super::bad_request(
        "validation_failed",
        format!("filtros inválidos: {}", rejection.body_text()),
    )
}
