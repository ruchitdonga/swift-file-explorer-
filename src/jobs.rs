//! Generation ids and cancel flags for background jobs.
//!
//! Every job (listing, search, sort, folder size...) gets a globally unique
//! generation id and an `AtomicBool` cancel flag. Starting a new job in a
//! slot cancels the previous one; results carrying an old generation are
//! dropped by the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

type Rescue = Box<dyn FnOnce()>;

thread_local! {
    static RESCUE: std::cell::RefCell<Option<Rescue>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` on this worker. Decoders for images, PDFs, audio and archives can
/// hit a bug on a damaged file; that must not close Swift.
///
/// Release builds abort on a panic (unwinding makes the program 30% bigger),
/// but the panic hook runs first: it calls `rescue`, which reports the
/// failure (and starts a new worker where one is needed), and then never
/// returns. So one stopped thread is left behind instead of a dead program.
pub fn guard<T>(f: impl FnOnce() -> T, rescue: impl FnOnce() + 'static) -> T {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            before(info);
            let rescue = RESCUE.try_with(|r| r.try_borrow_mut().ok().and_then(|mut r| r.take()));
            if let Ok(Some(rescue)) = rescue {
                rescue();
                // Tests unwind, and their harness changes the hook when it
                // ends, which would wait for this thread for ever.
                while cfg!(not(test)) {
                    std::thread::park();
                }
            }
        }));
    });
    let outer = RESCUE.replace(Some(Box::new(rescue)));
    let r = f();
    RESCUE.replace(outer);
    r
}

/// Run `f` on a thread of its own and wait: `None` when it panicked.
pub fn isolated<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let failed = tx.clone();
    std::thread::Builder::new()
        .name("isolated".into())
        .spawn(move || {
            let r = guard(f, move || {
                let _ = failed.send(None);
            });
            let _ = tx.send(Some(r));
        })
        .ok()?;
    rx.recv().ok().flatten()
}

#[test]
fn panics_stay_in_their_job() {
    assert_eq!(isolated(|| 7), Some(7));
    let v: Vec<u8> = Vec::new();
    assert_eq!(isolated(move || v[3]), None);
    // A guard inside a guard: the outer one still works afterwards.
    let r = isolated(|| {
        guard(|| 1, || ());
        panic!("outer");
    });
    assert_eq!(r, None::<()>);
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
