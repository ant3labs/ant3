use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

// Raw public responses stay in memory. Each reader extracts its own passage.
pub struct PublicPage {
    pub pdf: Option<Arc<[u8]>>,
    pub resolved_url: Option<String>,
    pub markdown: Arc<std::sync::OnceLock<String>>,
    pub url: String,
    pub media: String,
    pub text: String,
    pub digest: String,
    pub incomplete: bool,
}

struct Entry {
    scope: (String, i64),
    run: String,
    at: i64,
    page: Arc<PublicPage>,
}

#[derive(Default)]
pub(crate) struct PageCache(VecDeque<Entry>);

impl Store {
    fn page_scope(&self, run: &str) -> PResult<(String, i64)> {
        self.board_transaction(|tx| {
            let scope = active_scope(tx, run)?;
            Ok(tx.query_row(
                "SELECT id, created_at FROM board_tasks WHERE id=?",
                [scope["root_id"].as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    pub fn remember_public_page(&self, run: &str, page: PublicPage) {
        if page.text.len()
            > if page.pdf.is_some() {
                16 * 1024 * 1024
            } else {
                2 * 1024 * 1024
            }
        {
            return;
        }
        let Ok(scope) = self.page_scope(run) else {
            return;
        };
        let Ok(mut pages) = self.web_pages.lock() else {
            return;
        };
        let at = now();
        pages.0.retain(|entry| {
            at - entry.at < 900_000 && !(entry.scope == scope && entry.page.url == page.url)
        });
        // A document count alone prematurely evicts small reference pages.
        let size = |p: &PublicPage| {
            p.text.len()
                + p.pdf.as_ref().map_or(0, |b| b.len())
                + p.markdown.get().map_or(0, String::len)
        };
        let mut bytes = pages.0.iter().map(|e| size(&e.page)).sum::<usize>() + size(&page);
        while pages.0.len() >= 128 || bytes > 48 * 1024 * 1024 {
            let Some(old) = pages.0.front() else { return };
            bytes -= size(&old.page);
            pages.0.pop_front();
        }
        pages.0.push_back(Entry {
            scope,
            run: run.to_owned(),
            at,
            page: Arc::new(page),
        });
    }

    pub fn public_page(&self, run: &str, url: &str) -> Option<(i64, Arc<PublicPage>, bool)> {
        let scope = self.page_scope(run).ok()?;
        let mut pages = self.web_pages.lock().ok()?;
        let index = pages.0.iter().position(|entry| {
            entry.scope == scope
                && entry.page.url == url
                && (0..900_000).contains(&(now() - entry.at))
        })?;
        let entry = pages.0.remove(index)?;
        let result = (entry.at, entry.page.clone(), entry.run != run);
        pages.0.push_back(entry);
        Some(result)
    }
}

// Recover evidence, never commands, local paths, secrets or arbitrary shell output.
// The requeue is a trusted link to a previous attempt of this exact task.
pub(super) fn recovery(tx: &Transaction<'_>, id: &str) -> PResult<Option<Value>> {
    let run: Option<String> = tx
        .query_row(
            "SELECT json_extract(body,'$.previous_run_id') FROM events
         WHERE subject=? AND kind='board.task_requeued' AND seq>?
         ORDER BY seq DESC LIMIT 1",
            params![id, workshop::cycle(tx, id)?],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    // A user continuation after a lost lease can reuse public receipts. Do
    // not replay tools, or carry sources across ordinary completed turns.
    let run = match run {
        Some(run) => run,
        None => {
            let previous:Option<String> = tx.query_row(
                "SELECT json_extract(body,'$.previous_run_id') FROM events
                 WHERE subject=? AND kind='task.input_received' AND json_extract(body,'$.mode')='continuation'
                 ORDER BY seq DESC LIMIT 1", [id], |r|r.get(0)).optional()?.flatten();
            let Some(previous) = previous else {return Ok(None)};
            if !tx.query_row("SELECT EXISTS(SELECT 1 FROM runs WHERE id=? AND state='interrupted')",
                [&previous],|r|r.get::<_,bool>(0))? { return Ok(None); }
            previous
        }
    };
    let progress:Option<String>=tx.query_row("SELECT substr(json_extract(body,'$.message'),1,500) FROM events
        WHERE subject=? AND kind='board.progress_updated' AND json_extract(body,'$.run_id')=?
        AND json_extract(body,'$.generation_seconds') IS NULL AND json_extract(body,'$.tool_calls') IS NULL
        ORDER BY seq DESC LIMIT 1",params![id,run],|r|r.get(0)).optional()?;
    let mut stmt=tx.prepare("SELECT json_extract(body,'$.data.output.content.source'),
        json_extract(body,'$.data.output.content.digest'),json_extract(body,'$.data.output.content.start_byte'),
        substr(json_extract(body,'$.data.output.content.text'),1,220)
        FROM events WHERE subject=? AND kind='execution.tool_completed'
        AND json_extract(body,'$.data.call.name')='web_fetch'
        AND json_extract(body,'$.data.output.content.source') LIKE 'https://%'
        AND json_extract(body,'$.data.output.content.text')!=''
        AND coalesce(json_extract(body,'$.data.output.content.needs_render'),0)=0
        AND json_type(body,'$.data.output.content.digest')='text'
        ORDER BY seq DESC LIMIT 48")?;
    let mut seen = std::collections::HashSet::new();
    let mut sources = vec![];
    let mut room = 6144;
    for row in stmt.query_map([&run], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<u64>>(2)?,
            r.get::<_, String>(3)?,
        ))
    })? {
        let (url, digest, offset, excerpt) = row?;
        if !seen.insert(digest.clone()) {
            continue;
        }
        let item = json!({"url":url,"digest":digest,"byte_offset":offset,"excerpt":excerpt});
        let size = item.to_string().len();
        if size > room {
            continue;
        }
        room -= size;
        sources.push(item);
    }
    Ok(Some(
        json!({"last_milestone":progress,"public_sources":sources}),
    ))
}
