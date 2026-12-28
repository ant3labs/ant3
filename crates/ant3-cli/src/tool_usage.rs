//! Aggregate local receipts without exporting Run IDs, arguments, or output.
use ant3_storage::repositories::tool_usage::{ToolUsageEvent, visit_tool_usage};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Default)]
struct ToolStats {
    counts: BTreeMap<String, u64>,
    times: Vec<i64>,
    runs: HashSet<String>,
}

impl ToolStats {
    fn count(&mut self, name: &str, by: u64) {
        *self.counts.entry(name.to_owned()).or_default() += by;
    }
}

#[derive(Default)]
struct Report {
    tools: HashMap<String, ToolStats>,
    pending: HashMap<(String, String), i64>,
    seen: HashSet<(String, String, [u8; 32])>,
}

fn error_reason(receipt: &Value) -> String {
    let error = receipt["error"]["code"].as_str().unwrap_or("");
    match error {
        "web_http_error"
        | "web_redirect_requires_review"
        | "web_timeout"
        | "web_request_failed"
        | "web_text_required"
        | "invalid_arguments"
        | "browser_navigation_failed" => format!("reason_{error}"),
        _ if receipt["exit_code"].as_i64().is_some_and(|code| code != 0) => {
            "reason_exit_code".into()
        }
        _ => "reason_other".into(),
    }
}

impl Report {
    fn record(&mut self, event: ToolUsageEvent) {
        let call = &event.data["call"];
        let (Some(name), Some(id)) = (call["name"].as_str(), call["id"].as_str()) else {
            return;
        };
        if name.is_empty() || id.is_empty() {
            return;
        }
        let stats = self.tools.entry(name.into()).or_default();
        let key = (event.run.clone(), id.into());
        stats.runs.insert(event.run.clone());
        if event.started {
            if let Some(args) = call.get("arguments") {
                let mut args = args.clone();
                args.sort_all_objects();
                let digest = Sha256::digest(args.to_string().as_bytes()).into();
                let repeated = !self.seen.insert((event.run, name.into(), digest));
                stats.count("same_args", u64::from(repeated));
            }
            stats.count("starts", 1);
            self.pending.insert(key, event.at);
            return;
        }
        let begin = self.pending.remove(&key);
        let receipt = &event.data["receipt"];
        let outcome = receipt["outcome"].as_str().unwrap_or("unknown");
        stats.count("receipts", 1);
        stats.count(outcome, 1);
        if outcome == "error" {
            let error = &receipt["error"];
            if matches!(
                error["code"].as_str(),
                Some("web_http_error" | "web_redirect_requires_review")
            ) && let Some(status @ 100..=599) = error["details"]["status"].as_i64()
            {
                stats.count(&format!("http_{status}"), 1);
            }
            stats.count(&error_reason(receipt), 1);
        }
        if let Some(elapsed) = event.data["metrics"]["elapsed_ms"].as_i64() {
            stats.times.push(elapsed);
            stats.count("timed", 1);
        } else if let Some(at) = begin
            && event.at >= at
        {
            stats.times.push(event.at - at);
            stats.count("estimated", 1);
        }
    }
}

pub fn export(file: &Path, since: i64) -> ant3_cli::client::ClientResult<()> {
    let mut report = Report::default();
    visit_tool_usage(file, since, |event| report.record(event))?;
    let result = report
        .tools
        .into_iter()
        .map(|(name, mut stats)| {
            stats.times.sort_unstable();
            let mut counts = serde_json::to_value(stats.counts)?;
            counts["runs"] = json!(stats.runs.len());
            for percentile in [50, 95] {
                if !stats.times.is_empty() {
                    let index = (stats.times.len() * percentile).div_ceil(100) - 1;
                    counts[format!("p{percentile}_ms")] = json!(stats.times[index]);
                }
            }
            Ok((name, counts))
        })
        .collect::<Result<serde_json::Map<_, _>, serde_json::Error>>()?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
