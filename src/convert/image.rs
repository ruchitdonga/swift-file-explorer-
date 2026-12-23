//! Images (ported from Shiftdial's image.py; Pillow -> the image crate).
//! The image crate reads PNG, JPG, WEBP, GIF, BMP, ICO and writes PNG, JPG,
//! GIF, BMP, ICO. ffmpeg (already needed for video) reads HEIC, AVIF, TIFF,
//! TGA, PSD, QOI, DDS, JPEG 2000 and writes AVIF, TIFF and lossy WEBP.
//! Camera RAW: the full-size JPEG most cameras embed. EXIF rotation is
//! applied on load.

use super::{Ctx, Error, Output, Params, Result, num};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, RgbaImage};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

const WRITABLE: [&str; 8] = ["png", "jpg", "webp", "gif", "bmp", "ico", "avif", "tiff"];
/// Written by ffmpeg.
const VIA_FFMPEG: [&str; 2] = ["avif", "tiff"];
const JPEG_QUALITY: u8 = 92;

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Open, apply EXIF rotation. First frame only.
pub fn load(src: &Path) -> Result<DynamicImage> {
    let ext = super::ext_of(src);
    if super::CAMERA_RAW.split(' ').any(|r| r == ext) {
        return raw_preview(&std::fs::read(src)?)
            .ok_or_else(|| Error::Msg(format!("{} has no preview Swift can read", name_of(src))));
    }
    match load_native(src) {
        Ok(im) => Ok(im),
        // Formats the image crate doesn't read here: ffmpeg does.
        Err(e) => ffmpeg_decode(src).map_err(|_| e),
    }
}

fn load_native(src: &Path) -> Result<DynamicImage> {
    let bad = |e: image::ImageError| Error::Msg(format!("Can't read {}: {e}", name_of(src)));
    let mut dec = ImageReader::open(src)?
        .with_guessed_format()?
        .into_decoder()
        .map_err(bad)?;
    let orientation = dec.orientation().map_err(bad)?;
    let mut im = DynamicImage::from_decoder(dec).map_err(bad)?;
    im.apply_orientation(orientation);
    Ok(im)
}

/// The first frame as decoded by ffmpeg (PNG through a pipe).
fn ffmpeg_decode(src: &Path) -> Result<DynamicImage> {
    let exe = super::ffmpeg::exe().ok_or("ffmpeg isn't installed")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output()?;
    if out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(Error::Msg(format!(
            "Can't read {}: {}",
            name_of(src),
            err.lines().last().unwrap_or("unknown format")
        )));
    }
    image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)
        .map_err(|e| Error::Msg(format!("Can't read {}: {e}", name_of(src))))
}

/// Camera RAW: the largest JPEG embedded in the file (most cameras store a
/// full-size preview next to the sensor data).
pub fn raw_preview(data: &[u8]) -> Option<DynamicImage> {
    let mut best: Option<DynamicImage> = None;
    let mut tries = 0;
    let mut i = 0;
    while i + 3 < data.len() && tries < 64 {
        if data[i] == 0xFF && data[i + 1] == 0xD8 && data[i + 2] == 0xFF {
            tries += 1;
            if let Ok(im) =
                image::load_from_memory_with_format(&data[i..], image::ImageFormat::Jpeg)
                && best
                    .as_ref()
                    .is_none_or(|b| im.width() * im.height() > b.width() * b.height())
            {
                best = Some(im);
            }
        }
        i += 1;
    }
    best
}

