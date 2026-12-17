use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use obscura_dom::parse_html;
use reqwest::Url;
use std::collections::HashSet;

#[derive(Debug)]
pub(super) struct Endpoint {
    pub host: String,
    pub url: Url,
}

pub(super) fn endpoints(
    store: &Store,
    args: &Value,
    custom: Option<String>,
) -> Result<Vec<Endpoint>> {
    let query = args["query"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096)
        .ok_or_else(|| Error::new("invalid_query"))?;
    let pinned = args
        .get("engine")
        .map(|v| v.as_str().ok_or_else(|| Error::new("invalid_engine")))
        .transpose()?;
    if pinned.is_some_and(api::is_engine) {
        let url = api::endpoint(store)?;
        return Ok(vec![Endpoint {
            host: url.domain().unwrap().to_owned(),
            url,
        }]);
    }
    if let Some(raw) = custom {
        let url = source_url(&raw, Some(query))?;
        let host = url
            .domain()
            .ok_or_else(|| Error::new("invalid_search_endpoint"))?
            .to_owned();
        if pinned.is_some_and(|p| !same_host(p, &host)) {
            return Err(Error::new("search_endpoint_pinned"));
        }
        return Ok(vec![Endpoint { host, url }]);
    }
    let encoded = Url::parse_with_params("https://example.org/", [("q", query)]).unwrap();
    let encoded = &encoded.query().unwrap()[2..];
    if let Some(pinned) = pinned {
        let list = store
            .information_sources(&json!({"query":host_key(pinned),"limit":50}))
            .map_err(core_error)?;
        let Some(entry) = list["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| {
                entry["domain"]
                    .as_str()
                    .is_some_and(|domain| same_host(domain, pinned))
            })
        else {
            return Err(Error::new("unknown_search_engine").explain(
                "Choose a domain from information_sources, omit engine for general web search, or use engine \"deepseek\" for DeepSeek Search.",
                Value::Null,
            ));
        };
        let Some(endpoint) = template_endpoint(entry, encoded) else {
            return Err(Error::new("unknown_search_engine").explain(
                "That information source has no usable search_template. Open its site directly or use browser instead.",
                Value::Null,
            ));
        };
        return Ok(vec![endpoint]);
    }
    let list = store
        .information_sources(&json!({"kind":"search","limit":50}))
        .map_err(core_error)?;
    let mut out = vec![];
    for entry in list["sources"].as_array().into_iter().flatten() {
        let Some(host) = entry["domain"].as_str() else {
            continue;
        };
        if entry["origin"] != "builtin"
            || !matches!(
                host,
                "cn.bing.com"
                    | "google.com"
                    | "duckduckgo.com"
                    | "baidu.com"
                    | "search.brave.com"
                    | "bing.com"
                    | "sogou.com"
                    | "so.com"
                    | "search.yahoo.com"
            )
        {
            continue;
        }
        let Some(endpoint) = template_endpoint(entry, encoded) else {
            continue;
        };
        out.push(endpoint);
        if out.len() == 3 {
            break;
        }
    }
    if out.is_empty() {
        return Err(Error::new("unknown_search_engine"));
    }
    Ok(out)
}

fn host_key(value: &str) -> String {
    let host = value.trim().trim_end_matches('.').to_ascii_lowercase();
    host.strip_prefix("www.").unwrap_or(&host).to_owned()
}

fn same_host(a: &str, b: &str) -> bool {
    host_key(a) == host_key(b)
}

fn template_endpoint(entry: &Value, encoded: &str) -> Option<Endpoint> {
    let host = entry["domain"].as_str()?;
    let template = entry["search_template"].as_str()?;
    let url = source_url(&template.replace("{query}", encoded), None).ok()?;
    let key = host_key(host);
    let allowed = url.domain().is_some_and(|domain| {
        let domain = domain.trim_end_matches('.').to_ascii_lowercase();
        domain == key || domain.ends_with(&format!(".{key}"))
    });
    allowed.then(|| Endpoint {
        host: host.to_owned(),
        url,
    })
}

