//! Video, audio and subtitles via ffmpeg (ported from Shiftdial's
//! video.py, audio.py and subs.py; same encoder settings).

use super::ffmpeg::{self, Pass, Probe, s};
use super::{Ctx, Error, Output, Params, Result, num};
use std::path::{Path, PathBuf};

const MAP: [&str; 4] = ["-map", "0:v:0", "-map", "0:a:0?"];
/// H.264 4:2:0 needs even dimensions.
const EVEN: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";
const AUDIO_KBPS: u32 = 128;
/// First audio stream only; drops cover art, fails clearly if no audio.
const A: [&str; 4] = ["-vn", "-map", "0:a:0", "-c:a"];

fn audio_args(fmt: &str) -> Option<Vec<&'static str>> {
    let rest: &[&str] = match fmt {
        "mp3" => &["libmp3lame", "-q:a", "2"],
        "wav" => &["pcm_s16le"],
        "flac" => &["flac"],
        "ogg" => &["libvorbis", "-q:a", "5"],
        "m4a" | "aac" => &["aac", "-b:a", "192k"],
        "opus" => &["libopus", "-b:a", "128k"],
        "aiff" => &["pcm_s16be"],
        "alac" => &["alac"],
        "wma" => &["wmav2", "-b:a", "192k"],
        _ => return None,
    };
    let mut v = A.to_vec();
    v.extend(rest);
    Some(v)
}

