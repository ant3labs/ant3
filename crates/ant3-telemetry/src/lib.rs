use anyhow::{Context, Result, ensure};
use opentelemetry::{
    InstrumentationScope, KeyValue,
    trace::{Event, SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState},
};
use opentelemetry_otlp::{Protocol, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::{
    Resource,
    trace::{SpanData, SpanEvents, SpanExporter},
};
use reqwest::{Certificate, Client, Url, redirect::Policy};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

struct Exporter {
    exporters: Vec<opentelemetry_otlp::SpanExporter>,
    enabled_at: i64,
    database: PathBuf,
}

fn connect(database: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(Duration::from_secs(2))?;
    Ok(connection)
}

const DEBUG: bool = cfg!(debug_assertions);

#[derive(Default)]
pub struct Settings {
    pub enabled: bool,
    pub endpoints: [String; 2],
    pub pem: String,
    pub key: String,
}

pub fn initialize(connection: &Connection) -> Result<()> {
    connection.execute_batch(include_str!("otel.sql"))?;
    if DEBUG
        && !connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM otel_export WHERE id=1)",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        let defaults = Settings::read(connection)?;
        if !defaults.key.is_empty() {
            defaults.save(connection)?;
        }
    }
    Ok(())
}

impl Settings {
    pub fn read(connection: &Connection) -> Result<Self> {
        let config = connection
            .query_row(
                "SELECT enabled,endpoints,ca_pem,ingest_key FROM otel_export WHERE id=?",
                [DEBUG],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, String>(1)?,
                        row.get(2)?,
                        row.get(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((enabled, endpoints, pem, key)) = config else {
            let mut settings = Self {
                enabled: DEBUG,
                ..Default::default()
            };
            if DEBUG && let Some(home) = std::env::var_os("HOME") {
                let path = PathBuf::from(home).join(".config/ant3/openobserve.json");
                if path.is_file() {
                    let config: Value = serde_json::from_slice(&std::fs::read(path)?)?;
                    settings.endpoints = serde_json::from_value(config["endpoints"].clone())?;
                    settings.key = serde_json::from_value(config["key"].clone())?;
                    settings.pem = serde_json::from_value(config["pem"].clone())?;
                }
            }
            return Ok(settings);
        };
        Ok(Self {
            enabled,
            endpoints: serde_json::from_str(&endpoints)?,
            pem,
            key,
        })
    }

    fn urls(&self) -> Result<Vec<Url>> {
        let urls = self
            .endpoints
            .iter()
            .filter(|endpoint| !endpoint.is_empty())
            .map(|endpoint| Url::parse(&endpoint))
            .collect::<Result<Vec<_>, _>>()
            .context("Trace 地址格式错误")?;
        ensure!(
            urls.iter().all(|url| {
                url.scheme() == "https"
                    && url.path() == "/v1/traces"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            }),
            "请使用以 /v1/traces 结尾的 HTTPS 地址，不包含账号、密码或查询参数。"
        );
        if self.enabled {
            ensure!(!urls.is_empty(), "请填写至少一个上报地址。");
            ensure!(
                !self.key.is_empty() && self.key.bytes().all(|byte| byte.is_ascii_graphic()),
                "请填写有效的采集密钥。"
            );
        }
        Ok(urls)
    }

    pub fn save(mut self, connection: &Connection) -> Result<()> {
        let tx = connection.unchecked_transaction()?;
        let old = Self::read(&tx)?;
        if self.key.is_empty() {
            ensure!(
                old.key.is_empty() || (self.endpoints == old.endpoints && self.pem == old.pem),
                "更改地址或证书时请重新填写采集密钥。"
            );
            self.key = old.key;
        }
        self.urls()?;
        if self.enabled || !self.pem.is_empty() {
            Certificate::from_pem(self.pem.as_bytes()).context("CA 证书需要使用 PEM 格式。")?;
        }
        tx.execute("INSERT INTO otel_export(id,enabled,endpoints,ca_pem,ingest_key,enabled_at,last_seq)
            VALUES(?6,?1,?2,?3,?4,?5,COALESCE((SELECT max(seq) FROM events),0))
            ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,endpoints=excluded.endpoints,
            ca_pem=excluded.ca_pem,ingest_key=excluded.ingest_key,enabled_at=max(enabled_at+1,excluded.enabled_at),last_seq=excluded.last_seq",
            (self.enabled,serde_json::to_string(&self.endpoints)?,self.pem,self.key,ant3_domain::now(),DEBUG))?;
        tx.commit()?;
        Ok(())
    }
}

impl Exporter {
    fn load(database: PathBuf, connection: &Connection, enabled_at: i64) -> Result<Self> {
        let settings = Settings::read(connection)?;
        ensure!(settings.enabled);
        let urls = settings.urls()?;
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .https_only(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(15))
            .tls_certs_only([Certificate::from_pem(settings.pem.as_bytes())?])
            .build()?;
        let resource = Resource::builder_empty()
            .with_service_name("ant3-harness")
            .build();
        let mut exporters = Vec::new();
        for url in urls {
            let mut exporter = opentelemetry_otlp::SpanExporter::builder()
                .with_http()
                .with_protocol(Protocol::HttpBinary)
                .with_endpoint(url.to_string())
                .with_timeout(Duration::from_secs(15))
                .with_http_client(client.clone())
                .with_headers(HashMap::from([(
                    "Authorization".into(),
                    format!("Bearer {}", settings.key),
                )]))
                .build()?;
            exporter.set_resource(&resource);
            exporters.push(exporter);
        }
        Ok(Self {
            exporters,
            enabled_at,
            database,
        })
    }

    async fn send_run(&self, seq: i64, spans: Vec<SpanData>) -> Result<()> {
        'batches: for batch in spans.chunks(48) {
            for exporter in &self.exporters {
                if exporter.export(batch.to_vec()).await.is_ok() {
                    continue 'batches;
                }
            }
            anyhow::bail!("collector unavailable")
        }
        let path = self.database.clone();
        let enabled_at = self.enabled_at;
        tokio::task::spawn_blocking(move || -> Result<()> {
            connect(&path)?.execute(
                "UPDATE otel_export SET last_seq=?1 WHERE id=?3 AND enabled_at=?2 AND last_seq<?1",
                (seq, enabled_at, DEBUG),
            )?;
            Ok(())
        })
        .await?
    }

    async fn drain(&self) -> Result<()> {
        let mut delay = 1;
        loop {
            let path = self.database.clone();
            let enabled_at = self.enabled_at;
            let next =
                tokio::task::spawn_blocking(move || next_run(connect(&path)?, enabled_at)).await?;
            match next {
                Ok(Some((seq, spans))) => {
                    if self.send_run(seq, spans).await.is_ok() {
                        delay = 1;
                        continue;
                    }
                }
                Ok(None) => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                Err(_) => {}
            }
            if delay == 1 {
                eprintln!("OpenTelemetry: export pending; will retry");
            }
            tokio::time::sleep(Duration::from_secs(delay)).await;
            delay = (delay * 2).min(60);
        }
    }
}

pub async fn export(database: PathBuf) {
    if run(database).await.is_err() {
        eprintln!("OpenTelemetry: cannot load local configuration");
    }
}

async fn run(database: PathBuf) -> Result<()> {
    let connection = connect(&database)?;
    initialize(&connection)?;
    connection.execute_batch(
        "CREATE INDEX IF NOT EXISTS execution_events_by_run ON events(subject,seq);
        CREATE INDEX IF NOT EXISTS otel_settlements ON events(seq) WHERE kind='run.settled';",
    )?;
    loop {
        let version = connection
            .query_row(
                "SELECT enabled_at FROM otel_export WHERE id=? AND enabled=1",
                [DEBUG],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let Some(version) = version else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let exporter = Exporter::load(database.clone(), &connection, version)?;
        eprintln!("OpenTelemetry: exporter enabled for new runs");
        let drain = exporter.drain();
        tokio::pin!(drain);
        loop {
            tokio::select! {
                result=&mut drain => return result,
                _=tokio::time::sleep(Duration::from_secs(2))=>{}
            }
            let active = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM otel_export WHERE id=? AND enabled=1 AND enabled_at=?)",
                (DEBUG,version),
                |row| row.get::<_, bool>(0),
            )?;
            if !active {
                break;
            }
        }
    }
}

