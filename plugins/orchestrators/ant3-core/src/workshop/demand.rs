use ant3_domain::collaboration::Preferences;
pub fn trail(start: i64, key: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("{start}/{key}"));
    format!(
        "gap-{}",
        hash[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

pub fn allowed(collaboration: bool, preferences: &Preferences) -> bool {
    let fixed = |k: &str, v: &str| {
        preferences
            .0
            .get(k)
            .is_some_and(|s| s.len() == 1 && s.contains(v))
    };
    collaboration && !fixed("size", "solo") && !fixed("dependencies", "serial")
}
