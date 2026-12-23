//! PDF (ported from Shiftdial's pdf.py; PyMuPDF -> pure Rust):
//! rendering with hayro (built on the vello_cpu Swift already has), SVG with
//! hayro-svg, editing and AES-256 locking with lopdf. Also images -> PDF.

use super::{Ctx, Error, Output, Params, Result};
use hayro::hayro_interpret::TransformExt;
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DPI: f32 = 150.0;

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// "1-3, 5, 8-" -> sorted 0-based page indices; empty means every page.
pub fn parse_pages(spec: &str, count: usize) -> Result<Vec<usize>> {
    if spec.trim().is_empty() {
        return Ok((0..count).collect());
    }
    let mut pages = std::collections::BTreeSet::new();
    for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let bad = || Error::Msg(format!("Bad page range '{part}' (use e.g. 1-3, 5, 8-)"));
        let (first, last) = match part.split_once('-') {
            Some((a, b)) => {
                let a = a.trim();
                let b = b.trim();
                let first = if a.is_empty() {
                    1
                } else {
                    a.parse().map_err(|_| bad())?
                };
                let last = if b.is_empty() {
                    count
                } else {
                    b.parse().map_err(|_| bad())?
                };
                (first, last)
            }
            None => {
                let n: usize = part.parse().map_err(|_| bad())?;
                (n, n)
            }
        };
        if !(1 <= first && first <= last && last <= count) {
            return Err(Error::Msg(format!("Pages '{part}' are outside 1-{count}")));
        }
        pages.extend(first - 1..last);
    }
    Ok(pages.into_iter().collect())
}

fn open_render(src: &Path) -> Result<Pdf> {
    let data = std::fs::read(src)?;
    Pdf::new(data).map_err(|e| match e {
        hayro::hayro_syntax::LoadPdfError::Decryption(_) => {
            Error::Msg(format!("{} is password protected", name_of(src)))
        }
        other => Error::Msg(format!("Can't read {}: {other:?}", name_of(src))),
    })
}

/// The first page drawn to fit `px` x `px`, for previews (worker only).
pub fn first_page(src: &Path, px: u32) -> Option<(Vec<u8>, [usize; 2])> {
    if std::fs::metadata(src).ok()?.len() > 200 * 1024 * 1024 {
        return None;
    }
    let pdf = open_render(src).ok()?;
    let page = pdf.pages().first()?;
    let (w, h) = page.render_dimensions();
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let scale = px as f32 / w.max(h);
    let rgb = render_scaled(page, &hayro::RenderCache::new(), scale);
    let size = [rgb.width() as usize, rgb.height() as usize];
    let rgba = image::DynamicImage::ImageRgb8(rgb).to_rgba8();
    Some((rgba.into_raw(), size))
}

fn open_edit(src: &Path) -> Result<Document> {
    let doc =
        Document::load(src).map_err(|e| Error::Msg(format!("Can't read {}: {e}", name_of(src))))?;
    if doc.is_encrypted() {
        return Err(Error::Msg(format!(
            "{} is password protected",
            name_of(src)
        )));
    }
    Ok(doc)
}

fn save(doc: &mut Document, path: &Path) -> Result<()> {
    doc.prune_objects();
    doc.compress();
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let opts = lopdf::SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .build();
    doc.save_with_options(&mut f, opts)
        .map_err(|e| Error::Msg(format!("Can't save the PDF: {e}")))?;
    use std::io::Write;
    f.flush()?;
    Ok(())
}

/// One page as an opaque RGB picture at `DPI`.
fn render_rgb<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &hayro::RenderCache<'a>,
) -> image::RgbImage {
    render_scaled(page, cache, DPI / 72.0)
}

fn render_scaled<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &hayro::RenderCache<'a>,
    scale: f32,
) -> image::RgbImage {
    let pix = hayro::render(
        page,
        cache,
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let (w, h) = (pix.width() as u32, pix.height() as u32);
    let rgba = pix.data_as_u8_slice();
    let mut rgb = image::RgbImage::new(w, h);
    for (o, p) in rgb.pixels_mut().zip(rgba.chunks_exact(4)) {
        *o = image::Rgb([p[0], p[1], p[2]]);
    }
    rgb
}

/// One page as PNG, JPG or SVG bytes.
fn render_page<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &hayro::RenderCache<'a>,
    ext: &str,
) -> Result<Vec<u8>> {
    if ext == "svg" {
        let svg_cache = hayro_svg::RenderCache::new();
        let svg = hayro_svg::convert(
            page,
            &svg_cache,
            &InterpreterSettings::default(),
            &hayro_svg::SvgRenderSettings::default(),
        );
        Ok(svg.into_bytes())
    } else {
        encode(&render_rgb(page, cache), ext)
    }
}

