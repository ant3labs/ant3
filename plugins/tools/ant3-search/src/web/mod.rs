use super::*;
pub(super) mod api;
mod extract;
mod search;

pub fn proxy() -> Result<Option<String>> {
    let Ok(raw) = std::env::var("ANT3_WEB_PROXY") else {
        return Ok(None);
    };
    let proxy = reqwest::Url::parse(&raw).map_err(|_| Error::new("invalid_web_proxy"))?;
    if !matches!(proxy.scheme(), "http" | "https" | "socks5" | "socks5h")
        || proxy.host().is_none()
        || !proxy.username().is_empty()
        || proxy.password().is_some()
    {
        return Err(Error::new("invalid_web_proxy"));
    }
    Ok(Some(raw))
}

/// Resolve an explicit environment proxy (`HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY`)
/// honoring `NO_PROXY` for public web fetches when `ANT3_WEB_PROXY` is unset.
pub(super) fn env_proxy_for_url(url: &reqwest::Url) -> Result<Option<String>> {
    if env_no_proxy_matches(url) {
        return Ok(None);
    }
    let vars: &[&str] = match url.scheme() {
        "https" => &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"],
        "http" => &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"],
        _ => return Ok(None),
    };
    for name in vars {
        if let Ok(raw) = std::env::var(name) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed =
                reqwest::Url::parse(trimmed).map_err(|_| Error::new("web_proxy_error").explain(
                    format!("Invalid proxy URL in {name}."),
                    json!({"source": name}),
                ))?;
            if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h")
                || parsed.host().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(Error::new("web_proxy_error").explain(
                    format!("Unsupported proxy URL in {name}."),
                    json!({"source": name}),
                ));
            }
            return Ok(Some(trimmed.to_owned()));
        }
    }
    Ok(None)
}

fn env_no_proxy_matches(url: &reqwest::Url) -> bool {
    let raw = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    if raw.trim().is_empty() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if entry == "*" {
            return true;
        }
        let rule = entry.split(':').next().unwrap_or(entry).to_ascii_lowercase();
        let stripped = rule.trim_start_matches('.').trim_start_matches("*.");
        if stripped.is_empty() {
            continue;
        }
        if host_lower == stripped || host_lower.ends_with(&format!(".{stripped}")) {
            return true;
        }
    }
    false
}

pub(super) async fn check_response(response: &mut reqwest::Response, public: bool) -> Result<()> {
    let status = response.status();
    let headers = response.headers();
    let challenge = if headers
        .get("cf-mitigated")
        .is_some_and(|value| value == "challenge")
    {
        Some("Cloudflare")
    } else if matches!(status.as_u16(), 401 | 403)
        && headers
            .get("x-datadome")
            .is_some_and(|value| value == "protected")
    {
        Some("DataDome")
    } else {
        None
    };
    if public && let Some(provider) = challenge {
        return Err(Error::new("challenge").explain(
            "The site returned an automated-access challenge. No article was retrieved. Use another permitted source or a browser for an authorized interactive visit.",
            json!({"status":status.as_u16(),"challenge_provider":provider}),
        ));
    }
    if status.is_success() {
        return Ok(());
    }
    let mut details = json!({"status":status.as_u16()});
    if public
        && matches!(status.as_u16(), 401 | 403 | 429)
        && let Some(reason) = blocked_response(response).await
    {
        let message = match reason {
            "challenge" => {
                "The site returned an access verification page. No requested content was retrieved. Use another permitted source or a browser for an authorized interactive visit."
            }
            _ => "The site returned a sign-in page. Authorized access is required.",
        };
        details["evidence"] = json!("response_html");
        return Err(Error::new(reason).explain(message, details));
    }
    let (code, message) = match (public, status.as_u16()) {
        (true, 403) => (
            "web_access_denied",
            "The site refused this request (HTTP 403). Use another permitted source, or an authorized interactive browser visit if appropriate.".into(),
        ),
        (true, 401) => (
            "login_required",
            "The site requires authorized access (HTTP 401).".into(),
        ),
        (true, 429) => {
            if let Some(seconds) = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
            {
                details["retry_after_seconds"] = json!(seconds);
            }
            (
                "web_rate_limited",
                "The site is limiting requests (HTTP 429). Respect Retry-After when supplied, or use another source.".into(),
            )
        }
        _ => (
            "web_http_error",
            format!("The site returned HTTP {status}."),
        ),
    };
    Err(Error::new(code).explain(message, details))
}

