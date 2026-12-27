//! Video for the Space preview, through ffmpeg (an external program, see
//! `convert::ffmpeg`). On Windows this is the second choice, for files the
//! system's own player can't read (`platform::windows::video`).
//!
//! One thread owns everything: two ffmpeg processes decode the picture (small
//! PPM frames, at most 30 a second) and the sound (raw samples), a clock says
//! which frame is due, and the window only takes the newest frame. Seeking
//! starts the two again at the new place.

use crate::convert::ffmpeg;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest picture asked for: more would only cost memory in a preview.
pub const MAX_W: u32 = 1600;
pub const MAX_H: u32 = 900;
const FPS: f64 = 30.0;
const RATE: u32 = 48_000;

pub const SPEEDS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// There is a picture.
    pub ready: bool,
    pub playing: bool,
    pub ended: bool,
    pub pos: f64,
    pub total: f64,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    /// 0..1
    pub volume: f32,
    pub muted: bool,
}

impl Sound {
    pub fn level(self) -> f32 {
        if self.muted {
            0.0
        } else {
            // Ears aren't linear.
            self.volume.clamp(0.0, 1.0).powi(2)
        }
    }
}

pub struct Frame {
    pub rgba: Vec<u8>,
    pub size: [usize; 2],
}

enum Cmd {
    Play(bool),
    Seek(f64),
    Sound(Sound),
    Speed(f64),
    Loop(bool),
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    frame: Mutex<Option<Frame>>,
}

/// Plays one file; dropping it stops everything.
pub struct Player {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
}

impl Player {
    /// `wake` is called when there is something new to draw.
    pub fn open(path: &Path, sound: Sound, wake: impl Fn() + Send + 'static) -> Option<Self> {
        ffmpeg::exe()?;
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared::default());
        let (s2, path) = (shared.clone(), path.to_path_buf());
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || run(&path, sound, &rx, &s2, &wake))
            .ok()?;
        Some(Self { tx, shared })
    }

    pub fn state(&self) -> State {
        self.shared
            .state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// The newest picture, once.
    pub fn frame(&self) -> Option<Frame> {
        self.shared.frame.lock().ok()?.take()
    }

    pub fn play(&self, on: bool) {
        let _ = self.tx.send(Cmd::Play(on));
    }
    pub fn seek(&self, to: f64) {
        let _ = self.tx.send(Cmd::Seek(to));
    }
    pub fn sound(&self, s: Sound) {
        let _ = self.tx.send(Cmd::Sound(s));
    }
    pub fn speed(&self, v: f64) {
        let _ = self.tx.send(Cmd::Speed(v));
    }
    pub fn repeat(&self, on: bool) {
        let _ = self.tx.send(Cmd::Loop(on));
    }
}

/// Ends its process when it goes.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(args: &[&str], path: &Path, out: &[&str]) -> Option<(Proc, std::process::ChildStdout)> {
    let mut child = ffmpeg::command()
        .ok()?
        // Only the file itself: a playlist dressed up as a video must not
        // make ffmpeg fetch other things.
        .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file"])
        .args(args)
        .arg("-i")
        .arg(path)
        .args(out)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let o = child.stdout.take();
    let p = Proc(child);
    Some((p, o?))
}

