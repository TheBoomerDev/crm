//! Command line surface of the `crm` binary.
//!
//! Parsing is hand written with `std` on purpose (task F2-06): no `clap`, no new
//! dependencies. The grammar is tiny and stable:
//!
//! ```text
//! crm [serve]                            # default: API + SPA
//! crm admin reset-password --email <e>   # temporary password, printed once
//! crm seed-demo                          # stub until F3-06
//! crm version
//! crm help
//! ```
//!
//! Two rules keep the binary predictable:
//!
//! 1. `--help` / `-h` is answered **before** any configuration or MongoDB work,
//!    so `crm admin reset-password --help` works on a machine with no `.env`.
//! 2. A parse error is a distinct condition (exit code 2 upstream) from a
//!    runtime failure (exit code 1): a typo never looks like a failed deploy.

use std::fmt;

/// Version reported by `crm version`, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A subcommand, already parsed and validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start the HTTP server (the default when no argument is given).
    Serve,
    /// Print the version and exit.
    Version,
    /// Demo data placeholder until F3-06.
    SeedDemo,
    /// Generate a temporary password for `email`.
    ResetPassword { email: String },
    /// Print help and exit successfully.
    Help(String),
}

/// A malformed command line. The message is operator facing and safe to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    message: String,
}

impl CliError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// Human readable explanation, including the relevant usage block.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

/// Parses the arguments that follow the binary name.
///
/// An empty argument list is `serve`, not an error: `cargo run` and the
/// container entrypoint both rely on the server being the default.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, CliError> {
    let args: Vec<String> = args.into_iter().collect();

    let Some(first) = args.first().map(String::as_str) else {
        return Ok(Command::Serve);
    };

    match first {
        "serve" => no_arguments(&args, "serve").map(|()| Command::Serve),
        "version" => no_arguments(&args, "version").map(|()| Command::Version),
        "seed-demo" => no_arguments(&args, "seed-demo").map(|()| Command::SeedDemo),
        "help" | "-h" | "--help" => Ok(Command::Help(usage())),
        "admin" => parse_admin(&args[1..]),
        other => Err(CliError::new(format!(
            "comando desconocido: «{other}»\n\n{}",
            usage()
        ))),
    }
}

/// Full usage block (`crm help`).
pub fn usage() -> String {
    format!(
        "crm {VERSION} — CRM de un solo binario (API + SPA + MCP)\n\
         \n\
         uso:\n\
         \x20 crm [serve]                            arranca el servidor (por defecto)\n\
         \x20 crm admin reset-password --email <e>   contraseña temporal para un usuario\n\
         \x20 crm seed-demo                         10 empresas y 25 contactos de demo\n\
         \x20 crm version                            muestra la versión\n\
         \x20 crm help                               muestra esta ayuda\n\
         \n\
         `serve` necesita MONGODB_URI y CRM_JWT_SECRET; en el primer arranque con la\n\
         colección users vacía, también CRM_ADMIN_EMAIL y CRM_ADMIN_PASSWORD.\n"
    )
}

/// Usage block for `crm admin reset-password`.
pub fn reset_password_usage() -> String {
    "uso: crm admin reset-password --email <email>\n\
     \n\
     Genera una contraseña temporal para el usuario indicado, guarda su hash\n\
     Argon2id, marca must_change_password y sube token_version para invalidar las\n\
     sesiones vivas. La contraseña se imprime UNA sola vez por stdout; el hash no\n\
     se muestra nunca.\n\
     \n\
     Necesita la misma configuración de base de datos que el servidor\n\
     (MONGODB_URI, MONGODB_DB, CRM_JWT_SECRET). No abre ningún puerto.\n"
        .to_owned()
}

fn parse_admin(rest: &[String]) -> Result<Command, CliError> {
    let Some(first) = rest.first().map(String::as_str) else {
        return Err(CliError::new(format!(
            "falta el subcomando de «admin»\n\n{}",
            reset_password_usage()
        )));
    };

    match first {
        "reset-password" => parse_reset_password(&rest[1..]),
        "help" | "-h" | "--help" => Ok(Command::Help(reset_password_usage())),
        other => Err(CliError::new(format!(
            "subcomando de «admin» desconocido: «{other}»\n\n{}",
            reset_password_usage()
        ))),
    }
}

