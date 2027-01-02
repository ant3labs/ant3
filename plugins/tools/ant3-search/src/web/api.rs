//! Provider-specific request and response conventions belong here, never in the model prompt.
use super::*;
use reqwest::{Client, RequestBuilder, Url};

const DEEPSEEK_SEARCH_URL: &str = "https://api.deepseek.com/v1/tools/search";
const TAVILY_SEARCH_URL: &str = "https://api.tavily.com/search";
const BRAVE_SEARCH_URL: &str = "https://api.search.brave.com/res/v1/web/search";
const SERPER_SEARCH_URL: &str = "https://google.serper.dev/search";
const EXA_SEARCH_URL: &str = "https://api.exa.ai/search";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    DeepSeek,
    Tavily,
    Brave,
    Serper,
    Exa,
    Custom,
}

impl Provider {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "deepseek" | "deepseek-search" | "deepseek search" => Some(Self::DeepSeek),
            "tavily" | "tavily-search" | "tavily search" => Some(Self::Tavily),
            "brave" | "brave-search" | "brave search" => Some(Self::Brave),
            "serper" | "serper-search" | "serper search" => Some(Self::Serper),
            "exa" | "exa-search" | "exa search" => Some(Self::Exa),
            "custom" | "api" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Engine tokens that select a configured search API provider.
pub(super) fn is_engine(value: &str) -> bool {
    Provider::parse(value).is_some()
}

fn is_host_path(url: &Url, host: &str, path: &str) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port_or_known_default() == Some(443)
        && url.path().trim_end_matches('/') == path
}

fn is_deepseek(url: &Url) -> bool {
    is_host_path(url, "api.deepseek.com", "/v1/tools/search")
}

fn is_tavily(url: &Url) -> bool {
    is_host_path(url, "api.tavily.com", "/search")
}

fn is_brave(url: &Url) -> bool {
    is_host_path(url, "api.search.brave.com", "/res/v1/web/search")
}

fn is_serper(url: &Url) -> bool {
    is_host_path(url, "google.serper.dev", "/search")
}

fn is_exa(url: &Url) -> bool {
    is_host_path(url, "api.exa.ai", "/search")
}

fn validated_endpoint(raw: &str) -> Result<Url> {
    let url = source_url(raw, None)?;
    if url.scheme() != "https" || url.query().is_some() {
        return Err(Error::new("invalid_search_endpoint"));
    }
    Ok(url)
}

fn enabled_key(store: &dyn WebHost, enabled_setting: &str, key_setting: &str) -> Result<Option<String>> {
    if !store.search_api_enabled(enabled_setting)? {
        return Ok(None);
    }
    store.search_api_setting(key_setting)
}

pub(crate) fn configured_engines(store: &dyn WebHost) -> Vec<&'static str> {
    let mut engines = Vec::new();
    if store.search_api_enabled("deepseek_enabled").unwrap_or(true)
        && store.deepseek_search_api_key().ok().flatten().is_some()
    {
        engines.push("deepseek");
    }
    if enabled_key(store, "tavily_enabled", "tavily_api_key")
        .ok()
        .flatten()
        .is_some()
    {
        engines.push("tavily");
    }
    if enabled_key(store, "brave_enabled", "brave_api_key")
        .ok()
        .flatten()
        .is_some()
    {
        engines.push("brave");
    }
    if enabled_key(store, "serper_enabled", "serper_api_key")
        .ok()
        .flatten()
        .is_some()
    {
        engines.push("serper");
    }
    if enabled_key(store, "exa_enabled", "exa_api_key")
        .ok()
        .flatten()
        .is_some()
    {
        engines.push("exa");
    }
    if std::env::var("ANT3_SEARCH_API_URL").is_ok() {
        engines.push("api");
    }
    engines
}

