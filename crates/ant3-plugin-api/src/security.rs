//! Small, dependency-free safety predicates shared by memory boundaries.
//!
//! These checks identify credential-shaped data. They intentionally do not
//! classify ordinary prose by words such as `token`, `secret` or `password`.

fn compact_token(value: &str) -> Option<&str> {
    let token =
        value.trim_matches(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.'));
    (!token.is_empty()).then_some(token)
}

fn high_entropy_token(value: &str) -> bool {
    let Some(token) = compact_token(value) else {
        return false;
    };
    if token.len() < 16 || token.chars().any(char::is_whitespace) {
        return false;
    }
    let mut classes = 0;
    classes += token.bytes().any(|b| b.is_ascii_lowercase()) as usize;
    classes += token.bytes().any(|b| b.is_ascii_uppercase()) as usize;
    classes += token.bytes().any(|b| b.is_ascii_digit()) as usize;
    classes += token.bytes().any(|b| !b.is_ascii_alphanumeric()) as usize;
    classes >= 3
}

fn secret_assignment(value: &str) -> bool {
    value.split(['=', ':']).skip(1).any(|right| {
        right
            .split_whitespace()
            .any(|token| high_entropy_token(token) || known_secret_token(token))
    })
}

fn known_secret_token(value: &str) -> bool {
    value.split_whitespace().any(|word| {
        let word =
            word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'));
        (word.starts_with("sk-") && word.len() >= 20)
            || (word.starts_with("ghp_") && word.len() >= 20)
            || (word.starts_with("github_pat_") && word.len() >= 30)
            || (word.starts_with("xoxb-") && word.len() >= 20)
            || (word.starts_with("AIza") && word.len() >= 30)
            || (word.starts_with("AKIA") && word.len() >= 16)
            || (word.starts_with("eyJ") && word.split('.').count() == 3 && word.len() >= 40)
    })
}

fn credential_url(value: &str) -> bool {
    value.split_whitespace().any(|word| {
        let Some((scheme, rest)) = word.split_once("://") else {
            return false;
        };
        if !matches!(scheme, "http" | "https" | "ssh" | "ftp") {
            return false;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        authority.contains('@')
            || rest.split(['?', '&']).any(|part| {
                part.split_once('=')
                    .is_some_and(|(_, value)| high_entropy_token(value))
            })
    })
}

fn personal_identifier(value: &str) -> bool {
    let email = value.split_whitespace().any(|word| {
        let Some((local, domain)) = word.split_once('@') else {
            return false;
        };
        !local.is_empty() && domain.contains('.') && domain.chars().all(|c| c.is_ascii_graphic())
    });
    let digits = value.chars().filter(char::is_ascii_digit).count();
    let phone_shape = digits >= 10
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | ' '));
    email || phone_shape
}

/// Return true only when the value has a high-confidence secret or personal
/// identifier shape. Ordinary explanatory text and public URLs remain valid.
pub fn contains_sensitive_shape(value: &str) -> bool {
    value.contains("-----BEGIN ")
        || known_secret_token(value)
        || secret_assignment(value)
        || credential_url(value)
        || personal_identifier(value)
}

/// Validate a candidate before it enters private memory.
pub fn safe_memory_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.chars().any(char::is_control)
        && !contains_sensitive_shape(value)
}