/// AVIF, TIFF and lossy WEBP through ffmpeg (via a temporary PNG).
fn ffmpeg_encode(im: &DynamicImage, path: &Path, ext: &str, quality: Option<u8>) -> Result<()> {
    let exe = super::ffmpeg::exe().ok_or("ffmpeg isn't installed")?;
    let tmp = path.with_extension("swift-in.png");
    im.to_rgba8()
        .save_with_format(&tmp, image::ImageFormat::Png)
        .map_err(|e| Error::Msg(e.to_string()))?;
    let alpha = im.color().has_alpha();
    let q = quality.unwrap_or(match ext {
        "avif" => 80,
        _ => 90,
    }) as u32;
    let args: Vec<String> = match ext {
        "avif" => {
            let crf = ((100 - q.min(100)) as f32 * 0.63).round() as u32;
            [
                "-c:v",
                "libaom-av1",
                "-still-picture",
                "1",
                "-crf",
                &crf.to_string(),
                "-cpu-used",
                "6",
                "-pix_fmt",
                if alpha { "yuva420p" } else { "yuv420p" },
                "-f",
                "avif",
            ]
            .map(String::from)
            .to_vec()
        }
        "webp" => [
            "-c:v",
            "libwebp",
            "-quality",
            &q.to_string(),
            "-compression_level",
            "4",
            "-f",
            "webp",
        ]
        .map(String::from)
        .to_vec(),
        _ => [
            "-c:v",
            "tiff",
            "-compression_algo",
            "deflate",
            "-f",
            "image2",
            "-update",
            "1",
        ]
        .map(String::from)
        .to_vec(),
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i"])
        .arg(&tmp)
        .args(["-frames:v", "1"])
        .args(&args)
        .arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output();
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if !out.status.success() || !path.exists() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(Error::Msg(format!(
            "Can't save {}: {}",
            ext.to_ascii_uppercase(),
            err.lines().last().unwrap_or("ffmpeg failed")
        )));
    }
    Ok(())
}

