//! The single channel every worker uses to talk to the UI thread.

use crossbeam_channel::{Receiver, Sender};

/// Sender half handed to workers. Sending also wakes the UI
/// (`request_repaint`) so batches show up immediately.
pub struct Outbox<M> {
    tx: Sender<M>,
    ctx: Option<eframe::egui::Context>,
}

impl<M> Clone for Outbox<M> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
        }
    }
}

impl<M> Outbox<M> {
    pub fn new(tx: Sender<M>, ctx: Option<eframe::egui::Context>) -> Self {
        Self { tx, ctx }
    }

    /// Returns false when the UI is gone (the worker should stop).
    pub fn send(&self, m: M) -> bool {
        let ok = self.tx.send(m).is_ok();
        if let Some(c) = &self.ctx {
            c.request_repaint();
        }
        ok
    }

    pub fn map<N>(&self, tx: Sender<N>) -> Outbox<N> {
        Outbox {
            tx,
            ctx: self.ctx.clone(),
        }
    }
}

pub fn channel<M>(ctx: Option<eframe::egui::Context>) -> (Outbox<M>, Receiver<M>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    (Outbox::new(tx, ctx), rx)
}
