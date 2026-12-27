//! System clipboard on its own thread. It owns the `arboard::Clipboard`
//! (which must stay alive on X11 to serve what we copied) and keeps the UI
//! thread from ever waiting on another app's clipboard.
//!
//! Files: CF_HDROP + "Preferred DropEffect" on Windows (Explorer interop),
//! text/uri-list on Linux. Linux has no standard cut marker that arboard
//! can write, so a cut made in Swift is remembered here.

use crossbeam_channel::{Sender, bounded, unbounded};
use std::path::PathBuf;
use std::time::Duration;

enum Cmd {
    SetFiles(Vec<PathBuf>, bool),
    SetText(String),
    GetFiles(Sender<Result<(Vec<PathBuf>, bool), String>>),
    GetText(Sender<Option<String>>),
    GetLoose(Sender<Option<Loose>>),
    /// Empty the clipboard if it still holds these files.
    Forget(Vec<PathBuf>),
}

/// Something copied that isn't a file, ready to be saved as one.
pub enum Loose {
    Text(String),
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

#[derive(Clone)]
pub struct Clip {
    tx: Sender<Cmd>,
}

pub type ErrFn = Box<dyn Fn(String) + Send>;

impl Clip {
    /// Start the clipboard thread. `on_error` reports failed copies.
    pub fn spawn(on_error: ErrFn) -> Self {
        let (tx, rx) = unbounded::<Cmd>();
        let _ = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let mut cb: Option<arboard::Clipboard> = None;
                let mut last_cut: Option<Vec<PathBuf>> = None;
                for cmd in rx {
                    if cb.is_none() {
                        cb = arboard::Clipboard::new().ok();
                    }
                    let Some(c) = cb.as_mut() else {
                        match cmd {
                            Cmd::GetFiles(r) => {
                                let _ = r.send(Err("The clipboard is not available".into()));
                            }
                            Cmd::GetText(r) => {
                                let _ = r.send(None);
                            }
                            Cmd::GetLoose(r) => {
                                let _ = r.send(None);
                            }
                            _ => on_error("The clipboard is not available".into()),
                        }
                        continue;
                    };
                    match cmd {
                        Cmd::SetFiles(paths, cut) => match c.set().file_list(&paths) {
                            Ok(()) => {
                                #[cfg(windows)]
                                super::windows::clipboard::set_drop_effect(cut);
                                last_cut = cut.then_some(paths);
                            }
                            Err(e) => on_error(format!("Could not copy to the clipboard: {e}")),
                        },
                        Cmd::SetText(t) => {
                            last_cut = None;
                            if let Err(e) = c.set_text(t) {
                                on_error(format!("Could not copy to the clipboard: {e}"));
                            }
                        }
                        Cmd::GetFiles(r) => {
                            let res = match c.get().file_list() {
                                Ok(files) if !files.is_empty() => {
                                    let ours = last_cut.as_ref() == Some(&files);
                                    #[cfg(windows)]
                                    let cut = super::windows::clipboard::is_cut().unwrap_or(ours);
                                    #[cfg(not(windows))]
                                    let cut = ours;
                                    Ok((files, cut))
                                }
                                _ => Err("The clipboard has no files to paste".into()),
                            };
                            let _ = r.send(res);
                        }
                        Cmd::GetText(r) => {
                            let _ = r.send(c.get_text().ok());
                        }
                        Cmd::GetLoose(r) => {
                            // Text first: a copied table comes with a
                            // picture of itself.
                            let text = c.get_text().ok().filter(|t| !t.trim().is_empty());
                            let _ = r.send(text.map(Loose::Text).or_else(|| {
                                let i = c.get_image().ok()?;
                                Some(Loose::Image {
                                    width: u32::try_from(i.width).ok()?,
                                    height: u32::try_from(i.height).ok()?,
                                    rgba: i.bytes.into_owned(),
                                })
                            }));
                        }
                        Cmd::Forget(files) => {
                            if c.get().file_list().is_ok_and(|f| f == files) {
                                let _ = c.clear();
                                last_cut = None;
                            }
                        }
                    }
                }
            });
        Self { tx }
    }

    pub fn set_files(&self, paths: Vec<PathBuf>, cut: bool) {
        let _ = self.tx.send(Cmd::SetFiles(paths, cut));
    }

    /// After pasting cut files: they aren't there any more, so pasting
    /// again would only give errors.
    pub fn forget(&self, files: Vec<PathBuf>) {
        let _ = self.tx.send(Cmd::Forget(files));
    }

    pub fn set_text(&self, t: String) {
        let _ = self.tx.send(Cmd::SetText(t));
    }

    /// Blocking: call from a worker thread.
    pub fn get_files(&self) -> Result<(Vec<PathBuf>, bool), String> {
        let (tx, rx) = bounded(1);
        let _ = self.tx.send(Cmd::GetFiles(tx));
        rx.recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| Err("The clipboard did not answer".into()))
    }

    /// Copied text or picture. Blocking: call from a worker thread.
    pub fn get_loose(&self) -> Option<Loose> {
        let (tx, rx) = bounded(1);
        let _ = self.tx.send(Cmd::GetLoose(tx));
        rx.recv_timeout(Duration::from_secs(10)).ok().flatten()
    }

    /// Short wait (text fields' Ctrl+V); gives up after 250 ms.
    pub fn get_text(&self) -> Option<String> {
        let (tx, rx) = bounded(1);
        let _ = self.tx.send(Cmd::GetText(tx));
        rx.recv_timeout(Duration::from_millis(250)).ok().flatten()
    }
}
