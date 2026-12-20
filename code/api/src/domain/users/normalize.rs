//! Normalización de los campos que identifican a un usuario: email, nombre y
//! locale.
//!
//! El email es la clave de unicidad de `users` (MODELO_DATOS §6 y el índice
//! `users_email_unique`), así que `"  Marta.Ruiz@Acme.ES "` y
//! `"marta.ruiz@acme.es"` tienen que ser el mismo usuario. Esta es la única
//! puerta: el servicio normaliza aquí antes de buscar o escribir, y el
//! repositorio nunca recibe un email sin normalizar.
//!
//! No se reutiliza el normalizador de `contacts`: su contrato guarda también el
//! texto original (`email_raw`) porque un contacto se muestra tal y como lo dio
//! el usuario, mientras que un usuario inicia sesión con la forma canónica y no
//! necesita ese original.

use crate::error::AppError;

use super::bad_request;

/// Longitud máxima de un email (RFC 5321 para la ruta completa).
pub const MAX_EMAIL_CHARS: usize = 254;

/// Longitud máxima de la parte local.
pub const MAX_EMAIL_LOCAL_CHARS: usize = 64;

/// Longitud máxima del nombre visible.
pub const MAX_NAME_CHARS: usize = 100;

/// Locales que la API acepta hoy (UI en español e inglés).
pub const LOCALES: [&str; 2] = ["es", "en"];

/// Email canónico: `trim` + minúsculas, con la forma validada.
///
/// Un email vacío, con espacios, con más de una arroba o con un dominio que no
/// es ASCII con al menos dos etiquetas es un `400 validation_failed`.
pub fn email(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        return Err(invalid_email(raw, "es obligatorio"));
    }
    if trimmed.chars().count() > MAX_EMAIL_CHARS {
        return Err(invalid_email(
            raw,
            &format!("supera {MAX_EMAIL_CHARS} caracteres"),
        ));
    }
    if trimmed
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid_email(raw, "contiene espacios o controles"));
    }

    // `to_lowercase` también pliega acentos en la parte local
    // (`José@acme.es` → `josé@acme.es`): el login compara la forma canónica.
    let normalized = trimmed.to_lowercase();

    let (local, domain) = normalized
        .split_once('@')
        .ok_or_else(|| invalid_email(raw, "le falta la arroba"))?;

    if local.contains('@') || domain.contains('@') {
        return Err(invalid_email(raw, "tiene más de una arroba"));
    }

    validate_local(raw, local)?;
    validate_domain(raw, domain)?;

    Ok(normalized)
}

fn validate_local(raw: &str, local: &str) -> Result<(), AppError> {
    if local.is_empty() {
        return Err(invalid_email(raw, "no tiene texto antes de la arroba"));
    }
    if local.chars().count() > MAX_EMAIL_LOCAL_CHARS {
        return Err(invalid_email(
            raw,
            &format!("la parte local supera {MAX_EMAIL_LOCAL_CHARS} caracteres"),
        ));
    }
    if local.starts_with('.') || local.ends_with('.') {
        return Err(invalid_email(
            raw,
            "la parte local empieza o acaba en punto",
        ));
    }
    if local.contains("..") {
        return Err(invalid_email(
            raw,
            "la parte local tiene dos puntos seguidos",
        ));
    }

    let valid = local.chars().all(|character| {
        character.is_alphanumeric() || matches!(character, '.' | '_' | '%' | '+' | '-' | '\'')
    });
    if !valid {
        return Err(invalid_email(
            raw,
            "la parte local solo admite letras, dígitos y . _ % + - '",
        ));
    }

    Ok(())
}

fn validate_domain(raw: &str, domain: &str) -> Result<(), AppError> {
    if domain.is_empty() {
        return Err(invalid_email(raw, "no tiene dominio después de la arroba"));
    }
    if !domain.is_ascii() {
        return Err(invalid_email(
            raw,
            "el dominio solo admite ASCII; usa punycode (xn--...)",
        ));
    }

    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid_email(raw, "el dominio debe incluir un punto"));
    }

    for label in &labels {
        if label.is_empty() {
            return Err(invalid_email(raw, "el dominio tiene un punto consecutivo"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid_email(
                raw,
                "una etiqueta del dominio empieza o acaba en guion",
            ));
        }
        if !label
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
        {
            return Err(invalid_email(
                raw,
                "el dominio solo admite letras, dígitos y guiones",
            ));
        }
    }

    let tld = labels.last().copied().unwrap_or_default();
    if tld.len() < 2 || !tld.chars().all(|character| character.is_ascii_alphabetic()) {
        return Err(invalid_email(
            raw,
            "el dominio no tiene una extensión alfabética de dos o más letras",
        ));
    }

    Ok(())
}

