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
    /// Shared workspace barrier held by mutating shell/ACP commands.
    Workspace(PathBuf),
}

impl WriteKey {
    fn blocked_by(&self, active: &HashSet<WriteKey>) -> bool {
        match self {
            Self::Workspace(root) => active.iter().any(|key| match key {
                Self::Workspace(other) => other == root,
                Self::File(path) | Self::TextCommit(path) => path.starts_with(root),
                Self::Receipt(..) => false,
            }),
            Self::File(path) | Self::TextCommit(path) => {
                active.contains(self)
                    || active
                        .iter()
                        .any(|key| matches!(key, Self::Workspace(root) if path.starts_with(root)))
            }
            Self::Receipt(..) => active.contains(self),
        }
    }
}

pub struct WriteGuard(WriteKey);

static ACTIVE: LazyLock<Mutex<HashSet<WriteKey>>> = LazyLock::new(Default::default);
static RELEASED: Condvar = Condvar::new();

impl WriteGuard {
    pub fn wait(key: WriteKey) -> Self {
        let mut active = ACTIVE.lock().unwrap_or_else(|error| error.into_inner());
        while key.blocked_by(&active) {
            active = RELEASED
                .wait(active)
                .unwrap_or_else(|error| error.into_inner());
        }
        active.insert(key.clone());
        Self(key)
    }

    pub fn wait_workspace(root: PathBuf) -> Self {
        Self::wait(WriteKey::Workspace(root))
    }

    pub fn try_file(path: PathBuf) -> Result<Self, &'static str> {
        let key = WriteKey::File(path);
        let mut active = ACTIVE.lock().unwrap_or_else(|error| error.into_inner());
        if active.contains(&key) {
            return Err("edit_conflict");
        }
        let workspace_busy = key.blocked_by(&active);
        if workspace_busy {
            return Err("workspace_busy");
        }
        active.insert(key.clone());
        Ok(Self(key))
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
