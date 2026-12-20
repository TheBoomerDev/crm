//! Normalización y validación de los campos de `business_lines`.
//!
//! Todo lo que entra del cliente pasa por aquí antes de tocar el documento:
//! el nombre se recorta y colapsa, el slug se deriva del nombre (plegando
//! acentos) y el color se valida como `#rrggbb`. Así la API, la CLI y una
//! importación futura comparten las mismas reglas.

use crate::error::AppError;

use super::bad_request;
use super::model::{MAX_DESCRIPTION_CHARS, MAX_NAME_CHARS, MAX_SLUG_CHARS};

/// Nombre visible: recortado, con espacios colapsados y sin caracteres de
/// control.
///
/// La unicidad del nombre la resuelve el slug (se deriva de él), pero el
/// nombre también se compara en el servicio para dar un `409` que nombre la
/// línea existente.
pub fn name(raw: &str) -> Result<String, AppError> {
    let collapsed = collapse_whitespace(raw);

    if collapsed.is_empty() {
        return Err(bad_request(
            "validation_failed",
            "name no puede estar vacío",
        ));
    }
    if collapsed.chars().count() > MAX_NAME_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("name supera {MAX_NAME_CHARS} caracteres"),
        ));
    }
    if collapsed.chars().any(char::is_control) {
        return Err(bad_request(
            "validation_failed",
            "name no admite caracteres de control",
        ));
    }

    Ok(collapsed)
}

/// Slug canónico a partir de un texto libre.
///
/// `Consultoría TI` → `consultoria-ti`: los acentos se pliegan, todo lo que no
/// sea alfanumérico separa y los separadores repetidos se colapsan. Devuelve
/// `None` cuando el texto no aporta ningún carácter aprovechable (`"###"`), que
/// el servicio traduce a `400`.
pub fn slug(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut separator_pending = false;

    for character in raw.trim().to_lowercase().chars() {
        for folded in fold(character).chars() {
            if folded.is_ascii_alphanumeric() || folded.is_alphanumeric() {
                if separator_pending && !out.is_empty() && out.chars().count() < MAX_SLUG_CHARS {
                    out.push('-');
                }
                separator_pending = false;
                if out.chars().count() < MAX_SLUG_CHARS {
                    out.push(folded);
                }
            } else {
                separator_pending = true;
            }
        }
    }

    // El recorte por longitud puede dejar un separador final: fuera.
    let out = out.trim_end_matches('-');

    if out.is_empty() {
        None
    } else {
        Some(out.to_owned())
    }
}

/// Color `#rrggbb`, normalizado a minúsculas.
///
/// Se rechazan las formas cortas (`#fff`) y los nombres de color: el catálogo se
/// pinta tal cual en la UI y una representación ambigua acaba en un selector
/// que no la entiende.
pub fn color(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or_default();

    let valid = digits.len() == 6 && digits.chars().all(|value| value.is_ascii_hexdigit());
    if !valid {
        return Err(bad_request(
            "validation_failed",
            format!("color inválido: «{trimmed}». Formato admitido: #rrggbb"),
        ));
    }

    Ok(format!("#{}", digits.to_ascii_lowercase()))
}

/// Descripción libre: se recorta y una cadena vacía se guarda como `None`.
pub fn description(raw: &str) -> Result<Option<String>, AppError> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("description supera {MAX_DESCRIPTION_CHARS} caracteres"),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(bad_request(
            "validation_failed",
            "description no admite caracteres de control",
        ));
    }

    Ok(Some(trimmed.to_owned()))
}

/// Posición de orden: un entero no negativo.
pub fn position(value: i64) -> Result<i64, AppError> {
    if value < 0 {
        return Err(bad_request(
            "validation_failed",
            format!("position debe ser mayor o igual que 0, llegó {value}"),
        ));
    }
    Ok(value)
}

