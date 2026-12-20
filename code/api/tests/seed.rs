//! Integración de F2-06: bootstrap del admin (`src/seed.rs`) y CLI de
//! operación (`src/cli/`), contra un **MongoDB 7 real**.
//!
//! No hay mocks: cada test arranca su propio contenedor `mongo:7` efímero (el
//! mismo arnés de `tests/common/mod.rs`), aplica los índices de producción y
//! ejercita el código que corre en el binario. El CLI se prueba lanzando el
//! binario compilado (`CARGO_BIN_EXE_crm`), que es la única forma de verificar
//! el contrato de stdout («la temporal se imprime una sola vez»).
//!
//! Cubierto:
//!
//! 1. Primer arranque con `CRM_ADMIN_*` crea exactamente 1 admin Argon2id.
//! 2. Segundo arranque no crea ni duplica ni toca el hash.
//! 3. `users` vacía sin configuración → error que nombra las variables.
//! 4. `users` con filas sin configuración → no falla y no escribe nada.
//! 5. `reset-password` del CLI cambia el hash, sube `token_version` y marca
//!    `must_change_password` solo en el usuario indicado.
//! 6. `version`, `help` y `seed-demo` no necesitan configuración ni Mongo.

mod common;

use std::process::{Command, Output};

use common::MongoContainer;
use mongodb::bson::doc;
use mongodb::{Client, Database};

use crm::auth::password::verify_password;
use crm::config::{Config, ConfigInput};
use crm::db::indexes::ensure_indexes;
use crm::domain::users::{COLLECTION, CreateUser, Role, User, UserRepo, UserService};
use crm::seed::{SeedOutcome, seed_admin};

const SECRET: &str = "seed-tests-secret-0123456789abcdef";
const DATABASE: &str = "crm_seed_test";
const ADMIN_PASSWORD: &str = "clave-admin-2026";
const INITIAL_PASSWORD: &str = "inicial-larga-2026";

// ---------------------------------------------------------------------------
// Arnés
// ---------------------------------------------------------------------------

struct Harness {
    container: MongoContainer,
    db: Database,
}

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;

        let client = Client::with_uri_str(container.uri())
            .await
            .expect("el cliente debe conectar al contenedor de test");
        let db = client.database(DATABASE);

        ensure_indexes(&db)
            .await
            .expect("los índices de MODELO_DATOS §11 deben crearse");

        Self { container, db }
    }

    /// Configuración validada apuntando al contenedor del test.
    fn config(&self, email: Option<&str>, password: Option<&str>) -> Config {
        Config::from_input(ConfigInput {
            mongodb_uri: Some(self.container.uri()),
            mongodb_db: Some(DATABASE.to_owned()),
            crm_jwt_secret: Some(SECRET.to_owned()),
            crm_admin_email: email.map(str::to_owned),
            crm_admin_password: password.map(str::to_owned),
            crm_admin_name: Some("Admin de arranque".to_owned()),
            ..ConfigInput::default()
        })
        .expect("la configuración del test debe ser válida")
    }

    async fn users(&self) -> Vec<User> {
        use futures_util::TryStreamExt;

        self.db
            .collection::<User>(COLLECTION)
            .find(doc! {})
            .await
            .expect("consulta de users")
            .try_collect()
            .await
            .expect("lectura de users")
    }

    async fn user_by_email(&self, email: &str) -> User {
        UserRepo::new(&self.db)
            .find_by_email(email)
            .await
            .expect("búsqueda por email")
            .unwrap_or_else(|| panic!("debe existir el usuario {email}"))
    }

    async fn create_user(&self, email: &str, role: Role, password: &str) -> User {
        let (user, temporary) = UserService::from_db(&self.db)
            .create(
                CreateUser {
                    email: email.to_owned(),
                    name: format!("Usuario {email}"),
                    role: Some(role),
                    kind: None,
                    locale: None,
                    password: Some(password.to_owned()),
                },
                "test",
            )
            .await
            .expect("el usuario de prueba debe crearse");
        assert!(temporary.is_none(), "con contraseña no hay temporal");
        user
    }

    /// Runs the compiled `crm` binary against the test database.
    fn run_cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_crm"))
            .args(args)
            .env("MONGODB_URI", self.container.uri())
            .env("MONGODB_DB", DATABASE)
            .env("CRM_JWT_SECRET", SECRET)
            .env("RUST_LOG", "error")
            .output()
            .expect("el binario crm debe poder ejecutarse")
    }
}

