//! In-process queue connecting Worker learning handoff to the memory plugin job.
use crate::store::Store;
use ant3_storage::error::PResult;
use ant3_worker::host::LearningJob;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::Notify;

const MAX_PENDING: usize = 8;

#[derive(Default)]
pub(crate) struct MemoryLearningQueue {
    jobs: Mutex<VecDeque<LearningJob>>,
    notify: Notify,
}

impl MemoryLearningQueue {
    pub(crate) fn push(&self, job: LearningJob) -> bool {
        let mut jobs = self.jobs.lock().unwrap_or_else(|error| error.into_inner());
        if jobs.len() >= MAX_PENDING {
            return false;
        }
        jobs.push_back(job);
        self.notify.notify_one();
        true
    }

    pub(crate) fn pop(&self) -> Option<LearningJob> {
        self.jobs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pop_front()
    }

    pub(crate) fn clear(&self) {
        self.jobs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    pub(crate) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }
}

impl Store {
    pub fn queue_memory_learning(&self, job: LearningJob) -> PResult<bool> {
        if !self.contribution_active("action", "memory.learn")? {
            return Ok(false);
        }
        Ok(self.memory_learning.push(job))
    }
}
