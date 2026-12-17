//! Provider-specific request and response conventions belong here, never in the model prompt.
use super::*;
use reqwest::{Client, RequestBuilder, Url};

const DEEPSEEK_SEARCH_URL: &str = "https://api.deepseek.com/v1/tools/search";

/// Engine tokens that select DeepSeek Search. "deepseek" is canonical; "api"
/// stays accepted for prompts, saved tasks and clients written before the rename.
pub(super) fn is_engine(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "deepseek" | "deepseek-search" | "deepseek search" | "api"
    )
}

fn is_deepseek(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("api.deepseek.com")
        && url.port_or_known_default() == Some(443)
        && url.path().trim_end_matches('/') == "/v1/tools/search"
}

fn validated_endpoint(raw: &str) -> Result<Url> {
    let url = source_url(raw, None)?;
    if url.query().is_some() || url.domain().is_none() {
        return Err(Error::new("invalid_search_endpoint"));
    }
    Ok(url)
}

pub(crate) fn endpoint(store: &Store) -> Result<Url> {
    resolve_endpoint(store, std::env::var("ANT3_SEARCH_API_URL").ok())
}

pub(super) fn resolve_endpoint(store: &Store, configured: Option<String>) -> Result<Url> {
    if let Some(raw) = configured {
        return validated_endpoint(&raw);
    }
    if store
        .deepseek_search_api_key()
        .map_err(super::core_error)?
        .is_some()
    {
        return validated_endpoint(DEEPSEEK_SEARCH_URL);
    }
    Err(Error::new("search_api_not_configured"))
}

pub(crate) fn token(store: &Store, endpoint: &Url) -> Result<String> {
    resolve_token(store, endpoint, std::env::var("ANT3_SEARCH_API_KEY").ok())
}

pub(super) fn resolve_token(
    store: &Store,
    endpoint: &Url,
    configured: Option<String>,
) -> Result<String> {
    if let Some(token) = configured.filter(|token| !token.trim().is_empty()) {
        return Ok(token);
    }
    if is_deepseek(endpoint)
        && let Some(key) = store
            .deepseek_search_api_key()
            .map_err(super::core_error)?
            .filter(|key| !key.trim().is_empty())
    {
        return Ok(key);
    }
    Err(Error::new("missing_search_api_key"))
}

pub(crate) fn request(
    client: &Client,
    url: Url,
    query: &str,
    token: &str,
) -> Result<RequestBuilder> {
    if token.trim().is_empty() {
        return Err(Error::new("missing_search_api_key"));
    }
    let body = if is_deepseek(&url) {
        json!({"query":query,"count":12,"need_content":false})
    } else {
        json!({"query":query})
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
    ]
    .into_iter()
    .find_map(|path| data.pointer(path)?.as_array())
    .ok_or_else(|| Error::new("invalid_search_response"))?;
    let mut seen = std::collections::HashSet::new();
    Ok(rows.iter().filter_map(|r|{
        let url=source_url(r["url"].as_str()?,None).ok()?;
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
