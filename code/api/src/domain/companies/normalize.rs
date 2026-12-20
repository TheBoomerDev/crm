//! Normalización de los campos que se comparan entre sistemas.
//!
//! Un dominio llega como `https://www.Acme.ES/path?q=1`, como `acme.es` o como
//! `WWW.ACME.ES:8080/`; todos son la misma empresa y la deduplicación tiene que
//! verlo así. Estas funciones son la única puerta: el servicio las llama antes
//! de escribir y los tests de casos sucios viven aquí.

use std::collections::{HashMap, HashSet};

use crate::error::AppError;

use super::bad_request;

/// Longitud máxima del nombre comercial, en caracteres.
pub const MAX_NAME_CHARS: usize = 200;

/// Longitud máxima del host normalizado (límite del DNS).
pub const MAX_DOMAIN_CHARS: usize = 253;

/// Longitud máxima de una etiqueta de negocio.
pub const MAX_TAG_CHARS: usize = 64;

/// Etiquetas admitidas por empresa.
pub const MAX_TAGS: usize = 50;

/// Longitud máxima de las notas libres.
pub const MAX_NOTES_CHARS: usize = 20_000;

/// Normaliza un dominio a host puro: minúsculas, sin esquema, sin `www.`, sin
/// puerto, sin credenciales, sin path, sin query, sin barra ni punto final.
///
/// Devuelve `Ok(None)` cuando el campo viene vacío (el dominio es opcional) y
/// `Err(validation_failed)` cuando hay texto pero no es un dominio utilizable:
/// un valor basura no debe entrar en la clave de deduplicación.
pub fn domain(raw: &str) -> Result<Option<String>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    // `to_ascii_lowercase` no toca lo no-ASCII: eso se rechaza después, en vez
    // de plegarse a un host distinto del que tecleó el usuario.
    let mut rest = trimmed.to_ascii_lowercase();

    if let Some((_, after)) = rest.split_once("://") {
        rest = after.to_owned();
    }
    if let Some(after) = rest.strip_prefix("//") {
        rest = after.to_owned();
    }
    // Credenciales embebidas: `usuario:clave@host`.
    if let Some((_, after)) = rest.rsplit_once('@') {
        rest = after.to_owned();
    }

    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_owned();
    let host = strip_port(&host);
    let host = host.trim_end_matches('.').trim_start_matches("www.");
    let host = host.trim_end_matches('.');

    validate_host(raw, host)
}

/// Quita `:puerto` cuando el puerto son solo dígitos.
fn strip_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((head, port)) if !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()) => {
            head
        }
        _ => host,
    }
}

/// Reglas de host: ASCII, al menos dos etiquetas, etiquetas sin guiones en los
/// extremos y un TLD alfabético (o punycode).
fn validate_host(raw: &str, host: &str) -> Result<Option<String>, AppError> {
    if host.is_empty() {
        return Err(invalid_domain(raw, "no contiene un host"));
    }
    if !host.is_ascii() {
        return Err(invalid_domain(
            raw,
            "solo se admiten dominios ASCII; usa la forma punycode (xn--...)",
        ));
    }
    if host.chars().count() > MAX_DOMAIN_CHARS {
        return Err(invalid_domain(
            raw,
            &format!("supera {MAX_DOMAIN_CHARS} caracteres"),
        ));
    }

    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid_domain(
            raw,
            "debe incluir un punto (ejemplo: acme.es)",
        ));
    }

    for label in &labels {
        if label.is_empty() {
            return Err(invalid_domain(raw, "contiene un punto consecutivo"));
        }
        if label.len() > 63 {
            return Err(invalid_domain(
                raw,
                "tiene una etiqueta de más de 63 caracteres",
            ));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid_domain(
                raw,
                "tiene una etiqueta que empieza o termina con guion",
            ));
        }
        if !label
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        {
            return Err(invalid_domain(
                raw,
                "contiene caracteres no válidos (solo letras, dígitos y guiones)",
            ));
        }
    }

    let tld = labels.last().copied().unwrap_or_default();
    let tld_ok = tld.len() >= 2
        && (tld.chars().all(|ch| ch.is_ascii_alphabetic()) || tld.starts_with("xn--"));
    if !tld_ok {
        return Err(invalid_domain(
            raw,
            "el dominio de nivel superior no es válido",
        ));
    }

    Ok(Some(host.to_owned()))
}