fn encode(rgb: &image::RgbImage, ext: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let err = |e: image::ImageError| Error::Msg(e.to_string());
    match ext {
        "jpg" => {
            use image::ImageEncoder;
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
                .write_image(
                    rgb,
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(err)?;
        }
        _ => {
            rgb.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .map_err(err)?;
        }
    }
    Ok(out)
}

/// One file per page: a single file for a 1-page PDF, else a
/// "<name> pages" folder ("report p01.png", ...).
fn pages_out(src: &Path, ext: &str, ctx: &Ctx) -> Result<PathBuf> {
    let pdf = open_render(src)?;
    let pages = pdf.pages();
    let n = pages.len();
    let cache = hayro::RenderCache::new();
    let render = |page| render_page(page, &cache, ext);
    let name = name_of(src);
    if n == 1 {
        let out = Output::next_to(src, ext);
        std::fs::write(&out.tmp, render(&pages[0])?)?;
        return out.commit();
    }
    let stem = super::split_ext(&name).0;
    let folder = src.parent().unwrap_or(Path::new("."));
    let tmp = folder.join(format!(".{}", super::scratch("pages")));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let width = n.to_string().len();
    let r = (|| -> Result<()> {
        for (i, page) in pages.iter().enumerate() {
            ctx.check()?;
            ctx.report(
                i as f32 / n as f32,
                &format!("{name}: page {} of {n}", i + 1),
            );
            std::fs::write(
                tmp.join(format!("{stem} p{:0width$}.{ext}", i + 1)),
                render(page)?,
            )?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let dest = crate::fs::paths::unique_path(folder, &format!("{stem} pages"));
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

pub fn convert(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for src in paths {
        ctx.check()?;
        let name = name_of(src);
        match fmt {
            "png" | "jpg" | "svg" => outputs.push(pages_out(src, fmt, ctx)?),
            "txt" => {
                let pdf = open_render(src)?;
                let pages = pdf.pages();
                let mut texts = Vec::new();
                for (i, page) in pages.iter().enumerate() {
                    ctx.check()?;
                    ctx.report(
                        i as f32 / pages.len() as f32,
                        &format!("{name}: page {}", i + 1),
                    );
                    texts.push(page_text(page));
                }
                let out = Output::next_to(src, "txt");
                std::fs::write(&out.tmp, texts.join("\n\u{c}"))?;
                outputs.push(out.commit()?);
            }
            "cbz" => {
                use std::io::Write;
                let pdf = open_render(src)?;
                let pages = pdf.pages();
                let cache = hayro::RenderCache::new();
                let out = Output::next_to(src, "cbz");
                let mut z = zip::ZipWriter::new(std::fs::File::create(&out.tmp)?);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                for (i, page) in pages.iter().enumerate() {
                    ctx.check()?;
                    ctx.report(
                        i as f32 / pages.len() as f32,
                        &format!("{name}: page {}", i + 1),
                    );
                    z.start_file(format!("{:04}.jpg", i + 1), opts)
                        .map_err(|e| e.to_string())?;
                    z.write_all(&encode(&render_rgb(page, &cache), "jpg")?)?;
                }
                z.finish().map_err(|e| e.to_string())?;
                outputs.push(out.commit()?);
            }
            "docx" => outputs.extend(super::office::pdf_to_docx(src, ctx)?),
            _ => {
                return Err(Error::Msg(format!(
                    "Can't make {} from a PDF",
                    fmt.to_ascii_uppercase()
                )));
            }
        }
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

// ---------------------------------------------------------------------------
// Text: a device that collects positioned glyphs, then lines by position.

#[derive(Default)]
struct TextDevice {
    /// (x, y, size, text) in page space, y down.
    glyphs: Vec<(f64, f64, f64, String)>,
}

impl<'a> Device<'a> for TextDevice {
    fn draw_path(&mut self, _: &kurbo_bez::BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            let Some(text) = g.as_unicode() else { continue };
            let t = props.transform * g.transform();
            let [_, _, c, d, e, f] = t.as_coeffs();
            // Glyph space is 1/1000 of the font size.
            let size = (c.hypot(d) * 1000.0).max(1.0);
            let s = match text {
                hayro::hayro_interpret::hayro_cmap::BfString::Char(ch) => ch.to_string(),
                hayro::hayro_interpret::hayro_cmap::BfString::String(s) => s,
            };
            self.glyphs.push((e, f, size, s));
        }
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

use hayro::hayro_interpret::kurbo as kurbo_bez;

fn page_text(page: &hayro::hayro_syntax::page::Page<'_>) -> String {
    let cache = hayro::hayro_interpret::InterpreterCache::new();
    let (w, h) = page.render_dimensions();
    let mut ctx = Context::new(
        page.initial_transform(true).to_kurbo(),
        kurbo_bez::Rect::new(0.0, 0.0, w as f64, h as f64),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut dev = TextDevice::default();
    interpret_page(page, &mut ctx, &mut dev);
    lines_from_glyphs(dev.glyphs)
}

/// One glyph run on a line: x, end x, text.
type Run = (f64, f64, String);

/// Group glyphs into lines (top to bottom) and words (left to right).
pub fn lines_from_glyphs(mut glyphs: Vec<(f64, f64, f64, String)>) -> String {
    glyphs.sort_by(|a, b| a.1.total_cmp(&b.1));
    // (baseline y, font size, [(x, advance end, text)])
    let mut lines: Vec<(f64, f64, Vec<Run>)> = Vec::new();
    for (x, y, size, t) in glyphs {
        match lines.last_mut() {
            Some((ly, lsize, items)) if (y - *ly).abs() < 0.5 * lsize.min(size) => {
                items.push((x, size, t));
            }
            _ => lines.push((y, size, vec![(x, size, t)])),
        }
    }
    let mut out = String::new();
    for (_, _, mut items) in lines {
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut prev: Option<(f64, f64)> = None;
        for (x, size, t) in items {
            if let Some((px, psize)) = prev
                && x - px > 0.9 * psize
                && !out.ends_with(' ')
                && !t.starts_with(' ')
            {
                out.push(' ');
            }
            out.push_str(&t);
            prev = Some((x, size));
        }
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// Tools (lopdf).

fn each_edit(
    paths: &[PathBuf],
    ctx: &Ctx,
    label: &str,
    edit: impl Fn(&mut Document) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("{}: {label}", name_of(src)),
        );
        let mut doc = open_edit(src)?;
        edit(&mut doc)?;
        let out = Output::next_to(src, "pdf");
        save(&mut doc, &out.tmp)?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

pub fn tool(paths: &[PathBuf], id: &str, p: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let spec = p.get("pages").cloned().unwrap_or_default();
    match id {
        "pdf:merge" => merge(paths, ctx),
        "pdf:split" => split(paths, ctx),
        "pdf:rotate" => {
            let angle = super::num(p, "angle", 90.0) as i64;
            each_edit(paths, ctx, "Rotate", |doc| {
                let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
                for i in parse_pages(&spec, pages.len())? {
                    let id = pages[i];
                    let now = inherited_rotate(doc, id);
                    if let Ok(Object::Dictionary(d)) = doc.get_object_mut(id) {
                        d.set("Rotate", Object::Integer((now + angle).rem_euclid(360)));
                    }
                }
                Ok(())
            })
        }
        "pdf:delete" => each_edit(paths, ctx, "Delete pages", |doc| {
            let n = doc.get_pages().len();
            let doomed = parse_pages(&spec, n)?;
            if doomed.len() == n {
                return Err("That would delete every page".into());
            }
            let numbers: Vec<u32> = doomed.iter().map(|i| *i as u32 + 1).collect();
            doc.delete_pages(&numbers);
            Ok(())
        }),
        // Recompressed streams and object streams (no image resampling).
        "pdf:compress" => each_edit(paths, ctx, "Compress", |_| Ok(())),
        "pdf:lock" => {
            let pw = p.get("password").cloned().unwrap_or_default();
            if pw.is_empty() {
                return Err("Password is empty".into());
            }
            lock(paths, &pw, ctx)
        }
        "pdf:unlock" => unlock(
            paths,
            p.get("password").map(String::as_str).unwrap_or(""),
            ctx,
        ),
        _ => Err(Error::Msg(format!("Unknown tool {id}"))),
    }
}

fn inherited_rotate(doc: &Document, mut id: ObjectId) -> i64 {
    for _ in 0..32 {
        let Ok(d) = doc.get_dictionary(id) else {
            return 0;
        };
        if let Ok(r) = d.get(b"Rotate").and_then(Object::as_i64) {
            return r;
        }
        match d.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent) => id = parent,
            Err(_) => return 0,
        }
    }
    0
}

/// All PDFs into one, in order, named after the first.
fn merge(paths: &[PathBuf], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut max_id = 1;
    let mut pages: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("Adding {}", name_of(src)),
        );
        let mut doc = open_edit(src)?;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;
        for id in doc.get_pages().into_values() {
            if let Ok(o) = doc.get_object(id) {
                pages.insert(id, o.clone());
            }
        }
        objects.extend(doc.objects);
    }
    let mut out = Document::with_version("1.7");
    let mut catalog: Option<(ObjectId, Object)> = None;
    let mut pages_root: Option<(ObjectId, Object)> = None;
    for (id, o) in &objects {
        match o.type_name().unwrap_or(b"") {
            b"Catalog" => {
                catalog.get_or_insert((*id, o.clone()));
            }
            b"Pages" => {
                if let Ok(d) = o.as_dict() {
                    let mut merged = d.clone();
                    if let Some((_, Object::Dictionary(old))) = &pages_root {
                        merged.extend(old);
                    }
                    pages_root = Some((
                        pages_root.as_ref().map_or(*id, |(i, _)| *i),
                        Object::Dictionary(merged),
                    ));
                }
            }
            b"Page" | b"Outlines" | b"Outline" => {}
            _ => {
                out.objects.insert(*id, o.clone());
            }
        }
    }
    let (
        Some((pages_id, Object::Dictionary(mut pages_dict))),
        Some((catalog_id, Object::Dictionary(mut cat))),
    ) = (pages_root, catalog)
    else {
        return Err("These PDFs have no pages".into());
    };
    for (id, o) in &pages {
        if let Object::Dictionary(d) = o {
            let mut d = d.clone();
            d.set("Parent", pages_id);
            out.objects.insert(*id, Object::Dictionary(d));
        }
    }
    pages_dict.set("Count", pages.len() as u32);
    pages_dict.set(
        "Kids",
        pages
            .keys()
            .map(|id| Object::Reference(*id))
            .collect::<Vec<_>>(),
    );
    out.objects.insert(pages_id, Object::Dictionary(pages_dict));
    cat.set("Pages", pages_id);
    cat.remove(b"Outlines");
    out.objects.insert(catalog_id, Object::Dictionary(cat));
    out.trailer.set("Root", catalog_id);
    out.max_id = out.objects.len() as u32;
    out.renumber_objects();
    let o = Output::next_to(&paths[0], "pdf");
    save(&mut out, &o.tmp)?;
    ctx.report(1.0, "Done");
    Ok(vec![o.commit()?])
}

/// One file per page: "report p01.pdf", "report p02.pdf", ...
fn split(paths: &[PathBuf], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for src in paths {
        let doc = open_edit(src)?;
        let n = doc.get_pages().len() as u32;
        let width = n.to_string().len();
        let stem = super::split_ext(&name_of(src)).0;
        for k in 1..=n {
            ctx.check()?;
            ctx.report(
                (k - 1) as f32 / n as f32,
                &format!("{}: page {k}", name_of(src)),
            );
            let mut one = doc.clone();
            let others: Vec<u32> = (1..=n).filter(|x| *x != k).collect();
            one.delete_pages(&others);
            let out = Output::new(
                src.parent().unwrap_or(Path::new(".")),
                &format!("{stem} p{k:0width$}"),
                "pdf",
            );
            save(&mut one, &out.tmp)?;
            outputs.push(out.commit()?);
        }
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

fn lock(paths: &[PathBuf], password: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
    let mut outputs = Vec::new();
    for src in paths {
        ctx.check()?;
        ctx.report(0.2, &format!("{}: Lock", name_of(src)));
        let mut doc = open_edit(src)?;
        doc.prune_objects();
        doc.compress();
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| Error::Msg(format!("No random numbers: {e}")))?;
        let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let version = lopdf::EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: password,
            user_password: password,
            permissions: lopdf::Permissions::all(),
        };
        let state = lopdf::EncryptionState::try_from(version)
            .map_err(|e| Error::Msg(format!("Can't lock: {e}")))?;
        doc.encrypt(&state)
            .map_err(|e| Error::Msg(format!("Can't lock: {e}")))?;
        let out = Output::new(
            src.parent().unwrap_or(Path::new(".")),
            &format!("{} locked", super::split_ext(&name_of(src)).0),
            "pdf",
        );
        doc.save(&out.tmp)
            .map_err(|e| Error::Msg(format!("Can't save: {e}")))?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

fn unlock(paths: &[PathBuf], password: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for src in paths {
        ctx.check()?;
        let name = name_of(src);
        let plain =
            Document::load(src).map_err(|e| Error::Msg(format!("Can't read {name}: {e}")))?;
        if !plain.is_encrypted() {
            return Err(Error::Msg(format!("{name} isn't locked")));
        }
        // lopdf reads an encrypted file's objects only with the password.
        let mut doc = Document::load_with_password(src, password).map_err(|_| {
            Error::Msg(if password.is_empty() {
                format!("{name} needs its password")
            } else {
                format!("Wrong password for {name}")
            })
        })?;
        // Write it in the clear: no key kept to encrypt again on save.
        doc.encryption_state = None;
        doc.trailer.remove(b"Encrypt");
        let out = Output::new(
            src.parent().unwrap_or(Path::new(".")),
            &format!("{} unlocked", super::split_ext(&name).0),
            "pdf",
        );
        save(&mut doc, &out.tmp)?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

// ---------------------------------------------------------------------------
// Images -> one PDF (one page each, named after the first image).

pub fn images_to_pdf(paths: &[PathBuf], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    use lopdf::{Dictionary, Stream, dictionary};
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("Adding {}", name_of(src)),
        );
        let im = super::image::load(src)?;
        // Transparency onto white (PDF pages here have no alpha).
        let rgba = im.to_rgba8();
        let (w, h) = rgba.dimensions();
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for p in rgba.pixels() {
            let a = p[3] as u32;
            for c in 0..3 {
                rgb.push(((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8);
            }
        }
        let mut img = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w,
                "Height" => h,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
            },
            rgb,
        );
        let _ = img.compress();
        let img_id = doc.add_object(img);
        let content = format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q");
        let content_id = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()],
            "Contents" => content_id,
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
        });
        kids.push(Object::Reference(page_id));
    }
    let count = kids.len() as u32;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let out = Output::next_to(&paths[0], "pdf");
    save(&mut doc, &out.tmp)?;
    ctx.report(1.0, "Done");
    Ok(vec![out.commit()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("swift-pdf-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A small PDF with `n` pages, each saying "Page k" (Helvetica).
    fn sample(path: &Path, n: u32) {
        use lopdf::{Stream, dictionary};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let mut kids = Vec::new();
        for k in 1..=n {
            let content = format!("BT /F1 24 Tf 72 700 Td (Page {k} hello world) Tj ET");
            let c = doc.add_object(Stream::new(lopdf::Dictionary::new(), content.into_bytes()));
            let p = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => c,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            });
            kids.push(Object::Reference(p));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => kids, "Count" => n,
            }),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);
        doc.save(path).unwrap();
    }

    #[test]
    fn page_ranges() {
        assert_eq!(parse_pages("", 3).unwrap(), vec![0, 1, 2]);
        assert_eq!(parse_pages("1-2, 5, 8-", 9).unwrap(), vec![0, 1, 4, 7, 8]);
        assert_eq!(parse_pages("-2", 5).unwrap(), vec![0, 1]);
        assert!(parse_pages("4", 3).is_err());
        assert!(parse_pages("x", 3).is_err());
    }

    #[test]
    fn renders_text_and_edits() {
        let d = tmp("all");
        let src = d.join("doc.pdf");
        sample(&src, 3);
        let ctx = Ctx::default();
        // Text.
        let out = convert(std::slice::from_ref(&src), "txt", &ctx).unwrap();
        let text = std::fs::read_to_string(&out[0]).unwrap();
        assert!(text.contains("Page 2 hello world"), "{text:?}");
        assert_eq!(text.matches('\u{c}').count(), 2);
        // Pages to PNG: a folder of 3 pictures at 150 dpi.
        let folder = convert(std::slice::from_ref(&src), "png", &ctx).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(&folder[0])
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        assert_eq!(files.len(), 3);
        let first = image::open(&files[0]).unwrap();
        assert_eq!(first.width(), 1275);
        assert!(
            (1649..=1650).contains(&first.height()),
            "{}",
            first.height()
        );
        // Some dark pixels: the text was drawn.
        assert!(first.to_luma8().pixels().any(|p| p[0] < 100));
        // SVG and CBZ.
        assert!(convert(std::slice::from_ref(&src), "cbz", &ctx).unwrap()[0].exists());
        // Delete, rotate, split, merge.
        let mut p = Params::new();
        p.insert("pages".into(), "2".into());
        let del = tool(std::slice::from_ref(&src), "pdf:delete", &p, &ctx).unwrap();
        assert_eq!(Document::load(&del[0]).unwrap().get_pages().len(), 2);
        let mut p = Params::new();
        p.insert("angle".into(), "90".into());
        let rot = tool(std::slice::from_ref(&src), "pdf:rotate", &p, &ctx).unwrap();
        let rdoc = Document::load(&rot[0]).unwrap();
        let first_page = *rdoc.get_pages().values().next().unwrap();
        assert_eq!(inherited_rotate(&rdoc, first_page), 90);
        let parts = tool(
            std::slice::from_ref(&src),
            "pdf:split",
            &Params::new(),
            &ctx,
        )
        .unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1], d.join("doc p2.pdf"));
        let merged = tool(&parts, "pdf:merge", &Params::new(), &ctx).unwrap();
        let m = Document::load(&merged[0]).unwrap();
        assert_eq!(m.get_pages().len(), 3);
        let mtext = convert(std::slice::from_ref(&merged[0]), "txt", &ctx).unwrap();
        let mt = std::fs::read_to_string(&mtext[0]).unwrap();
        assert!(
            mt.find("Page 1").unwrap() < mt.find("Page 3").unwrap(),
            "{mt}"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn lock_and_unlock() {
        let d = tmp("lock");
        let src = d.join("secret.pdf");
        sample(&src, 1);
        let ctx = Ctx::default();
        let mut p = Params::new();
        p.insert("password".into(), "hunter2".into());
        let locked = tool(std::slice::from_ref(&src), "pdf:lock", &p, &ctx).unwrap();
        assert_eq!(locked[0], d.join("secret locked.pdf"));
        // hayro can't open it without the password; with it, it can.
        let data = std::fs::read(&locked[0]).unwrap();
        assert!(Pdf::new(data.clone()).is_err());
        let opened = Pdf::new_with_password(data, "hunter2").unwrap();
        assert_eq!(opened.pages().len(), 1);
        // Wrong password, then the right one.
        let mut bad = Params::new();
        bad.insert("password".into(), "nope".into());
        assert!(tool(std::slice::from_ref(&locked[0]), "pdf:unlock", &bad, &ctx).is_err());
        let open = tool(std::slice::from_ref(&locked[0]), "pdf:unlock", &p, &ctx).unwrap();
        let text = convert(&open, "txt", &ctx).unwrap();
        assert!(
            std::fs::read_to_string(&text[0])
                .unwrap()
                .contains("Page 1")
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn images_become_one_pdf() {
        let d = tmp("img");
        let a = d.join("a.png");
        image::RgbaImage::from_pixel(40, 30, image::Rgba([255, 0, 0, 255]))
            .save(&a)
            .unwrap();
        let b = d.join("b.png");
        image::RgbaImage::from_pixel(20, 50, image::Rgba([0, 0, 255, 128]))
            .save(&b)
            .unwrap();
        let out = images_to_pdf(&[a, b], &Ctx::default()).unwrap();
        assert_eq!(out[0], d.join("a.pdf"));
        let pdf = Pdf::new(std::fs::read(&out[0]).unwrap()).unwrap();
        assert_eq!(pdf.pages().len(), 2);
        assert_eq!(pdf.pages()[1].render_dimensions(), (20.0, 50.0));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