/// Nombre visible: espacios colapsados, no vacío y acotado.
pub fn name(raw: &str) -> Result<String, AppError> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");

    if collapsed.is_empty() {
        return Err(bad_request("validation_failed", "name es obligatorio"));
    }
    if collapsed.chars().count() > MAX_NAME_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("name supera {MAX_NAME_CHARS} caracteres"),
        ));
    }

    Ok(collapsed)
}

/// Locale admitido, en minúsculas (`es`, `en`).
pub fn locale(raw: &str) -> Result<String, AppError> {
    let normalized = raw.trim().to_ascii_lowercase();

    if LOCALES.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(bad_request(
            "validation_failed",
            format!(
                "locale inválido: «{raw}». Valores admitidos: {}",
                LOCALES.join(", ")
            ),
        ))
    }
}

fn invalid_email(raw: &str, reason: &str) -> AppError {
    // El email no es un secreto, pero se acota el eco del valor: un cuerpo
    // gigante no debe amplificarse en el mensaje de error.
    let echo: String = raw.chars().take(80).collect();
    bad_request(
        "validation_failed",
        format!("email inválido: «{echo}» {reason}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_and_surrounding_spaces() {
        assert_eq!(
            email("  Marta.Ruiz@Acme.ES  ").expect("email válido"),
            "marta.ruiz@acme.es"
        );
    }

    #[test]
    fn keeps_plus_addressing_and_underscores() {
        assert_eq!(
            email("Marta+CRM@acme.es").expect("válido"),
            "marta+crm@acme.es"
        );
        assert_eq!(
            email("a_b%c@sub.acme.es").expect("válido"),
            "a_b%c@sub.acme.es"
        );
    }

    #[test]
    fn folds_accents_in_the_local_part() {
        assert_eq!(email("José@Acme.es").expect("válido"), "josé@acme.es");
    }

    #[test]
    fn rejects_empty_whitespace_and_control_characters() {
        for raw in [
            "",
            "   ",
            "ma rta@acme.es",
            "marta\t@acme.es",
            "marta@ac\tme.es",
        ] {
            let error = email(raw).expect_err("{raw:?} no es un email");
            assert_eq!(error.code, "validation_failed", "{raw:?}");
            assert_eq!(error.status, 400);
        }
    }

    #[test]
    fn rejects_malformed_addresses() {
        for raw in [
            "marta",
            "marta@",
            "@acme.es",
            "marta@@acme.es",
            "marta@acme",
            "marta@acme..es",
            "marta@-acme.es",
            "marta@acme.e5",
            ".marta@acme.es",
            "marta.@acme.es",
            "mar..ta@acme.es",
            "marta@acmé.es",
            "marta ruiz@acme.es",
        ] {
            let error = email(raw).expect_err("{raw:?} no es un email válido");
            assert_eq!(error.code, "validation_failed", "{raw:?}");
            assert!(error.message.starts_with("email inválido"), "{raw:?}");
        }
    }

    #[test]
    fn rejects_an_address_that_is_too_long() {
        let local = "a".repeat(MAX_EMAIL_LOCAL_CHARS);
        let too_long = format!("{local}@{}.es", "b".repeat(200));
        assert_eq!(
            email(&too_long).expect_err("demasiado largo").code,
            "validation_failed"
        );
    }

    #[test]
    fn collapses_whitespace_in_the_name() {
        assert_eq!(name("  Marta \t Ruiz  ").expect("válido"), "Marta Ruiz");
        assert_eq!(
            name(&"a".repeat(MAX_NAME_CHARS)).expect("justo el máximo"),
            "a".repeat(MAX_NAME_CHARS)
        );
    }

    #[test]
    fn rejects_blank_and_oversized_names() {
        for raw in ["", "   ", "\t\n"] {
            assert_eq!(name(raw).expect_err("vacío").code, "validation_failed");
        }
        assert_eq!(
            name(&"a".repeat(MAX_NAME_CHARS + 1))
                .expect_err("demasiado largo")
                .status,
            400
        );
    }

    #[test]
    fn accepts_only_the_documented_locales() {
        assert_eq!(locale(" ES ").expect("válido"), "es");
        assert_eq!(locale("en").expect("válido"), "en");

        let error = locale("fr").expect_err("no soportado");
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("es, en"));
    }
}
