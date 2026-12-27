//! Find and run ffmpeg with progress and cancel (ported from Shiftdial).
//! ffmpeg is an external program: next to swift.exe (the Store package
//! bundles it), in a `bin` folder beside it, or on PATH.

use super::{Ctx, Error, Output, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// `SWIFT_FFMPEG` (tests), next to swift.exe, `bin\` beside it, then PATH.
pub fn exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SWIFT_FFMPEG") {
        return Some(PathBuf::from(p));
    }
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        for p in [dir.join(name), dir.join("bin").join(name)] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    crate::platform::which("ffmpeg", &[])
}

pub(crate) fn command() -> Result<Command> {
    let exe = exe().ok_or_else(|| {
        Error::Msg("ffmpeg isn't installed. Put ffmpeg.exe next to swift.exe or on PATH.".into())
    })?;
    let mut c = Command::new(exe);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(c)
}

/// What ffmpeg's banner says about a file (no ffprobe needed).
#[derive(Debug, Default, Clone)]
pub struct Probe {
    pub duration: Option<f64>,
    pub has_audio: bool,
    pub banner: String,
}

pub fn probe(src: &Path) -> Result<Probe> {
    let out = command()?
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(src)
        .output()?;
    Ok(parse_probe(&String::from_utf8_lossy(&out.stderr)))
}

pub fn parse_probe(banner: &str) -> Probe {
    let duration = banner.find("Duration: ").and_then(|i| {
        let t = banner[i + 10..].split([',', ' ']).next()?;
        let mut parts = t.split(':');
        let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
        Some(
            h.parse::<f64>().ok()? * 3600.0
                + m.parse::<f64>().ok()? * 60.0
                + s.parse::<f64>().ok()?,
        )
    });
    Probe {
        duration,
        has_audio: banner
            .lines()
            .any(|l| l.contains("Stream #") && l.contains("Audio:")),
        banner: banner.to_string(),
    }
}

/// Run ffmpeg with `args` (inputs ... output), reporting progress against
/// `duration` seconds. Killed if the job is cancelled.
pub fn run(args: &[String], duration: Option<f64>, ctx: &Ctx, stage: &str) -> Result<()> {
    let mut child = command()?
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-progress",
            "pipe:1",
            "-nostats",
        ])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    // stderr on its own thread so a chatty ffmpeg can't block on a full pipe.
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let (tx, rx) = crossbeam_channel::unbounded::<f64>();
    let out_thread = std::thread::spawn(move || {
        if let Some(o) = stdout {
            for line in BufReader::new(o).lines().map_while(std::result::Result::ok) {
                if let Some(v) = line.strip_prefix("out_time_us=")
                    && let Ok(us) = v.trim().parse::<f64>()
                {
                    let _ = tx.send(us / 1e6);
                }
            }
        }
    });
    let status = loop {
        if ctx.cancel.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_thread.join();
            let _ = err_thread.join();
            return Err(Error::Cancelled);
        }
        while let Ok(t) = rx.try_recv() {
            if let Some(d) = duration.filter(|d| *d > 0.0) {
                ctx.report((t / d) as f32, stage);
            }
        }
        match child.try_wait()? {
            Some(s) => break s,
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let _ = out_thread.join();
    let err = err_thread.join().unwrap_or_default();
    ctx.check()?;
    if !status.success() {
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        return Err(Error::Msg(format!(
            "ffmpeg failed: {}",
            if last.is_empty() {
                status.to_string()
            } else {
                last.to_string()
            }
        )));
    }
    ctx.report(1.0, stage);
    Ok(())
}

/// A pass: ffmpeg args and the seconds it covers (for the progress bar).
pub type Pass = (Vec<String>, Option<f64>);

pub fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// For each file: probe it, build its pass(es) writing to the tmp output,
/// run them, commit the output.
pub fn each(
    paths: &[PathBuf],
    ctx: &Ctx,
    label: &str,
    out_ext: impl Fn(&Path) -> String,
    passes: impl Fn(&Path, &Probe, &Path) -> Result<Vec<Pass>>,
) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    let n = paths.len().max(1) as f32;
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        let info = probe(src)?;
        let out = Output::next_to(src, &out_ext(src));
        let runs = passes(src, &info, &out.tmp)?;
        let k_n = runs.len().max(1) as f32;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stage = format!("{name}: {label}");
        for (k, (args, seconds)) in runs.iter().enumerate() {
            // Map this pass's 0..1 onto the whole job.
            let sub = Ctx::default();
            let base = (i as f32 + k as f32 / k_n) / n;
            let span = 1.0 / (k_n * n);
            let done = std::sync::atomic::AtomicBool::new(false);
            let watch = std::thread::scope(|scope| {
                let h = scope.spawn(|| {
                    while !done.load(Relaxed) {
                        if ctx.cancel.load(Relaxed) {
                            sub.cancel.store(true, Relaxed);
                        }
                        ctx.report(base + sub.fraction() * span, &stage);
                        std::thread::sleep(Duration::from_millis(100));
                    }
                });
                let r = run(args, *seconds, &sub, &stage);
                done.store(true, Relaxed);
                let _ = h.join();
                r
            });
            watch?;
        }
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

/// One run per file: `-i src <out_args> out`. `ext` when it differs from
/// the format (hevc -> mp4).
pub fn convert_each(
    paths: &[PathBuf],
    fmt: &str,
    out_args: &[&str],
    ctx: &Ctx,
    ext: Option<&str>,
) -> Result<Vec<PathBuf>> {
    let ext = ext.unwrap_or(fmt).to_string();
    each(
        paths,
        ctx,
        &format!("→ {}", fmt.to_ascii_uppercase()),
        |_| ext.clone(),
        |src, info, out| {
            let mut a = vec!["-i".to_string(), s(src)];
            a.extend(out_args.iter().map(|x| x.to_string()));
            a.push(s(out));
            Ok(vec![(a, info.duration)])
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_banner() {
        let b = "Input #0, mov,mp4, from 'a.mp4':\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1 kb/s\n  \
                 Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 1920x1080 [SAR 1:1 DAR 16:9], 30 fps\n  \
                 Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo\n";
        let p = parse_probe(b);
        assert_eq!(p.duration, Some(62.5));
        assert!(p.has_audio);
        let none = parse_probe("Input #0, wav\n  Duration: N/A\n");
        assert_eq!(none.duration, None);
        assert!(!none.has_audio);
    }
}
