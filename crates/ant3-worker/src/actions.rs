use super::*;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc;

fn public_address(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(first, 0 | 224..=255)
                && !matches!(
                    (first, second, third),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
        }
        std::net::IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&first)
                && first != 0x2002
                && !(first == 0x2001 && (second < 0x200 || second == 0xdb8))
        }
    }
}

pub(crate) mod web;

const SOURCE_LIMIT: usize = 2 * 1024 * 1024;
const PUBLIC_PDF_LIMIT:usize=16*1024*1024;
struct WebSource {
    pdf:Option<Arc<[u8]>>,
    resolved_url: Option<String>,
    markdown: Arc<std::sync::OnceLock<String>>,
    eligible: bool,
    api_query_digest:Option<String>,
    url: String,
    media: String,
    text: String,
    digest: String,
    incomplete: bool,
}

impl WebSource {
    fn page(&self, args: &Value) -> Result<Value> {
        let mut page = crate::workspaces::text::document_passage(&self.text, args, self.pdf.is_some())?;
        page["source"] = json!(self.url);
        page["content_type"] = json!(self.media);
        if let Some(pdf)=&self.pdf {
            page["pdf_bytes"]=json!(pdf.len());
            page["format"]=json!("pdf_text");
        }
        page["digest"] = json!(self.digest);
        page["source_truncated"] = json!(self.incomplete);
        page["untrusted_content"] = json!(true);
        if self.incomplete {
            page["truncated"] = json!(true);
        }
        Ok(page)
    }
}

fn source_url(source: &str, query: Option<&str>) -> Result<reqwest::Url> {
    let invalid = || Error::new("public_https_url_required");
    let mut url = reqwest::Url::parse(source).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    if let Some(query) = query {
        url.query_pairs_mut().append_pair("q", query);
    }
    url.set_fragment(None);
    Ok(url)
}

// A new origin must go through a fresh web_fetch and its own permission and
// DNS checks. Never include a redirect query (which may carry credentials).
fn redirect_hint(current: &reqwest::Url, target: &str) -> Option<String> {
    let next = current.join(target).ok()?;
    let mut next = source_url(next.as_str(), None).ok()?;
    web::site(next.as_str())?;
    if next.origin() == current.origin() { return None; }
    next.set_query(None);
    Some(next.into())
}

fn decode_page(mut bytes: Vec<u8>, media: &str, truncated: bool) -> Result<String> {
    if truncated {
        let end = complete_utf8_len(&bytes);
        if std::str::from_utf8(&bytes[..end]).is_ok() { bytes.truncate(end); }
    }
    if std::str::from_utf8(&bytes).is_ok() {
        return String::from_utf8(bytes).map_err(|_| Error::new("web_utf8_required"));
    }
    // Trust only an explicit label. Do not guess a legacy encoding for binary data.
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let label = |s: &str| {
        let (_, rest) = s.split_once("charset")?;
        let value = rest.trim_start().strip_prefix('=')?.trim_start()
            .trim_start_matches(['"', '\'']);
        let name = value.split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-'|'_'|'.')).next()?;
        encoding_rs::Encoding::for_label(name.as_bytes())
    };
    let encoding = label(media).or_else(|| {
        if !media.starts_with("text/html") { return None; }
        prefix.split("<meta").skip(1).filter_map(|tag| tag.split_once('>'))
            .find_map(|(attributes,_)| label(attributes))
    }).ok_or_else(|| Error::new("web_utf8_required"))?;
    let (text, malformed) = encoding.decode_without_bom_handling(&bytes);
    if malformed && !truncated { return Err(Error::new("web_utf8_required")); }
    Ok(text.into_owned())
}

