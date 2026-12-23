//! Live folder updates: the folders open in any pane are watched (not
//! recursively). Changes made by other programs are collected for 300 ms
//! and then reported as `Msg::Changed`, which refreshes those panes and
//! keeps the selection.

use super::Msg;
use crate::msg::Outbox;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use notify::{RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_secs(2);

pub struct FolderWatch {
    tx: Option<Sender<Vec<PathBuf>>>,
    last: Vec<PathBuf>,
}

impl FolderWatch {
    pub fn new(out: Outbox<Msg>) -> Self {
        let (tx, rx) = unbounded::<Vec<PathBuf>>();
        let ok = std::thread::Builder::new()
            .name("watch".into())
            .spawn(move || run(rx, out))
            .is_ok();
        Self {
            tx: ok.then_some(tx),
            last: Vec::new(),
        }
    }

    /// Watch exactly these folders (cheap when unchanged).
    pub fn set(&mut self, mut dirs: Vec<PathBuf>) {
        dirs.sort();
        dirs.dedup();
        if dirs == self.last {
            return;
        }
        self.last = dirs.clone();
        if let Some(tx) = &self.tx {
            let _ = tx.send(dirs);
        }
    }
}

fn run(rx: Receiver<Vec<PathBuf>>, out: Outbox<Msg>) {
    let (ev_tx, ev_rx) = unbounded::<(PathBuf, bool)>();
    let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if matches!(ev.kind, notify::EventKind::Access(_)) {
                return;
            }
            let gone = matches!(
                ev.kind,
                notify::EventKind::Remove(_)
                    | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
            );
            for p in ev.paths {
                // The open folder itself was deleted or renamed.
                if gone {
                    let _ = ev_tx.send((p.clone(), true));
                }
                // The folder that changed is the parent of the item.
                if let Some(d) = p.parent() {
                    let _ = ev_tx.send((d.to_path_buf(), false));
                }
            }
        }
    }) else {
        return;
    };
    let mut watched: HashSet<PathBuf> = HashSet::new();
    let mut pending: HashSet<PathBuf> = HashSet::new();
    let mut first: Option<Instant> = None;
    // Folders that can't be watched right now (deleted, drive away): tried
    // again every so often, and shown again once they are back.
    let mut lost: HashSet<PathBuf> = HashSet::new();
    let mut tried = Instant::now();
    loop {
        // New watch set?
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(dirs) => {
                let want: HashSet<PathBuf> = dirs.into_iter().collect();
                for d in watched.difference(&want) {
                    let _ = watcher.unwatch(d);
                }
                for d in want.difference(&watched) {
                    if watcher.watch(d, RecursiveMode::NonRecursive).is_err() {
                        lost.insert(d.clone());
                    }
                }
                watched = want;
                lost.retain(|d| watched.contains(d));
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !lost.is_empty() && tried.elapsed() >= RETRY {
            tried = Instant::now();
            lost.retain(|d| {
                let back = watcher.watch(d, RecursiveMode::NonRecursive).is_ok();
                if back {
                    pending.insert(d.clone());
                    first.get_or_insert_with(Instant::now);
                }
                !back
            });
        }
        while let Ok((d, gone)) = ev_rx.try_recv() {
            if watched.contains(&d) {
                if gone {
                    // The watch died with the folder.
                    let _ = watcher.unwatch(&d);
                    lost.insert(d.clone());
                }
                pending.insert(d);
                first.get_or_insert_with(Instant::now);
            }
        }
        if first.is_some_and(|t| t.elapsed() >= SETTLE) && !pending.is_empty() {
            let dirs: Vec<PathBuf> = pending.drain().collect();
            first = None;
            if !out.send(Msg::Changed(dirs)) {
                return;
            }
        }
    }
}
