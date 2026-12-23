//! Audio preview for Quick Look: one background thread owns the sound
//! device (opened only when something plays) and plays one file at a time.

use crossbeam_channel::{Receiver, Sender, unbounded};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub file: Option<PathBuf>,
    pub playing: bool,
    pub pos: Duration,
    pub total: Option<Duration>,
    pub error: Option<String>,
}

enum Cmd {
    Play(PathBuf),
    Toggle,
    Stop,
}

#[derive(Default)]
pub struct Audio {
    tx: Option<Sender<Cmd>>,
    pub status: Arc<Mutex<Status>>,
}

/// File types the player understands.
pub fn can_play(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "oga"
    )
}

impl Audio {
    fn sender(&mut self) -> Option<&Sender<Cmd>> {
        if self.tx.is_none() {
            let (tx, rx) = unbounded();
            let status = self.status.clone();
            let ok = std::thread::Builder::new()
                .name("audio".into())
                .spawn(move || run(rx, status))
                .is_ok();
            if ok {
                self.tx = Some(tx);
            }
        }
        self.tx.as_ref()
    }

    pub fn play(&mut self, path: PathBuf) {
        if let Some(tx) = self.sender() {
            let _ = tx.send(Cmd::Play(path));
        }
    }

    pub fn toggle(&mut self) {
        if let Some(tx) = self.sender() {
            let _ = tx.send(Cmd::Toggle);
        }
    }

    pub fn stop(&mut self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Cmd::Stop);
        }
    }

    pub fn snapshot(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn run(rx: Receiver<Cmd>, status: Arc<Mutex<Status>>) {
    use rodio::Source;
    let set = |f: &dyn Fn(&mut Status)| {
        if let Ok(mut s) = status.lock() {
            f(&mut s);
        }
    };
    let mut sink: Option<rodio::MixerDeviceSink> = None;
    let mut player: Option<rodio::Player> = None;
    loop {
        let cmd = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(c) => Some(c),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
            Err(_) => return,
        };
        match cmd {
            Some(Cmd::Play(path)) => {
                if let Some(p) = player.take() {
                    p.stop();
                }
                if sink.is_none() {
                    match rodio::DeviceSinkBuilder::open_default_sink() {
                        Ok(mut s) => {
                            s.log_on_drop(false);
                            sink = Some(s);
                        }
                        Err(e) => {
                            let msg = format!("No audio output: {e}");
                            set(&|s| {
                                s.error = Some(msg.clone());
                                s.playing = false;
                            });
                            continue;
                        }
                    }
                }
                let Some(s) = &sink else { continue };
                let opened = std::fs::File::open(crate::fs::paths::long_path(&path))
                    .map_err(|e| e.to_string())
                    .and_then(|f| {
                        crate::jobs::isolated(|| rodio::Decoder::new(std::io::BufReader::new(f)))
                            .ok_or("the file is damaged")?
                            .map_err(|e| e.to_string())
                    });
                match opened {
                    Ok(dec) => {
                        let total = dec.total_duration();
                        let p = rodio::Player::connect_new(s.mixer());
                        p.append(dec);
                        p.play();
                        player = Some(p);
                        set(&|st| {
                            st.file = Some(path.clone());
                            st.playing = true;
                            st.total = total;
                            st.pos = Duration::ZERO;
                            st.error = None;
                        });
                    }
                    Err(e) => {
                        let msg = format!("Can't play this file: {e}");
                        set(&|st| {
                            st.file = Some(path.clone());
                            st.playing = false;
                            st.error = Some(msg.clone());
                        });
                    }
                }
            }
            Some(Cmd::Toggle) => {
                if let Some(p) = &player {
                    if p.is_paused() {
                        p.play();
                    } else {
                        p.pause();
                    }
                }
            }
            Some(Cmd::Stop) => {
                if let Some(p) = player.take() {
                    p.stop();
                }
                set(&|s| {
                    s.playing = false;
                    s.file = None;
                });
                // Release the sound device when idle.
                sink = None;
            }
            None => {}
        }
        if let Some(p) = &player {
            let (pos, done, paused) = (p.get_pos(), p.empty(), p.is_paused());
            set(&|s| {
                s.pos = pos;
                s.playing = !done && !paused;
            });
        }
    }
}