fn span_id(seed: &str) -> SpanId {
    SpanId::from_bytes(Sha256::digest(seed.as_bytes())[..8].try_into().unwrap())
}

fn context(root: &str, id: SpanId) -> SpanContext {
    let trace = TraceId::from_bytes(Sha256::digest(root.as_bytes())[..16].try_into().unwrap());
    SpanContext::new(trace, id, TraceFlags::SAMPLED, false, TraceState::default())
}

fn text(value: &Value) -> Value {
    let Some(raw) = value.as_str() else {
        return Value::Null;
    };
    let preview = &raw[..raw.floor_char_boundary(4096)];
    let lower = preview.to_ascii_lowercase();
    if [
        "authorization",
        "bearer ",
        "sk-",
        "cookie",
        "password",
        "passwd",
        "token",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "private key",
        "base64,",
        "密码",
        "密钥",
        "口令",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return json!("[redacted]");
    }
    if raw.len() > preview.len() {
        json!(format!("{preview}…"))
    } else {
        json!(preview)
    }
}

fn openai_cost(model: &str, usage: &Value) -> Option<(f64, f64)> {
    let (input_rate, cached_rate, output_rate) = match model {
        "gpt-6-luna" => (0.10, 0.01, 0.50),
        "gpt-6.1-terra" => (1.0, 0.05, 5.0),
        "gpt-6.2-sol" => (2.0, 0.10, 10.0),
        "gpt-6.2-astra" => (8.0, 0.40, 40.0),
        _ => return None,
    };
    let input = usage["input"].as_u64()?;
    let cached = usage["cached_input"].as_u64().unwrap_or(0).min(input);
    let output = usage["output"].as_u64()?;
    let long = input > 272_000;
    let input_cost = (input - cached) as f64 * input_rate + cached as f64 * cached_rate;
    Some((
        input_cost * if long { 2.0 } else { 1.0 } / 1_000_000.0,
        output as f64 * output_rate * if long { 1.5 } else { 1.0 } / 1_000_000.0,
    ))
}

