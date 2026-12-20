//! `crm` binary — CLI dispatch plus the server bootstrap.
//!
//! Everything reusable lives in the `crm` library (`src/lib.rs`) so the
//! integration tests exercise exactly the same code. The binary only wires it:
//!
//! 1. [`cli::parse`] — pure argument parsing, no configuration, no network. A
//!    `--help` or `version` never touches `.env` or MongoDB.
//! 2. `serve` (default): `Config::load` (validated, fails fast, never echoes a
//!    secret), `db::connect` with retries (the listener does **not** open until
//!    MongoDB answers, ARQUITECTURA §8), `db::ensure_indexes`, then
//!    [`seed_admin`] — a missing bootstrap admin exits 1 **before** binding.
//! 3. `admin reset-password`: connects, prints the temporary password to stdout
//!    once and exits without opening a port.
//!
//! Exit codes: `0` success, `1` runtime/configuration failure, `2` malformed
//! command line. Never print a password or a hash through `tracing`.

use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use crm::cli::{self, Command};
use crm::config::Config;
use crm::db::{connect, ensure_indexes};
use crm::domain::users::UserService;
use crm::router;
use crm::seed::seed_admin;
use crm::state::AppState;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

#[tokio::main]
async fn main() {
    let command = match cli::parse(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("crm: {}", err.message());
            std::process::exit(2);
        }
    };

    let code = match command {
        Command::Help(text) => {
            print!("{text}");
            0
        }
        Command::Version => {
            println!("crm {}", cli::VERSION);
            0
        }
        Command::SeedDemo => seed_demo_command().await,
        Command::Serve => serve().await,
        Command::ResetPassword { email } => admin_reset_password(&email).await,
    };

    if code != 0 {
        std::process::exit(code);
    }
}

/// Server path: configure, connect, ensure indexes, seed the admin, listen.
///
/// Every failure returns 1 before the listener exists, so a half-bootstrapped
/// process never answers `/health` or accepts a request.
async fn serve() -> i32 {
    let config = match Config::load() {
        Ok(config) => config,
        Err(err) => {
            init_tracing();
            eprintln!("crm: configuración inválida — {}", err.message);
            eprintln!(
                "crm: revisa code/api/.env (plantilla en code/api/.env.example). No se arranca."
            );
            return 1;
        }
    };

    init_tracing();

    // `Secure` en las cookies depende de CRM_ENV y no está en `Config`: si falta,
    // el binario asume desarrollo. En un host que no sea localhost eso es un
    // fallo de seguridad silencioso, así que se avisa en cada arranque.
    if std::env::var("CRM_ENV").is_err() {
        tracing::warn!(
            "CRM_ENV no definido: se asume 'dev' y las cookies NO llevan Secure. \
             Define CRM_ENV=prod en producción."
        );
    }

    tracing::info!(
        bind = %config.bind,
        database = %config.mongodb_db,
        locale = %config.default_locale,
        static_dir = %config.static_dir.display(),
        cors_origins = config.cors_origins.len(),
        "crm api arrancando"
    );

    let connection = match connect(&config).await {
        Ok(connection) => connection,
        Err(err) => {
            tracing::error!(error = %err, "no se pudo conectar a MongoDB");
            eprintln!("crm: {err}");
            return 1;
        }
    };

    match ensure_indexes(&connection.db).await {
        Ok(report) => tracing::info!(
            collections = report.collections.len(),
            indexes = report.index_names.len(),
            "índices verificados"
        ),
        Err(err) => {
            tracing::error!(error = %err, "no se pudieron asegurar los índices");
            eprintln!("crm: {err}");
            return 1;
        }
    }

    if let Err(err) = seed_admin(&connection.db, &config).await {
        // The seed never logs the password; the message names the missing or
        // invalid variable. Without an admin the server is unusable, so this is
        // fatal and happens before the listener.
        tracing::error!(error = %err, "el bootstrap del administrador falló");
        eprintln!("crm: {}", err.message);
        eprintln!(
            "crm: no se arranca sin un administrador válido. Define CRM_ADMIN_EMAIL y \
             CRM_ADMIN_PASSWORD en .env y vuelve a intentarlo."
        );
        return 1;
    }

    let bind = config.bind;
    let app = router::build(AppState::new(config, connection.db));

    let listener = match TcpListener::bind(bind).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("crm: no se pudo abrir el listener en {bind}: {err}");
            return 1;
        }
    };

    tracing::info!(
        %bind,
        "escuchando: GET /health, GET /api/meta, GET / (SPA), /api/*, /mcp"
    );

    if let Err(err) = axum::serve(listener, app).await {
        eprintln!("crm: el servidor terminó con error: {err}");
        return 1;
    }

    0
}

