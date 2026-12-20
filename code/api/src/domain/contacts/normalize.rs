//! Normalización de los campos que se comparan entre sistemas: email y teléfono.
//!
//! El email es la clave de deduplicación de MODELO_DATOS §12 («Contacto →
//! `email` normalizado»), así que un `Marta.Ruiz@Acme.es` con espacios alrededor
//! y un `marta.ruiz@acme.es` tienen que ser el mismo contacto. Estas funciones
//! son la única puerta: el servicio las llama antes de escribir y los tests de
//! casos sucios viven aquí.
//!
//! Los ayudantes genéricos de texto (`collapse_whitespace`, `escape_regex`) se
//! comparten con `companies`: son utilidades, no reglas de un agregado.

use std::collections::{HashMap, HashSet};

use crate::error::AppError;

pub use crate::domain::companies::normalize::{collapse_whitespace, escape_regex};

use super::bad_request;

/// Longitud máxima de un email (límite de la RFC 5321 para la ruta completa).
pub const MAX_EMAIL_CHARS: usize = 254;

/// Longitud máxima de la parte local de un email.
pub const MAX_EMAIL_LOCAL_CHARS: usize = 64;

/// Longitud máxima de un nombre de pila o de un apellido.
pub const MAX_PERSON_NAME_CHARS: usize = 100;

/// Dígitos mínimos de un teléfono utilizable.
pub const MIN_PHONE_DIGITS: usize = 6;

/// Dígitos máximos (E.164 admite 15; se deja margen para extensiones mal pegadas).
pub const MAX_PHONE_DIGITS: usize = 20;

/// Longitud máxima de una etiqueta de negocio.
pub const MAX_TAG_CHARS: usize = 64;

/// Etiquetas admitidas por contacto.
pub const MAX_TAGS: usize = 50;

/// Longitud máxima de las notas libres.
pub const MAX_NOTES_CHARS: usize = 20_000;

/// Email normalizado y, si difiere, el original tal y como lo dio el usuario.
///
/// `email_raw` solo se rellena cuando hay algo que perder: guardar dos veces el
/// mismo texto duplicaría el documento sin añadir información.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email {
    /// Forma canónica: `trim` + minúsculas. Es la que se guarda y se compara.
    pub normalized: String,
    /// Texto original (recortado) cuando difiere del normalizado.
    pub raw: Option<String>,
}

/// Normaliza y valida un email.
///
/// Devuelve `Ok(None)` cuando el campo viene vacío (el email es opcional) y
/// `Err(validation_failed)` cuando hay texto pero no es un email utilizable: un
/// valor basura no debe entrar en la clave de deduplicación.
pub fn email(raw: &str) -> Result<Option<Email>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if trimmed.chars().count() > MAX_EMAIL_CHARS {
        return Err(invalid_email(
            raw,
            &format!("supera {MAX_EMAIL_CHARS} caracteres"),
        ));
    }

    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(invalid_email(
            raw,
            "contiene espacios o caracteres de control",
        ));
    }

    // `to_lowercase` sí toca lo no-ASCII: el dominio se valida ASCII más abajo,
    // pero la parte local puede llevar acentos (`josé@acme.es`) y debe plegarse
    // igual que el resto para que la deduplicación funcione.
    let normalized = trimmed.to_lowercase();

    let (local, domain) = normalized
        .split_once('@')
        .ok_or_else(|| invalid_email(raw, "le falta la arroba"))?;

    if local.contains('@') || domain.contains('@') {
        return Err(invalid_email(raw, "tiene más de una arroba"));
    }
    validate_local_part(raw, local)?;
    validate_email_domain(raw, domain)?;

    let raw_kept = if trimmed != normalized {
        Some(trimmed.to_owned())
    } else {
        None
    };

    Ok(Some(Email {
        normalized,
        raw: raw_kept,
    }))
}

fn validate_local_part(raw: &str, local: &str) -> Result<(), AppError> {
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
    let valid = local
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-' | '\''));
    if !valid {
        return Err(invalid_email(
            raw,
            "la parte local solo admite letras, dígitos y . _ % + - '",
        ));
    }
    Ok(())
}