fn parse_reset_password(args: &[String]) -> Result<Command, CliError> {
    let mut email: Option<String> = None;
    let mut index = 0;

    while index < args.len() {
        let argument = args[index].as_str();

        match argument {
            "-h" | "--help" => return Ok(Command::Help(reset_password_usage())),
            "--email" => {
                let value = args.get(index + 1).ok_or_else(|| {
                    CliError::new(format!(
                        "«--email» necesita un valor\n\n{}",
                        reset_password_usage()
                    ))
                })?;
                set_email(&mut email, value)?;
                index += 2;
                continue;
            }
            _ if argument.starts_with("--email=") => {
                set_email(&mut email, &argument["--email=".len()..])?;
            }
            other => {
                return Err(CliError::new(format!(
                    "opción desconocida: «{other}»\n\n{}",
                    reset_password_usage()
                )));
            }
        }

        index += 1;
    }

    let email = email.ok_or_else(|| {
        CliError::new(format!(
            "falta «--email <email>»\n\n{}",
            reset_password_usage()
        ))
    })?;

    Ok(Command::ResetPassword { email })
}

fn set_email(slot: &mut Option<String>, value: &str) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::new(format!(
            "«--email» se indicó más de una vez\n\n{}",
            reset_password_usage()
        )));
    }

    let value = value.trim();
    if value.is_empty() || value.starts_with('-') {
        return Err(CliError::new(format!(
            "«--email» necesita un email como valor\n\n{}",
            reset_password_usage()
        )));
    }

    *slot = Some(value.to_owned());
    Ok(())
}

fn no_arguments(args: &[String], command: &str) -> Result<(), CliError> {
    if args.len() == 1 {
        Ok(())
    } else {
        Err(CliError::new(format!(
            "«{command}» no admite argumentos\n\n{}",
            usage()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(args: &[&str]) -> Result<Command, CliError> {
        parse(args.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn no_arguments_means_serve() {
        assert_eq!(parse_str(&[]).expect("por defecto"), Command::Serve);
        assert_eq!(parse_str(&["serve"]).expect("explícito"), Command::Serve);
    }

    #[test]
    fn simple_subcommands_parse() {
        assert_eq!(parse_str(&["version"]).expect("versión"), Command::Version);
        assert_eq!(parse_str(&["seed-demo"]).expect("demo"), Command::SeedDemo);
    }

    #[test]
    fn reset_password_accepts_both_email_forms() {
        let expected = Command::ResetPassword {
            email: "operador@example.com".to_owned(),
        };

        assert_eq!(
            parse_str(&["admin", "reset-password", "--email", "operador@example.com"])
                .expect("forma separada"),
            expected
        );
        assert_eq!(
            parse_str(&["admin", "reset-password", "--email=operador@example.com"])
                .expect("forma con igual"),
            expected
        );
    }

    #[test]
    fn reset_password_rejects_missing_duplicate_or_empty_email() {
        for args in [
            vec!["admin", "reset-password"],
            vec!["admin", "reset-password", "--email"],
            vec!["admin", "reset-password", "--email", "  "],
            vec!["admin", "reset-password", "--email", "--otra"],
            vec![
                "admin",
                "reset-password",
                "--email",
                "a@b.es",
                "--email",
                "c@d.es",
            ],
        ] {
            let error = parse_str(&args).expect_err("argumentos inválidos");
            assert!(
                error.message().contains("--email"),
                "el mensaje debe nombrar la opción: {error}"
            );
        }
    }

    #[test]
    fn unknown_commands_and_options_fail_with_usage() {
        let error = parse_str(&["volcar"]).expect_err("comando desconocido");
        assert!(error.message().contains("uso:"), "{error}");

        let error = parse_str(&["admin", "reset-password", "--emial", "a@b.es"]).expect_err("typo");
        assert!(error.message().contains("opción desconocida"), "{error}");
    }

    #[test]
    fn help_is_answered_without_touching_configuration() {
        for args in [
            vec!["help"],
            vec!["--help"],
            vec!["-h"],
            vec!["admin", "reset-password", "--help"],
        ] {
            match parse_str(&args).expect("ayuda válida") {
                Command::Help(text) => assert!(!text.is_empty()),
                other => panic!("{args:?} debía ser ayuda, fue {other:?}"),
            }
        }
    }

    #[test]
    fn reset_password_help_names_the_email_option() {
        let Command::Help(text) = parse_str(&["admin", "reset-password", "--help"]).expect("ayuda")
        else {
            panic!("debía ser ayuda");
        };
        assert!(text.contains("--email"));
        assert!(text.contains("sola vez"));
    }
}
