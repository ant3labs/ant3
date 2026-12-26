//! Application-side source tokenization, independent of the search database.

use std::{collections::HashSet, sync::LazyLock};

static JIEBA: LazyLock<jieba_rs::Jieba> = LazyLock::new(jieba_rs::Jieba::new);

fn tokens(text: &str, expand: bool) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .flat_map(move |word| {
            if word.is_ascii() {
                vec![word]
            } else if expand {
                JIEBA.cut_for_search(word, true)
            } else {
                JIEBA.cut(word, true)
            }
        })
}

pub(crate) fn index_text(text: &str) -> String {
    tokens(&text.to_lowercase(), true)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn query_terms(text: &str, min_chars: usize) -> Vec<String> {
    let text: String = text
        .chars()
        .take(4096)
        .flat_map(char::to_lowercase)
        .collect();
    let mut seen = HashSet::new();
    tokens(&text, false)
        .filter(|term| {
            let len = term.chars().count();
            (min_chars..=96).contains(&len) && seen.insert(*term)
        })
        .take(48)
        .map(str::to_owned)
        .collect()
}
