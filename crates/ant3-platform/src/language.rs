//! Language is a property of a read, never of the shared event log.
use std::{collections::HashMap, sync::LazyLock};

const TAGS: [&str; 10] = [
    "zh-Hans", "en", "es", "pt-BR", "fr", "de", "ja", "ko", "ru", "sv",
];
type Catalog = HashMap<&'static str, HashMap<&'static str, &'static str>>;
static MESSAGES: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("messages.json")).expect("invalid bundled translations")
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language(&'static str);

impl Default for Language {
    fn default() -> Self {
        Self(TAGS[0])
    }
}

impl Language {
    pub fn negotiate(header: &str) -> Self {
        let mut best = Self::default();
        let mut quality = 0.0;
        for entry in header.split(',') {
            let mut parts = entry.trim().split(';');
            let range = parts.next().unwrap_or_default().trim();
            let weight = match parts.next() {
                None => 1.0,
                Some(parameter) => {
                    let Some((key, value)) = parameter.split_once('=') else {
                        continue;
                    };
                    if !key.trim().eq_ignore_ascii_case("q") {
                        continue;
                    }
                    let Ok(value) = value.trim().parse::<f32>() else {
                        continue;
                    };
                    value
                }
            };
            if !(weight > quality && weight <= 1.0) || parts.next().is_some() {
                continue;
            }
            let primary = range.split('-').next().unwrap_or_default();
            if let Some(tag) = TAGS.into_iter().find(|tag| {
                range == "*" || tag.split('-').next().unwrap().eq_ignore_ascii_case(primary)
            }) {
                best = Self(tag);
                quality = weight;
            }
        }
        best
    }

    pub fn tag(self) -> &'static str {
        self.0
    }

    pub fn text(self, source: &'static str) -> &'static str {
        MESSAGES
            .get(source)
            .and_then(|row| row.get(self.0))
            .copied()
            .unwrap_or(source)
    }

    pub(crate) fn format(self, source: &'static str, value: impl ToString) -> String {
        self.text(source).replacen("{}", &value.to_string(), 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_priority_and_fallback() {
        for (header, expected) in [
            ("", "zh-Hans"),
            ("it, en;q=0", "zh-Hans"),
            ("DE-de;q=0.3, pt-PT;q=0.9, en;q=0.9", "pt-BR"),
            ("fr;q=NaN, es;q=2, JA-jp", "ja"),
            ("zh-CN, en", "zh-Hans"),
        ] {
            assert_eq!(Language::negotiate(header).tag(), expected);
        }
    }

    #[test]
    fn every_translation_has_the_required_arguments() {
        for (source, row) in MESSAGES.iter() {
            for tag in &TAGS[1..] {
                let text = row[tag];
                assert!(!text.trim().is_empty(), "{tag}: {source}");
                assert_eq!(
                    source.matches("{}").count(),
                    text.matches("{}").count(),
                    "{tag}: {source}"
                );
            }
        }
    }
}