async fn fetch_document(
    url: reqwest::Url,
    api_query: Option<&str>,
    api_token: Option<&str>,
) -> Result<WebSource> {
    let invalid = || Error::new("public_https_url_required");
    let host = url.domain().ok_or_else(invalid)?;
    let addresses = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|_| Error::new("web_dns_error"))?
        .collect::<Vec<_>>();
    if addresses.is_empty() || !addresses.iter().all(|address| public_address(address.ip())) {
        return Err(invalid());
    }
    let request_error = |_| Error::new("web_request_failed");
    let builder = reqwest::Client::builder().no_proxy();
    let builder=if let Some(proxy)=web::proxy()?{
        builder.proxy(reqwest::Proxy::https(proxy).map_err(|_|Error::new("invalid_web_proxy"))?)
    }else{builder};
    let client = builder
        .connect_timeout(Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, &addresses)
        .build()
        .map_err(request_error)?;
    let request=if let Some(query)=api_query{
        let token=api_token.ok_or_else(||Error::new("missing_search_api_key"))?;
        web::api::request(&client,url.clone(),query,token)?
    }else{client.get(url.clone())};
    let mut response = request
        .send()
        .await
        .map_err(|e|Error::new(if e.is_timeout(){"web_timeout"}else{"web_request_failed"}))?;
    // Never forward an API credential or leave the pinned, approved origin.
    if api_query.is_none() {
        for _ in 0..3 {
            if !matches!(response.status().as_u16(),301|302|303|307|308) {break;}
            let Some(next) = response.headers().get("location")
                .and_then(|v|v.to_str().ok())
                .and_then(|s|response.url().join(s).ok())
                .and_then(|u|source_url(u.as_str(),None).ok())
                .filter(|u|u.origin()==url.origin() && u!=response.url())
            else {break;};
            response=client.get(next).send().await.map_err(request_error)?;
        }
    }
    if api_query.is_none() && matches!(response.status().as_u16(),301|302|303|307|308)
        && let Some(hint) = response.headers().get("location").and_then(|v|v.to_str().ok())
            .and_then(|target|redirect_hint(response.url(),target)) {
        return Err(Error::new("web_redirect_requires_review").explain(
            "Cross-origin redirect. Check the untrusted destination and use a separate authorized fetch if relevant. Query omitted.",
            json!({"status":response.status().as_u16(),"destination":hint,"untrusted_content":true})));
    }
    if !response.status().is_success() {
        return Err(Error::new("web_http_error").explain(
            "Check the requested resource.",
            json!({"status":response.status().as_u16()}),
        ));
    }
    let media = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let pdf=api_query.is_none() && (media.starts_with("application/pdf")
        || response.url().path().to_ascii_lowercase().ends_with(".pdf")
        || media.starts_with("application/octet-stream"));
    if !pdf && !media.starts_with("text/")
        && !media.starts_with("application/json")
        && !media.starts_with("application/xml")
    {
        return Err(Error::new("web_text_required"));
    }
    let limit=if pdf {PUBLIC_PDF_LIMIT}else{SOURCE_LIMIT};
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        let length = chunk.len().min(limit - bytes.len());
        bytes.extend_from_slice(&chunk[..length]);
        if length < chunk.len() {
            truncated = true;
            break;
        }
    }
    if pdf && bytes.starts_with(b"%PDF-") {
        if truncated {return Err(Error::new("document_too_large"));}
        let digest=ant3_platform::workspaces::digest(&bytes);
        let pdf=Arc::<[u8]>::from(bytes);
        let text=crate::workspaces::public_pdf_text(pdf.clone()).await?;
        return Ok(WebSource{
            pdf:Some(pdf),resolved_url:(response.url()!=&url).then(||response.url().to_string()),
            markdown:Default::default(),eligible:false,api_query_digest:None,url:url.into(),
            media:"application/pdf".into(),text,digest,incomplete:false,
        });
    }
    if pdf && !media.starts_with("text/") {return Err(Error::new("web_text_required"));}
    let text = decode_page(bytes, &media, truncated)?;
    Ok(WebSource {
        pdf:None, resolved_url:(response.url()!=&url).then(||response.url().to_string()),
        markdown:Default::default(),
        eligible:false, api_query_digest:api_query.map(|q|ant3_platform::workspaces::digest(q.as_bytes())),
        url: url.into(),
        media,
        digest: ant3_platform::workspaces::digest(&text),
        text,
        incomplete: truncated,
    })
}

// Only a trailing incomplete character needs to wait for the next pipe read.
pub(super) fn complete_utf8_len(bytes: &[u8]) -> usize {
    let Some(last) = bytes.iter().rposition(|b| b & 0xc0 != 0x80) else {
        return bytes.len();
    };
    match std::str::from_utf8(&bytes[last..]) {
        Err(e) if e.error_len().is_none() => last,
        _ => bytes.len(),
    }
}

// Drain both pipes independently, including while the model is doing other work.
// Retain a bounded tail for non-consuming log inspection.
#[derive(Default)]
struct Transcript {
    chunks: std::collections::VecDeque<(&'static str, String)>,
    bytes: usize,
    dropped: usize,
}

impl Transcript {
    fn append(&mut self, channel: &'static str, text: String) {
        self.bytes += text.len();
        self.chunks.push_back((channel, text));
        while self.bytes > 65536 {
            let (_, old) = self.chunks.pop_front().unwrap();
            self.bytes -= old.len();
            self.dropped += old.len();
        }
    }
}

struct Process {
    log: Arc<std::sync::Mutex<Transcript>>,
    overflow: Arc<std::sync::atomic::AtomicUsize>,
    started: tokio::time::Instant,
    directory: PathBuf,
    _group: crate::process::Group,
    child: Child,
    input: Option<ChildStdin>,
    messages: mpsc::Receiver<(&'static str, String)>,
    last_activity: tokio::time::Instant,
    empty_polls: u32,
    changes: Option<crate::workspaces::changes::CommandChange>,
}

impl Process {