/// One PPM picture from the pipe (its size is in front of it).
fn read_ppm(r: &mut impl BufRead) -> Option<Frame> {
    let mut word = || -> Option<String> {
        let mut s = Vec::new();
        loop {
            let mut b = [0u8];
            r.read_exact(&mut b).ok()?;
            if b[0].is_ascii_whitespace() {
                break;
            }
            s.push(b[0]);
            if s.len() > 8 {
                return None;
            }
        }
        String::from_utf8(s).ok()
    };
    if word()? != "P6" {
        return None;
    }
    let (w, h, max) = (
        word()?.parse::<usize>().ok()?,
        word()?.parse::<usize>().ok()?,
        word()?,
    );
    if max != "255" || w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    let mut line = vec![0u8; w * 3];
    for _ in 0..h {
        r.read_exact(&mut line).ok()?;
        for p in line.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    Some(Frame { rgba, size: [w, h] })
}

/// The running sound: silence when the samples are late, so that the sound
/// card's thread never waits for a pipe.
struct Samples {
    rx: Receiver<Vec<i16>>,
    now: Vec<i16>,
    at: usize,
}

impl Iterator for Samples {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.at >= self.now.len() {
            match self.rx.try_recv() {
                Ok(v) => {
                    self.now = v;
                    self.at = 0;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => return Some(0.0),
                Err(_) => return None,
            }
        }
        let v = self.now.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        Some(f32::from(v) / 32768.0)
    }
}

impl rodio::Source for Samples {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        const TWO: rodio::ChannelCount = rodio::ChannelCount::new(2).unwrap();
        TWO
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        const HZ: rodio::SampleRate = rodio::SampleRate::new(RATE).unwrap();
        HZ
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// What decodes from one starting point on.
struct Decode {
    frames: Receiver<Frame>,
    _video: Proc,
    audio: Option<(Receiver<Vec<i16>>, Proc)>,
}

fn decode(path: &Path, at: f64, speed: f64, with_audio: bool) -> Option<Decode> {
    let ss = format!("{:.3}", at.max(0.0));
    let vf = format!(
        "fps={FPS},scale='trunc(iw*sar/2)*2':ih,setsar=1,\
         scale='min({MAX_W},iw)':'min({MAX_H},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
    );
    let (video, out) = start(
        &["-ss", &ss],
        path,
        &[
            "-an",
            "-sn",
            "-vf",
            &vf,
            "-f",
            "image2pipe",
            "-c:v",
            "ppm",
            "pipe:1",
        ],
    )?;
    // Two frames waiting are enough, and they are big.
    let (tx, frames) = bounded(2);
    std::thread::Builder::new()
        .name("video-frames".into())
        .spawn(move || {
            let mut r = BufReader::with_capacity(1 << 18, out);
            while let Some(f) = read_ppm(&mut r) {
                if tx.send(f).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    let audio = with_audio
        .then(|| {
            let af = format!("atempo={speed}");
            let hz = RATE.to_string();
            let (p, mut out) = start(
                &["-ss", &ss],
                path,
                &[
                    "-vn", "-sn", "-af", &af, "-f", "s16le", "-ar", &hz, "-ac", "2", "pipe:1",
                ],
            )?;
            let (tx, rx) = bounded(16);
            std::thread::Builder::new()
                .name("video-sound".into())
                .spawn(move || {
                    let mut buf = vec![0u8; 16 * 1024];
                    while out.read_exact(&mut buf).is_ok() {
                        let v = buf
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|b| i16::from_le_bytes(*b))
                            .collect();
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                })
                .ok()?;
            Some((rx, p))
        })
        .flatten();
    Some(Decode {
        frames,
        _video: video,
        audio,
    })
}

fn run(path: &Path, sound: Sound, rx: &Receiver<Cmd>, shared: &Shared, wake: &dyn Fn()) {
    let set = |f: &dyn Fn(&mut State)| {
        if let Ok(mut s) = shared.state.lock() {
            f(&mut s);
        }
    };
    let fail = |why: &str| {
        set(&|s| {
            s.error = Some(why.to_string());
            s.playing = false;
        });
        wake();
    };
    let long = PathBuf::from(path);
    let Ok(info) = ffmpeg::probe(&long) else {
        return fail("ffmpeg couldn't be started");
    };
    if !info.banner.contains("Video:") {
        return fail("There is no picture in this file");
    }
    let total = info.duration.unwrap_or(0.0);
    set(&|s| s.total = total);

    let mut sound = sound;
    let mut speed = 1.0f64;
    let mut repeat = false;
    let mut playing = true;
    let mut device: Option<rodio::MixerDeviceSink> = None;
    if info.has_audio
        && let Ok(mut d) = rodio::DeviceSinkBuilder::open_default_sink()
    {
        d.log_on_drop(false);
        device = Some(d);
    }
    let mut begin = 0.0f64; // decode from here (again)
    loop {
        // From here: one run of the decoders, until a seek or the end.
        let Some(d) = decode(&long, begin, speed, device.is_some()) else {
            return fail("ffmpeg couldn't be started");
        };
        let Decode {
            frames,
            _video,
            audio,
        } = d;
        let mut audio_proc = None;
        let voice = device.as_ref().zip(audio).map(|(dev, (srx, proc))| {
            audio_proc = Some(proc);
            let p = rodio::Player::connect_new(dev.mixer());
            p.pause();
            p.set_volume(sound.level());
            // Start with the first samples at hand, or the sound would lag
            // behind the picture for good.
            let first = srx
                .recv_timeout(Duration::from_millis(1500))
                .unwrap_or_default();
            p.append(Samples {
                rx: srx,
                now: first,
                at: 0,
            });
            p
        });
        // Media time = base + time since `since`, times the speed.
        let mut base = begin;
        let mut since: Option<Instant> = None;
        let mut n = 0u64;
        let mut due: Option<(f64, Frame)> = None;
        let mut shown_one = false;
        let mut finished = false;
        let next = loop {
            let mut next = None;
            // Commands; without anything to do, wait for one.
            let idle = finished || (!playing && shown_one);
            let mut cmd = if idle {
                match rx.recv_timeout(Duration::from_secs(60)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(_) => return,
                }
            } else {
                match rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(crossbeam_channel::TryRecvError::Empty) => None,
                    Err(_) => return,
                }
            };
            let clock = |since: Option<Instant>, base: f64, speed: f64| {
                base + since.map_or(0.0, |t| t.elapsed().as_secs_f64() * speed)
            };
            while let Some(c) = cmd {
                match c {
                    Cmd::Play(on) => {
                        if on && finished {
                            next = Some(0.0);
                        } else if on != playing {
                            base = clock(since, base, speed);
                            since = (on && shown_one).then(Instant::now);
                            if let Some(v) = &voice {
                                if on {
                                    v.play();
                                } else {
                                    v.pause();
                                }
                            }
                        }
                        playing = on;
                    }
                    Cmd::Seek(to) => {
                        next = Some(to.clamp(0.0, (total - 0.05).max(0.0)));
                    }
                    Cmd::Sound(s) => {
                        sound = s;
                        if let Some(v) = &voice {
                            v.set_volume(s.level());
                        }
                    }
                    Cmd::Speed(v) => {
                        // The sound is made for one speed: start again here.
                        if !finished {
                            next = next.or(Some(clock(since, base, speed)));
                        }
                        speed = v.clamp(0.5, 2.0);
                    }
                    Cmd::Loop(on) => repeat = on,
                }
                cmd = rx.try_recv().ok();
            }
            if next.is_some() {
                break next;
            }
            if finished {
                set(&|s| s.playing = false);
                continue;
            }
            let now = clock(since, base, speed);
            set(&|s| {
                s.playing = playing;
                s.pos = if total > 0.0 { now.min(total) } else { now };
            });
            if due.is_none() && (playing || !shown_one) {
                match frames.recv_timeout(Duration::from_millis(20)) {
                    Ok(f) => {
                        due = Some((begin + n as f64 / FPS, f));
                        n += 1;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(_) => {
                        if !shown_one && begin <= 0.0 {
                            return fail("This video can't be read");
                        }
                        finished = true;
                        if repeat && playing {
                            break Some(0.0);
                        }
                        let end = if total > 0.0 { total } else { now };
                        set(&|s| {
                            s.ended = true;
                            s.playing = false;
                            s.pos = end;
                        });
                        wake();
                        continue;
                    }
                }
            }
            let Some((t, _)) = &due else { continue };
            let wait = (t - now) / speed;
            if shown_one && wait > 0.0 {
                if playing {
                    std::thread::sleep(Duration::from_secs_f64(wait.min(0.02)));
                }
                continue;
            }
            // Far behind (a slow PC): skip this picture.
            let late = shown_one && wait < -0.25 && !frames.is_empty();
            if let Some((_, f)) = due.take()
                && !late
            {
                if let Ok(mut slot) = shared.frame.lock() {
                    *slot = Some(f);
                }
                if !shown_one {
                    shown_one = true;
                    if playing {
                        since = Some(Instant::now());
                        if let Some(v) = &voice {
                            v.play();
                        }
                    }
                    set(&|s| {
                        s.ready = true;
                        s.ended = false;
                    });
                }
                wake();
            }
        };
        if let Some(v) = voice {
            v.stop();
        }
        drop(audio_proc);
        begin = next.unwrap_or(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tests_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("swift-video-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn ppm() {
        let mut data = b"P6\n2 1\n255\n".to_vec();
        data.extend([1, 2, 3, 4, 5, 6]);
        data.extend(b"P6\n1 1\n255\n");
        data.extend([7, 8, 9]);
        let mut r = &data[..];
        let a = read_ppm(&mut r).unwrap();
        assert_eq!((a.size, a.rgba), ([2, 1], vec![1, 2, 3, 255, 4, 5, 6, 255]));
        assert_eq!(read_ppm(&mut r).unwrap().rgba, [7, 8, 9, 255]);
        assert!(read_ppm(&mut r).is_none());
        assert!(read_ppm(&mut &b"P6\n99999 9\n255\n"[..]).is_none());
    }

    /// A made-up clip: plays, jumps, pauses, ends. (No sound card needed.)
    #[test]
    fn plays_a_clip() {
        let Some(exe) = ffmpeg::exe() else { return };
        let dir = tests_dir();
        let clip = dir.join("clip #1.mp4");
        let made = std::process::Command::new(exe)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=size=320x240:rate=25:duration=3")
            .args(["-c:v", "mpeg4"])
            .arg(&clip)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let quiet = Sound {
            volume: 0.0,
            muted: true,
        };
        let p = Player::open(&clip, quiet, || {}).unwrap();
        let wait = |what: &str, f: &dyn Fn(&State) -> bool| {
            let t = Instant::now();
            while !f(&p.state()) {
                assert!(
                    t.elapsed() < Duration::from_secs(20),
                    "{what}: {:?}",
                    p.state()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait("plays", &|s| s.ready && s.playing && s.pos > 0.3);
        assert_eq!(p.frame().unwrap().size, [320, 240]);
        assert!((p.state().total - 3.0).abs() < 0.2);
        p.play(false);
        wait("pauses", &|s| !s.playing);
        std::thread::sleep(Duration::from_millis(100));
        let at = p.state().pos;
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(p.state().pos, at);
        let _ = p.frame();
        p.seek(2.0);
        wait("jumps", &|s| s.pos >= 2.0);
        p.speed(2.0);
        p.play(true);
        wait("ends", &|s| s.ended);
        p.play(true);
        wait("starts again", &|s| s.playing && s.pos < 1.5);
        assert!(Player::open(&dir.join("no.mp4"), quiet, || {}).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