fn link(base: &Url, href: &str) -> Option<Url> {
    let mut url = base.join(href).ok()?;
    if url.domain() == base.domain() {
        let param = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_string())
        };
        let raw = match url.path() {
            "/url" => param("q").or_else(|| param("url"))?,
            "/l/" => param("uddg")?,
            "/ck/a" => String::from_utf8(
                URL_SAFE_NO_PAD
                    .decode(param("u")?.strip_prefix("a1")?)
                    .ok()?,
            )
            .ok()?,
            _ => return None,
        };
        url = Url::parse(&raw).ok()?;
    }
    url.set_fragment(None);
    if url.domain() == base.domain() || url.as_str().len() > 2048 {
        return None;
    }
    source_url(url.as_str(), None).ok()
}

fn clean(s: &str, limit: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

// A weak match is a reason to try another approved engine. Keep the original
// leads available for translations, aliases and other non-literal matches.
pub(super) fn relevance(query: &str, rows: &[Value]) -> usize {
    let query = query.to_lowercase();
    let words: Vec<_> = query
        .split_whitespace()
        .filter(|word| !word.contains(':') && !word.starts_with('-'))
        .flat_map(|word| word.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| word.chars().count() >= if word.is_ascii() { 3 } else { 2 })
        .collect();
    let domains = query
        .split_whitespace()
        .filter_map(|w| w.strip_prefix("site:"))
        .filter(|d| !d.is_empty())
        .collect::<Vec<_>>();
    rows.iter()
        .filter(|row| {
            if !domains.is_empty()
                && !row["url"]
                    .as_str()
                    .and_then(|u| Url::parse(u).ok())
                    .is_some_and(|url| {
                        url.domain().is_some_and(|host| {
                            domains
                                .iter()
                                .any(|d| host == *d || host.ends_with(&format!(".{d}")))
                        })
                    })
            {
                return false;
            }
            if words.is_empty() {
                return true;
            }
            let text = format!(
                "{} {}",
                row["title"].as_str().unwrap_or_default(),
                row["snippet"].as_str().unwrap_or_default()
            )
            .to_lowercase();
            let matches = words.iter().filter(|word| text.contains(**word)).count();
            matches >= words.len().min(2)
                || (rows.len() == 1 && words.len() == 2 && text.contains(words[0]))
        })
        .count()
}

pub(super) fn weak_match(relevant: usize, total: usize) -> bool {
    relevant == 0 || relevant * 3 < total
}

pub(super) fn results(base: &Url, html: &str) -> Vec<Value> {
    let dom = parse_html(html);
    let mut seen = HashSet::new();
    let mut rows = vec![];
    let selector =
        "li.b_algo, .result, .result-op, .c-container, .snippet, .g, .vrwrap, .res-list, .algo";
    let mut groups = dom.query_selector_all(selector).unwrap_or_default();
    if groups.is_empty() {
        groups = dom.query_selector_all("h2,h3").unwrap_or_default()
    }
    for group in groups.into_iter().take(60) {
        let first = |s: &str| dom.query_selector_all_from(group, s).ok()?.first().copied();
        let Some(a) = first("h2 a[href],h3 a[href],a.result__a,a:has(h3),a.heading")
            .or_else(|| first("a[href]"))
            .or_else(|| dom.get_node(group)?.parent)
        else {
            continue;
        };
        let Some(node) = dom.get_node(a) else {
            continue;
        };
        let Some(url) = node.get_attribute("href").and_then(|href| link(base, href)) else {
            continue;
        };
        let title = clean(&dom.text_content(a), 240);
        if title.is_empty() || !seen.insert(url.to_string()) {
            continue;
        }
        let snippet = first("p,.result__snippet,.c-abstract,.description,.VwiC3b,.compText")
            .map(|id| clean(&dom.text_content(id), 500));
        rows.push(
            json!({"title":title,"url":url.as_str(),"snippet":snippet,"domain":url.domain()}),
        );
        if rows.len() == 12 {
            break;
        }
    }
    rows
}