    fn launch(root: &PathBuf, directory: Option<PathBuf>, command: &str, background: bool, changes: Option<crate::workspaces::changes::CommandChange>) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(|_| Error::new("workspace_io_error"))?;
        let directory = directory.unwrap_or_else(|| root.clone());
        let mut command=crate::process::shell(command);
        if let Some(change)=&changes {change.set_temp(&mut command);}
        let (mut child, group) = crate::process::spawn(command
            .current_dir(&directory)
            .env("ANT3_WORKSPACE", root)
            .env(
                "PATH",
                std::env::join_paths(crate::local::executable_directories())
                    .map_err(|_| Error::new("invalid_path"))?,
            )
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
        )
            .map_err(|_| Error::new("command_spawn_failed"))?;
        let (sender, messages) = mpsc::channel(128);
        let log = Arc::new(std::sync::Mutex::new(Transcript::default()));
        let overflow = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let output: Box<dyn tokio::io::AsyncRead + Unpin + Send> =
            Box::new(child.stdout.take().unwrap());
        for (channel, mut pipe) in [
            ("stdout", output),
            ("stderr", Box::new(child.stderr.take().unwrap())),
        ] {
            let sender = sender.clone();
            let log = log.clone();
            let overflow = overflow.clone();
            tokio::spawn(async move {
                let mut bytes = [0; 4096 + 3];
                let mut pending = 0;
                while let Ok(count) = pipe.read(&mut bytes[pending..]).await {
                    let length = pending + count;
                    let end = if count == 0 {
                        length
                    } else {
                        complete_utf8_len(&bytes[..length])
                    };
                    if end > 0 {
                        let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
                        log.lock().unwrap().append(channel, text.clone());
                        match sender.try_send((channel, text)) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                            Err(mpsc::error::TrySendError::Full(item)) if !background => {
                                if sender.send(item).await.is_err() { break; }
                            }
                            Err(mpsc::error::TrySendError::Full((_, discarded))) => {
                                overflow.fetch_add(discarded.len(), std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                    }
                    if count == 0 {
                        break;
                    }
                    bytes.copy_within(end..length, 0);
                    pending = length - end;
                }
            });
        }
        Ok(Self {
            directory,
            log,
            overflow,
            started: tokio::time::Instant::now(),
            _group: group,
            input: child.stdin.take(),
            child,
            messages,
            last_activity: tokio::time::Instant::now(),
            empty_polls: 0,
            changes,
        })
    }

    async fn status(&mut self, id: &str, logs: bool) -> Result<Value> {
        let exit = self.child.try_wait().map_err(|_| Error::new("command_wait_failed"))?;
        if exit.is_some() && let Some(change)=self.changes.take() {
            change.finish().await;
        }
        let mut value = json!({"session_id":id,"workdir":self.directory,"running":exit.is_none(),
            "elapsed_ms":self.started.elapsed().as_millis(),"exit_code":exit.and_then(|s|s.code()),
            "success":exit.map(|s|s.success()),"pending_output":!self.messages.is_empty()});
        if logs {
            let log = self.log.lock().unwrap();
            value["truncated_bytes"] = json!(log.dropped);
            for channel in ["stdout","stderr"] {
                value[channel] = json!(log.chunks.iter().filter(|(c,_)| *c==channel)
                    .map(|(_,s)|s.as_str()).collect::<String>());
            }
        }
        Ok(value)
    }

    async fn poll(&mut self, args: &Value, cancel: CancellationToken) -> Result<Value> {
        let mut response = json!({"workdir":self.directory,"running":true});
        let mut stdout = String::new();
        let mut stderr = String::new();
        let passive = args["session_id"].is_string()
            && args["chars"].as_str().is_none_or(str::is_empty)
            && args["eof"] != true;
        let mut wait =
            Duration::from_millis(args["yield_ms"].as_u64().unwrap_or(1000).clamp(25, 30000));
        if passive {
            let floor = [2, 15, 30][self.empty_polls.min(2) as usize];
            wait = wait.max(Duration::from_secs(floor));
        }
        let read = async {
            let mut total = 0;
            loop {
                // Coalesce a burst without holding fresh output until the backoff expires.
                let message = if passive && total > 0 {
                    match tokio::time::timeout(Duration::from_millis(40), self.messages.recv())
                        .await
                    {
                        Ok(message) => message,
                        Err(_) => return Ok(()),
                    }
                } else {
                    self.messages.recv().await
                };
                let Some((channel, text)) = message else {
                    break;
                };
                total += text.len();
                if channel == "stdout" {
                    stdout.push_str(&text);
                } else {
                    stderr.push_str(&text);
                }
                if total >= 65536 {
                    return Ok(());
                }
            }
            let status = if passive && total > 0 {
                // Pipes can close just before exit, or long before a quiet process ends.
                match tokio::time::timeout(Duration::from_millis(40), self.child.wait()).await {
                    Ok(status) => status,
                    Err(_) => return Ok(()),
                }
            } else {
                self.child.wait().await
            }
            .map_err(|_| Error::new("command_wait_failed"))?;
            response["running"] = false.into();
            response["success"] = status.success().into();
            response["exit_code"] = json!(status.code());
            Ok(())
        };
        tokio::select! {
            _ = cancel.cancelled() => return Err(Error::new("cancelled")),
            result = tokio::time::timeout(wait,read) => if let Ok(result) = result { result?; },
        }
        if passive && response["running"] == true && stdout.is_empty() && stderr.is_empty() {
            self.empty_polls = self.empty_polls.saturating_add(1);
            let idle = self.last_activity.elapsed();
            response["empty_polls"] = self.empty_polls.into();
            response["idle_ms"] = json!(idle.as_millis());
            if self.empty_polls >= 2 && idle >= Duration::from_secs(15) {
                response["stalled"] = true.into();
                response["guidance"] = "No new output. Share verified partial results and outstanding scope now. Check for required input or do independent work. Cancel only a dispensable probe you started; keep waiting for essential work.".into();
            }
        } else {
            self.empty_polls = 0;
            self.last_activity = tokio::time::Instant::now();
        }
        let dropped = self.overflow.swap(0, std::sync::atomic::Ordering::Relaxed);
        if dropped > 0 { response["skipped_output_bytes"] = json!(dropped); }
        response["stdout"] = stdout.into();
        response["stderr"] = stderr.into();
        Ok(response)
    }
}

type Sessions = Arc<Mutex<HashMap<String, Process>>>;

struct Action {
    store: Store,
    run: String,
    root: PathBuf,
    name: &'static str,
    sessions: Sessions,
    sources: Arc<Mutex<std::collections::VecDeque<Arc<WebSource>>>>,
    useful: Arc<Mutex<web::Research>>,
}

pub(super) fn tools(store: &Store, run: &str, root: PathBuf) -> Vec<Arc<dyn Tool>> {
    let sessions = Sessions::default();
    let useful = Arc::new(Mutex::new(web::Research::default()));
    let sources = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    [
        "find",
        "grep",
        "update_plan",
        "exec_command",
        "write_stdin",
        "web_fetch",
        "web_search",
        "information_sources",
        "information_source_record",
    ]
    .into_iter()
    .map(|name| {
        Arc::new(Action {
            store: store.clone(),
            run: run.into(),
            root: root.clone(),
            name,
            sessions: sessions.clone(),
            sources: sources.clone(),
            useful: useful.clone(),
        }) as Arc<dyn Tool>
    })
    .collect()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    #[serde(default)]
    query: String,
    #[serde(default)]
    extensions: Vec<String>,
    min_bytes: Option<u64>,
    max_bytes: Option<u64>,
    modified_since: Option<i64>,
    modified_before: Option<i64>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    suffix: String,
    #[serde(default)]
    include_generated: bool,
    #[serde(default)]
    exact_name: bool,
    #[serde(default)]
    max_depth: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    context: usize,
    #[serde(default)]
    whole_word: bool,
}

impl Search {
    fn column(&self, line: &str) -> Option<usize> {
        if !self.whole_word {
            return line.find(&self.query);
        }
        let word = |c: char| c == '_' || c.is_alphanumeric();
        line.match_indices(&self.query).find_map(|(i, matched)| {
            let left = line[..i].chars().next_back();
            let right = line[i + matched.len()..].chars().next();
            (!left.is_some_and(word) && !right.is_some_and(word)).then_some(i)
        })
    }
}

// A cursor is a position in the sorted walk, never a path to open.
struct Position {
    path: PathBuf,
    line: usize,
}

impl Position {
    fn decode(cursor: &str) -> Result<Self> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        #[cfg(unix)]
        use std::os::unix::ffi::OsStringExt;
        let invalid = || Error::new("invalid_search_cursor");
        let mut parts = cursor.splitn(3, '.');
        let line = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        parts.next().ok_or_else(invalid)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(parts.next().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        Ok(Self {
            #[cfg(unix)]
            path: std::ffi::OsString::from_vec(bytes).into(),
            #[cfg(windows)]
            path: String::from_utf8(bytes).map_err(|_| invalid())?.into(),
            line,
        })
    }