/// Runs the binary with no environment and outside the repo, so a command that
/// needs configuration would fail loudly.
fn run_cli_without_environment(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crm"))
        .args(args)
        .current_dir("/")
        .env_clear()
        .output()
        .expect("el binario crm debe poder ejecutarse")
}

// ---------------------------------------------------------------------------
// seed_admin
// ---------------------------------------------------------------------------

#[tokio::test]
async fn first_boot_creates_exactly_one_argon2id_admin() {
    let harness = Harness::start().await;
    let config = harness.config(Some("  Admin@Example.COM "), Some(ADMIN_PASSWORD));

    let outcome = seed_admin(&harness.db, &config)
        .await
        .expect("el primer arranque debe crear el admin");

    let SeedOutcome::Created { email, id } = outcome else {
        panic!("el primer arranque debía crear el admin, fue {outcome:?}");
    };
    assert_eq!(email, "admin@example.com", "el email se normaliza");

    let users = harness.users().await;
    assert_eq!(users.len(), 1, "exactamente un usuario");

    let admin = harness.user_by_email("admin@example.com").await;
    assert_eq!(admin.id, id);
    assert_eq!(admin.role, Role::Admin);
    assert!(admin.active, "el admin inicial está activo");
    assert!(!admin.must_change_password);
    assert_eq!(admin.token_version, 0);
    assert_eq!(admin.name, "Admin de arranque");
    assert!(
        admin.password_hash.starts_with("$argon2id$"),
        "hash Argon2id, no {}",
        admin.password_hash
    );
    assert!(
        verify_password(ADMIN_PASSWORD, &admin.password_hash).expect("hash válido"),
        "la contraseña configurada debe verificar"
    );
}

#[tokio::test]
async fn second_boot_does_not_create_duplicate_or_reset_the_password() {
    let harness = Harness::start().await;
    let config = harness.config(Some("admin@example.com"), Some(ADMIN_PASSWORD));

    seed_admin(&harness.db, &config)
        .await
        .expect("primer arranque");
    let first = harness.user_by_email("admin@example.com").await;

    let outcome = seed_admin(&harness.db, &config)
        .await
        .expect("el segundo arranque no puede fallar");

    assert_eq!(
        outcome,
        SeedOutcome::Skipped { users: 1 },
        "el segundo arranque no escribe nada"
    );

    let users = harness.users().await;
    assert_eq!(users.len(), 1, "no se duplica");
    let second = harness.user_by_email("admin@example.com").await;
    assert_eq!(second.id, first.id);
    assert_eq!(
        second.password_hash, first.password_hash,
        "un reinicio no puede resetear la contraseña"
    );
    assert_eq!(second.updated_at, first.updated_at);
    assert_eq!(second.token_version, first.token_version);
}

#[tokio::test]
async fn empty_users_without_configuration_fails_and_names_the_variables() {
    let harness = Harness::start().await;
    let config = harness.config(None, None);

    let error = seed_admin(&harness.db, &config)
        .await
        .expect_err("sin configuración no se puede crear el admin");

    assert_eq!(error.code, "invalid_config");
    assert!(
        error.message.contains("CRM_ADMIN_EMAIL"),
        "el mensaje debe nombrar CRM_ADMIN_EMAIL: {}",
        error.message
    );
    assert!(
        error.message.contains("CRM_ADMIN_PASSWORD"),
        "el mensaje debe nombrar CRM_ADMIN_PASSWORD: {}",
        error.message
    );
    assert!(harness.users().await.is_empty(), "no se escribe nada");
}

