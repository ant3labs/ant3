use super::*;
use globset::{GlobBuilder, GlobMatcher};
use regex::{Match, Regex, RegexBuilder};
use std::sync::atomic::{AtomicUsize, Ordering};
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
    glob: Option<String>,
    #[serde(default = "default_true")]
    respect_gitignore: bool,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    ignore_case: bool,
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

fn default_true() -> bool {
    true
}

impl Search {
    fn grep_pattern(&self) -> Result<Regex> {
        let pattern = if self.regex {
            self.query.clone()
        } else {
            regex::escape(&self.query)
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(self.ignore_case)
            .build()
            .map_err(|error| {
                Error::new("invalid_search_pattern").before_execution(ToolRetry::CorrectArguments).explain(
                    error.to_string(),
                    json!({"field":"query","regex":self.regex}),
                )
            })
    }

    fn glob_matcher(&self) -> Result<Option<GlobMatcher>> {
        self.glob
            .as_ref()
            .map(|glob| {
                if glob.trim_start_matches("./").is_empty() {
                    return Err(Error::new("invalid_search_glob").before_execution(ToolRetry::CorrectArguments));
                }
                GlobBuilder::new(glob.trim_start_matches("./"))
                    .literal_separator(true)
                    .backslash_escape(true)
                    .build()
                    .map(|glob| glob.compile_matcher())
                    .map_err(|error| {
                        Error::new("invalid_search_glob").before_execution(ToolRetry::CorrectArguments)
                            .explain(error.to_string(), json!({"field":"glob"}))
                    })
            })
            .transpose()
    }

    fn line_match<'a>(&self, pattern: &Regex, line: &'a str) -> Option<Match<'a>> {
        if !self.whole_word {
            return pattern.find(line);
        }
        let word = |c: char| c == '_' || c.is_alphanumeric();
        pattern.find_iter(line).find(|matched| {
            let left = line[..matched.start()].chars().next_back();
            let right = line[matched.end()..].chars().next();
            !left.is_some_and(word) && !right.is_some_and(word)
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
    Error::new("search_cursor_stale").before_execution(ToolRetry::SafeAfterRefresh).explain(
        "Search scope or source changed. Restart without cursor.",
        Value::Null,
    )
}

fn preview(line: &str) -> &str {
    &line[..line.floor_char_boundary(256)]
}

pub(super) fn search(
    host: Arc<dyn FilesystemHost>,
    root: PathBuf,
    name: &str,
    args: Value,
    cancel: CancellationToken,
) -> Result<Value> {
    search_page(host, root, name, args, cancel, 10_000, 32 * 1024 * 1024)
}

fn search_page(
    host: Arc<dyn FilesystemHost>,
    root: PathBuf,
    name: &str,
    args: Value,
    cancel: CancellationToken,
    max_entries: usize,
    max_bytes: usize,
) -> Result<Value> {
    let invalid = || {
        let example = if name == "file.find" {
            json!({"query":"example.txt","exact_name":true})
        } else {
            json!({"query":"example text"})
        };
        Error::new("invalid_arguments").explain(
            "Use the query string for the name or text to search. exact_name is a boolean for file.find. Omit path to search the default workspace, and use only fields in the tool schema.",
            json!({"example":example}),
        )
    };
    let options: Search = serde_json::from_value(args).map_err(|_| invalid())?;
    let query = options.query.as_str();
    let limit = options.limit.unwrap_or(100);
    let filtered = !options.extensions.is_empty()
        || options.min_bytes.is_some()
        || options.max_bytes.is_some()
        || options.modified_since.is_some()
        || options.modified_before.is_some();
    if (query.is_empty() && (name == "file.grep" || (!filtered && options.glob.is_none())))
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
        || (name == "file.find"
            && (options.context != 0 || options.whole_word || options.regex || options.ignore_case))
        || (options.exact_name && query.is_empty())
    {
        return Err(invalid());
    }
    let scope = host.resolve(&root, &options.path)?;
    let glob = options.glob_matcher()?;
    let pattern = (name == "file.grep")
        .then(|| options.grep_pattern())
        .transpose()?;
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
        options.glob,
        options.respect_gitignore,
        options.regex,
        options.ignore_case,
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
    let excluded = Arc::new(AtomicUsize::new(0));
    let mut walker = ignore::WalkBuilder::new(&scope);
    let filter_host = host.clone();
    let filter_scope = scope.clone();
    let filter_root = root.clone();
    let filter_query = options.exact_name.then(|| options.query.clone());
    let include_generated = options.include_generated;
    let filter_excluded = excluded.clone();
    let resume_path = resume.as_ref().map(|position| position.path.clone());
    walker
        .standard_filters(false)
        .parents(options.respect_gitignore)
        .git_ignore(options.respect_gitignore)
        .require_git(false)
        .follow_links(false)
        .max_depth(options.max_depth)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let path = entry.path();
            let relative = path.strip_prefix(&filter_root).expect("workspace path");
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            // Skip subtrees before the resume position, keeping its ancestor chain.
            if let Some(position) = &resume_path
                && is_dir
                && relative < position.as_path()
                && !position.starts_with(relative)
            {
                return false;
            }
            if relative == Path::new(".tmp") && is_dir {
                return false;
            }
            // An exact directory match is returned as a result, without searching its children.
            if let Some(query) = &filter_query
                && path
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| *parent != filter_scope)
                    .any(|parent| {
                        parent
                            .file_name()
                            .is_some_and(|name| name == query.as_str())
                    })
            {
                return false;
            }
            let named = filter_query
                .as_ref()
                .is_some_and(|query| entry.file_name() == query.as_str());
            let generated = is_dir
                && !include_generated
                && if filter_query.is_some() {
                    filter_host.skip_directory(path)
                } else {
                    matches!(
                        entry.file_name().to_str(),
                        Some(".git" | "target" | "node_modules")
                    )
                };
            if generated || (named && is_dir) {
                filter_excluded.fetch_add(1, Ordering::Relaxed);
            }
            !generated || named
        });
    let mut visited = 0;
    'files: for entry in walker.build() {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        if entry.error().is_some() {
            skipped += 1;
        }
        let relative = entry.path().strip_prefix(&root).expect("workspace path");
        if let Some(pos) = &resume {
            match relative.cmp(&pos.path) {
                std::cmp::Ordering::Less => continue,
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
        let Some(kind) = entry.file_type() else {
            skipped += 1;
            continue;
        };
        if line_start > 0 && (name != "file.grep" || !kind.is_file()) {
            return Err(stale_cursor());
        }
        let named = options.exact_name && entry.depth() > 0 && entry.file_name() == query;
        if !kind.is_file() && !(named && kind.is_dir()) {
            continue;
        }
        let path = relative.to_string_lossy();
        let glob_path = if options.glob.as_ref().is_some_and(|glob| glob.contains('/')) {
            entry.path().strip_prefix(&scope).expect("search path")
        } else {
            Path::new(entry.file_name())
        };
        if !path.ends_with(&options.suffix)
            || glob.as_ref().is_some_and(|glob| !glob.is_match(glob_path))
        {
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
                    results.push(
                        json!({"path":path,"kind":if kind.is_dir() {"directory"} else {"file"}}),
                    );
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
                    && let Some(matched) =
                        options.line_match(pattern.as_ref().expect("grep pattern"), content)
                {
                    if results.len() == limit {
                        next = Some(Position::encode(relative, line + 1, &key, &text));
                        break 'files;
                    }
                    const WIDTH: usize = 512;
                    let column = matched.start();
                    let left = WIDTH.saturating_sub(matched.len()) / 2;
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
        json!({"matches":results,"truncated":next.is_some(),"next_cursor":next,"skipped":skipped,"excluded_dirs":excluded.load(Ordering::Relaxed),"respect_gitignore":options.respect_gitignore}),
    )
}

pub(super) fn spec(name: &str) -> ToolSpec {
    let string = json!({"type":"string","minLength":1});
    let (description, properties, required) = match name {
        "file.find" | "file.grep" => {
            let mut fields = json!({"query":{"type":"string","minLength":1,"description":"Name or text to search for."},"path":{"type":"string","minLength":1,"description":"Directory relative to the workspace. Omit to search its root."},"suffix":string,
                    "glob":{"type":"string","minLength":1,"description":"File glob, e.g. *.rs at any depth or src/**/*.rs relative to path. Use / as the separator."},
                    "respect_gitignore":{"type":"boolean","default":true,"description":"Respect project .gitignore files by default. Set false to search ignored files."},
                    "include_generated":{"type":"boolean","description":"Include generated/dependency directories normally skipped. Independent of respect_gitignore."},"limit":{"type":"integer","minimum":1,"maximum":100},
                    "cursor":{"type":"string","description":"Repeat the same search with next_cursor until null, even after an empty page. Restart after project changes."}});
            fields["max_depth"] = json!({"type":"integer","minimum":1,"description":"Limit traversal relative to path. Start shallow for broad discovery."});
            let description = if name == "file.find" {
                fields["query"]["description"] = json!("Name to find. For exact matching, put the basename here and set exact_name=true.");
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
                fields["exact_name"] = json!({"type":"boolean","description":"Set true to match the basename supplied in query. Example: {\"query\":\"example.txt\",\"exact_name\":true}. Report matching directories without descending into them. Skip dependency and generated trees by default."});
                "Find workspace files by literal query, glob or metadata (extensions, byte range, modified Unix seconds [since,before)). Example: {\"query\":\"example.txt\",\"exact_name\":true}. Glob alone can find files. Respects .gitignore by default. Skips .git, target and node_modules unless include_generated. Check next_cursor, skipped and excluded_dirs."
            } else {
                fields["regex"] = json!({"type":"boolean","default":false,"description":"Treat query as a Rust regular expression. Default is literal text."});
                fields["ignore_case"] = json!({"type":"boolean","default":false,"description":"Match text case-insensitively."});
                fields["context"] = json!({"type":"integer","minimum":0,"maximum":3,"description":"Nearby lines before and after each hit, previewed up to 256 bytes per line."});
                fields["whole_word"] = json!({"type":"boolean","description":"Match a complete word, bounded by characters other than letters, numbers and underscores. Useful for identifiers."});
                "Search file contents by literal query or regular expression (regex=true), one hit per line. Use ignore_case for case-insensitive matching and glob to filter files. Respects .gitignore by default. Use line and zero-based byte column as read offset and column. Check next_cursor, skipped and excluded_dirs."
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
