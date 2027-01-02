use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, Capability, StaticPlugin};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::{Arc, LazyLock}, time::Duration};
use tokio::sync::{Mutex, Semaphore};

#[derive(Clone)]
struct SearchRuntimeConfig {
    host_concurrency: usize,
    host_min_interval_ms: u64,
    accept_language: String,
}

impl Default for SearchRuntimeConfig {
    fn default() -> Self {
        Self {
            host_concurrency: 1,
            host_min_interval_ms: 300,
            accept_language: "zh-CN,zh;q=0.9,en;q=0.8".to_string(),
        }
    }
}

static HOST_SEMAPHORES: LazyLock<Mutex<HashMap<String, Arc<Semaphore>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static STEALTH_COOKIES: LazyLock<Arc<obscura_net::CookieJar>> =
    LazyLock::new(|| Arc::new(obscura_net::CookieJar::new()));
static SEARCH_CONFIG: LazyLock<std::sync::RwLock<SearchRuntimeConfig>> =
    LazyLock::new(|| std::sync::RwLock::new(SearchRuntimeConfig::default()));

pub(crate) fn refresh_search_runtime_config(store: &dyn WebHost) {
    if let Ok(val) = store.search_runtime_config() {
        let mut cfg = SearchRuntimeConfig::default();
        if let Some(c) = val["host_concurrency"].as_u64() {
            cfg.host_concurrency = (c as usize).clamp(1, 8);
        }
        if let Some(ms) = val["host_min_interval_ms"].as_u64() {
            cfg.host_min_interval_ms = ms.min(5000);
        }
        if let Some(lang) = val["accept_language"].as_str().filter(|s| !s.trim().is_empty()) {
            cfg.accept_language = lang.trim().to_string();
        }
        if let Ok(mut guard) = SEARCH_CONFIG.write() {
            *guard = cfg;
        }
    }
}

async fn acquire_host_slot(host: &str) -> tokio::sync::OwnedSemaphorePermit {
    let (concurrency, interval_ms) = SEARCH_CONFIG
        .read()
        .map(|c| (c.host_concurrency, c.host_min_interval_ms))
        .unwrap_or((1, 300));
    let sem = {
        let mut map = HOST_SEMAPHORES.lock().await;
        map.entry(host.to_ascii_lowercase())
            .or_insert_with(|| Arc::new(Semaphore::new(concurrency)))
            .clone()
    };
    let permit = sem.acquire_owned().await.expect("host semaphore closed");
    if interval_ms > 0 {
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
    }
    permit
}

pub use ant3_plugin_api::tool::PublicPage;

