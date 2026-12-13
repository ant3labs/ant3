//! Provider-specific request and response conventions belong here, never in the model prompt.
use super::*;
use reqwest::{Client, RequestBuilder, Url};
pub(crate) fn endpoint() -> Result<Url> {
    let raw = std::env::var("ANT3_SEARCH_API_URL")
        .map_err(|_| Error::new("search_api_not_configured"))?;
    let url = source_url(&raw, None)?;
    if url.query().is_some() || url.domain().is_none() {
        return Err(Error::new("invalid_search_endpoint"));
    }
    Ok(url)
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
    Ok(client
        .post(url)
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .body(json!({"query":query}).to_string()))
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
        let snippet=["snippet","description","content"].iter().find_map(|key|r[key].as_str());
        Some(json!({"title":title.chars().take(240).collect::<String>(),"url":url.as_str(),"domain":url.domain(),
          "snippet":snippet.map(|s|s.chars().take(500).collect::<String>())}))
    }).take(12).collect())
}