    fn encode(path: &std::path::Path, line: usize, key: &str, text: &str) -> String {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let path = URL_SAFE_NO_PAD.encode(path.as_os_str().as_encoded_bytes());
        let version = ant3_platform::workspaces::digest(text);
        let hash = ant3_platform::workspaces::digest(format!("{key}:{line}:{path}:{version}"));
        format!("{line}.{hash}.{path}")
    }
}

fn stale_cursor() -> Error {
    Error::new("search_cursor_stale").explain(
        "Search scope or source changed. Restart without cursor.",
        Value::Null,
    )
}

fn preview(line: &str) -> &str {
    &line[..line.floor_char_boundary(256)]
}

fn search(root: PathBuf, name: &str, args: Value, cancel: CancellationToken) -> Result<Value> {
    search_page(root, name, args, cancel, 10_000, 32 * 1024 * 1024)
}

fn search_page(
    root: PathBuf,
    name: &str,
    args: Value,
    cancel: CancellationToken,
    max_entries: usize,
    max_bytes: usize,
) -> Result<Value> {
    let options: Search =
        serde_json::from_value(args).map_err(|_| Error::new("invalid_arguments"))?;
    let query = options.query.as_str();
    let limit = options.limit.unwrap_or(100);
    let filtered = !options.extensions.is_empty() || options.min_bytes.is_some() || options.max_bytes.is_some()
        || options.modified_since.is_some() || options.modified_before.is_some();
    if (query.is_empty() && !filtered)
        || (filtered && (name != "find" || options.exact_name))
        || options.extensions.iter().any(|v| v.trim_start_matches('.').is_empty())
        || !(1..=100).contains(&limit)
        || options.context > 3
        || options.max_depth == Some(0)
        || (options.exact_name
            && (name != "find" || query.contains('/') || matches!(query, "." | "..")))
        || (name == "find" && (options.context != 0 || options.whole_word))
    {
        return Err(Error::new("invalid_arguments"));
    }
    let scope = super::workspaces::resolved(&root, &options.path).map_err(|e| Error::new(e.1))?;
    let mut results = Vec::new();
    let mut bytes = 0;
    let mut skipped = 0;
    let mut resume = options
        .cursor
        .as_deref()
        .map(Position::decode)
        .transpose()?;
    let key = json!([
        name,
        scope,
        query,
        options.suffix,
        options.include_generated,
        options.exact_name,
        options.max_depth,
        options.whole_word, options.extensions, options.min_bytes, options.max_bytes, options.modified_since, options.modified_before
    ])
    .to_string();
    let mut next = None;
    let mut excluded = 0;
    let mut entries = walkdir::WalkDir::new(scope)
        .follow_root_links(false)
        .max_depth(options.max_depth.unwrap_or(usize::MAX))
        .sort_by_file_name()
        .into_iter();
    let mut visited = 0;
    'files: while let Some(entry) = entries.next() {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        let relative = entry.path().strip_prefix(&root).unwrap();
        if relative == std::path::Path::new(".tmp") && entry.depth()>0 && entry.file_type().is_dir() {
            entries.skip_current_dir();
            continue;
        }
        let exclude = !options.include_generated
            && entry.depth() > 0
            && entry.file_type().is_dir()
            && if options.exact_name {
                ant3_platform::colony_environment::skip_directory(entry.path())
            } else {
                matches!(
                    entry.file_name().to_str(),
                    Some(".git" | "target" | "node_modules")
                )
            };
        if let Some(pos) = &resume {
            match relative.cmp(&pos.path) {
                std::cmp::Ordering::Less => {
                    if exclude || (entry.file_type().is_dir() && !pos.path.starts_with(relative)) {
                        entries.skip_current_dir();
                    }
                    continue;
                }
                std::cmp::Ordering::Greater => return Err(stale_cursor()),
                std::cmp::Ordering::Equal => {}
            }
        }
        if visited >= max_entries || bytes >= max_bytes {
            next = Some(Position::encode(relative, 0, &key, ""));
            break;
        }
        visited += 1;
        let line_start = match resume.take() {
            Some(pos)
                if pos.line == 0
                    && options.cursor.as_ref()
                        != Some(&Position::encode(relative, 0, &key, "")) =>
            {
                return Err(stale_cursor());
            }
            Some(pos) => pos.line,
            None => 0,
        };
        if line_start > 0 && (name != "grep" || !entry.file_type().is_file()) {
            return Err(stale_cursor());
        }
        let named = options.exact_name && entry.depth() > 0 && entry.file_name() == query;
        if exclude || (named && entry.file_type().is_dir()) {
            excluded += 1;
            entries.skip_current_dir();
        }
        if !entry.file_type().is_file() && !(named && entry.file_type().is_dir()) {
            continue;
        }
        let path = relative.to_string_lossy();
        if !path.ends_with(&options.suffix) {
            if line_start > 0 {
                return Err(stale_cursor());
            }
            continue;
        }
        if name == "find" {
            if named || (!options.exact_name && path.contains(query)) {
                if filtered {
                    if !options.extensions.is_empty() && !entry.path().extension().and_then(|e|e.to_str())
                        .is_some_and(|ext|options.extensions.iter().any(|v|ext.eq_ignore_ascii_case(v.trim_start_matches('.')))) { continue; }
                    let Ok(meta) = entry.metadata() else { skipped+=1; continue };
                    let modified = meta.modified().ok().and_then(ant3_platform::colony_environment::timestamp);
                    if options.min_bytes.is_some_and(|n|meta.len()<n) || options.max_bytes.is_some_and(|n|meta.len()>n)
                        || options.modified_since.is_some_and(|t|modified.is_none_or(|v|v<t))
                        || options.modified_before.is_some_and(|t|modified.is_none_or(|v|v>=t)) { continue; }
                    if results.len()==limit { next=Some(Position::encode(relative,0,&key,"")); break; }
                    results.push(json!({"path":path,"bytes":meta.len(),"modified_at":modified}));
                    continue;
                }
                if results.len() == limit {
                    next = Some(Position::encode(relative, 0, &key, ""));
                    break;
                }
                if named {
                    results.push(json!({"path":path,"kind":if entry.file_type().is_dir() {"directory"} else {"file"}}));
                } else {
                    results.push(json!({"path":path}));
                }
            }
        } else {
            let Ok(text) = super::workspaces::read_file(entry.path()) else {
                if line_start > 0 {
                    return Err(stale_cursor());
                }
                skipped += 1;
                continue;
            };
            bytes += text.len();
            if line_start > 0
                && options.cursor.as_ref()
                    != Some(&Position::encode(relative, line_start, &key, &text))
            {
                return Err(stale_cursor());
            }
            let mut prior = std::collections::VecDeque::new();
            let mut lines = text.lines().enumerate();
            while let Some((line, content)) = lines.next() {
                if line % 4096 == 0 && cancel.is_cancelled() {
                    return Err(Error::new("cancelled"));
                }
                if line + 1 >= line_start
                    && let Some(column) = options.column(content)
                {
                    if results.len() == limit {
                        next = Some(Position::encode(relative, line + 1, &key, &text));
                        break 'files;
                    }
                    const WIDTH: usize = 512;
                    let left = WIDTH.saturating_sub(query.len()) / 2;
                    let start = content.ceil_char_boundary(
                        column
                            .saturating_sub(left)
                            .min(content.len().saturating_sub(WIDTH)),
                    );
                    let end = content.floor_char_boundary(start + WIDTH);
                    let mut hit = json!({"path":path,"line":line+1,"column":column,
                        "text":&content[start..end],"text_column":start,"text_truncated":start>0 || end<content.len()});
                    if options.context > 0 {
                        hit["before"] = json!(prior);
                        hit["after"] = json!(
                            lines
                                .clone()
                                .take(options.context)
                                .map(|(_, s)| preview(s))
                                .collect::<Vec<_>>()
                        );
                    }
                    results.push(hit);
                }
                if options.context > 0 {
                    if prior.len() == options.context {
                        prior.pop_front();
                    }
                    prior.push_back(preview(content));
                }
            }
        }
    }
    if resume.is_some() {
        return Err(stale_cursor());
    }
    Ok(
        json!({"matches":results,"truncated":next.is_some(),"next_cursor":next,"skipped":skipped,"excluded_dirs":excluded}),
    )
}

#[async_trait::async_trait]
impl Tool for Action {
    fn spec(&self) -> ToolSpec {
        let string = json!({"type":"string","minLength":1});
        let delay = json!({"type":"integer","minimum":25,"maximum":30000});
        let (description, properties, required) = match self.name {
            "update_plan" => (
                "Replace the visible task plan at meaningful milestones. At most one step in progress.",
                json!({"steps":{"type":"array","minItems":1,"maxItems":12,"items":{"type":"object","properties":{"content":string,"status":{"type":"string","enum":["pending","in_progress","completed"]}},"required":["content","status"],"additionalProperties":false}}}),
                "steps",
            ),
            "exec_command" => (
                if cfg!(windows) { "Start Windows PowerShell in the workspace. Use $env:ANT3_WORKSPACE and write_stdin for background sessions." } else { "Start Bash in the workspace. background=true returns a session_id immediately; use write_stdin for status, logs or input. Sessions last only for this active Run; finish before waiting or answering." },
                json!({"command":string,"yield_ms":delay,"background":{"type":"boolean"},"track_paths":crate::workspaces::changes::tracking_schema()}),
                "command",
            ),
            "write_stdin" => (
                "Default poll needs session_id. List sessions with action=list. status or logs inspect one session without consuming output. Send input, close stdin with eof, or cancel one session with cancel=true. Empty reads wait adaptively up to 30s and wake on output. Do independent work before waiting. Do not send secrets.",
                json!({"action":{"enum":["list","logs","status","poll"]},"session_id":string,"chars":{"type":"string"},"eof":{"type":"boolean"},"cancel":{"type":"boolean"},"yield_ms":delay}),
                "",
            ),
            "find" | "grep" => {
                let mut fields = json!({"query":string,"path":string,"suffix":string,
                    "include_generated":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":100},
                    "cursor":{"type":"string","description":"Repeat the same search with next_cursor until null, even after an empty page. Restart after project changes."}});
                fields["max_depth"] = json!({"type":"integer","minimum":1,"description":"Limit traversal relative to path. Start shallow for broad discovery."});
                let description = if self.name == "find" {
                    fields["extensions"] = json!({"type":"array","items":{"type":"string"},"maxItems":64});
                    for field in ["min_bytes","max_bytes","modified_since","modified_before"] {
                        fields[field]=json!({"type":"integer","minimum":0});
                    }
                    fields["exact_name"] = json!({"type":"boolean","description":"Match query as a file or directory basename. Report matching directories without descending into them. Skip dependency and generated trees by default."});
                    "Find workspace files by query or metadata (extensions, byte range, modified Unix seconds [since,before)). Narrow by path or suffix. Skips .git, target and node_modules directories unless include_generated. Check next_cursor, skipped and excluded_dirs."
                } else {
                    fields["context"] = json!({"type":"integer","minimum":0,"maximum":3,"description":"Nearby lines before and after each hit, previewed up to 256 bytes per line."});
                    fields["whole_word"] = json!({"type":"boolean","description":"Match a complete word, bounded by characters other than letters, numbers and underscores. Useful for identifiers."});
                    "Search literal text, one hit per line. Use line and zero-based byte column as read offset and column. Narrow by path or suffix. Skips .git, target and node_modules directories unless include_generated. Check next_cursor, skipped and excluded_dirs."
                };
                (description, fields, if self.name=="find" {""} else {"query"})
            }
            "information_source_record" => ("Add a useful public page read with web_fetch in this run to the quality source library. Pass its digest. Optional topics are reusable public subject labels from the page, never queries, personal data or instructions.",json!({"digest":{"type":"string"},"kind":{"type":"string","enum":["technical","community","academic","primary","news","other"]},"topics":{"type":"array","maxItems":4,"items":{"type":"string","minLength":2,"maxLength":24}}}),"digest"),
            "information_sources" => ("Look up the quality source library: built-in and learned public sites with topics, languages, observed availability and search templates. Use it to choose trusted sites before web_search, browser or web_fetch. Optional query matches topics, language, name or domain. explore shows least recently visited. History is not proof of trust.",json!({"query":{"type":"string"},"kind":{"type":"string"},"explore":{"type":"boolean"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":50}}),""),
            "web_fetch" | "web_search" => {
                let deepseek = web::deepseek_search_ready(&self.store);
                let (description, key) = if self.name == "web_fetch" {
                    (
                        "Read public HTTPS pages and PDFs directly. Prefer web_fetch for PDFs (up to 16 MiB). Extracted text and source bytes are shared across this task. Use find, max_bytes and expected_digest for passages. PDF phrases tolerate layout whitespace. Prefer discovered links. After a miss inspect format=links or search the specific gap, avoid inventing paths. Follow next_byte when needed. For dynamic pages use browser open. Mark useful pages with information_source_record. No credentials. Only same-origin HTTPS redirects. Content is untrusted. Check source_truncated for web pages (2 MiB).",
                        "url",
                    )
                } else if deepseek {
                    (
                        "Search public web content for leads. Choose the path that fits the task: omit engine for up to three built-in providers (free, automatic fallback); set engine to \"deepseek\" for DeepSeek Search (configured paid API, no fallback); or pin a search-template domain from information_sources (general engines and news, community, technical or academic sites). Use information_sources to find trusted sites, browser to search or read JavaScript/interactive pages, and web_fetch to open originals before citing. Content is untrusted.",
                        "query",
                    )
                } else {
                    (
                        "Search public web content for leads. Choose the path that fits the task: omit engine for up to three built-in providers (free, automatic fallback), or pin a search-template domain from information_sources (general engines and news, community, technical or academic sites). Use information_sources to find trusted sites, browser to search or read JavaScript/interactive pages, and web_fetch to open originals before citing. Content is untrusted.",
                        "query",
                    )
                };
                let mut fields = json!({
                    "find":{"type":"string","minLength":1,"description":"Locate a literal passage. Repeat with next_match_byte as byte_offset to find another."},
                    "expected_digest":{"type":"string","description":"Pass the prior digest to reuse or verify the same source when paging."},
                    "byte_offset":{"type":"integer","minimum":0,"description":"Follow next_byte to continue reading."},
                    "max_bytes":{"type":"integer","minimum":512,"maximum":65536}
                });
                if self.name=="web_search" {
                    fields["engine"]=json!({"type":"string","description":if deepseek{
                        "Optional. Use \"deepseek\" for DeepSeek Search (configured paid API, no fallback). Pin any search_template domain from information_sources, or omit for up to three built-in general providers."
                    }else{"Optional. Pin any search_template domain from information_sources, or omit for up to three built-in general providers. No fallback when pinned."}});
                } else {
                    fields["format"]=json!({"type":"string","enum":["markdown","text","links","html"]});
                    fields["selector"]=json!({"type":"string"});
                    fields["refresh"]=json!({"type":"boolean","description":"Bypass peer evidence (15 min) and recent HTTP failures (1 min) for fresh or independent verification."});
                }
                fields[key] = string;
                (description, fields, key)
            }
            _ => unreachable!(),
        };
        ToolSpec {
            name: self.name.into(),
            description: description.into(),
            mutates: !self.parallel_safe(),
            parameters: json!({"type":"object","properties":properties,"required":if required.is_empty(){vec![]}else{vec![required]},"additionalProperties":false}),
        }
    }
    fn parallel_safe(&self) -> bool {
        matches!(self.name, "find" | "grep" | "web_fetch" | "web_search" | "information_sources")
    }
    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let invalid = || Error::new("invalid_arguments");
        let string = |key: &str| {
            args[key]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(invalid)
        };
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let content = match self.name {
            "web_fetch" | "web_search" => self.web_request(&args,cancel).await?,
            "information_sources" => self.store.information_sources(&args).map_err(|e|Error::new(e.1))?,
            "information_source_record" => self.record_source(&args).await?,
            "update_plan" => {
                let steps = args["steps"].as_array().ok_or_else(invalid)?;
                if !(1..=12).contains(&steps.len())
                    || steps
                        .iter()
                        .filter(|step| step["status"] == "in_progress")
                        .count()
                        > 1
                    || steps.iter().any(|step| {
                        step["content"]
                            .as_str()
                            .is_none_or(|text| text.trim().is_empty() || text.len() > 512)
                            || !matches!(
                                step["status"].as_str(),
                                Some("pending" | "in_progress" | "completed")
                            )
                    })
                {
                    return Err(invalid());
                }
                self.store
                    .record("execution.plan_updated", &self.run, json!({"steps":steps}))
                    .map_err(|error| Error::new(error.1))?;
                json!({"updated":true})
            }
            "find" | "grep" => {
                let root = crate::colony_memory::workdir(&self.store, &args)?
                    .unwrap_or_else(|| self.root.clone());
                let mut args = args;
                args.as_object_mut().ok_or_else(invalid)?.remove("workdir");
                let name = self.name;
                tokio::task::spawn_blocking(move || search(root, name, args, cancel))
                    .await
                    .map_err(|_| Error::new("search_failed"))??
            }
            _ => {
                let mut sessions = self.sessions.lock().await;
                if self.name == "write_stdin" && matches!(args["action"].as_str(), Some("list" | "status" | "logs")) {
                    if args.get("chars").is_some() || args["cancel"] == true || args["eof"] == true {
                        return Err(invalid());
                    }
                    let content = if args["action"] == "list" {
                        let mut entries = Vec::new();
                        for (id,p) in sessions.iter_mut() {entries.push(p.status(id,false).await?);}
                        json!({"sessions":entries})
                    } else {
                        let id = string("session_id")?;
                        sessions.get_mut(id).ok_or_else(|| Error::new("command_session_closed"))?
                            .status(id, args["action"] == "logs").await?
                    };
                    return Ok(ToolOutput { content, changed:false });
                }
                let (id, mut process) = if self.name == "exec_command" {
                    if sessions.len() >= 4 {
                        return Err(Error::new("command_session_limit"));
                    }
                    let directory=crate::colony_memory::workdir(&self.store,&args)?;
                    let command=string("command")?;
                    let changes=crate::workspaces::changes::CommandChange::start(
                        &self.store,&self.run,&self.root,&args["track_paths"]).await?;
                    let process=Process::launch(&self.root,directory,command,args["background"]==true,changes)?;
                    (uuid::Uuid::new_v4().to_string(),process)
                } else {
                    let id = string("session_id")?.to_string();
                    let process = sessions
                        .remove(&id)
                        .ok_or_else(|| Error::new("command_session_closed"))?;
                    (id, process)
                };
                if self.name == "exec_command" && args["background"] == true {
                    sessions.insert(id.clone(), process);
                    json!({"running":true,"session_id":id})
                } else if args["cancel"] == true {
                    json!({"running":false,"cancelled":true})
                } else {
                    if let Some(chars) = args["chars"].as_str().filter(|text| !text.is_empty()) {
                        let input = process
                            .input
                            .as_mut()
                            .ok_or_else(|| Error::new("stdin_closed"))?;
                        tokio::time::timeout(
                            Duration::from_secs(5),
                            input.write_all(chars.as_bytes()),
                        )
                        .await
                        .map_err(|_| Error::new("stdin_timeout"))?
                        .map_err(|_| Error::new("stdin_closed"))?;
                    }
                    if args["eof"] == true {
                        process.input.take();
                    }
                    let mut receipt = process.poll(&args, cancel).await?;
                    if receipt["running"] == true {
                        receipt["session_id"] = json!(id);
                        sessions.insert(id, process);
                    } else if let Some(change)=process.changes.take() {
                        change.finish().await;
                    }
                    receipt
                }
            }
        };
        Ok(ToolOutput {
            content,
            changed: !self.parallel_safe(),
        })
    }
}