pub(crate) fn endpoint_for(store: &dyn WebHost, engine: Option<&str>) -> Result<Url> {
    let provider = engine.and_then(Provider::parse).unwrap_or(Provider::Custom);
    match provider {
        Provider::DeepSeek => {
            if store.search_api_enabled("deepseek_enabled")?
                && store.deepseek_search_api_key()?.is_some()
            {
                return validated_endpoint(DEEPSEEK_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
        Provider::Tavily => {
            if enabled_key(store, "tavily_enabled", "tavily_api_key")?.is_some() {
                return validated_endpoint(TAVILY_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
        Provider::Brave => {
            if enabled_key(store, "brave_enabled", "brave_api_key")?.is_some() {
                return validated_endpoint(BRAVE_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
        Provider::Serper => {
            if enabled_key(store, "serper_enabled", "serper_api_key")?.is_some() {
                return validated_endpoint(SERPER_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
        Provider::Exa => {
            if enabled_key(store, "exa_enabled", "exa_api_key")?.is_some() {
                return validated_endpoint(EXA_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
        Provider::Custom => {
            if let Ok(raw) = std::env::var("ANT3_SEARCH_API_URL") {
                return validated_endpoint(&raw);
            }
            if store.search_api_enabled("deepseek_enabled")?
                && store.deepseek_search_api_key()?.is_some()
            {
                return validated_endpoint(DEEPSEEK_SEARCH_URL);
            }
            Err(Error::new("search_api_not_configured"))
        }
    }
}

pub(crate) fn endpoint(store: &dyn WebHost) -> Result<Url> {
    resolve_endpoint(store, std::env::var("ANT3_SEARCH_API_URL").ok())
}

pub(super) fn resolve_endpoint(store: &dyn WebHost, configured: Option<String>) -> Result<Url> {
    if let Some(raw) = configured {
        return validated_endpoint(&raw);
    }
    if store.deepseek_search_api_key()?.is_some() {
        return validated_endpoint(DEEPSEEK_SEARCH_URL);
    }
    Err(Error::new("search_api_not_configured"))
}

pub(crate) fn token(store: &dyn WebHost, endpoint: &Url) -> Result<String> {
    resolve_token(store, endpoint, std::env::var("ANT3_SEARCH_API_KEY").ok())
}

pub(super) fn resolve_token(
    store: &dyn WebHost,
    endpoint: &Url,
    configured: Option<String>,
) -> Result<String> {
    if is_deepseek(endpoint)
        && store.search_api_enabled("deepseek_enabled")?
        && let Some(key) = store
            .deepseek_search_api_key()?
            .filter(|key| !key.trim().is_empty())
    {
        return Ok(key);
    }
    if is_tavily(endpoint)
        && let Some(key) = enabled_key(store, "tavily_enabled", "tavily_api_key")?
    {
        return Ok(key);
    }
    if is_brave(endpoint)
        && let Some(key) = enabled_key(store, "brave_enabled", "brave_api_key")?
    {
        return Ok(key);
    }
    if is_serper(endpoint)
        && let Some(key) = enabled_key(store, "serper_enabled", "serper_api_key")?
    {
        return Ok(key);
    }
    if is_exa(endpoint)
        && let Some(key) = enabled_key(store, "exa_enabled", "exa_api_key")?
    {
        return Ok(key);
    }
    if let Some(token) = configured.filter(|token| !token.trim().is_empty()) {
        return Ok(token);
    }
    Err(Error::new("missing_search_api_key"))
}

pub(crate) fn request(
    client: &Client,
    mut url: Url,
    query: &str,
    token: &str,
) -> Result<RequestBuilder> {
    if token.trim().is_empty() {
        return Err(Error::new("missing_search_api_key"));
    }
    if is_brave(&url) {
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("count", "12");
        return Ok(client
            .get(url)
            .header("Accept", "application/json")
            .header("X-Subscription-Token", token));
    }
    if is_serper(&url) {
        let body = json!({"q": query, "num": 12});
        return Ok(client
            .post(url)
            .header("X-API-KEY", token)
            .header("Content-Type", "application/json")
            .body(body.to_string()));
    }
    if is_exa(&url) {
        let body = json!({"query": query, "numResults": 12});
        return Ok(client
            .post(url)
            .header("x-api-key", token)
            .header("Content-Type", "application/json")
            .body(body.to_string()));
    }
    let body = if is_deepseek(&url) {
        json!({"query": query, "count": 12, "need_content": false})
    } else if is_tavily(&url) {
        json!({"query": query, "max_results": 12})
    } else {
        json!({"query": query})
    };
    Ok(client
        .post(url)
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .body(body.to_string()))
}

pub(super) fn results(body: &str) -> Result<Vec<Value>> {
    let data: Value =
        serde_json::from_str(body).map_err(|_| Error::new("invalid_search_response"))?;
    let rows = [
        "/results",
        "/data/results",
        "/webPages/value",
        "/web/results",
        "/organic",
    ]
    .into_iter()
    .find_map(|path| data.pointer(path)?.as_array())
    .ok_or_else(|| Error::new("invalid_search_response"))?;
    let mut seen = std::collections::HashSet::new();
    Ok(rows.iter().filter_map(|r|{
        let raw_url = r["url"].as_str().or_else(|| r["link"].as_str())?;
        let url=source_url(raw_url,None).ok()?;
        let title=r["title"].as_str().or_else(||r["name"].as_str())?.trim();
        if title.is_empty()||!seen.insert(url.to_string())||url.as_str().len()>2048{return None}
        let snippet=["snippet","summary","description","content"].iter().find_map(|key| {
            r.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        });
        Some(json!({"title":title.chars().take(240).collect::<String>(),"url":url.as_str(),"domain":url.domain(),
          "snippet":snippet.map(|s|s.chars().take(500).collect::<String>())}))
    }).take(12).collect())
}
