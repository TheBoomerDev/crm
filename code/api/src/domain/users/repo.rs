//! Repositorio de `users`: acceso a Mongo y cursor keyset.
//!
//! El repositorio no decide reglas (eso es [`super::service`]): construye
//! filtros, ordena, pagina por `(email, _id)` y escribe. Todas las escrituras
//! devuelven el documento resultante para que el servicio pueda responder con la
//! forma pública sin una segunda lectura.
//!
//! El email llega **ya normalizado**: la normalización es del servicio y este
//! módulo no la repite, para que no existan dos formas canónicas.
//!
//! La paginación es keyset y no `skip`: el listado de usuarios es de solo
//! administración, pero un alta entre dos páginas con `skip` duplicaría o
//! saltaría filas exactamente igual que en el resto de listas.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::TryStreamExt;
use mongodb::bson::{DateTime, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::ReturnDocument;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

use super::bad_request;
use super::model::{COLLECTION, User};

/// Filtros del listado ya validados (los construye
/// [`UserFilters::into_query`](super::dto::UserFilters::into_query)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// Prefijo a buscar en `email` y `name`, sin distinguir mayúsculas.
    pub q: Option<String>,
    /// `Some(true)` solo activos, `Some(false)` solo desactivados.
    pub active: Option<bool>,
}

impl ListFilter {
    /// Traduce el filtro al documento de consulta de Mongo.
    ///
    /// `q` se aplica como `$regex` anclado (`^term`) sobre `email` y `name`: el
    /// índice único de email solo sirve para igualdad, y el listado de usuarios
    /// es un puñado de filas, no una colección grande.
    pub fn to_document(&self) -> Document {
        let mut clauses: Vec<Document> = Vec::new();

        if let Some(active) = self.active {
            clauses.push(doc! { "active": active });
        }
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let pattern = format!("^{}", crate::domain::companies::normalize::escape_regex(q));
            clauses.push(doc! {
                "$or": [
                    { "email": { "$regex": &pattern, "$options": "i" } },
                    { "name": { "$regex": &pattern, "$options": "i" } },
                ],
            });
        }

        match clauses.len() {
            0 => Document::new(),
            1 => clauses.remove(0),
            _ => doc! { "$and": clauses },
        }
    }
}

/// Cursor opaco de paginación: `(email, _id)` de la última fila.
///
/// Orden fijo `email` ascendente y `_id` como desempate; el cursor no lleva el
/// orden porque no hay otro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserCursor {
    pub email: String,
    pub id: String,
}

/// Forma serializada del cursor (base64url para que el cliente lo trate como
/// opaco).
#[derive(Debug, Serialize, Deserialize)]
struct RawCursor {
    e: String,
    i: String,
}

impl UserCursor {
    /// Cursor que continúa después de `user`.
    pub fn from_user(user: &User) -> Self {
        Self {
            email: user.email.clone(),
            id: user.id.clone(),
        }
    }

    /// Serializa a base64url sin relleno.
    pub fn encode(&self) -> String {
        let raw = RawCursor {
            e: self.email.clone(),
            i: self.id.clone(),
        };
        let json = serde_json::to_vec(&raw).expect("el cursor solo contiene tipos serializables");
        URL_SAFE_NO_PAD.encode(json)
    }

    /// Decodifica y valida un cursor recibido del cliente.
    pub fn decode(encoded: &str) -> Result<Self, AppError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded.trim())
            .map_err(|_| invalid_cursor("no es base64url válido"))?;
        let parsed: RawCursor =
            serde_json::from_slice(&bytes).map_err(|_| invalid_cursor("estructura desconocida"))?;

        if parsed.e.trim().is_empty() || parsed.i.trim().is_empty() {
            return Err(invalid_cursor("le falta el email o el id"));
        }

        Ok(Self {
            email: parsed.e,
            id: parsed.i,
        })
    }

    /// Cláusula keyset en el orden propio de `users`.
    fn clause(&self) -> Document {
        doc! {
            "$or": [
                { "email": { "$gt": &self.email } },
                { "email": &self.email, "_id": { "$gt": &self.id } },
            ],
        }
    }
}

fn invalid_cursor(reason: &str) -> AppError {
    bad_request("invalid_cursor", format!("cursor inválido: {reason}"))
}

/// Una página de resultados con su total y el cursor de la siguiente.
///
/// Serializa directamente como `{ "items": [...], "next_cursor": … | null,
/// "total": n }`, la forma que fija API.md §Convenciones.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// `None` cuando no quedan más filas.
    pub next_cursor: Option<String>,
    /// Total de documentos que cumplen el filtro, ignorando el cursor.
    pub total: u64,
}