/// `crm seed-demo` — datos de demostración (10 empresas, 25 contactos).
///
/// Idempotente: si ya hay filas con `source = "demo"` no escribe nada. El dueño
/// de las filas es el primer `admin` que exista, para que abrir una ficha en la
/// UI muestre un propietario real en lugar de un hueco.
async fn seed_demo_command() -> i32 {
    let config = match Config::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("crm: configuración inválida — {}", err.message);
            eprintln!(
                "crm: revisa code/api/.env (plantilla en code/api/.env.example). No se escribe nada."
            );
            return 1;
        }
    };

    let connection = match connect(&config).await {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("crm: {err}");
            return 1;
        }
    };

    let owner = match first_admin_id(&connection.db).await {
        Ok(owner) => owner,
        Err(err) => {
            eprintln!("crm: no se pudo leer el administrador: {err}");
            return 1;
        }
    };

    match crm::demo_seed::seed_demo(&connection.db, owner.as_deref()).await {
        Ok(crm::demo_seed::DemoOutcome::Created {
            companies,
            contacts,
            activities,
            lines,
        }) => {
            println!(
                "crm seed-demo: {companies} empresas, {contacts} contactos, {activities} \
                 actividades y {lines} líneas de negocio creados."
            );
            0
        }
        Ok(crm::demo_seed::DemoOutcome::Skipped {
            companies,
            contacts,
            activities,
            lines,
        }) => {
            println!(
                "crm seed-demo: ya había datos de demostración ({companies} empresas, \
                 {contacts} contactos, {activities} actividades, {lines} líneas); \
                 no se ha escrito nada."
            );
            0
        }
        Err(err) => {
            eprintln!(
                "crm: no se pudieron crear los datos de demo: {}",
                err.message
            );
            1
        }
    }
}

/// `_id` del primer administrador, si hay alguno.
async fn first_admin_id(db: &mongodb::Database) -> Result<Option<String>, mongodb::error::Error> {
    let users = db.collection::<mongodb::bson::Document>("users");
    let found = users
        .find_one(mongodb::bson::doc! { "role": "admin" })
        .await?;
    Ok(found.and_then(|doc| doc.get_str("_id").ok().map(str::to_owned)))
}

/// `crm admin reset-password --email <e>`.
///
/// Connects, resets through [`UserService`] (hash + `must_change_password` +
/// `token_version` + session revocation), prints the temporary password to
/// stdout exactly once, and closes. No listener, no tracing subscriber: the only
/// thing on stdout is the password.
async fn admin_reset_password(email: &str) -> i32 {
    let config = match Config::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("crm: configuración inválida — {}", err.message);
            eprintln!(
                "crm: revisa code/api/.env (plantilla en code/api/.env.example). No se resetea nada."
            );
            return 1;
        }
    };

    let connection = match connect(&config).await {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("crm: {err}");
            return 1;
        }
    };

    let service = UserService::from_db(&connection.db);

    let user = match service.find_by_email(email).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            eprintln!(
                "crm: no existe ningún usuario con el email «{}»",
                email.trim()
            );
            return 1;
        }
        Err(err) => {
            eprintln!("crm: {}", err.message);
            return 1;
        }
    };

    match service.reset_password(&user.id, "cli").await {
        Ok((updated, temporary)) => {
            eprintln!(
                "crm: contraseña temporal para {} (se muestra una sola vez por stdout):",
                updated.email
            );
            println!("{temporary}");
            0
        }
        Err(err) => {
            eprintln!(
                "crm: no se pudo resetear la contraseña de {}: {}",
                user.email, err.message
            );
            1
        }
    }
}
