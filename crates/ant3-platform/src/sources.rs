//! Public origins and observed availability, separate from task and page contents.
use crate::store::Store;
use ant3_plugin_api::source::{Change, catalog_domain};
use ant3_storage::error::{PResult, fault};
use serde_json::{Value, json};

impl Store {
    pub fn resolve_source_refs(&self, run: &str, refs: &[String]) -> PResult<Vec<String>> {
        if refs.len() > 8 || refs.iter().collect::<std::collections::HashSet<_>>().len() != refs.len() {
            return Err(fault(400, "invalid_source_reference"));
        }
        refs.iter().map(|reference| {
            if !ant3_plugin_api::tool::valid_source_reference(reference) {
                return Err(fault(400, "invalid_source_reference"));
            }
            let url = self.database().source_url_for_run(run, reference)?
                .ok_or_else(|| fault(400, "source_not_observed"))?;
            let url = reqwest::Url::parse(&url).map_err(|_| fault(400, "invalid_source_reference"))?;
            if !matches!((url.scheme(), url.port_or_known_default()), ("http", Some(80)) | ("https", Some(443)))
                || !url.username().is_empty() || url.password().is_some()
                || url.domain().and_then(catalog_domain).is_none()
            {
                return Err(fault(400, "invalid_source_reference"));
            }
            Ok(url.to_string())
        }).collect()
    }

    pub fn list_sources(&self, args: &Value) -> PResult<Value> {
        let query = args["query"].as_str().unwrap_or("").trim();
        let kind = args["kind"].as_str().unwrap_or("");
        let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 50);
        let offset = args["offset"].as_u64().unwrap_or(0).min(u32::MAX as u64);
        let (entries, more) = self.database().list_sources(
            kind, query, limit, offset, args["explore"] == true, args["include_deleted"] == true,
        )?;
        Ok(
            json!({"sources":entries,"next_offset":more.then_some(offset+limit),"untrusted_content":true}),
        )
    }

    pub fn change_source(&self, mut change: Change, key: &str) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let domain = catalog_domain(change.domain()).ok_or_else(|| fault(400, "invalid_source_domain"))?;
        if let Change::Create { source, .. } | Change::Update { source, .. } = &mut change {
            source.name = source.name.trim().to_owned();
            if source.name.is_empty() || source.name.len() > 160 || source.name.chars().any(char::is_control) {
                return Err(fault(400, "invalid_source_name"));
            }
            source.url = catalog_url(&source.url, &domain)?.to_string();
            if let Some(template) = source.search_template.as_mut() {
                *template = template.trim().to_owned();
                let marker = "ant3-catalog-query";
                if template.matches("{query}").count() != 1 || template.contains(marker) {
                    return Err(fault(400, "invalid_source_search_template"));
                }
                let rendered = catalog_url(&template.replace("{query}", marker), &domain)
                    .map_err(|_| fault(400, "invalid_source_search_template"))?;
                if !rendered.path().contains(marker)
                    && !rendered.query_pairs().any(|(_, value)| value.contains(marker))
                {
                    return Err(fault(400, "invalid_source_search_template"));
                }
            }
            for tags in [&mut source.topics, &mut source.languages] {
                if tags.len() > 16 { return Err(fault(400, "invalid_source_tags")); }
                let mut seen = std::collections::HashSet::new();
                for tag in tags {
                    *tag = tag.trim().to_owned();
                    if tag.is_empty() || tag.len() > 96 || tag.chars().any(char::is_control)
                        || !seen.insert(tag.to_lowercase()) {
                        return Err(fault(400, "invalid_source_tags"));
                    }
                }
            }
        }
        self.database().change_source(&domain, &change, key)
    }

    /// Keep built-in candidates visible. Learned and manually maintained sites
    /// surface when they match this task.
    pub fn source_candidates(&self, task: &str) -> PResult<Vec<Value>> {
        let task = task.to_lowercase();
        // Match ASCII labels as words, including when adjacent to Chinese text.
        let mut words = String::from(" ");
        for word in task
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
        {
            words.push_str(word);
            words.push(' ');
        }
        self.storage_source_candidates(&task, &words)
    }

    pub fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> PResult<()> {
        self.record_site(host, outcome, kind, &[])
    }

    pub fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> PResult<()> {
        self.record_site(host, "useful", kind, topics)
    }

    fn record_site(
        &self,
        host: &str,
        outcome: &str,
        kind: Option<&str>,
        topics: &[&str],
    ) -> PResult<()> {
        if host.len() > 253
            || !host.contains('.')
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(fault(400, "invalid_public_origin"));
        }
        let changed = self.record_site_in_storage(host, outcome, kind, topics)?;
        if outcome == "useful" && !changed {
            return Err(fault(400, "source_not_observed"));
        }
        Ok(())
    }
}

fn catalog_url(value: &str, domain: &str) -> PResult<reqwest::Url> {
    let value = value.trim();
    let invalid = || fault(400, "invalid_source_url");
    if value.len() > 2048 { return Err(invalid()); }
    let url = reqwest::Url::parse(value).map_err(|_| invalid())?;
    let host = url.domain().and_then(catalog_domain).ok_or_else(invalid)?;
    if !matches!((url.scheme(), url.port_or_known_default()), ("http", Some(80)) | ("https", Some(443)))
        || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()
        || !(host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))
    {
        return Err(invalid());
    }
    Ok(url)
}