/// Repositorio de la colección `users`.
#[derive(Debug, Clone)]
pub struct UserRepo {
    collection: Collection<User>,
}

impl UserRepo {
    /// Repositorio sobre la base de datos configurada.
    pub fn new(db: &Database) -> Self {
        Self {
            collection: db.collection(COLLECTION),
        }
    }

    /// Repositorio sobre una colección ya construida (tests y herramientas).
    pub fn from_collection(collection: Collection<User>) -> Self {
        Self { collection }
    }

    /// Colección subyacente, para consultas puntuales de otros agregados.
    pub fn collection(&self) -> &Collection<User> {
        &self.collection
    }

    /// Usuario por `_id`, esté activo o no (los administradores lo ven todo).
    pub async fn get(&self, id: &str) -> Result<Option<User>, AppError> {
        self.collection
            .find_one(doc! { "_id": id })
            .await
            .map_err(|err| database_error("leer", &err))
    }

    /// Usuario con ese email canónico (activo o no). `None` si no existe.
    pub async fn find_by_email(&self, email: &str) -> Result<Option<User>, AppError> {
        self.collection
            .find_one(doc! { "email": email })
            .await
            .map_err(|err| database_error("buscar por email", &err))
    }

    /// Inserta un usuario nuevo.
    ///
    /// Un choque con `users_email_unique` se traduce a `409 conflict`: el índice
    /// es la última palabra incluso si dos altas compiten entre la comprobación
    /// del servicio y la escritura.
    pub async fn insert(&self, user: &User) -> Result<(), AppError> {
        self.collection
            .insert_one(user)
            .await
            .map(|_| ())
            .map_err(|err| {
                if is_duplicate_key(&err) {
                    AppError::conflict(format!(
                        "ya existe un usuario con el email «{}»",
                        user.email
                    ))
                } else {
                    database_error("insertar", &err)
                }
            })
    }

    /// Cuántos administradores activos hay: la regla del último admin la usa
    /// para no dejar el sistema sin quien pueda administrarlo.
    pub async fn count_active_admins(&self) -> Result<u64, AppError> {
        self.collection
            .count_documents(doc! { "role": "admin", "active": true })
            .await
            .map_err(|err| database_error("contar administradores", &err))
    }

    /// Listado con filtros y paginación keyset, ordenado por email ascendente.
    pub async fn list(
        &self,
        filter: &ListFilter,
        cursor: Option<&UserCursor>,
        limit: u32,
    ) -> Result<Page<User>, AppError> {
        let base = filter.to_document();
        let total = self
            .collection
            .count_documents(base.clone())
            .await
            .map_err(|err| database_error("contar", &err))?;

        let page_filter = match cursor {
            Some(cursor) => doc! { "$and": [base, cursor.clause()] },
            None => base,
        };

        // Una fila de más: dice si hay página siguiente sin un count extra.
        let mut items: Vec<User> = self
            .collection
            .find(page_filter)
            .sort(doc! { "email": 1_i32, "_id": 1_i32 })
            .limit(i64::from(limit) + 1)
            .await
            .map_err(|err| database_error("listar", &err))?
            .try_collect()
            .await
            .map_err(|err| database_error("listar", &err))?;

        let has_more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_cursor = if has_more {
            items
                .last()
                .map(|user| UserCursor::from_user(user).encode())
        } else {
            None
        };

        Ok(Page {
            items,
            next_cursor,
            total,
        })
    }

    /// Aplica un `$set` parcial y, si `bump_token_version`, incrementa
    /// `token_version` en la misma escritura.
    ///
    /// Una sola escritura importa: desactivar debe dejar `active=false` y la
    /// versión nueva a la vez, o una petición concurrente podría leer el estado
    /// intermedio.
    pub async fn update(
        &self,
        id: &str,
        set: Document,
        bump_token_version: bool,
    ) -> Result<Option<User>, AppError> {
        let mut update = doc! { "$set": set };
        if bump_token_version {
            update.insert("$inc", doc! { "token_version": 1_i32 });
        }

        self.collection
            .find_one_and_update(doc! { "_id": id }, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|err| database_error("actualizar", &err))
    }