/// Reglas de dominio: ASCII, al menos dos etiquetas y un TLD alfabético.
///
/// Misma forma que `companies::normalize::domain`: si el dominio es internacional
/// debe venir en punycode (`xn--...`), no en Unicode.
fn validate_email_domain(raw: &str, domain: &str) -> Result<(), AppError> {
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
        return Err(invalid_email(
            raw,
            "el dominio debe incluir un punto (ejemplo: acme.es)",
        ));
    }

    for label in &labels {
        if label.is_empty() {
            return Err(invalid_email(raw, "el dominio tiene un punto consecutivo"));
        }
        if label.len() > 63 {
            return Err(invalid_email(
                raw,
                "el dominio tiene una etiqueta de más de 63 caracteres",
            ));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid_email(
                raw,
                "el dominio tiene una etiqueta que empieza o termina con guion",
            ));
        }
        if !label
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        {
            return Err(invalid_email(
                raw,
                "el dominio solo admite letras, dígitos y guiones",
            ));
        }
    }

    let tld = labels.last().copied().unwrap_or_default();
    let tld_ok = tld.len() >= 2
        && (tld.chars().all(|ch| ch.is_ascii_alphabetic()) || tld.starts_with("xn--"));
    if !tld_ok {
        return Err(invalid_email(
            raw,
            "el dominio de nivel superior no es válido",
        ));
    }

    Ok(())
}

fn invalid_email(raw: &str, reason: &str) -> AppError {
    bad_request(
        "validation_failed",
        format!("email inválido: «{raw}» {reason}"),
    )
}

/// Normaliza una lista de emails secundarios.
///
/// Cada valor se valida con [`email`]; los vacíos se descartan, los duplicados se
/// colapsan y el que coincide con el principal se omite (ya está en `email`).
pub fn emails_secondary(raw: Vec<String>, primary: Option<&str>) -> Result<Vec<String>, AppError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for value in raw {
        let Some(parsed) = email(&value)? else {
            continue;
        };
        let normalized = parsed.normalized;
        if primary.is_some_and(|primary| primary == normalized) {
            continue;
        }
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }

    Ok(out)
}

/// Normaliza un teléfono: conserva el `+` inicial y solo los dígitos.
///
/// `"+34 600 123 222"` y `"(34) 600-123-222"` son el mismo número; los separadores
/// que teclea la gente (espacios, guiones, paréntesis, puntos) no son parte del
/// número y rompen cualquier comparación posterior.
pub fn phone(raw: &str) -> Result<Option<String>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let international = trimmed.starts_with('+');
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();

    if digits.is_empty() {
        return Err(invalid_phone(raw, "no contiene ningún dígito"));
    }
    if digits.len() < MIN_PHONE_DIGITS {
        return Err(invalid_phone(
            raw,
            &format!("tiene menos de {MIN_PHONE_DIGITS} dígitos"),
        ));
    }
    if digits.len() > MAX_PHONE_DIGITS {
        return Err(invalid_phone(
            raw,
            &format!("tiene más de {MAX_PHONE_DIGITS} dígitos"),
        ));
    }

    Ok(Some(if international {
        format!("+{digits}")
    } else {
        digits
    }))
}

fn invalid_phone(raw: &str, reason: &str) -> AppError {
    bad_request(
        "validation_failed",
        format!("teléfono inválido: «{raw}» {reason}"),
    )
}

/// Nombre de pila o apellido: obligatorio, espacios colapsados y acotado.
pub fn person_name(field: &str, raw: &str) -> Result<String, AppError> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        return Err(bad_request(
            "validation_failed",
            format!("{field} es obligatorio"),
        ));
    }
    if cleaned.chars().count() > MAX_PERSON_NAME_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("{field} no puede superar {MAX_PERSON_NAME_CHARS} caracteres"),
        ));
    }
    Ok(cleaned)
}

/// `full_name` derivado: nombre + apellidos con un solo espacio.
pub fn full_name(first_name: &str, last_name: &str) -> String {
    collapse_whitespace(&format!("{first_name} {last_name}"))
}

/// Texto de una línea: `trim` + espacios colapsados; vacío se guarda como ausente.
pub fn text(raw: &str) -> Option<String> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Notas: se respetan los saltos de línea, se normaliza `\r\n` y se acota el tamaño.
pub fn notes(raw: &str) -> Result<Option<String>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_NOTES_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("notes no puede superar {MAX_NOTES_CHARS} caracteres"),
        ));
    }
    Ok(Some(trimmed.replace("\r\n", "\n").replace('\r', "\n")))
}

