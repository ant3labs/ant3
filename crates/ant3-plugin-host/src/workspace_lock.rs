//! Process-local serialization for workspace writes.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Condvar, LazyLock, Mutex},
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum WriteKey {
    Receipt(String, String),
    File(PathBuf),
    TextCommit(PathBuf),
}

pub struct WriteGuard(WriteKey);

static ACTIVE: LazyLock<Mutex<HashSet<WriteKey>>> = LazyLock::new(Default::default);
static RELEASED: Condvar = Condvar::new();

impl WriteGuard {
    pub fn wait(key: WriteKey) -> Self {
        let mut active = ACTIVE.lock().unwrap_or_else(|error| error.into_inner());
        while active.contains(&key) {
            active = RELEASED
                .wait(active)
                .unwrap_or_else(|error| error.into_inner());
        }
        active.insert(key.clone());
        Self(key)
    }

    pub fn try_file(path: PathBuf) -> Result<Self, &'static str> {
        let key = WriteKey::File(path);
        if ACTIVE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key.clone())
        {
            Ok(Self(key))
        } else {
            Err("edit_conflict")
        }
    }
}

impl Drop for WriteGuard {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.0);
        RELEASED.notify_all();
    }
}