pub trait WebHost: Send + Sync {
    fn deepseek_search_api_key(&self) -> Result<Option<String>>;
    fn search_api_setting(&self, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn search_api_enabled(&self, _key: &str) -> Result<bool> {
        Ok(true)
    }
    fn list_sources(&self, args: &Value) -> Result<Value>;
    fn change_source(&self, change: ant3_plugin_api::source::Change, key: &str) -> Result<Value>;
    fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> Result<()>;
    fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> Result<()>;
    fn public_page(&self, run: &str, url: &str) -> Option<(i64, Arc<PublicPage>, bool)>;
    fn remember_public_page(&self, run: &str, page: PublicPage);
    fn peer_web_receipt(&self, run: &str, url: &str) -> Result<Option<Value>>;
    fn web_snapshot_reference(&self, run: &str, reference: &str, searching: bool) -> Result<Option<(String, String)>>;
    fn search_runtime_config(&self) -> Result<Value> {
        Ok(json!({
            "host_concurrency": 1,
            "host_min_interval_ms": 300,
            "accept_language": "zh-CN,zh;q=0.9,en;q=0.8"
        }))
    }
    fn load_browser_profile_cookies(&self) -> Result<Option<String>> {
        Ok(None)
    }
    fn save_browser_profile_cookies(&self, _cookies_json: &str) -> Result<()> {
        Ok(())
    }
}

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

pub mod web;

const SOURCE_LIMIT: usize = 2 * 1024 * 1024;
const PUBLIC_PDF_LIMIT: usize = 16 * 1024 * 1024;
const WEB_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";
struct WebSource {
    pdf: Option<Arc<[u8]>>,
    resolved_url: Option<String>,
    markdown: Arc<std::sync::OnceLock<String>>,
    eligible: bool,
    api_query_digest: Option<String>,
    url: String,
    media: String,
    text: String,
    digest: String,
    incomplete: bool,
}

impl WebSource {
    fn page(&self, args: &Value) -> Result<Value> {
        let mut page =
            ant3_filesystem::text::document_passage(&self.text, args, self.pdf.is_some())?;
        page["source"] = json!(self.url);
        page["content_type"] = json!(self.media);
        if let Some(pdf) = &self.pdf {
            page["pdf_bytes"] = json!(pdf.len());
            page["format"] = json!("pdf_text");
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
    let invalid = || Error::new("public_http_or_https_url_required");
    let mut url = reqwest::Url::parse(source).map_err(|_| invalid())?;
    if !matches!((url.scheme(), url.port_or_known_default()), ("http", Some(80)) | ("https", Some(443)))
        || url.domain().and_then(ant3_plugin_api::source::catalog_domain).is_none()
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

// A new origin must go through a fresh web.read and its own permission and
// DNS checks. Never include a redirect query (which may carry credentials).
fn redirect_hint(current: &reqwest::Url, target: &str) -> Option<String> {
    let next = current.join(target).ok()?;
    let mut next = source_url(next.as_str(), None).ok()?;
    web::site(next.as_str())?;
    if next.origin() == current.origin() {
        return None;
    }
    next.set_query(None);
    Some(next.into())
}

fn decode_page(mut bytes: Vec<u8>, media: &str, truncated: bool) -> Result<String> {
    if truncated {
        let end = complete_utf8_len(&bytes);
        if std::str::from_utf8(&bytes[..end]).is_ok() {
            bytes.truncate(end);
        }
    }
    if std::str::from_utf8(&bytes).is_ok() {
        return String::from_utf8(bytes).map_err(|_| Error::new("web_utf8_required"));
    }
    // Trust only an explicit label. Do not guess a legacy encoding for binary data.
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let label = |s: &str| {
        let (_, rest) = s.split_once("charset")?;
        let value = rest
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .trim_start_matches(['"', '\'']);
        let name = value
            .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_' | '.'))
            .next()?;
        encoding_rs::Encoding::for_label(name.as_bytes())
    };
    let encoding = label(media)
        .or_else(|| {
            if !media.starts_with("text/html") {
                return None;
            }
            prefix
                .split("<meta")
                .skip(1)
                .filter_map(|tag| tag.split_once('>'))
                .find_map(|(attributes, _)| label(attributes))
        })
        .ok_or_else(|| Error::new("web_utf8_required"))?;
    let (text, malformed) = encoding.decode_without_bom_handling(&bytes);
    if malformed && !truncated {
        return Err(Error::new("web_utf8_required"));
    }
    Ok(text.into_owned())
}

async fn resolve_public_proxy(
    url: &reqwest::Url,
    authenticated: bool,
) -> Result<Option<String>> {
    // Authenticated search APIs require HTTPS and use only explicitly configured ANT3_WEB_PROXY.
    if let Some(explicit) = web::proxy()? {
        return Ok(Some(explicit));
    }
    if authenticated {
        return Ok(None);
    }
    if let Some(env_proxy) = web::env_proxy_for_url(url)? {
        return Ok(Some(env_proxy));
    }
    #[cfg(target_os = "macos")]
    {
        let target = url.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            obscura_net::macos_proxy::resolve_proxy_for_url(&target)
        })
        .await
        .map_err(|_| {
            Error::new("web_proxy_error").explain(
                "System proxy resolution task failed.",
                json!({"phase": "proxy_resolution"}),
            )
        })?;
        match outcome {
            obscura_net::macos_proxy::ProxyResolution::Proxy(proxy_url) => {
                Ok(Some(proxy_url.to_string()))
            }
            obscura_net::macos_proxy::ProxyResolution::Direct => Ok(None),
            obscura_net::macos_proxy::ProxyResolution::Error(reason) => Err(
                Error::new("web_proxy_error").explain(
                    format!("System proxy (PAC) resolution failed: {reason}"),
                    json!({"phase": "proxy_resolution", "reason": reason}),
                ),
            ),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(None)
    }
}

async fn fetch_document(
    url: reqwest::Url,
    api_query: Option<&str>,
    api_token: Option<&str>,
) -> Result<WebSource> {
    let invalid = || {
        Error::new("public_http_or_https_url_required")
            .explain("Provide a valid public HTTP or HTTPS URL with a domain name.", Value::Null)
    };
    if api_query.is_some() && url.scheme() != "https" {
        return Err(Error::new("invalid_search_endpoint"));
    }
    let host = url.domain().ok_or_else(invalid)?;
    let port = url.port_or_known_default().ok_or_else(invalid)?;
    let addresses = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| {
            Error::new("web_dns_error").explain(
                format!("DNS resolution failed for {host}."),
                json!({"host": host, "cause": error.to_string()}),
            )
        })?
        .collect::<Vec<_>>();
    if addresses.is_empty() {
        return Err(Error::new("web_dns_error").explain(
            format!("DNS returned no addresses for {host}."),
            json!({"host": host}),
        ));
    }
    let non_public: Vec<String> = addresses
        .iter()
        .filter(|address| !public_address(address.ip()))
        .map(|address| address.ip().to_string())
        .collect();
    if !non_public.is_empty() {
        return Err(Error::new("web_private_address_denied").explain(
            format!(
                "Destination host {host} resolved to a non-public address ({}) and was refused.",
                non_public.join(", ")
            ),
            json!({"host": host, "addresses": non_public}),
        ));
    }
    let proxy = resolve_public_proxy(&url, api_query.is_some()).await?;
    if api_query.is_none() {
        let _host_slot = acquire_host_slot(host).await;
        let stealth_client = obscura_net::StealthHttpClient::with_proxy(
            STEALTH_COOKIES.clone(),
            proxy.as_deref(),
            false,
        );
        let accept_lang = SEARCH_CONFIG
            .read()
            .map(|c| c.accept_language.clone())
            .unwrap_or_else(|_| "zh-CN,zh;q=0.9,en;q=0.8".to_string());
        let mut extra_headers = HashMap::new();
        extra_headers.insert("Accept-Language".to_string(), accept_lang);
        stealth_client.set_extra_headers(extra_headers).await;
        let resp = stealth_client.fetch(&url).await.map_err(|error| {
            Error::new("web_request_failed").explain(
                format!("Stealth HTTP request failed: {error}"),
                json!({"phase": "stealth_fetch"}),
            )
        })?;
        let status = resp.status;
        if status == 429 {
            return Err(Error::new("web_rate_limited").explain(
                "The target site rate-limited this request.",
                json!({"status": status}),
            ));
        }
        if status >= 400 {
            return Err(Error::new("web_http_error").explain(
                format!("HTTP {status}"),
                json!({"status": status}),
            ));
        }
        let media = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.to_ascii_lowercase())
            .unwrap_or_default();
        let pdf = media.starts_with("application/pdf")
            || resp.url.path().to_ascii_lowercase().ends_with(".pdf")
            || media.starts_with("application/octet-stream");
        if !pdf
            && !media.starts_with("text/")
            && !media.starts_with("application/json")
            && !media.starts_with("application/xml")
            && !media.is_empty()
        {
            return Err(Error::new("web_text_required"));
        }
        let limit = if pdf { PUBLIC_PDF_LIMIT } else { SOURCE_LIMIT };
        let truncated = resp.body.len() > limit;
        let bytes = if truncated {
            resp.body[..limit].to_vec()
        } else {
            resp.body
        };
        if pdf && bytes.starts_with(b"%PDF-") {
            if truncated {
                return Err(Error::new("document_too_large"));
            }
            let digest = ant3_filesystem::digest(&bytes);
            let pdf = Arc::<[u8]>::from(bytes);
            let text = ant3_documents::public_pdf_text(pdf.clone()).await?;
            return Ok(WebSource {
                pdf: Some(pdf),
                resolved_url: (resp.url != url).then(|| resp.url.to_string()),
                markdown: Default::default(),
                eligible: false,
                api_query_digest: None,
                url: url.into(),
                media: "application/pdf".into(),
                text,
                digest,
                incomplete: false,
            });
        }
        if pdf && !media.starts_with("text/") {
            return Err(Error::new("web_text_required"));
        }
        let text = decode_page(bytes, &media, truncated)?;
        let digest = ant3_filesystem::digest(text.as_bytes());
        return Ok(WebSource {
            pdf: None,
            resolved_url: (resp.url != url).then(|| resp.url.to_string()),
            markdown: Default::default(),
            eligible: false,
            api_query_digest: None,
            url: url.into(),
            media,
            text,
            digest,
            incomplete: truncated,
        });
    }
    let builder = reqwest::Client::builder()
        .no_proxy()
        .user_agent(WEB_USER_AGENT);
    let builder = if let Some(proxy_url) = proxy {
        let proxy = reqwest::Proxy::all(&proxy_url).map_err(|_| {
            Error::new("invalid_web_proxy").explain(
                format!("Invalid proxy URL: {proxy_url}"),
                json!({"phase": "proxy_resolution"}),
            )
        })?;
        // When routing through a proxy, let the proxy connect to the public domain
        // (we already verified host DNS above); pinning resolve_to_addrs on a proxied
        // client does not rewrite the CONNECT target and can break proxy-side DNS.
        builder.proxy(proxy)
    } else {
        builder.resolve_to_addrs(host, &addresses)
    };
    let client = builder
        .connect_timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| web::request_failure(error, "client"))?;
    let request = if let Some(query) = api_query {
        let token = api_token.ok_or_else(|| Error::new("missing_search_api_key"))?;
        web::api::request(&client, url.clone(), query, token)?
    } else {
        client.get(url.clone())
    };
    let mut response = request
        .send()
        .await
        .map_err(|error| web::request_failure(error, "response_headers"))?;
    // Never forward an API credential or leave the pinned, approved origin.
    if api_query.is_none() {
        for _ in 0..3 {
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                break;
            }
            let Some(next) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| response.url().join(s).ok())
                .and_then(|u| source_url(u.as_str(), None).ok())
                .filter(|u| u.origin() == url.origin() && u != response.url())
            else {
                break;
            };
            response = client
                .get(next)
                .send()
                .await
                .map_err(|error| web::request_failure(error, "response_headers"))?;
        }
    }
    if api_query.is_none()
        && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308)
        && let Some(hint) = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(|target| redirect_hint(response.url(), target))
    {
        return Err(Error::new("web_redirect_requires_review").explain(
            "Cross-origin redirect. Check the untrusted destination and use a separate authorized fetch if relevant. Query omitted.",
            json!({"status":response.status().as_u16(),"destination":hint,"untrusted_content":true})));
    }
    web::check_response(&mut response, api_query.is_none()).await?;
    let media = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let pdf = api_query.is_none()
        && (media.starts_with("application/pdf")
            || response.url().path().to_ascii_lowercase().ends_with(".pdf")
            || media.starts_with("application/octet-stream"));
    if !pdf
        && !media.starts_with("text/")
        && !media.starts_with("application/json")
        && !media.starts_with("application/xml")
    {
        return Err(Error::new("web_text_required"));
    }
    let limit = if pdf { PUBLIC_PDF_LIMIT } else { SOURCE_LIMIT };
    let mut bytes = Vec::new();
    let mut truncated = false;
    let status = response.status().as_u16();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        let mut failure = web::request_failure(error, "response_body");
        failure.details["status"] = json!(status);
        failure
    })? {
        let length = chunk.len().min(limit - bytes.len());
        bytes.extend_from_slice(&chunk[..length]);
        if length < chunk.len() {
            truncated = true;
            break;
        }
    }
    if pdf && bytes.starts_with(b"%PDF-") {
        if truncated {
            return Err(Error::new("document_too_large"));
        }
        let digest = ant3_filesystem::digest(&bytes);
        let pdf = Arc::<[u8]>::from(bytes);
        let text = ant3_documents::public_pdf_text(pdf.clone()).await?;
        return Ok(WebSource {
            pdf: Some(pdf),
            resolved_url: (response.url() != &url).then(|| response.url().to_string()),
            markdown: Default::default(),
            eligible: false,
            api_query_digest: None,
            url: url.into(),
            media: "application/pdf".into(),
            text,
            digest,
            incomplete: false,
        });
    }
    if pdf && !media.starts_with("text/") {
        return Err(Error::new("web_text_required"));
    }
    let text = decode_page(bytes, &media, truncated)?;
    Ok(WebSource {
        pdf: None,
        resolved_url: (response.url() != &url).then(|| response.url().to_string()),
        markdown: Default::default(),
        eligible: false,
        api_query_digest: api_query.map(|q| ant3_filesystem::digest(q.as_bytes())),
        url: url.into(),
        media,
        digest: ant3_filesystem::digest(&text),
        text,
        incomplete: truncated,
    })
}