// Error pages sometimes identify an access challenge only in the HTML title.
// Read a bounded prefix without delaying or replacing the known HTTP status.
async fn blocked_response(response: &mut reqwest::Response) -> Option<&'static str> {
    let media = response
        .headers()
        .get("content-type")?
        .to_str()
        .ok()?
        .to_ascii_lowercase();
    if !media.starts_with("text/html") {
        return None;
    }
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while bytes.len() < 8192 {
            let Ok(Some(chunk)) = response.chunk().await else {
                break;
            };
            let count = chunk.len().min(8192 - bytes.len());
            bytes.extend_from_slice(&chunk[..count]);
        }
    })
    .await;
    blocked(&decode_page(bytes, &media, true).ok()?)
}

pub(super) fn request_failure(error: reqwest::Error, phase: &'static str) -> Error {
    let mut detail = error.to_string();
    let lower = detail.to_ascii_lowercase();
    let is_tls = lower.contains("tls")
        || lower.contains("handshake")
        || lower.contains("certificate")
        || lower.contains("rustls");
    let phase = if is_tls {
        "tls"
    } else if error.is_connect() {
        "connect"
    } else {
        phase
    };
    if detail.len() > 240 {
        detail.truncate(detail.floor_char_boundary(240));
    }
    let (code, message) = if error.is_timeout() {
        if is_tls {
            ("web_timeout", "The TLS handshake timed out.")
        } else if phase == "connect" {
            ("web_timeout", "The TCP/TLS connection timed out.")
        } else {
            ("web_timeout", "The HTTP request timed out.")
        }
    } else {
        ("web_request_failed", "The HTTP transport failed.")
    };
    Error::new(code).explain(message, json!({"phase":phase,"cause":detail}))
}

fn configured() -> Option<String> {
    std::env::var("ANT3_SEARCH_URL").ok()
}

/// Whether this call asks for DeepSeek Search. The legacy `api` token is
/// accepted by `api::is_engine`.
pub(super) fn deepseek_engine(args: &Value) -> bool {
    args.get("engine")
        .and_then(Value::as_str)
        .is_some_and(api::is_engine)
}

pub fn deepseek_search_ready(store: &dyn WebHost) -> bool {
    api::endpoint(store).is_ok()
}

pub fn approval(store: &dyn WebHost, args: &Value) -> Result<Vec<String>> {
    let targets = search::endpoints(store, args, configured())?;
    Ok(targets
        .iter()
        .filter_map(|t| t.url.domain().map(str::to_string))
        .collect())
}

pub(crate) fn site(raw: &str) -> Option<String> {
    let url = source_url(raw, None).ok()?;
    ant3_plugin_api::source::catalog_domain(url.domain()?)
}

fn blocked(text: &str) -> Option<&'static str> {
    let prefix = text
        .chars()
        .take(50000)
        .collect::<String>()
        .to_ascii_lowercase();
    if [
        "challenge-form",
        "anomaly-modal__title",
        "<title>just a moment",
        "<title>captcha",
        "<title>百度安全验证",
        "<title>verify you are human",
    ]
    .iter()
    .any(|s| prefix.contains(s))
    {
        return Some("challenge");
    }
    if ["<title>sign in", "<title>login", "<title>登录"]
        .iter()
        .any(|s| prefix.contains(s))
    {
        return Some("login_required");
    }
    None
}

pub fn blocked_title(title: &str) -> Option<&'static str> {
    blocked(&format!("<title>{title}</title>"))
}