/// Escapa un texto para usarlo como literal dentro de un `$regex` anclado.
pub fn escape_regex(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for character in raw.chars() {
        if matches!(
            character,
            '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\'
        ) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// Plegado de acentos y ligaduras del español, el inglés y el resto de
/// alfabetos latinos que usa la cartera. Un carácter desconocido se conserva.
fn fold(character: char) -> String {
    let folded = match character {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => "a",
        'é' | 'è' | 'ê' | 'ë' => "e",
        'í' | 'ì' | 'î' | 'ï' => "i",
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => "o",
        'ú' | 'ù' | 'û' | 'ü' => "u",
        'ñ' => "n",
        'ç' => "c",
        'ý' | 'ÿ' => "y",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'ð' => "d",
        'þ' => "th",
        other => return other.to_string(),
    };
    folded.to_owned()
}

/// Recorta y colapsa los espacios (incluidos tabuladores y saltos) a uno solo.
fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_folds_accents_and_collapses_separators() {
        assert_eq!(slug("Consultoría TI").as_deref(), Some("consultoria-ti"));
        assert_eq!(
            slug("  Rutas y optimización  ").as_deref(),
            Some("rutas-y-optimizacion")
        );
        assert_eq!(slug("I+D / Soporte").as_deref(), Some("i-d-soporte"));
        assert_eq!(slug("Ñandú & Cía.").as_deref(), Some("nandu-cia"));
    }

    #[test]
    fn slug_returns_none_when_nothing_survives() {
        assert_eq!(slug("###"), None);
        assert_eq!(slug("   "), None);
        assert_eq!(slug(""), None);
    }

    #[test]
    fn slug_is_capped_without_leaving_a_trailing_separator() {
        let long = "a".repeat(200);
        let capped = slug(&long).expect("el texto produce slug");
        assert_eq!(capped.chars().count(), MAX_SLUG_CHARS);
        assert!(!capped.ends_with('-'));

        // El corte puede caer justo detrás de un separador: no debe quedar ahí.
        let words = "palabra ".repeat(40);
        let cut = slug(&words).expect("el texto produce slug");
        assert!(cut.chars().count() <= MAX_SLUG_CHARS);
        assert!(!cut.ends_with('-'), "«{cut}» no puede acabar en guion");
    }

    #[test]
    fn name_trims_collapses_and_rejects_empty() {
        assert_eq!(
            name("  Rutas   y  optimización ").expect("válido"),
            "Rutas y optimización"
        );
        assert_eq!(name(" ").expect_err("vacío").code, "validation_failed");
        assert_eq!(
            name(&"a".repeat(MAX_NAME_CHARS + 1))
                .expect_err("demasiado largo")
                .code,
            "validation_failed"
        );
    }

    #[test]
    fn color_accepts_only_the_six_digit_hex_form() {
        assert_eq!(color("#0EA5E9").expect("válido"), "#0ea5e9");
        assert_eq!(color(" #0ea5e9 ").expect("válido con espacios"), "#0ea5e9");

        for invalid in [
            "", "#fff", "0ea5e9", "#0ea5e", "#0ea5e99", "#zzzzzz", "azul",
        ] {
            assert_eq!(
                color(invalid).expect_err("color inválido").code,
                "validation_failed",
                "«{invalid}» no es un color válido"
            );
        }
    }

    #[test]
    fn description_clears_when_blank() {
        assert_eq!(description("   ").expect("válida"), None);
        assert_eq!(
            description("  Software de rutas.  ").expect("válida"),
            Some("Software de rutas.".to_owned())
        );
    }

    #[test]
    fn position_rejects_negative_values() {
        assert_eq!(position(0).expect("cero es válido"), 0);
        assert_eq!(
            position(-10).expect_err("negativo").code,
            "validation_failed"
        );
    }

    #[test]
    fn regex_escaping_makes_the_dot_literal() {
        assert_eq!(escape_regex("Rutas S.L."), "Rutas S\\.L\\.");
    }
}
