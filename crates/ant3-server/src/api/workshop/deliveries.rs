//! Workshop catalogues contain published metadata only. File bytes stay on the owner.
use super::*;

pub(in crate::api) use ant3_platform::collaboration::workshop::deliveries::Library;

pub(super) fn local(library: Library, store: &Store) -> PResult<Vec<Value>> {
    let mut all = vec![];
    let mut before = None;
    loop {
        let mut page = match library {
            Library::Files => store.published_files(before)?,
            Library::Work => store.completed_work(before)?,
        };
        if let Some(rows) = page["items"].as_array_mut() {
            all.append(rows)
        }
        before = page["next_before"].as_i64();
        if before.is_none() {
            return Ok(all);
        }
    }
}

impl Group {
    fn catalogue(&self, store: &Store, library: Library) -> PResult<Vec<Value>> {
        let local = local(library, store)?;
        Ok(self.with_mirrors(|peers| {
            ant3_platform::collaboration::workshop::deliveries::catalogue(
                local,
                &self.device,
                library,
                peers,
            )
        }))
    }
    pub(in crate::api) fn artifacts(&self, store: &Store) -> PResult<Value> {
        let mut artifacts = self.catalogue(store, Library::Files)?;
        artifacts.truncate(200);
        Ok(json!({"artifacts":artifacts}))
    }
    pub(in crate::api) fn deliveries(
        &self,
        store: &Store,
        library: Library,
        before: Option<i64>,
    ) -> PResult<Value> {
        Ok(ant3_platform::collaboration::workshop::deliveries::page(
            self.catalogue(store, library)?,
            before,
        )?)
    }
}
