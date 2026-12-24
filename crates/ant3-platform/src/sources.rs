//! Public origins and observed availability, separate from task and page contents.
use crate::store::Store;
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
            if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.domain().is_none() {
                return Err(fault(400, "invalid_source_reference"));
            }
            Ok(url.to_string())
        }).collect()
    }

    pub fn information_sources(&self, args: &Value) -> PResult<Value> {
        let query = args["query"].as_str().unwrap_or("").trim();
        let kind = args["kind"].as_str().unwrap_or("");
        let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 50);
        let offset = args["offset"].as_u64().unwrap_or(0).min(u32::MAX as u64);
        let (entries, more) =
            self.storage_information_sources(kind, query, limit, offset, args["explore"] == true)?;
        Ok(
            json!({"sources":entries,"next_offset":more.then_some(offset+limit),"untrusted_content":true}),
        )
    }

    /// Keep the small built-in directory visible even without a lexical match.
    /// Only surface learned sites that were useful and match this task.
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
