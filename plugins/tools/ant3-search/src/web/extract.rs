pub(super) fn extract_static(
    html: &str,
    url: &str,
    format: &str,
    selector: Option<&str>,
) -> std::result::Result<String, String> {
    let dom = obscura_dom::parse_html(html);
    if let Some(selector) = selector {
        return Ok(dom
            .query_selector(selector)?
            .map(|id| dom.text_content(id))
            .unwrap_or_default());
    }
    match format {
        "html" => Ok(html.to_string()),
        "links" => Ok(dom
            .query_selector_all("a[href]")?
            .iter()
            .filter_map(|id| dom.get_node(*id))
            .filter_map(|node| {
                node.get_attribute("href")
                    .map(|href| resolve_link(&dom, url, href))
            })
            .collect::<Vec<_>>()
            .join("\n")),
        _ => Ok(readable(&dom, format == "markdown", url)),
    }
}

fn resolve_link(dom: &obscura_dom::DomTree, url: &str, href: &str) -> String {
    let base = reqwest::Url::parse(url).ok();
    let base = dom
        .query_selector("base[href]")
        .ok()
        .flatten()
        .and_then(|id| dom.get_node(id))
        .and_then(|node| base.as_ref()?.join(node.get_attribute("href")?).ok())
        .or(base);
    base.and_then(|base| base.join(href).ok())
        .map(|url| url.to_string())
        .unwrap_or_else(|| href.into())
}

// Iterative traversal keeps deeply nested external HTML off the call stack.
pub(super) fn readable(dom: &obscura_dom::DomTree, markdown: bool, url: &str) -> String {
    readable_view(dom, markdown, url, false)
}

pub(super) fn readable_view(
    dom: &obscura_dom::DomTree,
    markdown: bool,
    url: &str,
    compact: bool,
) -> String {
    use obscura_dom::NodeData;
    // Only fold explicitly identified navigation outside an actual content region.
    // Footer, byline, dates and arbitrary repeated prose remain evidence.
    let main = dom
        .query_selector_all("main,article,[role=main]")
        .unwrap_or_default();
    let has_content = main
        .iter()
        .any(|id| !dom.text_content(*id).trim().is_empty());
    let root = dom
        .query_selector("body")
        .ok()
        .flatten()
        .unwrap_or(dom.document());
    let mut stack = vec![(Some(root), String::new())];
    let mut out = String::new();
    let mut verbatim = Vec::new();
    while let Some((id, suffix)) = stack.pop() {
        let Some(id) = id else {
            out.push_str(&suffix);
            continue;
        };
        let Some(node) = dom.get_node(id) else {
            continue;
        };
        let mut close = String::new();
        match &node.data {
            NodeData::Text { contents } => {
                let mut whitespace = out.ends_with(char::is_whitespace);
                for ch in contents.chars() {
                    if ch.is_whitespace() {
                        if !whitespace {
                            out.push(' ');
                        }
                        whitespace = true;
                    } else {
                        out.push(ch);
                        whitespace = false;
                    }
                }
                continue;
            }
            NodeData::Element { name, .. } => {
                let tag = name.local.as_ref();
                if compact
                    && has_content
                    && (tag == "nav" || node.get_attribute("role") == Some("navigation"))
                {
                    let mut ancestor = node.parent;
                    let mut inside_content = false;
                    while let Some(id) = ancestor {
                        if main.contains(&id) {
                            inside_content = true;
                            break;
                        }
                        ancestor = dom.get_node(id).and_then(|n| n.parent);
                    }
                    if !inside_content {
                        continue;
                    }
                }
                let is_wechat_body = node.get_attribute("id") == Some("js_content");
                if matches!(tag, "script" | "style" | "noscript" | "template" | "head")
                    || node.get_attribute("hidden").is_some()
                    || node.get_attribute("aria-hidden") == Some("true")
                    || (!is_wechat_body
                        && node.get_attribute("style").is_some_and(|style| {
                            let style: String =
                                style.chars().filter(|ch| !ch.is_whitespace()).collect();
                            let style = style.to_ascii_lowercase();
                            style.contains("display:none") || style.contains("visibility:hidden")
                        }))
                {
                    continue;
                }
                if tag == "pre" {
                    let text = dom.text_content(id);
                    if markdown {
                        let run = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                        let fence = "`".repeat(3.max(run + 1));
                        out.push_str(&format!("\n{fence}\n{text}\n{fence}\n\n"));
                    } else {
                        out.push('\n');
                        let start = out.len();
                        out.push_str(&text);
                        verbatim.push(start..out.len());
                        out.push_str("\n\n");
                    }
                    continue;
                }
                match tag {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if markdown => {
                        out.push('\n');
                        out.push_str(&"#".repeat(tag.as_bytes()[1] as usize - b'0' as usize));
                        out.push(' ');
                        close = "\n\n".into();
                    }
                    "a" if markdown => {
                        out.push('[');
                        close = format!(
                            "]({})",
                            resolve_link(dom, url, node.get_attribute("href").unwrap_or(""))
                        );
                    }
                    "img" if markdown => {
                        let alt = node.get_attribute("alt").unwrap_or("");
                        let src = resolve_link(dom, url, node.get_attribute("src").unwrap_or(""));
                        if src.starts_with("http://") || src.starts_with("https://") {
                            out.push_str(&format!("![{alt}]({src})"));
                        } else {
                            out.push_str(alt);
                        }
                    }
                    "code" if markdown => {
                        out.push('`');
                        close = "`".into();
                    }
                    "b" | "strong" if markdown => {
                        out.push_str("**");
                        close = "**".into();
                    }
                    "em" | "i" if markdown => {
                        out.push('*');
                        close = "*".into();
                    }
                    "pre" if markdown => {
                        out.push_str("\n```\n");
                        close = "\n```\n".into();
                    }
                    "li" => {
                        out.push_str(if markdown { "\n- " } else { "\n" });
                        close = "\n".into();
                    }
                    "br" | "hr" => out.push('\n'),
                    "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "tr"
                    | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        out.push('\n');
                        close = "\n".into();
                    }
                    "td" | "th" => close = "\t".into(),
                    _ => {}
                }
            }
            NodeData::Document => {}
            _ => continue,
        }
        stack.push((None, close));
        stack.extend(
            dom.children(id)
                .into_iter()
                .rev()
                .map(|id| (Some(id), String::new())),
        );
    }
    let mut normalized = String::new();
    let mut blank = false;
    let mut fence = 0;
    let mut byte_offset = 0;
    for raw_line in out.split_inclusive('\n') {
        let start = byte_offset;
        byte_offset += raw_line.len();
        let line = raw_line.trim_end_matches('\n');
        if verbatim
            .iter()
            .any(|range| start < range.end && byte_offset > range.start)
        {
            normalized.push_str(line);
            normalized.push('\n');
            blank = false;
            continue;
        }
        let run = line.chars().take_while(|c| *c == '`').count();
        if run >= 3 && (fence == 0 || run >= fence) {
            fence = if fence == 0 { run } else { 0 };
            normalized.push_str(line);
            normalized.push('\n');
            blank = false;
            continue;
        }
        if fence > 0 {
            normalized.push_str(line);
            normalized.push('\n');
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            if !blank && !normalized.is_empty() {
                normalized.push('\n');
            }
            blank = true;
        } else {
            normalized.push_str(line);
            normalized.push('\n');
            blank = false;
        }
    }
    normalized.trim_matches('\n').to_string()
}