#[tokio::test]
async fn existing_users_without_configuration_is_not_an_error_and_changes_nothing() {
    let harness = Harness::start().await;
    let existing = harness
        .create_user("operador@example.com", Role::Admin, INITIAL_PASSWORD)
        .await;

    let outcome = seed_admin(&harness.db, &harness.config(None, None))
        .await
        .expect("con usuarios existentes el seed no necesita configuración");

    assert_eq!(outcome, SeedOutcome::Skipped { users: 1 });
    let users = harness.users().await;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].id, existing.id);
    assert_eq!(
        users[0].password_hash, existing.password_hash,
        "no se resetea nada"
    );
}

#[tokio::test]
async fn a_half_or_invalid_configuration_fails_before_writing() {
    let harness = Harness::start().await;

    // Falta solo la contraseña.
    let error = seed_admin(
        &harness.db,
        &harness.config(Some("admin@example.com"), None),
    )
    .await
    .expect_err("sin contraseña");
    assert!(
        error.message.contains("CRM_ADMIN_PASSWORD"),
        "{}",
        error.message
    );

    // Falta solo el email.
    let error = seed_admin(&harness.db, &harness.config(None, Some(ADMIN_PASSWORD)))
        .await
        .expect_err("sin email");
    assert!(
        error.message.contains("CRM_ADMIN_EMAIL"),
        "{}",
        error.message
    );

    // Email inválido.
    let error = seed_admin(
        &harness.db,
        &harness.config(Some("no-es-un-email"), Some(ADMIN_PASSWORD)),
    )
    .await
    .expect_err("email inválido");
    assert!(
        error.message.contains("CRM_ADMIN_EMAIL"),
        "{}",
        error.message
    );

    // Contraseña por debajo del mínimo de 12 caracteres.
    let error = seed_admin(
        &harness.db,
        &harness.config(Some("admin@example.com"), Some("corta")),
    )
    .await
    .expect_err("contraseña corta");
    assert!(
        error.message.contains("CRM_ADMIN_PASSWORD"),
        "{}",
        error.message
    );
    assert!(!error.message.contains("corta"), "{}", error.message);

    assert!(
        harness.users().await.is_empty(),
        "ningún intento fallido escribe un admin a medias"
    );
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cli_reset_password_changes_hash_and_bumps_token_version_for_the_target_only() {
    let harness = Harness::start().await;
    let target = harness
        .create_user("operador@example.com", Role::Admin, INITIAL_PASSWORD)
        .await;
    let other = harness
        .create_user("otro@example.com", Role::Member, INITIAL_PASSWORD)
        .await;

    // Mayúsculas: el CLI normaliza el email como el login.
    let output = harness.run_cli(&["admin", "reset-password", "--email", "Operador@Example.COM"]);

    let stdout = String::from_utf8(output.stdout).expect("stdout UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert!(output.status.success(), "stderr: {stderr}");

    let temporary = stdout.trim();
    assert_eq!(
        temporary.lines().count(),
        1,
        "stdout lleva solo la temporal: {stdout:?}"
    );
    assert_eq!(
        temporary.chars().count(),
        20,
        "temporal de 20 caracteres: {temporary:?}"
    );
    assert_ne!(temporary, INITIAL_PASSWORD);
    assert!(
        !stdout.contains("argon2") && !stdout.contains("$argon2id$"),
        "el stdout no puede llevar el hash: {stdout}"
    );
    assert!(
        !stderr.contains(temporary),
        "la temporal no se duplica en stderr: {stderr}"
    );

    let repo = UserRepo::new(&harness.db);
    let after = repo
        .get(&target.id)
        .await
        .expect("lectura")
        .expect("el usuario sigue existiendo");

    assert_eq!(
        after.token_version,
        target.token_version + 1,
        "reset sube token_version"
    );
    assert!(
        after.must_change_password,
        "reset marca must_change_password"
    );
    assert_ne!(after.password_hash, target.password_hash, "el hash cambia");
    assert!(
        verify_password(temporary, &after.password_hash).expect("hash válido"),
        "la temporal impresa debe verificar contra el hash guardado"
    );
    assert!(
        !verify_password(INITIAL_PASSWORD, &after.password_hash).expect("hash válido"),
        "la contraseña anterior deja de servir"
    );

    let untouched = repo
        .get(&other.id)
        .await
        .expect("lectura")
        .expect("el otro usuario sigue existiendo");
    assert_eq!(untouched.token_version, other.token_version);
    assert_eq!(untouched.password_hash, other.password_hash);
    assert!(!untouched.must_change_password);
}

#[tokio::test]
async fn serve_exits_one_without_writing_when_admin_configuration_is_missing() {
    let harness = Harness::start().await;

    // `serve` must connect, see `users` empty and stop before binding: exit 1
    // with a message that names both variables, and no half-created admin.
    let output = Command::new(env!("CARGO_BIN_EXE_crm"))
        .arg("serve")
        .env("MONGODB_URI", harness.container.uri())
        .env("MONGODB_DB", DATABASE)
        .env("CRM_JWT_SECRET", SECRET)
        .env("RUST_LOG", "error")
        // Explicitly empty: `Config` normalizes empty to `None`, and dotenv
        // cannot fill them behind our back.
        .env("CRM_ADMIN_EMAIL", "")
        .env("CRM_ADMIN_PASSWORD", "")
        .output()
        .expect("el binario crm debe poder ejecutarse");

    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert_eq!(
        output.status.code(),
        Some(1),
        "sin admin el proceso no arranca; stderr: {stderr}"
    );
    assert!(
        stderr.contains("CRM_ADMIN_EMAIL") && stderr.contains("CRM_ADMIN_PASSWORD"),
        "el mensaje debe nombrar las variables: {stderr}"
    );
    assert!(
        harness.users().await.is_empty(),
        "el arranque fallido no escribe un admin a medias"
    );
}

#[tokio::test]
async fn cli_reset_password_for_an_unknown_email_fails_without_writing() {
    let harness = Harness::start().await;
    let existing = harness
        .create_user("operador@example.com", Role::Admin, INITIAL_PASSWORD)
        .await;

    let output = harness.run_cli(&["admin", "reset-password", "--email", "fantasma@example.com"]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "fallo de ejecución, no de sintaxis"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert!(stderr.contains("fantasma@example.com"), "{stderr}");
    assert!(stderr.contains("no existe"), "{stderr}");
    assert!(
        output.stdout.is_empty(),
        "sin usuario no hay contraseña en stdout"
    );

    let after = harness.user_by_email("operador@example.com").await;
    assert_eq!(after.password_hash, existing.password_hash);
    assert_eq!(after.token_version, existing.token_version);
}

#[test]
fn cli_version_and_help_need_no_configuration() {
    let version = run_cli_without_environment(&["version"]);
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)
            .expect("stdout UTF-8")
            .trim(),
        format!("crm {}", crm::cli::VERSION)
    );

    let help = run_cli_without_environment(&["admin", "reset-password", "--help"]);
    assert!(
        help.status.success(),
        "el help no puede exigir configuración"
    );
    let help = String::from_utf8(help.stdout).expect("stdout UTF-8");
    assert!(help.contains("--email"), "{help}");
    assert!(help.contains("sola vez"), "{help}");
}

/// `seed-demo` escribe en Mongo desde F3: sin configuración falla con un
/// mensaje accionable, no con un pánico ni saliendo 0 como si hubiera hecho algo.
#[test]
fn cli_seed_demo_without_configuration_fails_with_a_clear_message() {
    let demo = run_cli_without_environment(&["seed-demo"]);
    assert!(
        !demo.status.success(),
        "sin configuración no puede decir que ha sembrado"
    );
    let stderr = String::from_utf8(demo.stderr).expect("stderr UTF-8");
    assert!(
        stderr.contains("configuración inválida"),
        "el error debe nombrar la configuración: {stderr}"
    );
}
