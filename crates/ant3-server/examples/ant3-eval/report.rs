use super::*;
use serde::Serialize;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Trial {
    pub id: String,
    pub area: String,
    pub state: String,
    pub errors: Vec<String>,
    pub elapsed_ms: u64,
    pub energy: i64,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub interventions: u64,
    #[serde(default)]
    pub intervention_kinds: Vec<String>,
    #[serde(default)]
    pub tools_started: Vec<String>,
    pub usage_samples: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}
impl Trial {
    pub fn passed(&self) -> bool {
        self.state == "completed" && self.errors.is_empty()
    }
    pub fn observe(&mut self, event: &Value) {
        let data = &event["data"]["data"];
        match event["kind"].as_str() {
            Some("execution.model_started") => self.model_calls += 1,
            Some("execution.model_completed") => {
                let u = &data["usage"];
                if let (Some(i), Some(o)) = (u["input"].as_u64(), u["output"].as_u64()) {
                    self.usage_samples += 1;
                    self.input_tokens += i;
                    self.output_tokens += o;
                }
            }
            Some("execution.tool_completed") => self.tool_calls += 1,
            Some("execution.tool_started") => {
                if let Some(name) = data["name"].as_str() {
                    self.tools_started.push(name.to_owned());
                }
            }
            Some("run.question") => {
                self.interventions += 1;
                let kind = if event["data"]["kind"] == "approval" {
                    "approval"
                } else {
                    "question"
                };
                self.intervention_kinds.push(kind.into());
            }
            _ => {}
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Report {
    configuration: Value,
    revision: Option<String>,
    pub summary: Value,
    pub trials: Vec<Trial>,
}

impl Report {
    pub fn new(identity: Value, trials: Vec<Trial>) -> Self {
        let configuration = json!({"version":1,"suite":digest(CASES.as_bytes()),"provider":identity,"budget":BUDGET,"timeout_seconds":TIMEOUT,"role":"worker","collaboration":false});
        let revision = std::process::Command::new("git")
            .args([
                "describe",
                "--always",
                "--dirty",
                "--abbrev=40",
                "--exclude=*",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()
            .filter(|v| v.status.success())
            .map(|v| String::from_utf8_lossy(&v.stdout).trim().to_string());
        let summary = Self::summarize(&trials);
        Self {
            configuration,
            revision,
            summary,
            trials,
        }
    }
    fn summarize(rows: &[Trial]) -> Value {
        let n = rows.len();
        let passed = rows.iter().filter(|r| r.passed()).count();
        let completed = rows.iter().filter(|r| r.state == "completed").count();
        let energy = rows.iter().map(|r| r.energy).sum::<i64>();
        let tokens = rows
            .iter()
            .all(|r| r.model_calls > 0 && r.model_calls == r.usage_samples)
            .then(|| {
                rows.iter()
                    .map(|r| r.input_tokens + r.output_tokens)
                    .sum::<u64>()
            });
        json!({"total":n,"passed":passed,"completed":completed,"completed_but_rejected":completed-passed,
            "success_rate":passed as f64/n as f64,
            "outputs_correct":rows.iter().filter(|r|r.errors.is_empty()).count(),
            "waiting":rows.iter().filter(|r|r.state=="waiting").count(),
            "timeouts":rows.iter().filter(|r|r.state=="timeout").count(),
            "average_ms":rows.iter().map(|r|r.elapsed_ms).sum::<u64>() as f64/n as f64,"energy_spent":energy,"energy_per_success":(passed>0).then(||energy as f64/passed as f64),
            "tokens":tokens,"elapsed_ms":rows.iter().map(|r|r.elapsed_ms).sum::<u64>(),
            "tool_calls":rows.iter().map(|r|r.tool_calls).sum::<u64>(),
            "model_calls":rows.iter().map(|r|r.model_calls).sum::<u64>(),
            "interventions":rows.iter().map(|r|r.interventions).sum::<u64>()})
    }
    fn index(&self) -> Result<BTreeMap<&str, &Trial>> {
        let map: BTreeMap<_, _> = self.trials.iter().map(|t| (t.id.as_str(), t)).collect();
        ensure!(
            !map.is_empty() && map.len() == self.trials.len(),
            "empty or duplicate trials"
        );
        Ok(map)
    }
    pub fn compare(&self, after: &Self) -> Result<Value> {
        ensure!(
            self.configuration == after.configuration,
            "incompatible evaluation settings"
        );
        let old = self.index()?;
        let new = after.index()?;
        ensure!(old.keys().eq(new.keys()), "different case sets");
        let mut regressions = vec![];
        let mut improvements = vec![];
        for (id, a) in old {
            match (a.passed(), new[id].passed()) {
                (true, false) => regressions.push(id),
                (false, true) => improvements.push(id),
                _ => {}
            }
        }
        Ok(
            json!({"revisions":[self.revision,after.revision],"regressions":regressions,"improvements":improvements,
            "before":Self::summarize(&self.trials),"after":Self::summarize(&after.trials)}),
        )
    }
}

#[test]
fn waiting_is_not_success_and_diagnostics_omit_arguments() {
    let mut trial = Trial {
        state: "waiting".into(),
        ..Default::default()
    };
    trial.observe(&json!({"kind":"execution.tool_started","data":{"data":{
        "name":"platform.workspace.publish","arguments":{"path":"private-path"}
    }}}));
    trial.observe(
        &json!({"kind":"run.question","data":{"kind":"approval","prompt":"private-path"}}),
    );
    trial.observe(&json!({"kind":"run.question","data":{"prompt":"private-question"}}));
    assert_eq!(trial.intervention_kinds, ["approval", "question"]);
    assert_eq!(trial.tools_started, ["platform.workspace.publish"]);
    let mut old = json!(trial);
    assert!(!old.to_string().contains("private"));
    old.as_object_mut().unwrap().remove("tools_started");
    old.as_object_mut().unwrap().remove("intervention_kinds");
    let summary = Report::summarize(&[serde_json::from_value(old).unwrap()]);
    assert_eq!(summary["outputs_correct"], 1);
    assert_eq!(summary["waiting"], 1);
    assert_eq!(summary["passed"], 0);
}