    /// Activa o desactiva un usuario. `bump_token_version` invalida todo lo
    /// emitido (lo usa el servicio al desactivar).
    pub async fn set_active(
        &self,
        id: &str,
        active: bool,
        bump_token_version: bool,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<User>, AppError> {
        let mut set = doc! { "active": active, "updated_at": at };
        if let Some(actor) = actor {
            set.insert("updated_by", actor);
        }

        self.update(id, set, bump_token_version).await
    }

    /// Guarda un hash nuevo, marca `must_change_password` e incrementa
    /// `token_version` (reset de contraseña: cierra las sesiones vivas).
    pub async fn set_credentials(
        &self,
        id: &str,
        password_hash: &str,
        must_change_password: bool,
        actor: Option<&str>,
        at: DateTime,
    ) -> Result<Option<User>, AppError> {
        let mut set = doc! {
            "password_hash": password_hash,
            "must_change_password": must_change_password,
            "updated_at": at,
        };
        if let Some(actor) = actor {
            set.insert("updated_by", actor);
        }

        self.update(id, set, true).await
    }
}

fn is_duplicate_key(error: &mongodb::error::Error) -> bool {
    match error.kind.as_ref() {
        ErrorKind::Write(WriteFailure::WriteError(write)) => write.code == 11000,
        _ => false,
    }
}

fn database_error(operation: &str, error: &mongodb::error::Error) -> AppError {
    AppError::internal(format!(
        "mongo: no se pudo {operation} en «{COLLECTION}»: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use mongodb::bson::Bson;

    use super::*;
    use crate::auth::Role;
    use crate::domain::users::UserKind;

    fn user(email: &str, id: &str) -> User {
        User {
            id: id.to_owned(),
            email: email.to_owned(),
            name: "Test".to_owned(),
            password_hash: String::new(),
            role: Role::Member,
            kind: UserKind::Human,
            locale: "es".to_owned(),
            theme: "system".to_owned(),
            active: true,
            must_change_password: false,
            last_login_at: None,
            token_version: 0,
            created_at: DateTime::from_millis(0),
            updated_at: DateTime::from_millis(0),
            created_by: None,
            updated_by: None,
        }
    }

    #[test]
    fn an_empty_filter_matches_everything() {
        assert!(ListFilter::default().to_document().is_empty());
    }

    #[test]
    fn the_filter_combines_active_and_search_without_colliding_keys() {
        let document = ListFilter {
            q: Some(" marta ".to_owned()),
            active: Some(true),
        }
        .to_document();

        let clauses = document.get_array("$and").expect("dos cláusulas → $and");
        assert_eq!(clauses.len(), 2);
        assert!(clauses.iter().any(|clause| {
            clause
                .as_document()
                .is_some_and(|d| d.get_bool("active") == Ok(true))
        }));

        let search = clauses
            .iter()
            .filter_map(Bson::as_document)
            .find_map(|clause| clause.get_array("$or").ok())
            .expect("la búsqueda vive en su propio $or");
        let pattern = search[0]
            .as_document()
            .and_then(|branch| branch.get_document("email").ok())
            .and_then(|email| email.get_str("$regex").ok());
        assert_eq!(pattern, Some("^marta"));
    }

    #[test]
    fn the_search_escapes_regex_metacharacters() {
        let document = ListFilter {
            q: Some("a.c*(1)".to_owned()),
            active: None,
        }
        .to_document();
        let pattern = document
            .get_array("$or")
            .expect("$or")
            .first()
            .and_then(Bson::as_document)
            .and_then(|branch| branch.get_document("email").ok())
            .and_then(|email| email.get_str("$regex").ok());
        assert_eq!(pattern, Some("^a\\.c\\*\\(1\\)"));
    }

    #[test]
    fn a_cursor_round_trips_and_stays_opaque() {
        let cursor = UserCursor::from_user(&user("marta@acme.es", "0193"));
        let encoded = cursor.encode();

        assert!(
            !encoded.contains("marta@acme.es"),
            "el cursor va codificado"
        );
        assert_eq!(UserCursor::decode(&encoded).expect("válido"), cursor);
    }

    #[test]
    fn a_corrupt_cursor_is_an_invalid_cursor_error() {
        for raw in ["no-es-un-cursor", "e30", "eyJlIjoiIiwiaSI6IiJ9"] {
            let error = UserCursor::decode(raw).expect_err("cursor corrupto");
            assert_eq!(error.code, "invalid_cursor", "{raw}");
        }
    }

    #[test]
    fn the_cursor_clause_walks_forward_with_the_id_as_tie_break() {
        let clause = UserCursor {
            email: "marta@acme.es".to_owned(),
            id: "0193".to_owned(),
        }
        .clause();

        let branches = clause.get_array("$or").expect("$or");
        assert_eq!(branches.len(), 2);
        let first = branches[0].as_document().expect("rama");
        assert_eq!(
            first
                .get_document("email")
                .expect("email")
                .get_str("$gt")
                .expect("comparación"),
            "marta@acme.es"
        );
        let second = branches[1].as_document().expect("rama");
        assert_eq!(
            second
                .get_document("_id")
                .expect("_id")
                .get_str("$gt")
                .expect("comparación"),
            "0193"
        );
    }
}
