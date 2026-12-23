//! Generation ids and cancel flags for background jobs.
//!
//! Every job (listing, search, sort, folder size...) gets a globally unique
//! generation id and an `AtomicBool` cancel flag. Starting a new job in a
//! slot cancels the previous one; results carrying an old generation are
//! dropped by the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Run `f`, turning a panic into `None`. Decoders for images, PDFs, audio
/// and archives can hit a bug on a damaged file; the worker must go on.
pub fn guard<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

pub fn next_gen() -> u64 {
    NEXT_GEN.fetch_add(1, Ordering::Relaxed)
}

/// Shared cancel flag handed to a worker.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A slot that holds at most one running job.
#[derive(Debug, Default)]
pub struct JobSlot {
    generation: u64,
    cancel: Option<Cancel>,
}

impl JobSlot {
    /// Cancel whatever ran before and start a new generation.
    pub fn start(&mut self) -> (u64, Cancel) {
        self.stop();
        let generation = next_gen();
        let c = Cancel::new();
        self.generation = generation;
        self.cancel = Some(c.clone());
        (generation, c)
    }

    /// Cancel the running job (if any). Late results become stale.
    pub fn stop(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        self.generation = 0;
    }

    /// Mark the job finished without invalidating its generation.
    pub fn finish(&mut self, generation: u64) {
        if self.generation == generation {
            self.cancel = None;
        }
    }

    pub fn is_current(&self, generation: u64) -> bool {
        generation != 0 && self.generation == generation
    }

    pub fn is_running(&self) -> bool {
        self.cancel.is_some()
    }
}

impl Drop for JobSlot {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_job_cancels_old() {
        let mut slot = JobSlot::default();
        let (g1, c1) = slot.start();
        assert!(slot.is_current(g1));
        assert!(slot.is_running());
        let (g2, c2) = slot.start();
        assert!(c1.is_cancelled(), "old job must be cancelled");
        assert!(!c2.is_cancelled());
        assert!(!slot.is_current(g1), "late results of old job are stale");
        assert!(slot.is_current(g2));
        slot.finish(g2);
        assert!(!slot.is_running());
        assert!(slot.is_current(g2), "finished job results still apply");
        slot.stop();
        assert!(!slot.is_current(g2));
    }

    #[test]
    fn dropping_slot_cancels() {
        let c = {
            let mut slot = JobSlot::default();
            slot.start().1
        };
        assert!(c.is_cancelled());
    }
}
