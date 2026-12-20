//! Integration tests for the refresh-session lifecycle against a real MongoDB.
//!
//! No mocks: the container comes from [`common::MongoContainer`] (`mongo:7`,
//! ephemeral port, removed on `Drop`). What is exercised here is the exact code
//! the handlers call in F2-03, including the atomic claim that makes rotation
//! safe and the reuse detection that revokes a whole session family.
//!
//! Covered flow (the one in the task):
//! create → find → rotate → reuse the old one (must fail) → revoke all →
//! verify that none of them is valid any more.

mod common;

use chrono::Utc;
use common::MongoContainer;
use crm::auth::session::repo::SessionRepo;
use crm::auth::session::{SESSION_TTL_DAYS, SessionError, hash_refresh_token};

/// Starts a container, waits for `ping`, and returns the repo plus the guard
/// that removes the container when the test ends.
///
/// Each test gets its own container, so the three tests of this binary run in
/// parallel without sharing state; [`MongoContainer`] already retries the port
/// reservation and removes the container on `Drop`.
async fn harness() -> (MongoContainer, SessionRepo) {
    let container = MongoContainer::start();
    container.wait_until_ready().await;

    let client = mongodb::Client::with_uri_str(container.uri())
        .await
        .expect("el cliente debe conectar al contenedor de test");
    let db = client.database("crm_auth_test");

    (container, SessionRepo::new(&db))
}

#[tokio::test]
async fn create_find_rotate_reuse_and_revoke_all() {
    let (container, repo) = harness().await;
    let user = "0190f5a2-0000-7000-8000-000000000001";

    // --- create ---------------------------------------------------------
    let first = repo
        .create(user, Some("Firefox/142"), Some("127.0.0.1"))
        .await
        .expect("crear la sesión");

    assert_eq!(first.session.user_id, user);
    assert_eq!(first.session.refresh_hash, hash_refresh_token(&first.token));
    assert!(
        !first.session.refresh_hash.contains(&first.token),
        "el token en claro no puede estar en la fila"
    );
    assert!(
        first.session.is_active(Utc::now()),
        "una sesión recién creada está viva"
    );
    assert_eq!(
        first.session.expires_at.timestamp_millis() - first.session.created_at.timestamp_millis(),
        chrono::Duration::days(SESSION_TTL_DAYS).num_milliseconds(),
        "30 días de vida"
    );

    // --- find -----------------------------------------------------------
    let found = repo
        .find_by_refresh(&first.token)
        .await
        .expect("buscar")
        .expect("la sesión recién creada debe existir");
    assert_eq!(found.id, first.session.id);
    assert_eq!(found.user_agent.as_deref(), Some("Firefox/142"));

    // --- rotate ---------------------------------------------------------
    let rotated = repo
        .rotate(&first.token, Some("Firefox/142"), Some("127.0.0.1"))
        .await
        .expect("rotar la sesión viva");

    assert_eq!(rotated.previous_id, first.session.id);
    assert_ne!(rotated.token, first.token, "el refresh se renueva");
    assert_eq!(rotated.session.user_id, user);

    let old = repo
        .find_by_refresh(&first.token)
        .await
        .expect("buscar")
        .expect("la fila antigua sigue ahí, revocada");
    assert!(old.is_revoked(), "el refresh anterior queda revocado");
    assert!(!old.is_active(Utc::now()));

    let new = repo
        .find_by_refresh(&rotated.token)
        .await
        .expect("buscar")
        .expect("la sesión nueva existe");
    assert!(new.is_active(Utc::now()), "la sesión nueva está viva");

    // --- reuse the old refresh token ------------------------------------
    let reuse = repo.rotate(&first.token, None, None).await;
    assert!(
        matches!(reuse, Err(SessionError::Reused)),
        "reutilizar el refresh viejo debe fallar como Reused"
    );

    // Reuse is not a normal failure: it revokes every session of that user.
    let after_reuse = repo
        .find_by_refresh(&rotated.token)
        .await
        .expect("buscar")
        .expect("la sesión nueva sigue ahí");
    assert!(
        after_reuse.is_revoked(),
        "detectar reutilización revoca todas las sesiones del usuario"
    );

    // --- revoke all -----------------------------------------------------
    let a = repo.create(user, None, None).await.expect("crear a");
    let b = repo.create(user, None, None).await.expect("crear b");

    assert!(
        repo.revoke(&a.session.id).await.expect("revocar a"),
        "una sesión viva se revoca una vez"
    );
    assert!(
        !repo
            .revoke(&a.session.id)
            .await
            .expect("revocar a otra vez"),
        "revocar dos veces no es un error, pero no revoca nada"
    );

    let revoked = repo.revoke_all_for_user(user).await.expect("revocar todas");
    assert_eq!(revoked, 1, "solo `b` seguía viva");

    for token in [&a.token, &b.token, &rotated.token, &first.token] {
        let session = repo.find_by_refresh(token).await.expect("buscar");
        if let Some(session) = session {
            assert!(
                !session.is_active(Utc::now()),
                "ninguna sesión del usuario puede seguir valiendo"
            );
        }
    }

    // A revoked token is never accepted again, even if it is not swept.
    assert!(matches!(
        repo.rotate(&b.token, None, None).await,
        Err(SessionError::Reused)
    ));

    container.remove();
    assert!(
        !container.exists(),
        "el contenedor de test se elimina siempre"
    );
}