/// Transparency onto white, for formats without alpha.
fn flatten(im: &DynamicImage) -> DynamicImage {
    if !im.color().has_alpha() {
        return im.clone();
    }
    let rgba = im.to_rgba8();
    let mut out = image::RgbImage::new(rgba.width(), rgba.height());
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = p[3] as u32;
        for c in 0..3 {
            o[c] = ((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
    }
    DynamicImage::ImageRgb8(out)
}

/// Tools keep the format when Swift can write it; others become JPG.
fn same_ext(src: &Path) -> String {
    let e = super::ext_of(src);
    let e = match e.as_str() {
        "jpeg" | "jfif" => "jpg".to_string(),
        "tif" => "tiff".to_string(),
        _ => e,
    };
    if WRITABLE.contains(&e.as_str()) {
        e
    } else {
        "jpg".into()
    }
}

fn save(im: &DynamicImage, path: &Path, ext: &str, quality: Option<u8>) -> Result<()> {
    if VIA_FFMPEG.contains(&ext) {
        return ffmpeg_encode(im, path, ext, quality);
    }
    // WEBP: lossy at Shiftdial's quality through ffmpeg when it can; the
    // image crate's lossless encoder otherwise.
    if ext == "webp"
        && super::ffmpeg::exe().is_some()
        && ffmpeg_encode(im, path, "webp", quality).is_ok()
    {
        return Ok(());
    }
    let enc_err = |e: image::ImageError| Error::Msg(format!("Can't save {ext}: {e}"));
    let mut w = BufWriter::new(std::fs::File::create(path)?);
    match ext {
        "jpg" => {
            let rgb = flatten(im).to_rgb8();
            JpegEncoder::new_with_quality(&mut w, quality.unwrap_or(JPEG_QUALITY))
                .write_image(
                    &rgb,
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(enc_err)?;
        }
        "png" => {
            let rgba = im.to_rgba8();
            let (color, data): (image::ExtendedColorType, Vec<u8>) = if im.color().has_alpha() {
                (image::ExtendedColorType::Rgba8, rgba.into_raw())
            } else {
                (image::ExtendedColorType::Rgb8, im.to_rgb8().into_raw())
            };
            PngEncoder::new_with_quality(&mut w, CompressionType::Best, FilterType::Adaptive)
                .write_image(&data, im.width(), im.height(), color)
                .map_err(enc_err)?;
        }
        "webp" => {
            let rgba = im.to_rgba8();
            image::codecs::webp::WebPEncoder::new_lossless(&mut w)
                .write_image(
                    &rgba,
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(enc_err)?;
        }
        "bmp" => {
            flatten(im)
                .write_to(&mut w, image::ImageFormat::Bmp)
                .map_err(enc_err)?;
        }
        "gif" => {
            DynamicImage::ImageRgba8(im.to_rgba8())
                .write_to(&mut w, image::ImageFormat::Gif)
                .map_err(enc_err)?;
        }
        "ico" => save_ico(im, &mut w).map_err(enc_err)?,
        _ => {
            return Err(Error::Msg(format!(
                "Can't write {}",
                ext.to_ascii_uppercase()
            )));
        }
    }
    use std::io::Write;
    w.flush()?;
    Ok(())
}

/// Square, at most 256 px, every standard size up to that.
fn save_ico(im: &DynamicImage, w: &mut impl std::io::Write) -> image::ImageResult<()> {
    let side = im.width().max(im.height());
    let mut canvas = RgbaImage::new(side, side);
    image::imageops::overlay(
        &mut canvas,
        &im.to_rgba8(),
        ((side - im.width()) / 2) as i64,
        ((side - im.height()) / 2) as i64,
    );
    let top = side.min(256);
    let mut frames = Vec::new();
    for s in [16u32, 24, 32, 48, 64, 128, 256] {
        if s > top {
            break;
        }
        let small = image::imageops::resize(&canvas, s, s, image::imageops::FilterType::Lanczos3);
        frames.push(image::codecs::ico::IcoFrame::as_png(
            small.as_raw(),
            s,
            s,
            image::ExtendedColorType::Rgba8,
        )?);
    }
    image::codecs::ico::IcoEncoder::new(w).encode_images(&frames)
}

/// Load each image, `edit` it, save next to the source.
fn each(
    paths: &[PathBuf],
    ctx: &Ctx,
    label: &str,
    edit: impl Fn(DynamicImage) -> Result<DynamicImage>,
    ext_for: impl Fn(&Path) -> String,
    quality: Option<u8>,
) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    let n = paths.len().max(1) as f32;
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        let name = name_of(src);
        ctx.report(i as f32 / n, &format!("{name}: {label}"));
        let im = load(src)?;
        ctx.report((i as f32 + 0.35) / n, &format!("{name}: {label}"));
        let im = edit(im)?;
        ctx.check()?;
        ctx.report((i as f32 + 0.6) / n, &format!("{name}: saving"));
        let ext = ext_for(src);
        let out = Output::next_to(src, &ext);
        save(&im, &out.tmp, &ext, quality)?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

pub fn convert(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    if !WRITABLE.contains(&fmt) {
        return Err(Error::Msg(format!(
            "Swift can't write {} yet",
            fmt.to_ascii_uppercase()
        )));
    }
    let f = fmt.to_string();
    each(
        paths,
        ctx,
        &format!("→ {}", fmt.to_ascii_uppercase()),
        Ok,
        |_| f.clone(),
        None,
    )
}

fn lanczos(im: &DynamicImage, w: u32, h: u32) -> DynamicImage {
    im.resize_exact(w.max(1), h.max(1), image::imageops::FilterType::Lanczos3)
}

/// "x0,y0,x1,y1" fractions -> pixel rectangle, at least 1x1.
pub fn crop_rect(b: [f64; 4], w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    let l = ((b[0] * w as f64).round() as u32).min(w - 1);
    let t = ((b[1] * h as f64).round() as u32).min(h - 1);
    let r = ((b[2] * w as f64).round() as u32).clamp(l + 1, w);
    let btm = ((b[3] * h as f64).round() as u32).clamp(t + 1, h);
    (l, t, r - l, btm - t)
}

pub fn tool(paths: &[PathBuf], id: &str, p: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    match id {
        "image:resize" => {
            let mode = p.get("mode").map_or("percent", String::as_str).to_string();
            let value = num(p, "value", 50.0);
            let (tw, th) = (num(p, "width", 0.0).round(), num(p, "height", 0.0).round());
            let keep = p.get("keep").is_none_or(|v| v != "false");
            if mode == "size" && (tw <= 0.0 || th <= 0.0) {
                return Err("Width and height must be positive".into());
            }
            if mode != "size" && value <= 0.0 {
                return Err("Size must be positive".into());
            }
            each(
                paths,
                ctx,
                "Resize",
                |im| {
                    let (w, h) = (im.width() as f64, im.height() as f64);
                    Ok(match mode.as_str() {
                        "size" if !keep => lanczos(&im, tw as u32, th as u32),
                        "size" => {
                            let s = (tw / w).min(th / h);
                            lanczos(&im, (w * s).round() as u32, (h * s).round() as u32)
                        }
                        m => {
                            let s = if m == "percent" {
                                value / 100.0
                            } else {
                                value / w.max(h)
                            };
                            lanczos(&im, (w * s).round() as u32, (h * s).round() as u32)
                        }
                    })
                },
                same_ext,
                None,
            )
        }
        "image:compress" => {
            // JPG, WEBP and AVIF at `quality`; PNG re-packed at the best
            // compression; other formats become JPG.
            let q = num(p, "quality", 75.0).clamp(1.0, 100.0) as u8;
            let ffmpeg = super::ffmpeg::exe().is_some();
            each(
                paths,
                ctx,
                "Compress",
                Ok,
                move |src| match same_ext(src).as_str() {
                    "png" => "png".into(),
                    e @ ("webp" | "avif") if ffmpeg => e.to_string(),
                    _ => "jpg".into(),
                },
                Some(q),
            )
        }
        "image:rotate" => {
            let op = p.get("op").map_or("right", String::as_str).to_string();
            each(
                paths,
                ctx,
                "Rotate",
                |im| {
                    Ok(match op.as_str() {
                        "left" => im.rotate270(),
                        "180" => im.rotate180(),
                        "flip_h" => im.fliph(),
                        "flip_v" => im.flipv(),
                        _ => im.rotate90(),
                    })
                },
                same_ext,
                None,
            )
        }
        "image:crop" => {
            let b = super::media::box_param(p)?;
            each(
                paths,
                ctx,
                "Crop",
                |im| {
                    let (x, y, w, h) = crop_rect(b, im.width(), im.height());
                    Ok(im.crop_imm(x, y, w, h))
                },
                same_ext,
                None,
            )
        }
        "image:grayscale" => each(
            paths,
            ctx,
            "Grayscale",
            |im| {
                Ok(if im.color().has_alpha() {
                    DynamicImage::ImageLumaA8(im.to_luma_alpha8())
                } else {
                    DynamicImage::ImageLuma8(im.to_luma8())
                })
            },
            same_ext,
            None,
        ),
        "image:strip_exif" => strip_exif(paths, ctx),
        _ => Err(Error::Msg(format!("Unknown tool {id}"))),
    }
}

/// Remove EXIF/GPS. Upright JPEGs lose only their metadata segments (no
/// re-encoding); others are re-saved (Swift never writes metadata).
fn strip_exif(paths: &[PathBuf], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("{}: Strip EXIF", name_of(src)),
        );
        let data = std::fs::read(src)?;
        if data.starts_with(&[0xFF, 0xD8])
            && crate::fs::image_ops::jpeg_orientation(&data) <= 1
            && let Some(clean) = jpeg_without_metadata(&data)
        {
            let out = Output::next_to(src, "jpg");
            std::fs::write(&out.tmp, clean)?;
            outputs.push(out.commit()?);
            continue;
        }
        let ext = same_ext(src);
        let out = Output::next_to(src, &ext);
        save(&load(src)?, &out.tmp, &ext, Some(95))?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

/// The JPEG with APP1 (EXIF, XMP) and APP13 (IPTC) segments removed.
/// APP2 (the colour profile) and the image data are kept byte for byte.
pub fn jpeg_without_metadata(d: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    while i + 4 <= d.len() {
        if d[i] != 0xFF {
            return None;
        }
        let marker = d[i + 1];
        if marker == 0xDA {
            // Start of scan: the rest is image data.
            out.extend_from_slice(&d[i..]);
            return Some(out);
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let end = i + 2 + len;
        if len < 2 || end > d.len() {
            return None;
        }
        if marker != 0xE1 && marker != 0xED {
            out.extend_from_slice(&d[i..end]);
        }
        i = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("swift-img-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample(d: &Path) -> PathBuf {
        let mut im = RgbaImage::new(40, 20);
        for (x, _, p) in im.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 6) as u8, 100, 200, if x < 20 { 255 } else { 128 }]);
        }
        let src = d.join("pic.png");
        im.save(&src).unwrap();
        src
    }

    #[test]
    fn converts_to_every_writable_format() {
        let d = tmp("conv");
        let src = sample(&d);
        let ctx = Ctx::default();
        let has_ffmpeg = super::super::ffmpeg::exe().is_some();
        for f in WRITABLE {
            if VIA_FFMPEG.contains(&f) && !has_ffmpeg {
                continue;
            }
            let out =
                super::super::run(std::slice::from_ref(&src), f, &Params::new(), &ctx).unwrap();
            assert_eq!(out.len(), 1);
            let back = load(&out[0]).unwrap_or_else(|e| panic!("{f}: {e}"));
            if f != "ico" {
                assert_eq!((back.width(), back.height()), (40, 20), "{f}");
            }
        }
        // png -> png didn't overwrite the source.
        assert!(d.join("pic (1).png").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reads_formats_through_ffmpeg() {
        let Some(exe) = super::super::ffmpeg::exe() else {
            return;
        };
        let d = tmp("ffread");
        let src = sample(&d);
        for ext in ["tga", "tiff", "qoi"] {
            let out = d.join(format!("pic.{ext}"));
            let ok = std::process::Command::new(&exe)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&src)
                .arg(&out)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                continue; // this ffmpeg build lacks the encoder
            }
            let im = load(&out).unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert_eq!((im.width(), im.height()), (40, 20), "{ext}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn camera_raw_uses_the_embedded_jpeg() {
        let d = tmp("raw");
        let jpeg = |w, h| {
            let mut buf = std::io::Cursor::new(Vec::new());
            DynamicImage::new_rgb8(w, h)
                .write_to(&mut buf, image::ImageFormat::Jpeg)
                .unwrap();
            buf.into_inner()
        };
        let mut data = b"II*\0 sensor data".to_vec();
        data.extend(jpeg(16, 12));
        data.extend([0u8; 100]);
        data.extend(jpeg(64, 48));
        data.extend([0xFF, 0xD8, 0xFF, 0x00, 0x01]); // a broken marker
        let raw = d.join("shot.cr2");
        std::fs::write(&raw, &data).unwrap();
        let im = load(&raw).unwrap();
        assert_eq!((im.width(), im.height()), (64, 48));
        std::fs::write(&raw, b"no preview here").unwrap();
        assert!(load(&raw).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn tools_resize_rotate_crop_gray() {
        let d = tmp("tools");
        let src = sample(&d);
        let ctx = Ctx::default();
        let mut p = Params::new();
        p.insert("mode".into(), "percent".into());
        p.insert("value".into(), "50".into());
        let r = tool(std::slice::from_ref(&src), "image:resize", &p, &ctx).unwrap();
        assert_eq!(image::open(&r[0]).unwrap().width(), 20);
        let mut p = Params::new();
        p.insert("op".into(), "right".into());
        let r = tool(std::slice::from_ref(&src), "image:rotate", &p, &ctx).unwrap();
        assert_eq!(image::open(&r[0]).unwrap().width(), 20);
        let mut p = Params::new();
        p.insert("box".into(), "0,0,0.5,1".into());
        let r = tool(std::slice::from_ref(&src), "image:crop", &p, &ctx).unwrap();
        assert_eq!(image::open(&r[0]).unwrap().width(), 20);
        let r = tool(
            std::slice::from_ref(&src),
            "image:grayscale",
            &Params::new(),
            &ctx,
        )
        .unwrap();
        let g = image::open(&r[0]).unwrap().to_rgba8();
        let px = g.get_pixel(5, 5);
        assert!(px[0] == px[1] && px[1] == px[2]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn strips_jpeg_metadata_losslessly() {
        // SOI, APP1(EXIF "abc"), APP2 (kept), SOS + data.
        let jpg = [
            0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x05, b'a', b'b', b'c', 0xFF, 0xE2, 0x00, 0x03, b'x',
            0xFF, 0xDA, 0x01, 0x02, 0xFF, 0xD9,
        ];
        let clean = jpeg_without_metadata(&jpg).unwrap();
        assert_eq!(
            clean,
            [
                0xFF, 0xD8, 0xFF, 0xE2, 0x00, 0x03, b'x', 0xFF, 0xDA, 0x01, 0x02, 0xFF, 0xD9
            ]
        );
        assert!(jpeg_without_metadata(&[0xFF, 0xD8, 0x00, 0x00, 0x00]).is_none());
    }

    #[test]
    fn crop_rect_stays_inside() {
        assert_eq!(crop_rect([0.0, 0.0, 1.0, 1.0], 40, 20), (0, 0, 40, 20));
        assert_eq!(crop_rect([0.25, 0.5, 0.75, 1.0], 40, 20), (10, 10, 20, 10));
        let (x, y, w, h) = crop_rect([0.99, 0.99, 1.0, 1.0], 40, 20);
        assert!(x + w <= 40 && y + h <= 20 && w >= 1 && h >= 1);
    }
}
