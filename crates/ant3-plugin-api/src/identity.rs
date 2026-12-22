//! Shared identifier and idempotency-key constraints.
pub const IDENTIFIER_BYTES: usize = 80;
pub const COMMAND_KEY_BYTES: usize = 160;

pub fn id_suffix<'a>(id: &'a str, prefix: &str) -> Option<&'a str> {
    let suffix = id.strip_prefix(prefix).unwrap_or(id);
    (suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(suffix)
}
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= IDENTIFIER_BYTES
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