pub fn observe_browser(store: &dyn WebHost, content: &Value) -> bool {
    let Some(host) = content["url"].as_str().and_then(site) else {
        return false;
    };
    let status = content["status"].as_u64().unwrap_or_default();
    let text = content["text"].as_str().unwrap_or("").trim();
    let title = content["title"].as_str().unwrap_or("");
    let state = if let Some(block) = blocked_title(title) {
        block
    } else if !(200..300).contains(&status) {
        "network_error"
    } else if text.is_empty() {
        "empty"
    } else {
        "readable"
    };
    let _ = store.observe_site(&host, state, None);
    state == "readable"
}

#[derive(Default)]
pub(super) struct Research {
    references: HashMap<String, (String, String)>,
    pub(super) links: HashMap<String, String>,
    recorded: std::collections::HashSet<String>,
    leads: std::collections::HashSet<String>,
    missing: std::collections::HashSet<String>,
    stale: usize,
    passages: std::collections::HashSet<(String, u64, u64)>,
    low_yield: usize,
    read_bytes: usize,
    recent: std::collections::VecDeque<bool>,
}

impl Research {
    fn register(&mut self, store: &dyn WebHost, run: &str, page: &mut Value, search: bool) {
        let Some(url) = page["source"].as_str() else { return; };
        let Some(digest) = page["digest"].as_str() else { return; };
        if !search && (page["needs_render"] == true || page["found"] == false
            || page["format"] == "links" || page["text"].as_str().is_none_or(|text| text.trim().is_empty())) {
            page["source_status"] = json!(if page["format"] == "links" { "lead" } else { "unreadable" });
            page["source_ref"] = Value::Null;
            return;
        }
        let reference = if search {
            source_reference(run, url, digest).replacen("src_", "search_", 1)
        } else {
            source_reference(run, url, digest)
        };
        let host = (!search).then(|| site(url)).flatten();
        let record = (url.to_owned(), digest.to_owned());
        self.references.insert(reference.clone(), record);
        if search {
            page["search_ref"] = json!(reference);
            // Always replace peer references. A lead is not evidence of a read.
            for result in page["results"].as_array_mut().into_iter().flatten() {
                let Some(fields) = result.as_object_mut() else { continue };
                fields.remove("link_ref");
                let Some(url) = fields.get("url").and_then(Value::as_str) else { continue };
                if source_url(url, None).is_ok() {
                    let id = source_reference(run, url, "link").replacen("src_", "link_", 1);
                    self.links.insert(id.clone(), url.to_owned());
                    fields.insert("link_ref".into(), json!(id));
                }
            }
        } else {
            page["source_ref"] = json!(reference);
            page["source_status"] = json!("readable");
            if let Some(host) = host {
                if self.recorded.contains(&host) {
                    page["source_registration"] = json!("already_registered");
                } else if store.mark_useful_site(&host, None, &[]).is_ok() {
                    self.recorded.insert(host);
                    page["source_registration"] = json!("registered");
                } else {
                    page["source_registration"] = json!("unavailable");
                }
            }
        }
    }

