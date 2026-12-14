use serde_json::{Value, json};

// Project only the report being handed off. Never copy another board.result
// receipt recursively, or infer success from selected excerpts.
pub(crate) fn compact(report: &Value) -> Value {
    project(report, 4096, false)
}

pub(crate) fn for_audit(report: &Value) -> Value {
    project(report, crate::limits::AUDIT_EVIDENCE_BYTES / 6, true)
}

fn project(report: &Value, budget: usize, excerpts: bool) -> Value {
    let observations = report["observations"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut result = json!({"observation_count": observations.len()});
    for key in [
        "output",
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
    let mut evidence = Vec::new();
    let mut remaining = budget;
    for obs in observations.iter().rev() {
        let name = obs["call"]["name"].as_str().unwrap_or_default();
        let content = &obs["output"]["content"];
        let mut item = json!({"tool":name,"id":obs["call"]["id"]});
        match name {
            "platform.workspace.publish" | "platform.board.delivery" => {
                item["receipt"] = content.clone();
            }
            "web_fetch" if content["digest"].is_string() => {
                item["source"] = content["source"].clone();
                item["digest"] = content["digest"].clone();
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
            "bash" | "exec_command" | "write_stdin" if content["exit_code"].is_number() => {
                item["exit_code"] = content["exit_code"].clone();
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

#[test]
fn handoff_keeps_answer_and_audit_keeps_both_ends_of_output() {
    let report = json!({"output":"final","observations":[
        {"call":{"name":"platform.board.result"},"output":{"content":{"content":"nested report"}}},
        {"call":{"name":"bash","id":"check"},"output":{"content":{"exit_code":0,
            "stdout":{"text":format!("checks passed{}done","字".repeat(5000))}}}}
    ]});
    let handoff = compact(&report);
    assert_eq!(handoff["output"], "final");
    assert_eq!(handoff["evidence_samples"][0]["exit_code"], 0);
    assert!(!handoff.to_string().contains("nested report"));
    let audit = for_audit(&report);
    let excerpt = audit["evidence_samples"][0]["stdout"].as_str().unwrap();
    assert!(excerpt.starts_with("checks passed") && excerpt.ends_with("done"));
}
