use serde_json::{Value, json};

// Project only the report being handed off. Never copy another board.result
// receipt recursively, or infer success from selected excerpts.
pub(crate) fn compact(report: &Value) -> Value {
    project(report, 4096, false)
}

pub(crate) fn for_audit(report: &Value) -> Value {
    project(
        report,
        crate::core_host::limits::AUDIT_EVIDENCE_BYTES / 6,
        true,
    )
}

fn project(report: &Value, budget: usize, excerpts: bool) -> Value {
    let observations = report["observations"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut result = json!({"observation_count": observations.len()});
    for key in [
        "summary",
        "error",
        "completion_kind",
        "is_document",
        "artifacts",
    ] {
        if let Some(value) = report.get(key) {
            result[key] = value.clone();
        }
    }
    if let Some(output) = report.get("output") {
        if excerpts {
            result["output"] = output.clone();
        } else if let Some(text) = output.as_str() {
            let preview: String = text.chars().take(1200).collect();
            if preview.len() < text.len() {
                result["output_truncated"] = json!(true);
                result["output_characters"] = json!(text.chars().count());
            }
            result["output"] = json!(preview);
        }
    }
    let mut evidence = Vec::new();
    let mut seen_passages = std::collections::HashSet::new();
    let mut remaining = budget;
    for obs in observations.iter().rev() {
        let name = obs["call"]["name"].as_str().unwrap_or_default();
        let content = &obs["output"]["content"];
        let receipt = &obs["receipt"];
        let mut item = json!({"tool":name,"id":obs["call"]["id"]});
        match name {
            "workspace.artifact.publish" | "ant3.delivery.submit" => {
                item["receipt"] = content.clone();
            }
            "web.read" | "browser"
                if receipt["outcome"] == "returned" && content["source_status"] == "readable"
                    && receipt["references"]["source_ref"].is_string() && content["digest"].is_string() =>
            {
                // Preserve distinct passages from the same source. Repeated
                // reads and failed literal searches add no supporting text.
                if excerpts {
                    if content["found"] == false || content["needs_render"] == true {
                        continue;
                    }
                    if let (Some(source), Some(digest), Some(text)) = (
                        content["source"].as_str().or_else(|| content["url"].as_str()),
                        content["digest"].as_str(),
                        content["text"].as_str(),
                    ) && (text.is_empty() || !seen_passages.insert((source, digest, text)))
                    {
                        continue;
                    }
                }
                item["source"] = content.get("source").unwrap_or(&content["url"]).clone();
                item["digest"] = content["digest"].clone();
                item["source_ref"] = receipt["references"]["source_ref"].clone();
                item["source_status"] = content["source_status"].clone();
                if !excerpts {
                    item["truncated"] =
                        json!(content["truncated"] == true || content["source_truncated"] == true);
                    if !seen_passages.insert((
                        content
                            .get("source")
                            .unwrap_or(&content["url"])
                            .as_str()
                            .unwrap_or_default(),
                        content["digest"].as_str().unwrap_or_default(),
                        "",
                    )) {
                        continue;
                    }
                }
                if excerpts && let Some(text) = content["text"].as_str() {
                    let center = content["match_byte"]
                        .as_u64()
                        .unwrap_or(0)
                        .saturating_sub(content["start_byte"].as_u64().unwrap_or(0))
                        as usize;
                    let start =
                        text.floor_char_boundary(center.saturating_sub(128).min(text.len()));
                    item["excerpt"] = json!(
                        &text[start..text.floor_char_boundary((start + 768).min(text.len()))]
                    );
                }
            }
            "web.read" | "web.search" | "browser" if !excerpts => {
                if let Some(code) = receipt["error"]["code"]
                    .as_str()
                    .or_else(|| content["error"].as_str())
                {
                    item["error"] = json!(code);
                } else if content["found"] == false
                    || content["results"].as_array().is_some_and(Vec::is_empty)
                {
                    item["source_status"] = json!("empty");
                } else if content["source_status"] == "unreadable" {
                    item["source_status"] = json!("unreadable");
                } else {
                    continue;
                }
            }
            "shell.run" | "shell.output" | "shell.input" | "shell.stop" | "shell.start" | "shell.session" if receipt["exit_code"].is_number() => {
                item["exit_code"] = receipt["exit_code"].clone();
                if excerpts {
                    for channel in ["stdout", "stderr"] {
                        if let Some(text) = content[channel]["text"]
                            .as_str()
                            .or_else(|| content[channel].as_str())
                            .filter(|s| !s.is_empty())
                        {
                            item[channel] = if text.len() <= 3072 {
                                json!(text)
                            } else {
                                let head = text.floor_char_boundary(1536);
                                let tail = text.ceil_char_boundary(text.len() - 1536);
                                json!(format!("{}\n[...]\n{}", &text[..head], &text[tail..]))
                            };
                        }
                    }
                }
            }
            _ => continue,
        }
        let bytes = item.to_string().len() + 1;
        if bytes <= remaining {
            remaining -= bytes;
            evidence.push(item);
        }
        if remaining < 64 {
            break;
        }
    }
    evidence.reverse();
    result["evidence_samples"] = json!(evidence);
    result
}
