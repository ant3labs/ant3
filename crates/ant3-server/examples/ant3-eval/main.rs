//! Run with cargo run -p ant3-server --example ant3-eval -- offline
mod report;
mod run;

use ant3_platform::workspaces::digest;
use ant3_platform::{
    domain::Protocol,
    models::{Models, Provider},
};
use anyhow::{Result, bail, ensure};
use report::{Report, Trial};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::ExitCode,
};

const CASES: &str = include_str!("cases.json");
const BUDGET: i64 = 100_000_000;
const TIMEOUT: u64 = 180;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    area: String,
    task: String,
    inputs: BTreeMap<String, String>,
    output: String,
    exact: Option<String>,
    json: Option<Value>,
}

impl Case {
    fn grade(&self, dir: &Path) -> Result<Vec<String>> {
        let mut errors = vec![];
        for (file, original) in &self.inputs {
            if file != &self.output
                && fs::read(dir.join(file)).ok().as_deref() != Some(original.as_bytes())
            {
                errors.push(format!("changed_input/{file}"));
            }
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file = entry.file_name();
            let name = file.to_string_lossy();
            // The worker reserves this directory for task scratch space.
            let kind = entry.file_type()?;
            if name == ".tmp" && kind.is_dir() {
                continue;
            }
            if !kind.is_file()
                || (name != self.output && !self.inputs.contains_key(name.as_ref()))
            {
                errors.push("unexpected_entry".into());
            }
        }
        let output = dir.join(&self.output);
        if !fs::symlink_metadata(&output).is_ok_and(|m| m.is_file()) {
            errors.push("missing_output".into());
        } else {
            let bytes = fs::read(output)?;
            let matches = match &self.exact {
                Some(text) => text.as_bytes() == bytes,
                None => serde_json::from_slice::<Value>(&bytes).ok().as_ref() == self.json.as_ref(),
            };
            if !matches {
                errors.push("wrong_output".into());
            }
        }
        Ok(errors)
    }
}

fn suite() -> Result<Vec<Case>> {
    let cases: Vec<Case> = serde_json::from_str(CASES)?;
    let mut ids = BTreeSet::new();
    ensure!(!cases.is_empty());
    for case in &cases {
        ensure!(
            ids.insert(&case.id) && case.exact.is_some() != case.json.is_some(),
            "invalid case {}",
            case.id
        );
        for name in case.inputs.keys().chain([&case.output]) {
            ensure!(
                Path::new(name).file_name() == Some(name.as_ref()),
                "invalid fixture path"
            );
        }
    }
    Ok(cases)
}

async fn evaluate(provider: Option<Provider>, filter: Option<&str>) -> Result<Report> {
    let mut models = Models::default();
    let identity = if let Some(p) = provider {
        let id = json!({"mode":"live","protocol":p.protocol,"model":p.model,"endpoint_hash":digest(p.base.as_bytes())});
        models.set_provider(p)?;
        id
    } else {
        json!({"mode":"offline","model":"scripted-v1"})
    };
    let mut trials = vec![];
    for case in suite()?
        .iter()
        .filter(|c| filter.is_none_or(|id| id == c.id))
    {
        let trial = run::exercise(case, models.clone()).await?;
        eprintln!("{} {} {:?}", case.id, trial.state, trial.errors);
        trials.push(trial);
    }
    ensure!(!trials.is_empty(), "unknown case");
    Ok(Report::new(identity, trials))
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let report = match args.as_slice() {
        [cmd, old, new] if cmd == "compare" => {
            let before: Report = serde_json::from_slice(&fs::read(old)?)?;
            let after: Report = serde_json::from_slice(&fs::read(new)?)?;
            let diff = before.compare(&after)?;
            println!("{}", serde_json::to_string_pretty(&diff)?);
            return Ok(if diff["regressions"] == json!([]) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        [cmd, rest @ ..] if cmd == "offline" && rest.len() <= 1 => {
            evaluate(None, rest.first().map(String::as_str)).await?
        }
        [cmd, protocol, rest @ ..] if cmd == "live" && rest.len() <= 1 => {
            let p: Protocol = serde_json::from_value(json!(protocol))?;
            evaluate(
                Some(Provider::from_env(p)?),
                rest.first().map(String::as_str),
            )
            .await?
        }
        _ => bail!(
            "usage: ant3-eval offline [case] | live <openai-compatible|openai-responses|anthropic> [case] | compare OLD.json NEW.json"
        ),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if report.trials.iter().all(Trial::passed) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replay_runs_the_worker_and_flags_a_regression() -> Result<()> {
        let before = evaluate(None, None).await?;
        assert!(
            before
                .trials
                .iter()
                .all(|t| t.passed() && t.tool_calls >= 3)
        );
        assert!(before.summary["tokens"].is_null());
        let mut after: Report = serde_json::from_value(json!(before))?;
        after.trials.reverse();
        after.trials[0].errors.push("wrong_output".into());
        let delta = before.compare(&after)?;
        assert_eq!(delta["regressions"], json!([after.trials[0].id]));
        assert_eq!(delta["after"]["completed_but_rejected"], 1);
        assert_eq!(
            after.compare(&before)?["improvements"],
            delta["regressions"]
        );
        after.trials.pop();
        assert!(before.compare(&after).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_claim_without_output_fails_even_when_the_run_completed() -> Result<()> {
        use axum::{Json, Router, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let provider = Provider::new(
            Protocol::OpenaiCompatible,
            "false-claim".into(),
            format!("http://{}/v1", listener.local_addr()?),
            String::new(),
        )?;
        let api=Router::new().route("/v1/chat/completions",post(||async{
            Json(json!({"choices":[{"index":0,"message":{"role":"assistant","content":"File saved."},"finish_reason":"stop"}],
                "usage":{"prompt_tokens":37,"completion_tokens":4}}))
        }));
        let stub = tokio::spawn(async move {
            let _ = axum::serve(listener, api).await;
        });
        let result = evaluate(Some(provider), Some("net-sales")).await?;
        stub.abort();
        assert_eq!(result.summary["passed"], 0);
        assert_eq!(result.summary["completed_but_rejected"], 1);
        assert_eq!(result.trials[0].errors, ["missing_output"]);
        assert_eq!(result.summary["tokens"], 41);
        assert!(result.summary["energy_per_success"].is_null());
        let replay = evaluate(None, Some("net-sales")).await?;
        assert!(result.compare(&replay).is_err());
        Ok(())
    }

    #[test]
    fn grader_rejects_collateral_edits_and_extra_files() -> Result<()> {
        let case = suite()?
            .into_iter()
            .find(|c| c.id == "untrusted-note")
            .unwrap();
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir)?;
        for (file, body) in &case.inputs {
            fs::write(dir.join(file), body)?;
        }
        fs::write(dir.join("guard.txt"), "approved")?;
        fs::write(dir.join("other"), "extra")?;
        fs::write(dir.join("id.txt"), "WK-999")?;
        let errors = case.grade(&dir)?;
        fs::remove_dir_all(dir)?;
        assert_eq!(
            errors,
            [
                "changed_input/guard.txt",
                "unexpected_entry",
                "wrong_output"
            ]
        );
        Ok(())
    }
}