    fn default_limit(&self, args: &Value) -> usize {
        let scale = if self.read_bytes >= 64 * 1024 { 2 } else { 1 };
        if let Some(needle) = args["find"].as_str() {
            return (3072 / scale).max(needle.len().min(3072));
        }
        if args.get("byte_offset").is_some() {
            6144
        } else {
            6144 / scale
        }
    }
    fn record_yield(&mut self, useful: bool) {
        if self.recent.len() == 8 {
            self.recent.pop_front();
        }
        self.recent.push_back(useful);
    }
    fn diminishing(&self) -> bool {
        self.recent.len() == 8 && self.recent.iter().filter(|v| **v).count() <= 2
    }
    fn passage(&mut self, page: &mut Value) {
        let Some(digest) = page["digest"].as_str() else {
            return;
        };
        let range = (
            digest.to_owned(),
            page["start_byte"].as_u64().unwrap_or_default(),
            page["end_byte"].as_u64().unwrap_or_default(),
        );
        let useful = page["found"] != false
            && page["needs_render"] != true
            && range.2 > range.1
            && self.passages.insert(range);
        self.read_bytes = self
            .read_bytes
            .saturating_add(page["text"].as_str().map_or(0, str::len));
        self.record_yield(useful);
        self.low_yield = if useful { 0 } else { self.low_yield + 1 };
        if self.low_yield >= 2 || self.diminishing() {
            page["guidance"] = json!(
                "Few new passages recently. Use shared findings. Stop this line if supported, otherwise identify a material gap and change source or method."
            );
        }
    }
    fn recover_link(&mut self, raw: &str, error: &mut Error) {
        if !matches!(error.details["status"].as_u64(), Some(404 | 410)) {
            return;
        }
        let Ok(url) = source_url(raw, None) else {
            return;
        };
        self.missing.insert(url.to_string());
        let words = |path: &str| {
            path.split(|c: char| !c.is_alphanumeric())
                .filter(|s| s.len() >= 3)
                .map(str::to_lowercase)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let wanted = words(url.path());
        let mut candidates = self
            .leads
            .iter()
            .filter_map(|raw| {
                if raw.len() > 512 {
                    return None;
                }
                let candidate = source_url(raw, None).ok()?;
                if url.origin() != candidate.origin() || self.missing.contains(candidate.as_str()) {
                    return None;
                }
                let overlap = words(candidate.path()).intersection(&wanted).count();
                (overlap > 0).then_some((std::cmp::Reverse(overlap), candidate.to_string()))
            })
            .collect::<Vec<_>>();
        candidates.sort();
        error.details["untrusted_discovered_links"] = json!(
            candidates
                .iter()
                .take(3)
                .map(|(_, url)| url)
                .collect::<Vec<_>>()
        );
        error.details["next_action"] = json!(
            "Check discovered links for relevance or search this site for the missing claim. Avoid guessing another URL. If unresolved report the gap."
        );
    }
    fn assess(&mut self, page: &mut Value) {
        let mut new = 0;
        for url in page["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["url"].as_str())
        {
            if self.leads.insert(url.to_owned()) {
                new += 1;
            }
        }
        // Opt in new receipts only. Historical sessions replay their original projection.
        page["deduplicate_leads"] = json!(true);
        page["new_urls"] = json!(new);
        if new == 0 || page["weak_match"] == true {
            self.stale += 1;
        } else {
            self.stale = 0;
        }
        if self.stale >= 2 || self.diminishing() {
            page["guidance"] = json!(
                "Repeated low-yield searches. If the key claims are supported, synthesize now. Otherwise name the remaining gap and change path: use another query or search-template site from source.catalog, DeepSeek Search (engine \"deepseek\") when configured, or browser for JavaScript/interactive search pages. Disclose unresolved gaps."
            );
        }
    }
}

/// Expand before approval, then use the ordinary URL validation and fetch path.
pub fn resolve_link(args: &mut Value, lookup: impl FnOnce(&str) -> Result<Option<String>>) -> Result<()> {
    let Some(reference) = args.get("link_ref") else { return Ok(()) };
    let invalid = || Error::new("invalid_link_reference").explain(
        "Use one link_ref from this run's search results, or one original HTTP or HTTPS URL, never both.",
        Value::Null,
    ).before_execution(ToolRetry::CorrectArguments);
    if args.get("url").is_some() {
        return Err(invalid());
    }
    let id = reference.as_str().filter(|s| s.starts_with("link_") && s.len() == 37).ok_or_else(invalid)?;
    let url = lookup(id)?.ok_or_else(invalid)?;
    source_url(&url, None)?;
    args.as_object_mut().unwrap().remove("link_ref");
    args["url"] = json!(url);
    Ok(())
}

impl Action {
    pub(super) async fn web_request(
        &self,
        args: &Value,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let mut bounded;
        let args = if self.name == "web.read" && args.get("max_bytes").is_none() {
            bounded = args.clone();
            bounded["max_bytes"] = json!(self.useful.lock().await.default_limit(args));
            &bounded
        } else {
            args
        };
        let token: Option<Arc<str>> = if self.name == "web.search" && deepseek_engine(args) {
            let endpoint = api::endpoint_for(self.store.as_ref(), args["engine"].as_str())?;
            Some(api::token(self.store.as_ref(), &endpoint)?.into())
        } else {
            None
        };
        let mut result = self
            .request_with(args, cancel, async move |url, api_query| {
                let token = token.clone();
                fetch_document(url, api_query, token.as_deref()).await
            })
            .await;
        let mut research = self.useful.lock().await;
        if let Ok(page) = &mut result {
            // A cached peer receipt must receive a reference scoped to this Run.
            if let Some(fields) = page.as_object_mut() {
                fields.remove("source_ref");
                fields.remove("source_status");
                fields.remove("source_registration");
            }
            research.register(self.store.as_ref(), &self.run, page, self.name == "web.search");
        }
        if self.name == "web.read" {
            match &mut result {
                Ok(page) => {
                    if page["format"] == "links"
                        && let Some(links) = page["text"].as_str()
                    {
                        research.leads.extend(
                            links
                                .lines()
                                .filter(|l| l.len() <= 512 && site(l).is_some())
                                .take(64)
                                .map(str::to_owned),
                        );
                    }
                    research.passage(page);
                }
                Err(e) if e.code != "cancelled" => {
                    research.record_yield(false);
                    if let Some(url) = args["url"].as_str() {
                        research.recover_link(url, e);
                    }
                }
                _ => {}
            }
        }
        result
    }
    async fn request_with(
        &self,
        args: &Value,
        cancel: CancellationToken,
        fetch: impl AsyncFn(reqwest::Url, Option<&str>) -> Result<WebSource>,
    ) -> Result<Value> {
        let searching = self.name == "web.search";
        let mut targets = if searching {
            search::endpoints(self.store.as_ref(), args, configured())?
        } else {
            let raw = args["url"]
                .as_str()
                .ok_or_else(|| Error::new("invalid_url"))?;
            vec![search::Endpoint {
                host: site(raw).ok_or_else(|| Error::new("public_http_or_https_url_required"))?,
                url: source_url(raw, None)?,
            }]
        };
        if let Some(approved) = args["_approved_hosts"].as_array() {
            targets.retain(|target| {
                target
                    .url
                    .domain()
                    .is_some_and(|d| approved.iter().any(|v| v == d))
            });
            if targets.is_empty() {
                return Err(Error::new("search_targets_changed"));
            }
        }
        let commercial = searching && deepseek_engine(args);
        let reference_field = if searching { "search_ref" } else { "source_ref" };
        if args.get("expected_digest").is_some() || args.get(if searching { "source_ref" } else { "search_ref" }).is_some() {
            return Err(Error::new("invalid_arguments"));
        }
        let reference = if let Some(raw) = args.get(reference_field) {
            let reference = raw.as_str().ok_or_else(|| Error::new("invalid_source_reference"))?;
            let entry = self.useful.lock().await.references.get(reference).cloned();
            let entry = match entry {
                Some(entry) => Some(entry),
                None => self.store.web_snapshot_reference(&self.run, reference, searching)?,
            };
            let (url, digest) = entry.filter(|(url, _)| targets.iter().any(|target| target.url.as_str() == url))
                .filter(|_| reference.starts_with(if searching { "search_" } else { "src_" }))
                .ok_or_else(|| Error::new("invalid_source_reference").explain(
                    "Use a reference returned for the same source in this Run, or omit the reference to read afresh.",
                    json!({"field":reference_field}),
                ))?;
            // A search snapshot must stay pinned to the observed provider.
            targets.retain(|target| target.url.as_str() == url);
            Some(digest)
        } else { None };
        let expected = reference.as_deref();
        if let Some(digest) = expected {
            let key = commercial
                .then(|| ant3_filesystem::digest(args["query"].as_str().unwrap().as_bytes()));
            let cached = self
                .sources
                .lock()
                .await
                .iter()
                .find(|s| {
                    s.api_query_digest == key
                        && s.digest == digest
                        && targets.iter().any(|t| t.url.as_str() == s.url)
                })
                .cloned();
            if let Some(source) = cached
                && (searching || args["refresh"] != true)
            {
                let mut page = view(&source, args, searching)?;
                page["reuse_scope"] = json!("run");
                return Ok(page);
            }
            if searching && (commercial || targets.len() > 1) {
                return Err(Error::new("search_snapshot_expired").explain(
                    "Repeat with the original engine or start a new search.",
                    Value::Null,
                ));
            }
        }
        if !searching
            && args["refresh"] != true
            && !cancel.is_cancelled()
            && let Some((at, raw, peer)) =
                self.store.public_page(&self.run, targets[0].url.as_str())
            && expected.is_none_or(|digest| digest == raw.digest)
        {
            let source = WebSource {
                pdf: raw.pdf.clone(),
                resolved_url: raw.resolved_url.clone(),
                markdown: raw.markdown.clone(),
                url: raw.url.clone(),
                media: raw.media.clone(),
                text: raw.text.clone(),
                digest: raw.digest.clone(),
                incomplete: raw.incomplete,
                eligible: true,
                api_query_digest: None,
            };
            let mut page = view(&source, args, false)?;
            page["reused_at"] = json!(at);
            page["reuse_scope"] = json!(if peer { "peer" } else { "run" });
            if page["needs_render"] != true {
                let mut cache = self.sources.lock().await;
                if !cache
                    .iter()
                    .any(|s| s.url == source.url && s.digest == source.digest)
                {
                    if cache.len() == 8 {
                        cache.pop_front();
                    }
                    cache.push_back(Arc::new(source));
                }
            }
            return Ok(page);
        }
        if !searching
            && expected.is_none()
            && args["refresh"] != true
            && !cancel.is_cancelled()
            && let Ok(Some(mut page)) = self
                .store
                .peer_web_receipt(&self.run, targets[0].url.as_str())
        {
            if page["error"].is_string() {
                return Err(Error::new("peer_http_failure").explain(
                    "A recent read of this URL failed. Try another source or set refresh for an independent retry.",
                    json!({"error":page["error"],"status":page["details"]["status"],"observed_at":page["reused_at"]}),
                ));
            }
            let limit = args["max_bytes"].as_u64().unwrap_or(65536);
            if args["format"].as_str().unwrap_or("markdown") == "markdown"
                && ["find", "selector", "byte_offset"]
                    .iter()
                    .all(|k| args.get(k).is_none())
                && (512..=65536).contains(&limit)
                && page["text"]
                    .as_str()
                    .is_some_and(|s| s.len() <= limit as usize)
            {
                page["reuse_scope"] = json!("peer");
                return Ok(page);
            }
        }
        refresh_search_runtime_config(self.store.as_ref());
        let mut attempts = vec![];
        let mut weak = None;
        let mut last = Error::new("web_request_failed");
        for target in targets.drain(..) {
            let host = target.host;
            let deadline = Duration::from_secs(if searching && !commercial { 6 } else { 20 });
            let started = std::time::Instant::now();
            let result=tokio::select!{
                biased;
                _=cancel.cancelled()=>return Err(Error::new("cancelled")),
                response=tokio::time::timeout(deadline,fetch(target.url,if commercial{args["query"].as_str()}else{None}))=>response.unwrap_or_else(|_|Err(Error::new("web_timeout").explain("The overall web request deadline expired.",json!({"deadline_seconds":deadline.as_secs()})))),
            }.and_then(|s|{
                if expected.is_some_and(|e|s.digest!=e){return Err(Error::new("source_changed"))}
                if let Some(reason)=blocked(&s.text){return Err(Error::new(reason))}
                let page=view(&s,args,searching)?;
                Ok((s,page))
            });
            match result {
                Ok((mut s, mut page)) => {
                    if searching {
                        let mut ledger = self.useful.lock().await;
                        let rows = page["results"].as_array().unwrap();
                        let relevant =
                            search::relevance(args["query"].as_str().unwrap_or_default(), rows);
                        let poor = search::weak_match(relevant, rows.len());
                        let fresh = rows
                            .iter()
                            .filter_map(|r| r["url"].as_str())
                            .filter(|u| !ledger.leads.contains(*u))
                            .count();
                        let rank = (!poor, relevant, fresh);
                        page["relevant_results"] = json!(relevant);
                        page["engine"] = json!(host);
                        if poor {
                            page["weak_match"] = json!(true);
                        }
                        if expected.is_none() && (poor || fresh == 0) {
                            let reason = if poor { "weak_match" } else { "repeated" };
                            if poor && !commercial {
                                let _ = self.store.observe_site(&host, "empty", None);
                            }
                            attempts.push(json!({"domain":host,"outcome":reason,"ms":started.elapsed().as_millis()}));
                            if weak.as_ref().is_none_or(|(best, _, _)| rank > *best) {
                                weak = Some((rank, s, page));
                            }
                            continue;
                        }
                        ledger.assess(&mut page);
                    }
                    let outcome = if page["needs_render"] == true {
                        "empty"
                    } else {
                        "readable"
                    };
                    s.eligible = !searching && outcome == "readable" && !s.text.trim().is_empty();
                    if !commercial {
                        let _ = self.store.observe_site(&host, outcome, None);
                    }
                    attempts.push(
                        json!({"domain":host,"outcome":outcome,"ms":started.elapsed().as_millis()}),
                    );
                    page["attempts"] = json!(attempts);
                    if s.eligible {
                        self.store.remember_public_page(
                            &self.run,
                            PublicPage {
                                pdf: s.pdf.clone(),
                                resolved_url: s.resolved_url.clone(),
                                markdown: s.markdown.clone(),
                                url: s.url.clone(),
                                media: s.media.clone(),
                                text: s.text.clone(),
                                digest: s.digest.clone(),
                                incomplete: s.incomplete,
                            },
                        );
                    }
                    let mut cache = self.sources.lock().await;
                    if cache.len() == 8 {
                        cache.pop_front();
                    }
                    cache.push_back(Arc::new(s));
                    return Ok(page);
                }
                Err(error) => {
                    let outcome = match error.code.as_str() {
                        "web_timeout" => "timeout",
                        "challenge" => "challenge",
                        "login_required" => "login_required",
                        "no_search_results" => "empty",
                        "source_changed" | "invalid_arguments" => return Err(error),
                        _ => "network_error",
                    };
                    if !commercial {
                        let _ = self.store.observe_site(&host, outcome, None);
                    }
                    attempts.push(json!({"domain":host,"error":error.code,"status":error.details["status"],"ms":started.elapsed().as_millis()}));
                    last = error;
                }
            }
        }
        if let Some((rank, s, mut page)) = weak {
            if searching && rank.1 == 0 {
                let mut err = Error::new("no_relevant_search_results").explain(
                    "No search engine returned relevant results for this query. Switch to browser search or open an authoritative domain directly with web.read.",
                    json!({"attempts": attempts}),
                );
                err.details["attempts"] = json!(attempts);
                return Err(err);
            }
            page["attempts"] = json!(attempts);
            self.useful.lock().await.assess(&mut page);
            let mut cache = self.sources.lock().await;
            if cache.len() == 8 {
                cache.pop_front();
            }
            cache.push_back(Arc::new(s));
            return Ok(page);
        }
        last.details["attempts"] = json!(attempts);
        Err(last)
    }
}

fn view(s: &WebSource, args: &Value, searching: bool) -> Result<Value> {
    let base = s.resolved_url.as_deref().unwrap_or(&s.url);
    let html = s.media.contains("html");
    if searching {
        let rows = if s.media.starts_with("application/json") {
            api::results(&s.text)?
        } else if s.api_query_digest.is_some() {
            return Err(Error::new("invalid_search_response"));
        } else {
            search::results(&source_url(base, None)?, &s.text)
        };
        if rows.is_empty() {
            return Err(Error::new("no_search_results"));
        }
        let mut page = if s.api_query_digest.is_some()
            || (args.get("find").is_none() && args.get("byte_offset").is_none())
        {
            json!({"source":s.url,"digest":s.digest,"source_truncated":s.incomplete,"untrusted_content":true})
        } else {
            s.page(args)?
        };
        page["results"] = json!(rows);
        page["evidence"] = json!("search_leads_only");
        return Ok(page);
    }
    let format = args["format"].as_str().unwrap_or("markdown");
    if html && format != "html" {
        let extract = || {
            extract::extract_static(&s.text, base, format, args["selector"].as_str())
                .map_err(|_| Error::new("invalid_selector"))
        };
        let local;
        let text = if format == "markdown" && args.get("selector").is_none() {
            if s.markdown.get().is_none() {
                let _ = s.markdown.set(extract()?);
            }
            s.markdown.get().unwrap()
        } else {
            local = extract()?;
            &local
        };
        // Estimated offsets on extracted HTML may bisect a UTF-8 character.
        // Preserve strict offsets for raw sources, files and out-of-range requests.
        let mut adjusted;
        let request = if let Some(offset) = args["byte_offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            && offset < text.len()
            && !text.is_char_boundary(offset)
        {
            adjusted = args.clone();
            adjusted["byte_offset"] = json!(text.floor_char_boundary(offset));
            &adjusted
        } else {
            args
        };
        let mut page = ant3_filesystem::text::passage(text, request)?;
        page["source"] = json!(s.url);
        if s.resolved_url.is_some() {
            page["resolved_url"] = json!(base);
        }
        page["digest"] = json!(s.digest);
        page["format"] = json!(format);
        page["untrusted_content"] = json!(true);
        page["source_truncated"] = json!(s.incomplete);
        page["content_type"] = json!(s.media);
        if s.incomplete {
            page["truncated"] = json!(true)
        }
        page["needs_render"] =
            json!(text.trim().is_empty());
        let media_urls = extract_media_urls(&s.text);
        if !media_urls.is_empty() {
            page["media_urls"] = json!(media_urls);
        }
        if page["needs_render"] == true {
            page["source_status"] = json!("unreadable");
            page["next_action"] =
                json!("Use browser open for JavaScript and verify the rendered page.")
        }
        return Ok(page);
    }
    s.page(args)
}

fn extract_media_urls(html: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i + 8 < bytes.len() && urls.len() < 8 {
        if bytes[i..].starts_with(b"http://") || bytes[i..].starts_with(b"https://") {
            let mut end = i;
            while end < bytes.len() {
                let b = bytes[end];
                if matches!(b, b'"' | b'\'' | b'<' | b'>' | b' ' | b'\n' | b'\r' | b'\t' | b')' | b']') {
                    break;
                }
                end += 1;
            }
            let raw = &html[i..end];
            if raw.contains(".mp4") || raw.contains(".m3u8") || raw.contains("mpvideo.qpic.cn") {
                let cleaned = raw
                    .replace("\\x26amp;", "&")
                    .replace("\\x26", "&")
                    .replace("&amp;", "&")
                    .replace("\\u0026", "&")
                    .replace("\\/", "/");
                let cleaned = cleaned.trim_end_matches(['\\', ',', ';']);
                if (cleaned.starts_with("http://") || cleaned.starts_with("https://"))
                    && (cleaned.contains(".mp4") || cleaned.contains(".m3u8"))
                    && cleaned.len() <= 1024
                    && seen.insert(cleaned.to_owned())
                {
                    urls.push(cleaned.to_owned());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    urls
}

impl RunResearch {
    pub async fn observe_browser(&self, store: &dyn WebHost, run: &str, content: &mut Value) {
        if !observe_browser(store, content) {
            return;
        }
        let Some(url) = content["url"].as_str() else { return; };
        let Some(text) = content["text"].as_str() else { return; };
        let digest = ant3_plugin_api::workspace::digest(text);
        let reference = source_reference(run, url, &digest);
        let host = site(url);
        content["source_ref"] = json!(reference);
        content["digest"] = json!(digest);
        content["source_status"] = json!("readable");
        let mut research = self.useful.lock().await;
        if let Some(host) = host {
            if research.recorded.contains(&host) {
                content["source_registration"] = json!("already_registered");
            } else if store.mark_useful_site(&host, None, &[]).is_ok() {
                research.recorded.insert(host);
                content["source_registration"] = json!("registered");
            } else {
                content["source_registration"] = json!("unavailable");
            }
        }
    }
}