/// Código de idioma: minúsculas y sin espacios (`ES` → `es`).
pub fn locale(raw: &str) -> Option<String> {
    let cleaned = collapse_whitespace(raw).to_lowercase();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Etiquetas: minúsculas, sin vacías y sin duplicados, en el orden de entrada.
pub fn tags(raw: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for value in raw {
        let tag = collapse_whitespace(&value).to_lowercase();
        if tag.is_empty() {
            continue;
        }
        if tag.chars().count() > MAX_TAG_CHARS {
            return Err(bad_request(
                "validation_failed",
                format!("tag «{tag}» supera {MAX_TAG_CHARS} caracteres"),
            ));
        }
        if seen.insert(tag.clone()) {
            out.push(tag);
            if out.len() == MAX_TAGS {
                break;
            }
        }
    }

    Ok(out)
}

/// Claves externas: clave en minúsculas y sin espacios, valor recortado; las
/// parejas incompletas se descartan.
pub fn external_ids(raw: HashMap<String, String>) -> HashMap<String, String> {
    raw.into_iter()
        .filter_map(|(key, value)| {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                None
            } else {
                Some((key, value.to_owned()))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(raw: &str) -> Email {
        email(raw).expect("email válido").expect("email presente")
    }

    #[test]
    fn trims_lowercases_and_keeps_the_original_only_when_it_differs() {
        let dirty = normalized("  Mayus@Example.COM  ");
        assert_eq!(dirty.normalized, "mayus@example.com");
        assert_eq!(dirty.raw.as_deref(), Some("Mayus@Example.COM"));

        let clean = normalized("mayus@example.com");
        assert_eq!(clean.normalized, "mayus@example.com");
        assert_eq!(clean.raw, None, "sin diferencia no se guarda email_raw");
    }

    #[test]
    fn accepts_the_forms_real_imports_carry() {
        let cases = [
            ("Marta.Ruiz@Acme.es", "marta.ruiz@acme.es"),
            (
                "\tmarta+etiqueta@sub.acme.co.uk\n",
                "marta+etiqueta@sub.acme.co.uk",
            ),
            ("o'brien@acme.ie", "o'brien@acme.ie"),
            ("100%_raro-1@acme.es", "100%_raro-1@acme.es"),
            ("JOSÉ@ACME.ES", "josé@acme.es"),
            ("ventas@xn--mnchen-3ya.de", "ventas@xn--mnchen-3ya.de"),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                normalized(raw).normalized,
                expected,
                "«{raw}» debe normalizarse a «{expected}»"
            );
        }
    }

    #[test]
    fn empty_input_is_absent_not_invalid() {
        assert_eq!(email("").expect("vacío es válido"), None);
        assert_eq!(email("   \t ").expect("espacios es válido"), None);
    }

    #[test]
    fn rejects_values_that_are_not_an_email() {
        for raw in [
            "marta.ruiz",
            "marta.ruiz@",
            "@acme.es",
            "marta@acme",
            "marta@@acme.es",
            "marta@acme@es",
            "marta ruiz@acme.es",
            "marta..ruiz@acme.es",
            ".marta@acme.es",
            "marta.@acme.es",
            "marta@acme..es",
            "marta@-acme.es",
            "marta@acme-.es",
            "marta@acme.c",
            "marta@acme.123",
            "marta@ac me.es",
            "marta(1)@acme.es",
        ] {
            let error = email(raw).expect_err(&format!("«{raw}» debe rechazarse"));
            assert_eq!(error.code, "validation_failed", "raw: {raw}");
            assert!(error.message.contains("email inválido"), "raw: {raw}");
            assert_eq!(error.status, 400, "raw: {raw}");
        }
    }

    #[test]
    fn rejects_emails_longer_than_the_rfc_limit() {
        let local = "a".repeat(MAX_EMAIL_LOCAL_CHARS + 1);
        let error = email(&format!("{local}@acme.es")).expect_err("parte local larga");
        assert!(error.message.contains("64"));

        let domain = format!("{}.es", "a".repeat(250));
        let error = email(&format!("marta@{domain}")).expect_err("email largo");
        assert!(error.message.contains("254"));
    }

    #[test]
    fn secondary_emails_are_normalized_deduped_and_skip_the_primary() {
        let secondary = emails_secondary(
            vec![
                "  M.Ruiz@Acme.es ".to_owned(),
                "m.ruiz@acme.es".to_owned(),
                String::new(),
                "MARTA.RUIZ@ACME.ES".to_owned(),
                "otra@acme.es".to_owned(),
            ],
            Some("marta.ruiz@acme.es"),
        )
        .expect("secundarios válidos");

        assert_eq!(
            secondary,
            vec!["m.ruiz@acme.es".to_owned(), "otra@acme.es".to_owned()]
        );
    }

    #[test]
    fn secondary_emails_reject_garbage() {
        let error = emails_secondary(vec!["sin arroba".to_owned()], None)
            .expect_err("email secundario inválido");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn phone_keeps_the_plus_and_digits_only() {
        assert_eq!(
            phone("  +34 600 123 222 ").expect("válido"),
            Some("+34600123222".to_owned())
        );
        assert_eq!(
            phone("(34) 600-123-222").expect("válido"),
            Some("34600123222".to_owned())
        );
        assert_eq!(
            phone("600.12.34.56").expect("válido"),
            Some("600123456".to_owned())
        );
        assert_eq!(phone("   ").expect("vacío"), None);
    }

    #[test]
    fn phone_rejects_values_without_enough_digits() {
        for raw in ["llamar", "+", "12345", "+34 600 123 222 333 444 555 666"] {
            let error = phone(raw).expect_err(&format!("«{raw}» debe rechazarse"));
            assert_eq!(error.code, "validation_failed", "raw: {raw}");
            assert!(error.message.contains("teléfono inválido"), "raw: {raw}");
        }
    }

    #[test]
    fn person_name_collapses_whitespace_and_is_mandatory() {
        assert_eq!(
            person_name("first_name", "  Marta \t de la ").expect("nombre válido"),
            "Marta de la"
        );

        let error = person_name("last_name", "   ").expect_err("apellido vacío");
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("last_name es obligatorio"));

        let error = person_name("first_name", &"a".repeat(MAX_PERSON_NAME_CHARS + 1))
            .expect_err("nombre demasiado largo");
        assert!(error.message.contains("100"));
    }

    #[test]
    fn full_name_is_the_two_parts_with_a_single_space() {
        assert_eq!(full_name("Marta", "de la Ruiz"), "Marta de la Ruiz");
        assert_eq!(full_name("Marta", "  "), "Marta");
    }

    #[test]
    fn text_and_locale_clean_their_input() {
        assert_eq!(text("  "), None);
        assert_eq!(
            text("  Directora  de  Operaciones "),
            Some("Directora de Operaciones".to_owned())
        );
        assert_eq!(locale(" ES "), Some("es".to_owned()));
        assert_eq!(locale("  "), None);
    }

    #[test]
    fn notes_keep_line_breaks_and_are_bounded() {
        assert_eq!(
            notes("  Línea uno\r\nLínea dos\r\n").expect("notas válidas"),
            Some("Línea uno\nLínea dos".to_owned())
        );
        assert_eq!(notes(" \n ").expect("vacío"), None);

        let error = notes(&"x".repeat(MAX_NOTES_CHARS + 1)).expect_err("notas largas");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn tags_lowercase_dedupe_and_drop_empty_values() {
        let cleaned = tags(vec![
            "  Operaciones ".to_owned(),
            "operaciones".to_owned(),
            String::new(),
            "Inbound".to_owned(),
        ])
        .expect("tags válidas");
        assert_eq!(
            cleaned,
            vec!["operaciones".to_owned(), "inbound".to_owned()]
        );

        let error = tags(vec!["x".repeat(MAX_TAG_CHARS + 1)]).expect_err("tag larga");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn external_ids_lowercase_keys_and_drop_empty_pairs() {
        let raw = HashMap::from([
            (" Twenty ".to_owned(), " person-xyz ".to_owned()),
            ("hubspot".to_owned(), "   ".to_owned()),
            (String::new(), "x".to_owned()),
        ]);
        let cleaned = external_ids(raw);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(
            cleaned.get("twenty").map(String::as_str),
            Some("person-xyz")
        );
    }
}