/// Encoder args for a video container (`crf` overrides the quality).
fn codec(ext: &str, crf: Option<u32>) -> Vec<String> {
    let v: Vec<String> = if ext == "webm" {
        let crf = crf.unwrap_or(32).to_string();
        [
            "-c:v",
            "libvpx-vp9",
            "-crf",
            &crf,
            "-b:v",
            "0",
            "-row-mt",
            "1",
            "-deadline",
            "good",
            "-cpu-used",
            "4",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "libopus",
            "-b:a",
            "128k",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect()
    } else {
        let crf = crf.unwrap_or(23).to_string();
        [
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            &crf,
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-movflags",
            "+faststart",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect()
    };
    v
}

fn video_args(fmt: &str) -> Option<Vec<String>> {
    let st = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let with_map = |rest: Vec<String>| {
        let mut v = st(&MAP);
        v.extend(rest);
        v
    };
    Some(match fmt {
        "mp4" | "mov" => with_map([st(&["-vf", EVEN]), codec(fmt, None)].concat()),
        "webm" => with_map(codec("webm", None)),
        "mkv" => {
            // Matroska: no faststart flag.
            let mut c = codec("mkv", None);
            c.truncate(c.len() - 2);
            with_map([st(&["-vf", EVEN]), c].concat())
        }
        // Palette made and used in one filter graph keeps GIF colours decent.
        "gif" => st(&[
            "-an",
            "-vf",
            "fps=12,scale='min(480,iw)':-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse",
            "-loop",
            "0",
        ]),
        "mp3" => audio_args("mp3")?.iter().map(|x| x.to_string()).collect(),
        // hvc1: plays on Apple devices.
        "hevc" => with_map(st(&[
            "-vf",
            EVEN,
            "-c:v",
            "libx265",
            "-preset",
            "medium",
            "-crf",
            "26",
            "-pix_fmt",
            "yuv420p",
            "-tag:v",
            "hvc1",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-movflags",
            "+faststart",
        ])),
        "av1" => with_map(st(&[
            "-vf",
            EVEN,
            "-c:v",
            "libaom-av1",
            "-crf",
            "32",
            "-b:v",
            "0",
            "-cpu-used",
            "6",
            "-row-mt",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-movflags",
            "+faststart",
        ])),
        "avi" => with_map(st(&[
            "-vf",
            EVEN,
            "-c:v",
            "mpeg4",
            "-q:v",
            "3",
            "-c:a",
            "libmp3lame",
            "-q:a",
            "3",
        ])),
        "apng" => st(&[
            "-an",
            "-vf",
            "fps=12,scale='min(480,iw)':-1:flags=lanczos",
            "-plays",
            "0",
            "-f",
            "apng",
        ]),
        _ => return None,
    })
}

fn out_ext(fmt: &str) -> Option<&'static str> {
    match fmt {
        "hevc" | "av1" => Some("mp4"),
        "apng" => Some("png"),
        "alac" => Some("m4a"),
        _ => None,
    }
}

pub fn convert(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let video = super::kind_of_all(paths) == "video";
    let args: Vec<String> = if video {
        video_args(fmt)
    } else {
        audio_args(fmt).map(|v| v.iter().map(|x| x.to_string()).collect())
    }
    .ok_or_else(|| Error::Msg(format!("Can't make {}", fmt.to_ascii_uppercase())))?;
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ffmpeg::convert_each(paths, fmt, &refs, ctx, out_ext(fmt))
}

/// Subtitles: re-saved as UTF-8 first (old files are often Windows-1252).
pub fn convert_subs(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stage = format!("{name} → {}", fmt.to_ascii_uppercase());
        ctx.report(i as f32 / paths.len() as f32, &stage);
        let text = read_text(&std::fs::read(src)?);
        let tmp_dir = std::env::temp_dir().join(format!("swift-subs-{}-{i}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir)?;
        let clean = tmp_dir.join(format!("in.{}", super::ext_of(src)));
        std::fs::write(&clean, text)?;
        let out = Output::next_to(src, fmt);
        let r = ffmpeg::run(&["-i".into(), s(&clean), s(&out.tmp)], None, ctx, &stage);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        r?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

/// UTF-8 (with or without BOM), UTF-16 with BOM, else Windows-1252.
pub fn read_text(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |le: bool, rest: &[u8]| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(true, rest);
    }
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(false, rest);
    }
    match std::str::from_utf8(b) {
        Ok(t) => t.to_string(),
        Err(_) => b.iter().map(|&c| cp1252(c)).collect(),
    }
}

fn cp1252(c: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match c {
        0x80..=0x9F => HIGH[(c - 0x80) as usize],
        _ => c as char,
    }
}

// ---------------------------------------------------------------------------
// Tools.

/// Tools keep MP4/MOV/WEBM; other containers become MP4.
fn same_video_ext(src: &Path) -> String {
    let e = super::ext_of(src);
    if matches!(e.as_str(), "mp4" | "mov" | "webm") {
        e
    } else {
        "mp4".into()
    }
}

/// Tools keep the audio format when ffmpeg can encode it; else M4A.
fn same_audio_ext(src: &Path) -> String {
    let e = super::ext_of(src);
    if audio_args(&e).is_some() {
        e
    } else {
        "m4a".into()
    }
}

#[derive(Default)]
struct Reencode<'a> {
    label: &'a str,
    vf: String,
    af: String,
    before: Vec<String>,
    after: Vec<String>,
    seconds: Option<f64>,
    crf: Option<u32>,
}

/// Re-encode each video with optional filters, keeping its container.
fn reencode_video(paths: &[PathBuf], ctx: &Ctx, r: Reencode) -> Result<Vec<PathBuf>> {
    ffmpeg::each(paths, ctx, r.label, same_video_ext, |src, info, out| {
        let ext = super::ext_of(out);
        let mut a = r.before.clone();
        a.extend(["-i".into(), s(src)]);
        a.extend(r.after.clone());
        a.extend(MAP.iter().map(|x| x.to_string()));
        let vf: Vec<&str> = [r.vf.as_str(), EVEN]
            .into_iter()
            .filter(|f| !f.is_empty())
            .collect();
        a.extend(["-vf".into(), vf.join(",")]);
        if !r.af.is_empty() && info.has_audio {
            a.extend(["-af".into(), r.af.clone()]);
        }
        a.extend(codec(&ext, r.crf));
        a.push(s(out));
        Ok(vec![(a, r.seconds.or(info.duration))])
    })
}

fn reencode_audio(
    paths: &[PathBuf],
    ctx: &Ctx,
    label: &str,
    extra: &[String],
    before: &[String],
    seconds: Option<f64>,
) -> Result<Vec<PathBuf>> {
    ffmpeg::each(paths, ctx, label, same_audio_ext, |src, info, out| {
        let ext = super::ext_of(out);
        let mut a = before.to_vec();
        a.extend(["-i".into(), s(src)]);
        a.extend(
            audio_args(&ext)
                .unwrap_or_default()
                .iter()
                .map(|x| x.to_string()),
        );
        a.extend(extra.iter().cloned());
        a.push(s(out));
        Ok(vec![(a, seconds.or(info.duration))])
    })
}

/// atempo takes 0.5..100 per instance; chain halves for slower speeds.
pub fn atempo_chain(mut factor: f64) -> String {
    let mut parts = Vec::new();
    while factor < 0.5 {
        parts.push("atempo=0.5".to_string());
        factor /= 0.5;
    }
    parts.push(format!("atempo={}", trim_num(factor)));
    parts.join(",")
}

fn trim_num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn trim_range(p: &Params) -> Result<(f64, f64)> {
    let (start, end) = (num(p, "start", 0.0), num(p, "end", -1.0));
    if !(0.0 <= start && start < end) {
        return Err(Error::Msg(format!("Bad trim range {start}..{end}")));
    }
    Ok((start, end))
}

pub fn tool(paths: &[PathBuf], id: &str, p: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let f3 = |v: f64| format!("{v:.3}");
    match id {
        "video:trim" => {
            let (start, end) = trim_range(p)?;
            reencode_video(
                paths,
                ctx,
                Reencode {
                    label: "Trim",
                    before: vec!["-ss".into(), f3(start)],
                    after: vec!["-t".into(), f3(end - start)],
                    seconds: Some(end - start),
                    ..Default::default()
                },
            )
        }
        "video:speed" => {
            let factor = num(p, "factor", 2.0);
            if !(0.1..=16.0).contains(&factor) {
                return Err("Speed must be between 0.1x and 16x".into());
            }
            reencode_video(
                paths,
                ctx,
                Reencode {
                    label: &format!("Speed ×{}", trim_num(factor)),
                    vf: format!("setpts=PTS/{}", trim_num(factor)),
                    af: atempo_chain(factor),
                    ..Default::default()
                },
            )
        }
        "video:mute" => ffmpeg::each(
            paths,
            ctx,
            "Mute",
            |src| {
                let e = super::ext_of(src);
                if e.is_empty() { "mp4".into() } else { e }
            },
            |src, info, out| {
                Ok(vec![(
                    vec![
                        "-i".into(),
                        s(src),
                        "-map".into(),
                        "0:v".into(),
                        "-c".into(),
                        "copy".into(),
                        "-an".into(),
                        s(out),
                    ],
                    info.duration,
                )])
            },
        ),
        "video:frame" => {
            let t = num(p, "time", 0.0).max(0.0);
            ffmpeg::each(
                paths,
                ctx,
                "Frame",
                |_| "png".into(),
                |src, info, out| {
                    // At or after the last frame a seek finds nothing: read the
                    // final seconds and keep overwriting one image instead.
                    let a: Vec<String> = if info.duration.is_some_and(|d| t > d - 0.5) {
                        ["-sseof", "-3", "-i", &s(src), "-update", "1", &s(out)]
                            .map(String::from)
                            .to_vec()
                    } else {
                        [
                            "-ss",
                            &f3(t),
                            "-i",
                            &s(src),
                            "-frames:v",
                            "1",
                            "-update",
                            "1",
                            &s(out),
                        ]
                        .map(String::from)
                        .to_vec()
                    };
                    Ok(vec![(a, None)])
                },
            )
        }
        "video:scale" => {
            let h = num(p, "height", 720.0) as u32;
            if !(120..=4320).contains(&h) {
                return Err(Error::Msg(format!("Height {h} is out of range")));
            }
            reencode_video(
                paths,
                ctx,
                Reencode {
                    label: &format!("Resize to {h}p"),
                    vf: format!("scale=-2:{h}:flags=lanczos"),
                    ..Default::default()
                },
            )
        }
        "video:subs" => ffmpeg::each(
            paths,
            ctx,
            "Subtitles",
            |_| "srt".into(),
            |src, info: &Probe, out| {
                if !info.banner.contains("Subtitle:") {
                    let name = src
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    return Err(Error::Msg(format!("{name} has no subtitle track")));
                }
                Ok(vec![(
                    ["-i", &s(src), "-map", "0:s:0", "-c:s", "srt", &s(out)]
                        .map(String::from)
                        .to_vec(),
                    None,
                )])
            },
        ),
        "video:crop" => {
            let b = box_param(p)?;
            reencode_video(
                paths,
                ctx,
                Reencode {
                    label: "Crop",
                    vf: format!(
                        "crop=iw*{:.6}:ih*{:.6}:iw*{:.6}:ih*{:.6}",
                        b[2] - b[0],
                        b[3] - b[1],
                        b[0],
                        b[1]
                    ),
                    ..Default::default()
                },
            )
        }
        "video:compress" => compress_video(paths, p, ctx),
        "audio:trim" => {
            let (start, end) = trim_range(p)?;
            reencode_audio(
                paths,
                ctx,
                "Trim",
                &["-t".into(), f3(end - start)],
                &["-ss".into(), f3(start)],
                Some(end - start),
            )
        }
        // EBU R128 loudness to -16 LUFS; it resamples, so pin 48 kHz.
        "audio:normalize" => reencode_audio(
            paths,
            ctx,
            "Normalize",
            &[
                "-af".into(),
                "loudnorm=I=-16:TP=-1.5:LRA=11".into(),
                "-ar".into(),
                "48000".into(),
            ],
            &[],
            None,
        ),
        "audio:mono" => reencode_audio(paths, ctx, "Mono", &["-ac".into(), "1".into()], &[], None),
        "audio:stereo" => {
            reencode_audio(paths, ctx, "Stereo", &["-ac".into(), "2".into()], &[], None)
        }
        _ => Err(Error::Msg(format!("Unknown tool {id}"))),
    }
}

/// "box" = "x0,y0,x1,y1" fractions of the frame.
pub fn box_param(p: &Params) -> Result<[f64; 4]> {
    let v: Vec<f64> = p
        .get("box")
        .map(|b| b.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();
    match v.as_slice() {
        [x0, y0, x1, y1]
            if 0.0 <= *x0 && x0 < x1 && *x1 <= 1.0 && 0.0 <= *y0 && y0 < y1 && *y1 <= 1.0 =>
        {
            Ok([*x0, *y0, *x1, *y1])
        }
        _ => Err(Error::Msg("Bad crop box".into())),
    }
}

/// mode "crf" (18 best .. 40 smallest) or "size" (target_mb, two-pass MP4).
fn compress_video(paths: &[PathBuf], p: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    if p.get("mode").map_or("crf", String::as_str) == "crf" {
        return reencode_video(
            paths,
            ctx,
            Reencode {
                label: "Compress",
                crf: Some(num(p, "crf", 28.0) as u32),
                ..Default::default()
            },
        );
    }
    let target_mb = num(p, "target_mb", 25.0);
    let log_dir = std::env::temp_dir().join(format!("swift-2pass-{}", std::process::id()));
    std::fs::create_dir_all(&log_dir)?;
    let log = s(&log_dir.join("pass"));
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let r = ffmpeg::each(
        paths,
        ctx,
        &format!("Compress to {} MB", trim_num(target_mb)),
        |_| "mp4".into(),
        |src, info, out| -> Result<Vec<Pass>> {
            let dur = info
                .duration
                .ok_or_else(|| Error::Msg(format!("Can't read the length of {}", src.display())))?;
            let audio = if info.has_audio { AUDIO_KBPS } else { 0 };
            let video_kbps = (target_mb * 8.0 * 1024.0 / dur) as i64 - audio as i64;
            if video_kbps < 50 {
                return Err(Error::Msg(format!(
                    "{} MB is too small for {dur:.0} s of video",
                    trim_num(target_mb)
                )));
            }
            let common: Vec<String> = [
                "-i",
                &s(src),
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-vf",
                EVEN,
                "-c:v",
                "libx264",
                "-preset",
                "medium",
                "-b:v",
                &format!("{video_kbps}k"),
                "-pix_fmt",
                "yuv420p",
                "-passlogfile",
                &log,
            ]
            .map(String::from)
            .to_vec();
            let mut first = common.clone();
            first.extend(["-pass", "1", "-an", "-f", "null", null].map(String::from));
            let mut second = common;
            second.extend(
                [
                    "-pass",
                    "2",
                    "-c:a",
                    "aac",
                    "-b:a",
                    &format!("{AUDIO_KBPS}k"),
                    "-movflags",
                    "+faststart",
                    &s(out),
                ]
                .map(String::from),
            );
            Ok(vec![(first, Some(dur)), (second, Some(dur))])
        },
    );
    let _ = std::fs::remove_dir_all(&log_dir);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_chain() {
        assert_eq!(atempo_chain(2.0), "atempo=2");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.5");
        assert_eq!(atempo_chain(0.3), "atempo=0.5,atempo=0.6");
    }

    #[test]
    fn decodes_old_subtitles() {
        assert_eq!(read_text(b"caf\xe9 \x93hi\x94"), "café “hi”");
        assert_eq!(read_text("ok ü".as_bytes()), "ok ü");
        assert_eq!(read_text(&[0xEF, 0xBB, 0xBF, b'a']), "a");
        assert_eq!(read_text(&[0xFF, 0xFE, b'a', 0]), "a");
    }

    #[test]
    fn crop_box_checks() {
        let mut p = Params::new();
        p.insert("box".into(), "0.1,0.2,0.9,1".into());
        assert_eq!(box_param(&p).unwrap(), [0.1, 0.2, 0.9, 1.0]);
        p.insert("box".into(), "0.5,0,0.4,1".into());
        assert!(box_param(&p).is_err());
    }

    #[test]
    fn args_for_every_listed_format() {
        for f in [
            "mp4", "hevc", "av1", "webm", "mkv", "mov", "avi", "gif", "apng", "mp3",
        ] {
            assert!(video_args(f).is_some(), "{f}");
        }
        for f in [
            "mp3", "m4a", "aac", "opus", "ogg", "flac", "wav", "aiff", "alac", "wma",
        ] {
            assert!(audio_args(f).is_some(), "{f}");
        }
    }

    /// End to end with a real ffmpeg (skipped when there's none).
    #[test]
    fn converts_and_trims_with_ffmpeg() {
        if ffmpeg::exe().is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("swift-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("tone.wav");
        let ok = std::process::Command::new(ffmpeg::exe().unwrap())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=2",
            ])
            .arg(&src)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }
        let ctx = Ctx::default();
        let out =
            super::super::run(std::slice::from_ref(&src), "mp3", &Params::new(), &ctx).unwrap();
        assert_eq!(out, vec![d.join("tone.mp3")]);
        assert!(std::fs::metadata(&out[0]).unwrap().len() > 1000);
        let mut p = Params::new();
        p.insert("start".into(), "0.5".into());
        p.insert("end".into(), "1.5".into());
        let trimmed =
            super::super::run(std::slice::from_ref(&src), "audio:trim", &p, &ctx).unwrap();
        assert_eq!(trimmed, vec![d.join("tone (1).wav")]);
        let info = ffmpeg::probe(&trimmed[0]).unwrap();
        assert!(
            (info.duration.unwrap() - 1.0).abs() < 0.1,
            "{:?}",
            info.duration
        );
        // No tmp files left behind.
        assert!(
            std::fs::read_dir(&d).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp."))
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
