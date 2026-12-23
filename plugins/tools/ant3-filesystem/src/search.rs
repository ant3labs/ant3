use super::*;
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
        let version = digest(text);
        let hash = digest(format!("{key}:{line}:{path}:{version}"));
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

pub(super) fn search(
    host: &dyn FilesystemHost,
    root: PathBuf,
    name: &str,
    args: Value,
    cancel: CancellationToken,
) -> Result<Value> {
    search_page(host, root, name, args, cancel, 10_000, 32 * 1024 * 1024)
}

fn search_page(
    host: &dyn FilesystemHost,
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
    let filtered = !options.extensions.is_empty()
        || options.min_bytes.is_some()
        || options.max_bytes.is_some()
        || options.modified_since.is_some()
        || options.modified_before.is_some();
    if (query.is_empty() && !filtered)
        || (filtered && (name != "file.find" || options.exact_name))
        || options
            .extensions
            .iter()
            .any(|v| v.trim_start_matches('.').is_empty())
        || !(1..=100).contains(&limit)
        || options.context > 3
        || options.max_depth == Some(0)
        || (options.exact_name
            && (name != "file.find" || query.contains('/') || matches!(query, "." | "..")))
        || (name == "file.find" && (options.context != 0 || options.whole_word))
    {
        return Err(Error::new("invalid_arguments"));
    }
    let scope = host.resolve(&root, &options.path)?;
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
        options.whole_word,
        options.extensions,
        options.min_bytes,
        options.max_bytes,
        options.modified_since,
        options.modified_before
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
        if relative == std::path::Path::new(".tmp")
            && entry.depth() > 0
            && entry.file_type().is_dir()
        {
            entries.skip_current_dir();
            continue;
        }
        let exclude = !options.include_generated
            && entry.depth() > 0
            && entry.file_type().is_dir()
            && if options.exact_name {
                host.skip_directory(entry.path())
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
        if line_start > 0 && (name != "file.grep" || !entry.file_type().is_file()) {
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
        if name == "file.find" {
            if named || (!options.exact_name && path.contains(query)) {
                if filtered {
                    if !options.extensions.is_empty()
                        && !entry
                            .path()
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|ext| {
                                options
                                    .extensions
                                    .iter()
                                    .any(|v| ext.eq_ignore_ascii_case(v.trim_start_matches('.')))
                            })
                    {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else {
                        skipped += 1;
                        continue;
                    };
                    let modified = meta.modified().ok().and_then(|time| host.timestamp(time));
                    if options.min_bytes.is_some_and(|n| meta.len() < n)
                        || options.max_bytes.is_some_and(|n| meta.len() > n)
                        || options
                            .modified_since
                            .is_some_and(|t| modified.is_none_or(|v| v < t))
                        || options
                            .modified_before
                            .is_some_and(|t| modified.is_none_or(|v| v >= t))
                    {
                        continue;
                    }
                    if results.len() == limit {
                        next = Some(Position::encode(relative, 0, &key, ""));
                        break;
                    }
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
            let Ok(text) = host.read_file(entry.path()) else {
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

pub(super) fn spec(name: &str) -> ToolSpec {
    let string = json!({"type":"string","minLength":1});
    let (description, properties, required) = match name {
        "file.find" | "file.grep" => {
            let mut fields = json!({"query":string,"path":string,"suffix":string,
                    "include_generated":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":100},
                    "cursor":{"type":"string","description":"Repeat the same search with next_cursor until null, even after an empty page. Restart after project changes."}});
            fields["max_depth"] = json!({"type":"integer","minimum":1,"description":"Limit traversal relative to path. Start shallow for broad discovery."});
            let description = if name == "file.find" {
                fields["extensions"] =
                    json!({"type":"array","items":{"type":"string"},"maxItems":64});
                for field in [
                    "min_bytes",
                    "max_bytes",
                    "modified_since",
                    "modified_before",
                ] {
                    fields[field] = json!({"type":"integer","minimum":0});
                }
                fields["exact_name"] = json!({"type":"boolean","description":"Match query as a file or directory basename. Report matching directories without descending into them. Skip dependency and generated trees by default."});
                "Find workspace files by query or metadata (extensions, byte range, modified Unix seconds [since,before)). Narrow by path or suffix. Skips .git, target and node_modules directories unless include_generated. Check next_cursor, skipped and excluded_dirs."
            } else {
                fields["context"] = json!({"type":"integer","minimum":0,"maximum":3,"description":"Nearby lines before and after each hit, previewed up to 256 bytes per line."});
                fields["whole_word"] = json!({"type":"boolean","description":"Match a complete word, bounded by characters other than letters, numbers and underscores. Useful for identifiers."});
                "Search literal text, one hit per line. Use line and zero-based byte column as read offset and column. Narrow by path or suffix. Skips .git, target and node_modules directories unless include_generated. Check next_cursor, skipped and excluded_dirs."
            };
            (
                description,
                fields,
                if name == "file.find" { "" } else { "query" },
            )
        }
        _ => unreachable!(),
    };
    ToolSpec {
        name: name.into(),
        description: description.into(),
        mutates: false,
        parameters: json!({"type":"object","properties":properties,"required":if required.is_empty(){vec![]}else{vec![required]},"additionalProperties":false}),
    }
}
