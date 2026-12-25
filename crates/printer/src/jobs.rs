//! In-memory job history (last 300 jobs, raw bytes only: receipts are
//! parsed and rendered on demand, which keeps memory use flat).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Local};

pub const MAX_JOBS: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobSource {
    Network,
    File,
}

#[derive(Debug)]
pub struct Job {
    pub id: u64,
    pub received: DateTime<Local>,
    /// Remote address, or the file name for opened files.
    pub peer: String,
    pub source: JobSource,
    pub data: Vec<u8>,
}

type Listener = Box<dyn Fn(&Arc<Job>) + Send + Sync>;

#[derive(Default)]
pub struct JobStore {
    jobs: Mutex<VecDeque<Arc<Job>>>,
    next_id: AtomicU64,
    listeners: Mutex<Vec<Listener>>,
}

impl JobStore {
    pub fn new() -> Arc<JobStore> {
        Arc::new(JobStore::default())
    }

    /// Called (from the listener thread) after every new job.
    pub fn on_new(&self, f: impl Fn(&Arc<Job>) + Send + Sync + 'static) {
        self.listeners.lock().unwrap().push(Box::new(f));
    }

    pub fn add(&self, peer: String, source: JobSource, data: Vec<u8>) -> Arc<Job> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let job = Arc::new(Job { id, received: Local::now(), peer, source, data });
        {
            let mut j = self.jobs.lock().unwrap();
            j.push_back(job.clone());
            while j.len() > MAX_JOBS {
                j.pop_front();
            }
        }
        for l in self.listeners.lock().unwrap().iter() {
            l(&job);
        }
        job
    }

    /// Snapshot, oldest first.
    pub fn list(&self) -> Vec<Arc<Job>> {
        self.jobs.lock().unwrap().iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.jobs.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        self.jobs.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_last_300() {
        let s = JobStore::new();
        for i in 0..310u32 {
            s.add("t".into(), JobSource::File, i.to_le_bytes().to_vec());
        }
        let l = s.list();
        assert_eq!(l.len(), MAX_JOBS);
        assert_eq!(l[0].id, 11);
        assert_eq!(l.last().unwrap().id, 310);
    }
}
