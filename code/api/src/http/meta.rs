//! `GET /api/meta` — what the UI shell needs before it renders anything.
//!
//! Version, default locale and the global counters that the sidebar shows.
//!
//! Los contadores se leen de Mongo en cada petición: cuatro `count_documents`
//! con filtro de no borrados, baratos con los índices de `deleted_at`. Antes
//! estaban cableados a cero «hasta que existieran los dominios»; con datos
//! reales eso hacía que el panel dijera «0 empresas» con miles de filas dentro,
//! es decir, el shell mentía.

use axum::Json;
use axum::extract::State;
use mongodb::bson::{Bson, Document, doc};
use serde::Serialize;

use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct Meta {
    /// Version of the crate (`CARGO_PKG_VERSION`), the same string in the binary
    /// and the image tag.
    pub version: &'static str,
    /// Default locale from `CRM_DEFAULT_LOCALE`; the UI falls back to it.
    pub locale: String,
    pub counters: Counters,
}

/// Global counters for the shell. Solo cuenta lo vivo: lo archivado no sale en
/// las listas y tampoco debe salir aquí.
#[derive(Debug, Default, Serialize)]
pub struct Counters {
    pub companies: u64,
    pub contacts: u64,
    pub deals: u64,
    pub open_actions: u64,
}

/// Filtro de «vivo». `$in: [null]` cubre el campo ausente y el nulo, que es lo
/// que Mongo interpreta igual que el `deleted_at: null` de los índices
/// parciales.
fn alive() -> Document {
    doc! { "deleted_at": { "$in": [Bson::Null] } }
}

async fn count(state: &AppState, collection: &str, filter: Document) -> Result<u64, AppError> {
    state
        .db
        .collection::<Document>(collection)
        .count_documents(filter)
        .await
        .map_err(|error| AppError::internal(format!("no se pudo contar {collection}: {error}")))
}

pub async fn meta(State(state): State<AppState>) -> Result<Json<Meta>, AppError> {
    // Acciones abiertas = tareas pendientes (`kind=task` y `status=open`); las
    // interacciones ya ocurridas no son trabajo por hacer.
    let open_actions = doc! {
        "deleted_at": { "$in": [Bson::Null] },
        "kind": "task",
        "status": "open",
    };

    Ok(Json(Meta {
        version: env!("CARGO_PKG_VERSION"),
        locale: state.config.default_locale.clone(),
        counters: Counters {
            companies: count(&state, "companies", alive()).await?,
            contacts: count(&state, "contacts", alive()).await?,
            deals: count(&state, "deals", alive()).await?,
            open_actions: count(&state, "activities", open_actions).await?,
        },
    }))
}