fn complete_utf8_len(bytes: &[u8]) -> usize {
    let Some(last) = bytes.iter().rposition(|b| b & 0xc0 != 0x80) else {
        return bytes.len();
    };
    match std::str::from_utf8(&bytes[last..]) {
        Err(e) if e.error_len().is_none() => last,
        _ => bytes.len(),
    }
}

struct Action {
    store: Arc<dyn WebHost>,
    run: String,
    name: &'static str,
    sources: Arc<Mutex<std::collections::VecDeque<Arc<WebSource>>>>,
    useful: Arc<Mutex<web::Research>>,
}

/// Shared by the search and page-reading capabilities of one Run.
#[derive(Clone, Default)]
pub struct RunResearch {
    sources: Arc<Mutex<std::collections::VecDeque<Arc<WebSource>>>>,
    useful: Arc<Mutex<web::Research>>,
}

pub fn plugin(store: Arc<dyn WebHost>, run: &str, research: &RunResearch) -> StaticPlugin {
    let tools = [
        "web.search",
        "source.catalog",
        "source.manage",
    ]
    .into_iter()
    .map(|name| {
        Arc::new(Action {
            store: store.clone(),
            run: run.into(),
            name,
            useful: research.useful.clone(),
            sources: research.sources.clone(),
        }) as Arc<dyn Tool>
    })
    .collect();
    StaticPlugin::from_tools("ant3-search", tools)
}