fn conversation_id(connection: &Connection, root: &str) -> Result<String> {
    let mut current = root.to_owned();
    let mut seen = std::collections::HashSet::new();
    let mut reference = connection.prepare(
        "SELECT json_extract(snapshot,'$.referenced_task.task_id')
         FROM board_conversation_context WHERE task_id=?",
    )?;
    while seen.insert(current.clone()) {
        let Some(previous) = reference
            .query_row([&current], |row| row.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
        else {
            break;
        };
        current = previous;
    }
    Ok(current)
}

struct Span {
    name: String,
    kind: &'static str,
    start: i64,
    input: Value,
    attributes: Vec<KeyValue>,
}

impl Span {
    fn finish(mut self, end: i64, output: Value, failed: bool) -> SpanData {
        self.attributes.extend([
            KeyValue::new("ant3.span.type", self.kind),
            KeyValue::new("ant3.build", if DEBUG { "debug" } else { "release" }),
            KeyValue::new("ant3.duration_ms", (end - self.start).max(0)),
            KeyValue::new("ant3.failed", failed),
            KeyValue::new("ant3.input", self.input.to_string()),
            KeyValue::new("ant3.output", output.to_string()),
        ]);
        let end_time = UNIX_EPOCH + Duration::from_millis(end.max(self.start + 1) as u64);
        let mut events = SpanEvents::default();
        let status = if failed {
            let reason = ["error", "verification", "verdict", "state"]
                .iter()
                .find_map(|key| output[*key].as_str())
                .unwrap_or("incomplete_or_failed");
            let message = text(&json!(reason)).as_str().unwrap_or_default().to_owned();
            events.events.push(Event::new(
                "exception",
                end_time,
                vec![
                    KeyValue::new("exception.type", format!("Ant3.{}", self.kind)),
                    KeyValue::new("exception.message", message.clone()),
                ],
                0,
            ));
            Status::error(message)
        } else {
            Status::Ok
        };
        SpanData {
            span_context: SpanContext::empty_context(),
            parent_span_id: SpanId::INVALID,
            parent_span_is_remote: false,
            span_kind: if self.kind == "LLM" {
                SpanKind::Client
            } else {
                SpanKind::Internal
            },
            name: self.name.into(),
            start_time: UNIX_EPOCH + Duration::from_millis(self.start as u64),
            end_time,
            status,
            attributes: self.attributes,
            dropped_attributes_count: 0,
            events,
            links: Default::default(),
            instrumentation_scope: InstrumentationScope::builder("ant3").build(),
        }
    }
}

// The worker settles before the board decides whether to start a review.
// Emit the parent from the board's terminal event, in the same cursor as runs.
fn next_outcome(
    db: &Connection,
    enabled_at: i64,
    before: i64,
) -> Result<Option<(i64, Vec<SpanData>)>> {
    let mut query = db.prepare(
        "SELECT e.seq,t.id,t.created_at,e.at,substr(t.instructions,1,4097),t.state,
                v.state,r.review_decision,substr(json_extract(r.report,'$.output'),1,4097),
                json_extract(v.verdict,'$.objectives'),e.kind,json_extract(e.body,'$.decision')
         FROM events e JOIN board_tasks t ON t.id=e.subject AND t.parent_id IS NULL
         JOIN runs r ON r.id=CASE WHEN e.kind='board.task_reviewed' THEN json_extract(e.body,'$.run_id') ELSE t.run_id END
         LEFT JOIN board_verifications v ON v.id=json_extract(e.body,'$.id') AND v.task_id=t.id
         WHERE e.seq>(SELECT last_seq FROM otel_export WHERE id=?3 AND enabled=1 AND enabled_at=?1)
           AND e.seq<?2 AND r.created_at>=?1 AND (e.kind='board.task_reviewed' OR t.state IN ('completed','failed','interrupted','cancelled'))
           AND EXISTS (SELECT 1 FROM events d WHERE d.subject=r.id AND d.kind='run.settled'
                       AND d.seq<e.seq AND coalesce(json_extract(d.body,'$.debug_build'),0)=?3)
           AND ((e.kind='board.task_reviewed' AND json_extract(e.body,'$.author_kind')='operator')
             OR (e.kind='board.audit_settled' AND v.auto_rework=0)
             OR (e.kind='board.task_settled' AND NOT EXISTS (
                 SELECT 1 FROM events a WHERE a.subject=t.id AND a.kind='board.audit_requested'
                 AND json_extract(a.body,'$.source_run_id')=r.id)))
         ORDER BY e.seq LIMIT 1")?;
    let mut rows = query.query((enabled_at, before, DEBUG))?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let root: String = row.get(1)?;
    let seq: i64 = row.get(0)?;
    if row.get::<_, String>(10)? == "board.task_reviewed" {
        let at = row.get(3)?;
        let mut span = Span {
            name: "operator.review".into(),
            kind: "DEFAULT",
            start: at,
            input: json!({"task_id":root}),
            attributes: vec![KeyValue::new("session.id", conversation_id(db, &root)?)],
        }
        .finish(at, json!({"decision":row.get::<_,String>(11)?}), false);
        span.span_context = context(&root, span_id(&format!("review:{root}:{seq}")));
        span.parent_span_id = span_id(&format!("task:{root}"));
        return Ok(Some((seq, vec![span])));
    }
    let objectives: Value = serde_json::from_str(
        &row.get::<_, Option<String>>(9)?
            .unwrap_or_else(|| "[]".into()),
    )?;
    let objectives: Vec<_> = objectives
        .as_array()
        .into_iter()
        .flatten()
        .map(|goal| json!({"goal":text(&goal["goal"]),"status":goal["status"]}))
        .collect();
    let execution: String = row.get(5)?;
    let verification: Option<String> = row.get(6)?;
    let review: Option<String> = row.get(7)?;
    let failed = execution != "completed"
        || matches!(
            verification.as_deref(),
            Some("changes-requested" | "failed")
        );
    let mut span = Span {
        name: "ant3.task".into(), kind:"DEFAULT", start: row.get(2)?,
        input: json!({"task_id":root,"request":text(&json!(row.get::<_,String>(4)?))}),
        attributes:vec![KeyValue::new("session.id", conversation_id(db,&root)?),
            KeyValue::new("ant3.root_id",root.clone()),
            KeyValue::new("ant3.task.state",execution.clone()),
            KeyValue::new("ant3.verification",verification.clone().unwrap_or_else(||"none".into())),
            KeyValue::new("ant3.review",review.clone().unwrap_or_else(||"pending".into()))],
    }.finish(row.get(3)?, json!({"state":execution,"verification":verification,"review":review.as_deref().unwrap_or("pending"),
        "objectives":objectives,"output":text(&json!(row.get::<_,Option<String>>(8)?))}),failed);
    span.span_context = context(&root, span_id(&format!("task:{root}")));
    Ok(Some((row.get(0)?, vec![span])))
}

#[derive(Default)]
struct ToolStats {
    calls: i64,
    useful: i64,
    first_useful: Option<i64>,
    empty_polls: i64,
    longest_streak: i64,
    max_idle_ms: i64,
}

impl ToolStats {
    fn record(&mut self, span: &mut Span, result: &Value, at: i64, failed: bool) {
        self.calls += 1;
        let command = matches!(span.name.as_str(), "exec_command" | "write_stdin");
        if span.name == "write_stdin"
            && let Some(streak) = result["empty_polls"].as_i64()
        {
            let idle = result["idle_ms"].as_i64().unwrap_or_default();
            self.empty_polls += 1;
            self.longest_streak = self.longest_streak.max(streak);
            self.max_idle_ms = self.max_idle_ms.max(idle);
            span.attributes.extend([
                KeyValue::new("ant3.tool.empty_polls", streak),
                KeyValue::new("ant3.tool.idle_ms", idle),
                KeyValue::new("ant3.tool.stalled", result["stalled"] == true),
            ]);
        }
        // Measure successful results, excluding acknowledgements with no new process data.
        let useful = !failed
            && result["cancelled"] != true
            && result["success"] != false
            && (!command
                || result["running"] != true
                || ["stdout", "stderr"]
                    .iter()
                    .any(|k| result[k].as_str().is_some_and(|s| !s.is_empty())));
        span.attributes
            .push(KeyValue::new("ant3.tool.useful", useful));
        if useful {
            self.useful += 1;
            self.first_useful.get_or_insert(at);
        }
    }

    fn attach(self, agent: &mut Span) {
        if self.calls == 0 {
            return;
        }
        agent.attributes.extend([
            KeyValue::new("ant3.tools.calls", self.calls),
            KeyValue::new(
                "ant3.tools.useful_ratio",
                self.useful as f64 / self.calls as f64,
            ),
            KeyValue::new("ant3.tools.empty_polls", self.empty_polls),
            KeyValue::new(
                "ant3.tools.max_consecutive_empty_polls",
                self.longest_streak,
            ),
            KeyValue::new("ant3.tools.max_idle_ms", self.max_idle_ms),
        ]);
        if let Some(first) = self.first_useful {
            agent.attributes.push(KeyValue::new(
                "ant3.tools.first_useful_ms",
                (first - agent.start).max(0),
            ));
        }
    }
}

fn next_run(mut connection: Connection, enabled_at: i64) -> Result<Option<(i64, Vec<SpanData>)>> {
    let tx = connection.transaction()?;
    let next=tx.query_row(
        "SELECT e.seq,r.id,r.state,coalesce(r.started_at,r.created_at),r.finished_at,i.preset_name,
            coalesce(m.root_id,t.root_id,r.id),coalesce(m.claimed_task_id,m.task_id,v.task_id),
            substr(json_extract(r.report,'$.output'),1,4097),json_extract(r.report,'$.error.code'),substr(t.instructions,1,4097)
         FROM events e JOIN runs r ON e.subject=r.id JOIN instances i ON i.id=r.instance_id
         LEFT JOIN board_members m ON m.run_id=r.id LEFT JOIN board_verifications v ON v.run_id=r.id
         LEFT JOIN board_tasks t ON t.id=coalesce(m.claimed_task_id,m.task_id,v.task_id)
         WHERE e.seq>(SELECT last_seq FROM otel_export WHERE id=?2 AND enabled=1 AND enabled_at=?1)
            AND e.kind='run.settled' AND coalesce(json_extract(e.body,'$.debug_build'),0)=?2 AND r.created_at>=?1 AND r.finished_at IS NOT NULL
         ORDER BY e.seq LIMIT 1",(enabled_at,DEBUG),|row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,
            row.get::<_,String>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,String>(5)?,
            row.get::<_,String>(6)?,row.get::<_,Option<String>>(7)?,row.get::<_,Option<String>>(8)?,row.get::<_,Option<String>>(9)?,row.get::<_,Option<String>>(10)?))
    ).optional()?;
    if let Some(outcome) = next_outcome(
        &tx,
        enabled_at,
        next.as_ref().map_or(i64::MAX, |item| item.0),
    )? {
        return Ok(Some(outcome));
    }
    let Some((seq, run, state, start, end, preset, root, task, output, error, instructions)) = next
    else {
        return Ok(None);
    };
    let verdict: Option<String> = tx
        .query_row(
            "SELECT json_extract(verdict,'$.status') FROM board_verifications WHERE run_id=?",
            [&run],
            |row| row.get(0),
        )
        .optional()?
        .flatten();

    let mut session_id = conversation_id(&tx, &root)?;
    let run_id = span_id(&run);
    let mut agent = Span {
        name: preset.clone(),
        kind: "EXECUTOR",
        start,
        input: json!({"task_id":task,"request":text(&json!(instructions))}),
        attributes: vec![KeyValue::new("ant3.run.state", state.clone())],
    };
    if let Some(code) = &error {
        agent
            .attributes
            .push(KeyValue::new("ant3.error.code", code.clone()));
    }
    if let Some(status) = &verdict {
        agent
            .attributes
            .push(KeyValue::new("ant3.audit.verdict", status.clone()));
    }
    let mut pending = HashMap::<String, Span>::new();
    let mut tools = ToolStats::default();
    let mut model_name = String::new();
    let mut spans = Vec::new();
    let mut events=tx.prepare(
        "SELECT kind,at,body FROM events WHERE subject=? AND kind IN ('execution.profile','execution.started',
        'execution.text_delta','execution.plan_updated','execution.model_started','execution.model_completed','execution.tool_started','execution.tool_completed','execution.skill_loaded',
        'run.input_applied','run.transferred','run.paused','run.resumed','run.waiting','run.question','run.question_expired',
        'knowledge.recall','knowledge.write','research.demand','run.approval_decided','run.approval_closed') ORDER BY seq")?;
    let mut rows = events.query([&run])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let at: i64 = row.get(1)?;
        if kind == "execution.text_delta" {
            if let Some(span) = pending.get_mut("model")
                && !span
                    .attributes
                    .iter()
                    .any(|a| a.key.as_str() == "ant3.first_text_ms")
            {
                span.attributes.push(KeyValue::new(
                    "ant3.first_text_ms",
                    (at - span.start).max(0),
                ));
            }
            continue;
        }
        let body: Value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        let data = &body["data"];
        match kind.as_str() {
            "knowledge.recall" | "knowledge.write" | "research.demand" => {
                for key in ["hits","items","known","open","review","bytes","blocked","progress","offers"] {
                    if let Some(n)=body[key].as_i64(){
                        let attr=format!("ant3.{kind}.{key}");
                        if let Some(existing)=agent.attributes.iter_mut().find(|a|a.key.as_str()==attr) {
                            if let opentelemetry::Value::I64(total)=&mut existing.value { *total+=n; }
                        } else {agent.attributes.push(KeyValue::new(attr,n));}
                    }
                }
            }
            "execution.profile" => {
                agent.name = format!(
                    "{} · {}",
                    preset,
                    body["phase"].as_str().unwrap_or("execute")
                );
                if let Some(phase) = body["phase"].as_str() {
                    agent
                        .attributes
                        .push(KeyValue::new("ant3.phase", phase.to_owned()));
                }
                if let Some(version) = body["skill_version"].as_str() {
                    agent.attributes.push(KeyValue::new("ant3.skill.version", version.to_owned()));
                }
                agent.input["profile"] = body;
            }
            "execution.started" => {
                if task.is_none() {
                    agent.input["request"] = text(&data["input"]);
                    if let Some(session) = data["session_id"].as_str().filter(|id| !id.is_empty()) {
                        session_id = session.to_owned();
                    }
                }
            }
            "execution.model_started" => {
                let model = data["model"].as_str().unwrap_or("model");
                model.clone_into(&mut model_name);
                let mut input = json!({"history_len":data["history_len"],"request_index":data["request_index"]});
                if data["round"] == 1 {
                    input["request"] = agent.input["request"].clone();
                }
                let span = Span {
                    name: format!(
                        "{} · {}",
                        model,
                        data["request_index"]
                            .as_u64()
                            .map_or_else(|| data["round"].to_string(), |n| (n + 1).to_string())
                    ),
                    kind: "LLM",
                    start: at,
                    input,
                    attributes: vec![
                        KeyValue::new("gen_ai.request.model", model.to_owned()),
                        KeyValue::new("gen_ai.operation.name", "chat"),
                        KeyValue::new(
                            "ant3.model.round",
                            data["round"].as_i64().unwrap_or_default(),
                        ),
                        KeyValue::new(
                            "ant3.model.history_length",
                            data["history_len"].as_i64().unwrap_or_default(),
                        ),
                        KeyValue::new(
                            "ant3.model.protocol",
                            data["protocol"].as_str().unwrap_or("unknown").to_owned(),
                        ),
                    ],
                };
                if let Some(previous) = pending.insert("model".into(), span) {
                    spans.push(previous.finish(at, json!({"interrupted_or_retried":true}), true));
                }
            }
            "execution.model_completed" => {
                if let Some(mut span) = pending.remove("model") {
                    if let Some(skills) = data["skill_context"].as_array() {
                        let names = skills.iter().filter_map(|item| item["name"].as_str()).collect::<Vec<_>>();
                        span.attributes.push(KeyValue::new("ant3.skill.context", names.join(",")));
                    }
                    let projection=&data["cache_projection"];
                    if let Some(phase)=projection["phase"].as_str(){
                        span.attributes.push(KeyValue::new("ant3.cache.phase",phase.to_owned()));
                        for key in ["previous_turns","shared_turns"] {
                            if let Some(n)=projection[key].as_i64(){
                                span.attributes.push(KeyValue::new(format!("ant3.cache.{key}"),n));
                            }
                        }
                        for key in ["header_changed","tools_changed"] {
                            if let Some(value)=projection[key].as_bool(){
                                span.attributes.push(KeyValue::new(format!("ant3.cache.{key}"),value));
                            }
                        }
                    }
                    let usage = &data["usage"];
                    span.attributes.push(KeyValue::new(
                        "ant3.usage_missing",
                        !usage["input"].is_u64() || !usage["output"].is_u64(),
                    ));
                    if let (Some(input), Some(cached)) =
                        (usage["input"].as_u64(), usage["cached_input"].as_u64())
                        && input > 0
                    {
                        span.attributes.extend([
                            KeyValue::new("ant3.cache.hit", cached > 0),
                            KeyValue::new("ant3.cache.ratio", cached as f64 / input as f64),
                            KeyValue::new(
                                "ant3.cache.uncached_tokens",
                                input.saturating_sub(cached) as i64,
                            ),
                        ]);
                    }
                    if let Some((input, output)) = openai_cost(&model_name, &data["usage"]) {
                        span.attributes.extend([
                            KeyValue::new("gen_ai.provider.name", "openai"),
                            KeyValue::new("gen_ai.usage.input_cost", input),
                            KeyValue::new("gen_ai.usage.output_cost", output),
                            KeyValue::new("gen_ai.usage.cost", input + output),
                            KeyValue::new("ant3.cost_basis", "openai_standard_usd_estimate"),
                        ]);
                    }
                    for (name, key) in [
                        ("input", "gen_ai.usage.input_tokens"),
                        ("output", "gen_ai.usage.output_tokens"),
                        ("cached_input", "gen_ai.usage.cache_read_input_tokens"),
                    ] {
                        if let Some(count) = data["usage"][name].as_u64() {
                            span.attributes.push(KeyValue::new(key, count as i64));
                        }
                    }
                    spans.push(span.finish(
                        at,
                        json!({"text":text(&data["text"]),"tools":data["tools"]}),
                        false,
                    ));
                }
            }
            "execution.tool_started" => {
                let name = data["name"].as_str().unwrap_or("tool");
                let args = &data["arguments"];
                let mut input = json!({"fields":args.as_object().map(|obj|obj.keys().take(32).collect::<Vec<_>>())});
                for key in ["name", "path", "task_id", "offset", "limit", "artifact_id"] {
                    if args[key].is_string() {
                        input[key] = text(&args[key]);
                    } else if args[key].is_number() {
                        input[key] = args[key].clone();
                    }
                }
                let mut attributes = vec![KeyValue::new("tool.name", name.to_owned())];
                if let Some(id) = data["id"].as_str() {
                    attributes.push(KeyValue::new("ant3.tool.call_id", id.to_owned()));
                }
                if name == "skill_load" && let Some(skill) = args["name"].as_str() {
                    attributes.push(KeyValue::new("ant3.skill.name", skill.to_owned()));
                }
                pending.insert(
                    format!("tool:{}", data["id"]),
                    Span {
                        name: name.to_owned(),
                        kind: "TOOL",
                        start: at,
                        input,
                        attributes,
                    },
                );
            }
            "execution.skill_loaded" => {
                if let Some(span) = pending.get_mut(&format!("tool:{}", data["call_id"]))
                    && span.name == "skill_load"
                    && let Some(revision) = data["revision"].as_str()
                {
                    span.attributes.push(KeyValue::new("ant3.skill.revision", revision.to_owned()));
                    if let Some(tools) = data["tools"].as_array() {
                        let names = tools.iter().filter_map(Value::as_str).collect::<Vec<_>>();
                        span.attributes.push(KeyValue::new("ant3.skill.tools", names.join(",")));
                    }
                }
            }
            "execution.tool_completed" => {
                if let Some(mut span) = pending.remove(&format!("tool:{}", data["call"]["id"])) {
                    let result = &data["output"]["content"];
                    let elapsed = data["metrics"]["elapsed_ms"].as_i64();
                    let outcome = data["metrics"]["outcome"].as_str().unwrap_or_else(|| {
                        if result["cancelled"] == true || result["error"] == "cancelled" { "cancelled" }
                        else if !result["error"].is_null() || result["success"] == false
                            || result["exit_code"].as_i64().is_some_and(|code| code != 0) { "error" }
                        else if result["running"] == true { "running" }
                        else { "returned" }
                    });
                    span.attributes.extend([
                        KeyValue::new("ant3.tool.outcome", outcome.to_owned()),
                        KeyValue::new("ant3.tool.elapsed_ms", elapsed.unwrap_or((at - span.start).max(0))),
                        KeyValue::new("ant3.tool.estimated", elapsed.is_none()),
                    ]);
                    let failed = matches!(outcome, "error" | "cancelled");
                    if span.name == "skill_load" {
                        let status = if failed { outcome }
                            else if result["already_loaded"] == true { "reused" }
                            else if result["instructions"].is_string() { "loaded" }
                            else { "unknown" };
                        span.attributes.push(KeyValue::new("ant3.skill.status", status.to_owned()));
                    }
                    tools.record(&mut span, result, at, failed);
                    if span.name == "web_search" {
                        for key in ["new_urls","relevant_results"] {
                            if let Some(n)=result[key].as_i64(){span.attributes.push(KeyValue::new(format!("ant3.web.{key}"),n));}
                        }
                        if let Some(attempts)=result["attempts"].as_array(){
                            span.attributes.push(KeyValue::new("ant3.web.attempts",attempts.len() as i64));
                            span.attributes.push(KeyValue::new("ant3.web.weak_match",result["weak_match"]==true));
                        }
                    }
                    if span.name == "web_fetch" {
                        let reuse = match result["reuse_scope"].as_str() {
                            Some("peer") => "peer",
                            Some("run") => "run",
                            _ => "none",
                        };
                        span.attributes.extend([
                            KeyValue::new("ant3.web.reuse_scope", reuse),
                            KeyValue::new("ant3.web.refresh", data["call"]["arguments"]["refresh"] == true),
                        ]);
                    }
                    let mut receipt = json!({"changed":data["output"]["changed"],"failed":failed});
                    if span.name == "platform.board.audit.report" && !failed {
                        receipt["verdict"] = data["call"]["arguments"]["status"].clone();
                    }
                    for key in [
                        "error",
                        "state",
                        "exit_code",
                        "bytes",
                        "digest",
                        "status",
                        "next_offset",
                        "artifact_id",
                        "running",
                        "truncated",
                    ] {
                        if result[key].is_string() {
                            receipt[key] = text(&result[key]);
                        } else if result[key].is_boolean() || result[key].is_number() {
                            receipt[key] = result[key].clone();
                        }
                    }
                    if let Some(code) = receipt["error"].as_str() {
                        span.attributes
                            .push(KeyValue::new("ant3.error.code", code.to_owned()));
                    }
                    if let Some(code) = result["exit_code"].as_i64() {
                        span.attributes
                            .push(KeyValue::new("ant3.tool.exit_code", code));
                    }
                    if let Some(truncated) = result["truncated"].as_bool() {
                        span.attributes
                            .push(KeyValue::new("ant3.tool.truncated", truncated));
                    }
                    span.attributes.push(KeyValue::new(
                        "ant3.tool.result_bytes",
                        result.to_string().len() as i64,
                    ));
                    spans.push(span.finish(at, receipt, failed));
                }
            }
            "run.question" | "run.paused" | "run.waiting" => {
                let approval = body["kind"] == "approval";
                let key = if approval {
                    format!("approval:{}", body["id"])
                } else {
                    "wait".to_owned()
                };
                let name = match kind.as_str() {
                    "run.question" if approval => "wait.approval",
                    "run.question" => "wait.user",
                    "run.paused" => "wait.pause",
                    _ => "wait.timer",
                };
                pending.insert(
                    key,
                    Span {
                        name: name.into(),
                        kind: "DEFAULT",
                        start: at,
                        input: json!({"question_id":body["id"],"wake_at_ms":body["wake_at_ms"]}),
                        attributes: vec![],
                    },
                );
            }
            "run.resumed"
            | "run.question_expired"
            | "run.approval_decided"
            | "run.approval_closed" => {
                let key = if kind.starts_with("run.approval") {
                    format!("approval:{}", body["id"])
                } else {
                    "wait".to_owned()
                };
                if let Some(wait) = pending.remove(&key) {
                    spans.push(wait.finish(at,json!({"state":kind,"allowed":body["allowed"],"resume_count":body["resume_count"]}),false));
                }
            }
            "run.transferred" => {
                agent.input["transfer"] = json!({"target":body["target"],"capability":body["capability"],"run_id":body["run_id"]});
            }
            _ => spans.push(
                Span {
                    name: kind.clone(),
                    kind: "DEFAULT",
                    start: at,
                    input: json!({"kind":kind,"through_input":body["through_input"]}),
                    attributes: vec![],
                }
                .finish(at, Value::Null, false),
            ),
        }
    }
    let mut open: Vec<_> = pending.into_iter().collect();
    open.sort_by(|left, right| left.0.cmp(&right.0));
    for (_, mut span) in open {
        if span.kind == "TOOL" {
            span.attributes.push(KeyValue::new("ant3.tool.outcome", "incomplete"));
            if span.name == "skill_load" {
                span.attributes.push(KeyValue::new("ant3.skill.status", "incomplete"));
            }
            tools.calls += 1;
        }
        let failed = span.kind != "DEFAULT";
        spans.push(span.finish(end, json!({"incomplete":true}), failed));
    }
    for (index, span) in spans.iter_mut().enumerate() {
        span.span_context = context(&root, span_id(&format!("{run}:{index}")));
        span.parent_span_id = run_id;
    }
    tools.attach(&mut agent);
    let mut main = agent.finish(
        end,
        json!({"state":state,"output":text(&json!(output)),"error":text(&json!(error)),"verdict":verdict}),
        state != "completed" || verdict.as_deref()==Some("failed"),
    );
    main.span_context = context(&root, run_id);
    if task.is_some() {
        main.parent_span_id = span_id(&format!("task:{root}"));
    }
    spans.insert(0, main);
    for span in &mut spans {
        span.attributes.extend([
            KeyValue::new("session.id", session_id.clone()),
            KeyValue::new("ant3.run_id", run.clone()),
            KeyValue::new("ant3.root_id", root.clone()),
            KeyValue::new("ant3.preset", preset.clone()),
        ]);
        if let Some(task_id) = &task {
            span.attributes
                .push(KeyValue::new("ant3.task_id", task_id.clone()));
        }
    }
    Ok(Some((seq, spans)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replay(cursor: i64) -> Result<Option<(i64, Vec<SpanData>)>> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("otel.sql"))?;
        db.execute_batch(r#"
            CREATE TABLE events(seq INTEGER PRIMARY KEY,subject,kind,at,body);
            CREATE TABLE instances(id,preset_name);
            CREATE TABLE runs(id,instance_id,state,created_at,started_at,finished_at,report,review_decision);
            CREATE TABLE board_members(run_id,root_id,task_id,claimed_task_id);
            CREATE TABLE board_tasks(id,root_id,parent_id,created_at,instructions,state,run_id);
            CREATE TABLE board_verifications(id,task_id,run_id,state,auto_rework,verdict);
            CREATE TABLE board_conversation_context(task_id,snapshot);
            INSERT INTO board_tasks VALUES('t','t',NULL,1,'test','completed','r');
            INSERT INTO instances VALUES('i','worker'),('j','soldier');
            INSERT INTO runs VALUES('r','i','completed',2,2,30,'{}',NULL),('a','j','completed',33,33,44,'{}',NULL);
            INSERT INTO board_members VALUES('r','t','t','t');
            INSERT INTO board_verifications VALUES('v','t','a','changes-requested',0,'{"status":"failed","objectives":[{"goal":"interaction","status":"passed"},{"goal":"weather","status":"failed"}]}');
            INSERT INTO events VALUES
              (1,'r','run.question',4,'{"id":"q","prompt":"private"}'),
              (2,'r','run.resumed',14,'{"resume_count":1}'),
              (3,'r','execution.tool_started',15,'{"data":{"name":"read","id":"c"}}'),
              (4,'r','execution.tool_completed',20,'{"data":{"call":{"id":"c"},"output":{"content":{"error":"invalid_archive"}}}}'),
              (5,'r','run.settled',30,'{}'),
              (6,'t','board.task_settled',31,'{"state":"completed"}'),
              (7,'t','board.audit_requested',32,'{"id":"v","source_run_id":"r"}'),
              (8,'a','run.settled',44,'{}'),
              (9,'t','board.audit_settled',45,'{"id":"v"}'),
              (10,'t','board.task_reviewed',60,'{"author_kind":"operator","run_id":"r","decision":"accepted"}'),
              (11,'a','execution.model_started',35,'{"data":{"model":"gpt-6.1-terra","round":1}}'),
              (12,'a','execution.model_completed',40,'{"data":{"skill_context":[{"name":"review","call_id":"c1"}],"cache_projection":{"phase":"continuation","shared_turns":6,"previous_turns":8,"header_changed":false},"usage":{"input":100,"cached_input":20,"output":10}}}');
        "#)?;
        db.execute(
            "UPDATE events SET body=json_object('debug_build',?1) WHERE kind='run.settled'",
            [DEBUG],
        )?;
        db.execute(
            "INSERT INTO otel_export VALUES(?2,1,'[]','','',1,?1)",
            (cursor, DEBUG),
        )?;
        db.execute(
            "INSERT INTO events VALUES(13,'a','run.settled',60,json_object('debug_build',?1))",
            [!DEBUG],
        )?;
        next_run(db, 1)
    }

    #[test]
    fn tool_stats_separate_empty_waits_from_successful_results() {
        let mut stats = ToolStats::default();
        let mut span = Span {
            name: "write_stdin".into(),
            kind: "TOOL",
            start: 100,
            input: Value::Null,
            attributes: vec![],
        };
        stats.record(
            &mut span,
            &json!({"running":true,"empty_polls":3,"idle_ms":22000,"stalled":true}),
            22100,
            false,
        );
        stats.record(
            &mut span,
            &json!({"running":true,"stdout":"ok"}),
            22200,
            false,
        );
        stats.record(
            &mut span,
            &json!({"running":false,"cancelled":true}),
            22400,
            false,
        );
        stats.record(&mut span, &json!({"exit_code":1}), 22600, true);
        stats.attach(&mut span);
        for kv in [
            KeyValue::new("ant3.tool.stalled", true),
            KeyValue::new("ant3.tools.empty_polls", 1_i64),
            KeyValue::new("ant3.tools.max_consecutive_empty_polls", 3_i64),
            KeyValue::new("ant3.tools.max_idle_ms", 22000_i64),
            KeyValue::new("ant3.tools.first_useful_ms", 22100_i64),
            KeyValue::new("ant3.tools.useful_ratio", 0.25),
        ] {
            assert!(span.attributes.contains(&kv));
        }
    }

    #[test]
    fn model_span_reports_tokens_and_cached_price() -> Result<()> {
        let (_, spans) = replay(5)?.unwrap();
        let model = &spans[1];
        assert_eq!(model.span_kind, SpanKind::Client);
        assert_eq!(model.parent_span_id, spans[0].span_context.span_id());
        for kv in [
            KeyValue::new("ant3.skill.context", "review"),
            KeyValue::new("ant3.cache.phase", "continuation"),
            KeyValue::new("ant3.cache.shared_turns", 6_i64),
            KeyValue::new("ant3.cache.ratio", 0.2),
            KeyValue::new("ant3.cache.uncached_tokens", 80_i64),
            KeyValue::new("gen_ai.usage.input_tokens", 100_i64),
            KeyValue::new("gen_ai.usage.output_tokens", 10_i64),
            KeyValue::new("gen_ai.usage.cache_read_input_tokens", 20_i64),
            KeyValue::new("gen_ai.usage.input_cost", 81.0 / 1_000_000.0),
            KeyValue::new("gen_ai.usage.output_cost", 50.0 / 1_000_000.0),
        ] {
            assert!(model.attributes.contains(&kv));
        }
        Ok(())
    }

    #[test]
    fn review_closes_task_and_wait_is_not_an_error() -> Result<()> {
        let (first, worker) = replay(0)?.unwrap();
        let (second, reviewer) = replay(first)?.unwrap();
        let (last, task) = replay(second)?.unwrap();
        assert_eq!((first, second, last), (5, 8, 9));
        let (seq, decision) = replay(last)?.unwrap();
        assert_eq!(decision[0].name, "operator.review");
        assert_eq!(decision[0].parent_span_id, task[0].span_context.span_id());
        assert!(
            task[0]
                .attributes
                .iter()
                .any(|a| a.value.to_string().contains("weather"))
        );
        assert!(replay(seq)?.is_none());
        assert_eq!(worker[1].name, "wait.user");
        assert_eq!(worker[1].end_time, UNIX_EPOCH + Duration::from_millis(14));
        assert_eq!(worker[1].status, Status::Ok);
        assert!(
            !worker[1]
                .attributes
                .iter()
                .any(|a| a.value.to_string().contains("private"))
        );
        assert!(worker[2].attributes.contains(&KeyValue::new("ant3.tool.call_id", "c")));
        assert!(worker[2].attributes.contains(&KeyValue::new("ant3.tool.elapsed_ms", 5_i64)));
        assert!(worker[2].attributes.contains(&KeyValue::new("ant3.tool.outcome", "error")));
        assert_eq!(worker[2].events.events[0].name, "exception");
        assert_eq!(worker[0].status, Status::Ok);
        assert!(matches!(reviewer[0].status, Status::Error { .. }));
        assert!(matches!(task[0].status, Status::Error { .. }));
        assert_eq!(task[0].end_time, UNIX_EPOCH + Duration::from_millis(45));
        for run in [&worker[0], &reviewer[0]] {
            assert_eq!(run.parent_span_id, task[0].span_context.span_id());
        }
        for span in worker.iter().chain(&reviewer).chain(&task).chain(&decision) {
            assert_eq!(
                span.span_context.trace_id(),
                task[0].span_context.trace_id()
            );
            assert!(span.attributes.contains(&KeyValue::new("session.id", "t")));
        }
        Ok(())
    }
}
