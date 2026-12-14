use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

// Raw public responses stay in memory. Each reader extracts its own passage.
pub struct PublicPage {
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
        if page.text.len() > 2 * 1024 * 1024 {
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
        if pages.0.len() >= 24 {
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
        let pages = self.web_pages.lock().ok()?;
        pages
            .0
            .iter()
            .rev()
            .find(|entry| {
                entry.scope == scope
                    && entry.page.url == url
                    && (0..900_000).contains(&(now() - entry.at))
            })
            .map(|entry| (entry.at, entry.page.clone(), entry.run != run))
    }
}