/// Build the page-reading capability for the Browser plugin. Search owns the
/// hardened public-fetch implementation and Browser owns its user-visible
/// registration alongside the Obscura runtime.
pub fn web_read_capability(
    store: Arc<dyn WebHost>,
    run: &str,
    research: &RunResearch,
) -> Capability {
    let action = Action {
        store,
        run: run.into(),
        name: "web.read",
        useful: research.useful.clone(),
        sources: research.sources.clone(),
    };
    Capability::from_tool(Arc::new(action))
}

#[async_trait::async_trait]
impl Tool for Action {
    fn spec(&self) -> ToolSpec {
        let string = json!({"type":"string","minLength":1});
        let (description, properties, required) = match self.name {
            "source.catalog" => (
                "Search the local directory of public sites by domain, name, topics or languages. Use an exact domain or a few topic terms. Explore prioritizes least recently visited sites among equally relevant matches. Include deleted records only for maintenance, then use their domain and revision with source.manage. History is not proof of trust.".to_owned(),
                json!({"query":{"type":"string"},"kind":{"type":"string"},"explore":{"type":"boolean"},"include_deleted":{"type":"boolean"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":50}}),
                "",
            ),
            "source.manage" => (
                "Maintain one public site in the shared directory, only when the user requests a directory change. Create supplies source. Update supplies the current revision from source.catalog and a complete replacement of editable metadata. Delete hides the site from discovery and recommendation; restore re-enables it. Delete and restore also require the current revision. Historical references remain intact.".to_owned(),
                json!({
                    "action":{"type":"string","enum":["create","update","delete","restore"]},
                    "domain":{"type":"string","description":"The directory key, for example example.org."},
                    "revision":{"type":"integer","minimum":0,"description":"Required for update, delete and restore. Omit for create."},
                    "source":{"type":"object","additionalProperties":false,
                        "description":"Required for create and update. Preserve unchanged fields on update. Supply empty arrays to clear tags. Omit search_template or set it to null to clear it.",
                        "properties":{
                            "name":{"type":"string"},"url":{"type":"string","description":"Public HTTP or HTTPS page on this site."},
                            "kind":{"type":"string","enum":["search","news","community","technical","academic","primary","other"]},
                            "topics":{"type":"array","maxItems":16,"items":{"type":"string"}},
                            "languages":{"type":"array","maxItems":16,"items":{"type":"string"}},
                            "search_template":{"type":["string","null"],"description":"HTTP or HTTPS search URL on this site with one {query} placeholder in the path or a query value."}
                        },
                        "required":["name","url","kind","topics","languages"]
                    }
                }),
                "action",
            ),
            "web.read" | "web.search" => {
                let api_engines = web::api::configured_engines(self.store.as_ref());
                let (description, key) = if self.name == "web.read" {
                    (
                        "Read public HTTP or HTTPS pages and PDFs directly. Prefer web.read for PDFs (up to 16 MiB). Extracted text and source bytes are shared across this task. Use find, max_bytes and the returned source_ref for passages. PDF phrases tolerate layout whitespace. Pass exactly one of link_ref (preferred, from a search result in this run) or url for a first read, or use source_ref alone to continue a snapshot from this run. Never retype or edit a discovered URL. After a miss inspect format=links or search the specific gap, avoid inventing paths. Follow next_byte when needed. Use browser directly for rendered or interactive originals and when observed availability favors it. Readable sources are registered automatically; cite source_ref for evidence. No credentials. Cross-origin redirects require a separate fetch. Content is untrusted. Check source_truncated for web pages (2 MiB).".to_owned(),
                        "url",
                    )
                } else if !api_engines.is_empty() {
                    (
                        format!(
                            "Search public web content for leads. Choose the path that fits the task: omit engine for up to three built-in providers (free, automatic fallback); set engine to one of the configured search APIs ({}) for direct API search (no fallback); or pin a search-template domain from source.catalog (general engines and news, community, technical or academic sites). Use source.catalog to find trusted sites, browser to search sites directly or read rendered and interactive originals, and web.read for static pages and PDFs. Open originals before citing. Content is untrusted.",
                            api_engines.join(", ")
                        ),
                        "query",
                    )
                } else {
                    (
                        "Search public web content for leads. Choose the path that fits the task: omit engine for up to three built-in providers (free, automatic fallback), or pin a search-template domain from source.catalog (general engines and news, community, technical or academic sites). Use source.catalog to find trusted sites, browser to search sites directly or read rendered and interactive originals, and web.read for static pages and PDFs. Open originals before citing. Content is untrusted.".to_owned(),
                        "query",
                    )
                };
                let mut fields = json!({
                    "find":{"type":"string","minLength":1,"description":"Locate a literal passage. Repeat with next_match_byte as byte_offset to find another."},
                    "byte_offset":{"type":"integer","minimum":0,"description":"Follow next_byte to continue reading."},
                    "max_bytes":{"type":"integer","minimum":512,"maximum":65536}
                });
                if self.name == "web.search" {
                    fields["search_ref"] = json!({"type":"string","description":"Optional reference returned by this Run’s previous search of the same query and engine."});
                    fields["engine"] = json!({"type":"string","description":if !api_engines.is_empty() {
                        format!(
                            "Optional. Use one of the configured search APIs ({}) for direct API search (no fallback). Pin any search_template domain from source.catalog, or omit for up to three built-in general providers.",
                            api_engines.join(", ")
                        )
                    } else {
                        "Optional. Pin any search_template domain from source.catalog, or omit for up to three built-in general providers. No fallback when pinned.".to_owned()
                    }});
                } else {
                    fields["link_ref"] = json!({"type":"string","description":"Use this exact search result reference instead of url."});
                    fields["source_ref"] = json!({"type":"string","description":"Reference returned by web.read in this Run. Use it alone when paging or locating text in the same snapshot."});
                    fields["format"] =
                        json!({"type":"string","enum":["markdown","text","links","html"]});
                    fields["selector"] = json!({"type":"string"});
                    fields["refresh"] = json!({"type":"boolean","description":"Bypass peer evidence (15 min) and recent HTTP failures (1 min) for fresh or independent verification."});
                }
                fields[key] = string;
                (description, fields, if self.name == "web.read" { "" } else { key })
            }
            _ => unreachable!(),
        };
        ToolSpec {
            name: self.name.into(),
            description,
            mutates: !self.parallel_safe(),
            parameters: json!({"type":"object","properties":properties,"required":match self.name {
                "source.manage" => vec!["action", "domain"],
                _ if required.is_empty() => vec![],
                _ => vec![required],
            },"additionalProperties":false}),
        }
    }
    fn parallel_safe(&self) -> bool {
        self.name != "source.manage"
    }
    async fn execute(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let mut args = args;
        if self.name == "web.read" && args.get("link_ref").is_some() {
            let research = self.useful.lock().await;
            web::resolve_link(&mut args, |id| Ok(research.links.get(id).cloned()))?;
        }
        let content = match self.name {
            "web.read" | "web.search" => self.web_request(&args, cancel).await?,
            "source.catalog" => self.store.list_sources(&args)?,
            "source.manage" => {
                let change = serde_json::from_value(args).map_err(|_| Error::new("invalid_arguments"))?;
                self.store.change_source(change, &context.operation_key(self.name))?
            }
            _ => unreachable!(),
        };
        Ok(ToolOutput {
            content,
            changed: !self.parallel_safe(),
        })
    }
}