fn invalid_domain(raw: &str, reason: &str) -> AppError {
    bad_request(
        "validation_failed",
        format!("domain inválido: «{raw}» {reason}"),
    )
}

/// Nombre comercial: espacios colapsados, sin controles y con longitud acotada.
pub fn name(raw: &str) -> Result<String, AppError> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        return Err(bad_request("validation_failed", "name es obligatorio"));
    }
    if cleaned.chars().count() > MAX_NAME_CHARS {
        return Err(bad_request(
            "validation_failed",
            format!("name no puede superar {MAX_NAME_CHARS} caracteres"),
        ));
    }
    Ok(cleaned)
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

/// Código de país: dos letras se guardan en mayúsculas (`es` → `ES`); cualquier
/// otro texto se conserva tal cual para no inventar un país.
pub fn country(raw: &str) -> Option<String> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        None
    } else if cleaned.len() == 2 && cleaned.chars().all(|ch| ch.is_ascii_alphabetic()) {
        Some(cleaned.to_ascii_uppercase())
    } else {
        Some(cleaned)
    }
}

/// Etiquetas: minúsculas, sin vacías y sin duplicados, en el orden de entrada.
pub fn tags(raw: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for value in raw {
        let tag = collapse_whitespace(&value).to_ascii_lowercase();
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

/// IDs de referencia (`business_line_ids`): `trim`, sin vacíos y sin duplicados.
pub fn ids(raw: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    raw.into_iter()
        .filter_map(|value| {
            let id = value.trim().to_owned();
            if id.is_empty() || !seen.insert(id.clone()) {
                None
            } else {
                Some(id)
            }
        })
        .collect()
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

/// Colapsa cualquier secuencia de espacios, tabs y saltos de línea en un espacio.
pub fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Escapa los metacaracteres de regex para usar el texto como prefijo literal
/// en un `$regex` anclado (`^term`), que es la búsqueda que MODELO_DATOS §11
/// permite con los índices disponibles.
pub fn escape_regex(input: &str) -> String {
    const SPECIAL: [char; 14] = [
        '\\', '.', '^', '$', '*', '+', '?', '(', ')', '[', ']', '{', '}', '|',
    ];
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if SPECIAL.contains(&ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(raw: &str) -> String {
        domain(raw)
            .expect("dominio válido")
            .expect("dominio presente")
    }

    #[test]
    fn strips_scheme_www_path_query_port_and_trailing_slash() {
        assert_eq!(normalized("HTTPS://WWW.Acme.ES/path?q=1"), "acme.es");
        assert_eq!(normalized("http://acme.es:8080/"), "acme.es");
        assert_eq!(normalized("https://acme.es//"), "acme.es");
        assert_eq!(normalized("acme.es/path"), "acme.es");
        assert_eq!(normalized("acme.es/"), "acme.es");
        assert_eq!(normalized("acme.es?utm=1"), "acme.es");
        assert_eq!(normalized("acme.es#top"), "acme.es");
        assert_eq!(normalized("www.acme.es"), "acme.es");
        assert_eq!(normalized("acme.es."), "acme.es");
        assert_eq!(normalized("  WWW.Acme.ES:443/  "), "acme.es");
        assert_eq!(normalized("//acme.es/login"), "acme.es");
        assert_eq!(normalized("https://user:pass@www.acme.es/x"), "acme.es");
        assert_eq!(normalized("acme.co.uk"), "acme.co.uk");
        assert_eq!(normalized("xn--mnchen-3ya.de"), "xn--mnchen-3ya.de");
        assert_eq!(normalized("acme.museum"), "acme.museum");
    }

    #[test]
    fn empty_input_is_absent_not_invalid() {
        assert_eq!(domain("").expect("vacío es válido"), None);
        assert_eq!(domain("   ").expect("espacios es válido"), None);
    }

    #[test]
    fn rejects_values_that_are_not_a_host() {
        for raw in [
            "no es un dominio",
            "acme",
            "-acme.es",
            "acme-.es",
            "acme..es",
            "acme.es:abc",
            "acme_es.com",
            ".acme.es",
            "münchen.de",
            "https://",
            "acme.123",
            "acme.c",
        ] {
            let error = domain(raw).expect_err(&format!("«{raw}» debe rechazarse"));
            assert_eq!(error.code, "validation_failed", "raw: {raw}");
            assert!(error.message.contains("domain inválido"), "raw: {raw}");
        }
    }

    #[test]
    fn rejects_hosts_longer_than_the_dns_limit() {
        let label = "a".repeat(63);
        let raw = format!("{label}.{label}.{label}.{label}.com");
        let error = domain(&raw).expect_err("host demasiado largo");
        assert!(error.message.contains("253"));
    }

    #[test]
    fn collapses_name_whitespace_and_keeps_case() {
        assert_eq!(
            name("  Acme \t Iberia\n Sl ").expect("nombre válido"),
            "Acme Iberia Sl"
        );
    }

    #[test]
    fn name_is_mandatory_and_bounded() {
        let error = name("   ").expect_err("name vacío");
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("obligatorio"));

        assert!(name(&"a".repeat(MAX_NAME_CHARS)).is_ok());
        let error = name(&"a".repeat(MAX_NAME_CHARS + 1)).expect_err("name demasiado largo");
        assert!(error.message.contains("200"));
    }

    #[test]
    fn text_returns_none_for_blank_values() {
        assert_eq!(text("  "), None);
        assert_eq!(text("  Valencia "), Some("Valencia".to_owned()));
    }

    #[test]
    fn notes_keep_line_breaks_and_normalize_carriage_returns() {
        assert_eq!(
            notes("  Línea uno\r\nLínea dos\r\n").expect("notas válidas"),
            Some("Línea uno\nLínea dos".to_owned())
        );
        assert_eq!(notes(" \n ").expect("vacío"), None);
    }

    #[test]
    fn country_uppercases_two_letter_codes_only() {
        assert_eq!(country("es"), Some("ES".to_owned()));
        assert_eq!(country(" España "), Some("España".to_owned()));
        assert_eq!(country(""), None);
    }

    #[test]
    fn tags_lowercase_dedupe_and_drop_empty_values() {
        let tags = tags(vec![
            "  Feria-2026 ".to_owned(),
            "feria-2026".to_owned(),
            "".to_owned(),
            "Inbound".to_owned(),
        ])
        .expect("tags válidas");
        assert_eq!(tags, vec!["feria-2026".to_owned(), "inbound".to_owned()]);
    }

    #[test]
    fn tags_reject_over_long_values() {
        let error = tags(vec!["x".repeat(MAX_TAG_CHARS + 1)]).expect_err("tag larga");
        assert_eq!(error.code, "validation_failed");
    }

    #[test]
    fn ids_dedupe_and_drop_blank_values() {
        assert_eq!(
            ids(vec![
                " a ".to_owned(),
                "a".to_owned(),
                "".to_owned(),
                "b".to_owned()
            ]),
            vec!["a".to_owned(), "b".to_owned()]
        );
    }

    #[test]
    fn external_ids_lowercase_keys_and_drop_empty_pairs() {
        let raw = HashMap::from([
            (" Twenty ".to_owned(), " abc-123 ".to_owned()),
            ("hubspot".to_owned(), "   ".to_owned()),
            ("".to_owned(), "x".to_owned()),
        ]);
        let cleaned = external_ids(raw);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned.get("twenty").map(String::as_str), Some("abc-123"));
    }

    #[test]
    fn escape_regex_neutralizes_metacharacters() {
        assert_eq!(escape_regex("a.c*(d)"), "a\\.c\\*\\(d\\)");
        assert_eq!(escape_regex("acme"), "acme");
    }
}
