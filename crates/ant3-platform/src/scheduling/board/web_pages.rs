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
            Ok(ant3_storage::repositories::web_pages::task_scope_tx(
                tx, scope["root_id"].as_str().unwrap_or_default(),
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
    ant3_storage::repositories::web_pages::recovery_tx(tx, id, workshop::cycle(tx, id)?)
}