#[tokio::test]
async fn revoke_all_only_touches_one_user() {
    let (container, repo) = harness().await;

    let mine = repo.create("user-a", None, None).await.expect("crear");
    let other = repo.create("user-b", None, None).await.expect("crear");

    let revoked = repo
        .revoke_all_for_user("user-a")
        .await
        .expect("revocar las de user-a");
    assert_eq!(revoked, 1);

    let mine = repo
        .find_by_refresh(&mine.token)
        .await
        .expect("buscar")
        .expect("existe");
    assert!(mine.is_revoked());

    let other_after = repo
        .find_by_refresh(&other.token)
        .await
        .expect("buscar")
        .expect("existe");
    assert!(
        other_after.is_active(Utc::now()),
        "las sesiones de otro usuario no se tocan"
    );

    container.remove();
}

#[tokio::test]
async fn unknown_and_expired_tokens_are_rejected_without_creating_sessions() {
    let (container, repo) = harness().await;
    let user = "user-exp";

    assert!(matches!(
        repo.rotate("token-que-nunca-existió", None, None).await,
        Err(SessionError::NotFound)
    ));

    // Nacida ya caducada: created_at hace 31 días, ttl de 30.
    let expired = repo
        .create_at(
            user,
            None,
            None,
            Utc::now() - chrono::Duration::days(SESSION_TTL_DAYS + 1),
            chrono::Duration::days(SESSION_TTL_DAYS),
        )
        .await
        .expect("crear una sesión caducada");

    assert!(
        !expired.session.is_active(Utc::now()),
        "la sesión nace caducada"
    );
    assert!(
        matches!(
            repo.rotate(&expired.token, None, None).await,
            Err(SessionError::Expired)
        ),
        "un refresh caducado no rota"
    );

    // Nothing was created for that user besides the expired row.
    let purged = repo.purge_expired().await.expect("limpiar caducadas");
    assert!(purged >= 1, "la sesión caducada se borra");
    assert!(
        repo.find_by_refresh(&expired.token)
            .await
            .expect("buscar")
            .is_none(),
        "tras limpiar, el hash ya no está"
    );

    // A live session survives the cleanup.
    let live = repo.create(user, None, None).await.expect("crear viva");
    assert_eq!(repo.purge_expired().await.expect("limpiar"), 0);
    assert!(
        repo.find_by_refresh(&live.token)
            .await
            .expect("buscar")
            .expect("existe")
            .is_active(Utc::now())
    );

    container.remove();
}
