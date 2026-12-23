//! File conversion and tools: the dial (ported from Shiftdial).
//!
//! A dial item is either a format ("webp") or a tool id ("video:trim").
//! `run` is the single entry point; engines live in the submodules:
//! images (the `image` crate), audio, video and subtitles (ffmpeg, an
//! external program found next to swift.exe or on PATH), and file tools.
//!
//! Outputs never replace anything: each one is written to `name.tmp.ext`
//! and renamed to the first free `name.ext`, `name (1).ext`, ... only when
//! complete. A cancelled or failed job leaves nothing behind.

pub mod data;
pub mod ffmpeg;
pub mod files;
pub mod image;
pub mod media;
pub mod office;
pub mod pdf;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Registry: which formats and tools apply to which files.

pub const CAMERA_RAW: &str =
    "cr2 cr3 nef nrw arw srf sr2 dng orf rw2 raf pef srw raw rwl 3fr erf kdc mrw x3f";

const KINDS: [(&str, &str); 16] = [
    (
        "image",
        "png jpg jpeg jfif webp avif ico bmp dib gif tif tiff heic heif tga ppm pgm pbm pnm \
         pcx dds jp2 j2k jpf icns qoi psd sgi xbm",
    ),
    ("vector", "svg svgz emf wmf"),
    (
        "video",
        "mp4 mov mkv webm avi m4v wmv flv mpg mpeg 3gp 3g2 ts m2ts mts ogv vob",
    ),
    (
        "audio",
        "mp3 wav flac ogg oga opus m4a aac wma aif aiff amr ape wv tta dsf dff dts ac3 \
         eac3 mka caf spx",
    ),
    ("subtitle", "srt ass ssa vtt"),
    ("pdf", "pdf"),
    (
        "document",
        "doc docx docm dot dotx odt fodt ott rtf wps wpd",
    ),
    ("spreadsheet", "xls xlsx xlsm xlt xltx ods fods csv tsv"),
    ("slides", "ppt pptx pptm pot potx pps ppsx odp otp fodp"),
    ("text", "txt md markdown htm html"),
    ("ebook", "epub mobi azw azw3 fb2 cbz xps oxps"),
    ("data", "json jsonl ndjson yaml yml toml xml"),
    ("font", "ttf otf woff woff2"),
    ("model", "glb gltf stl obj ply 3mf off"),
    ("cad", "dxf"),
    ("archive", "zip 7z rar tar tgz tbz2 txz tzst iso cab"),
];
const COMPOUND_ARCHIVES: [&str; 4] = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"];

/// Formats each kind converts to (Shiftdial's full list; `available`
/// filters out the ones Swift can't make yet).
const FORMATS: [(&str, &[&str]); 15] = [
    (
        "image",
        &[
            "png", "jpg", "webp", "avif", "tiff", "gif", "bmp", "ico", "pdf", "svg",
        ],
    ),
    ("vector", &["pdf", "png", "jpg"]),
    (
        "video",
        &[
            "mp4", "hevc", "av1", "webm", "mkv", "mov", "avi", "gif", "apng", "mp3",
        ],
    ),
    (
        "audio",
        &[
            "mp3", "m4a", "aac", "opus", "ogg", "flac", "wav", "aiff", "alac", "wma",
        ],
    ),
    ("subtitle", &["srt", "ass", "vtt"]),
    ("pdf", &["png", "jpg", "txt", "docx", "svg", "cbz"]),
    ("document", &["pdf", "docx", "odt", "rtf", "txt", "html"]),
    (
        "spreadsheet",
        &["pdf", "xlsx", "ods", "csv", "tsv", "html", "json"],
    ),
    ("slides", &["pdf", "png", "jpg", "pptx", "ppt", "odp"]),
    ("text", &["pdf", "docx", "html", "md", "txt"]),
    ("ebook", &["pdf", "txt"]),
    (
        "data",
        &["json", "yaml", "toml", "xml", "csv", "xlsx", "jsonl"],
    ),
    ("font", &["ttf", "woff", "woff2"]),
    ("model", &["glb", "stl", "obj", "ply", "off"]),
    ("cad", &["pdf", "svg", "png"]),
];
pub const ARCHIVES: [&str; 3] = ["zip", "7z", "tar.gz"];

/// A tool: `id` is "<kind>:<name>"; `window` = it asks for settings first.
#[derive(Clone, Copy, Debug)]
pub struct Tool {
    pub id: &'static str,
    pub label: &'static str,
    pub window: bool,
    pub min_files: usize,
}

const fn t(id: &'static str, label: &'static str, window: bool) -> Tool {
    Tool {
        id,
        label,
        window,
        min_files: 1,
    }
}

pub const TOOLS: [Tool; 37] = [
    t("image:resize", "Resize", true),
    t("image:compress", "Compress", true),
    t("image:rotate", "Rotate", true),
    t("image:crop", "Crop", true),
    t("image:grayscale", "Grayscale", false),
    t("image:strip_exif", "Strip EXIF", false),
    t("image:watermark", "Watermark", true),
    t("image:text", "Get text", false),
    t("image:nobg", "Remove bg", false),
    t("video:compress", "Compress", true),
    t("video:trim", "Trim", true),
    t("video:speed", "Speed", true),
    t("video:scale", "Resize", true),
    t("video:mute", "Mute", false),
    t("video:frame", "Frame", true),
    t("video:crop", "Crop", true),
    t("video:subs", "Subtitles", false),
    t("audio:trim", "Trim", true),
    t("audio:normalize", "Normalize", false),
    t("audio:mono", "Mono", false),
    t("audio:stereo", "Stereo", false),
    Tool {
        min_files: 2,
        ..t("pdf:merge", "Merge", false)
    },
    t("pdf:split", "Split", false),
    t("pdf:rotate", "Rotate", true),
    t("pdf:delete", "Delete pages", true),
    t("pdf:compress", "Compress", false),
    t("pdf:lock", "Lock", true),
    t("pdf:unlock", "Unlock", false),
    t("archive:extract", "Extract", false),
    t("folder:zip", "Zip", false),
    t("folder:7z", "7Z", false),
    t("folder:targz", "TAR.GZ", false),
    t("any:rename", "Rename", true),
    t("file:hash", "SHA-256", false),
    t("file:locks", "In use by", false),
    Tool {
        min_files: 2,
        ..t("file:same", "Same?", false)
    },
    t("any:lock7z", "Lock 7Z", true),
];

/// What Swift can do today for files of `kind`. Everything else in the
/// registry needs a library Swift doesn't include yet.
pub fn available(kind: &str, item: &str) -> bool {
    if let Some(t) = tool(item) {
        return matches!(
            t.id,
            "image:resize"
                | "image:compress"
                | "image:rotate"
                | "image:crop"
                | "image:grayscale"
                | "image:strip_exif"
                | "video:compress"
                | "video:trim"
                | "video:speed"
                | "video:scale"
                | "video:mute"
                | "video:frame"
                | "video:crop"
                | "video:subs"
                | "audio:trim"
                | "audio:normalize"
                | "audio:mono"
                | "audio:stereo"
                | "pdf:merge"
                | "pdf:split"
                | "pdf:rotate"
                | "pdf:delete"
                | "pdf:compress"
                | "pdf:lock"
                | "pdf:unlock"
                | "archive:extract"
                | "folder:zip"
                | "folder:7z"
                | "any:rename"
                | "file:hash"
                | "file:locks"
                | "file:same"
        );
    }
    if matches!(item, "zip" | "7z") {
        return true; // Swift's own archives
    }
    match kind {
        "image" => {
            matches!(item, "png" | "jpg" | "webp" | "gif" | "bmp" | "ico" | "pdf")
                || (matches!(item, "avif" | "tiff") && ffmpeg::exe().is_some())
        }
        "pdf" => matches!(item, "png" | "jpg" | "svg" | "txt" | "cbz" | "docx"),
        "video" | "audio" | "subtitle" => true, // ffmpeg makes every listed format
        "data" => item != "tar.gz",
        // The office suite on the PC (Microsoft Office or LibreOffice).
        "document" | "spreadsheet" | "slides" => item != "tar.gz",
        _ => false,
    }
}

pub fn ext_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn kind_of(path: &Path) -> &'static str {
    if path.is_dir() {
        return "folder";
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if COMPOUND_ARCHIVES.iter().any(|c| name.ends_with(c)) {
        return "archive";
    }
    let ext = ext_of(path);
    if CAMERA_RAW.split(' ').any(|r| r == ext) {
        return "image";
    }
    KINDS
        .iter()
        .find(|(_, exts)| exts.split_whitespace().any(|e| e == ext))
        .map_or("other", |(k, _)| k)
}

/// The shared kind of every path, or "mixed".
pub fn kind_of_all(paths: &[PathBuf]) -> &'static str {
    let mut kinds = paths.iter().map(|p| kind_of(p));
    match kinds.next() {
        Some(first) if kinds.all(|k| k == first) => first,
        Some(_) => "mixed",
        None => "other",
    }
}

/// Formats valid for every path (Shiftdial's rule: packing is always
/// offered; all three archive kinds when the list is short).
pub fn formats_for(paths: &[PathBuf]) -> Vec<&'static str> {
    let kind = kind_of_all(paths);
    if kind == "archive" {
        return vec!["archive:extract", "zip", "7z", "tar.gz"];
    }
    let own: &[&str] = FORMATS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or(&[], |(_, f)| f);
    let mut v: Vec<&'static str> = own.to_vec();
    if own.len() <= 7 {
        v.extend(ARCHIVES);
    } else {
        v.push("zip");
    }
    v
}

/// The extension every path shares (lower case), if they all share one.
fn common_ext(paths: &[PathBuf]) -> Option<String> {
    let mut it = paths.iter().map(|p| {
        p.extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });
    let first = it.next()?;
    (!first.is_empty() && it.all(|e| e == first)).then_some(first)
}

fn same_format(ext: &str, format: &str) -> bool {
    let norm = |s: &str| match s {
        "jpeg" | "jpe" => "jpg".to_string(),
        "tif" => "tiff".to_string(),
        "htm" => "html".to_string(),
        other => other.to_string(),
    };
    norm(ext) == norm(format)
}

/// One or two words under a format on the dial: what it's good for.
pub fn hint_for(item: &str) -> &'static str {
    match item {
        "jpg" => "photos",
        "png" => "lossless",
        "webp" => "small, web",
        "avif" => "smallest",
        "gif" => "animation",
        "bmp" => "raw",
        "tiff" => "print",
        "ico" => "icon",
        "pdf" => "document",
        "zip" => "archive",
        "7z" => "smaller",
        "tar.gz" => "Linux",
        "mp4" => "universal",
        "webm" => "web video",
        "mkv" => "flexible",
        "mov" => "Apple",
        "mp3" => "universal",
        "m4a" | "aac" => "small",
        "flac" => "lossless",
        "wav" => "raw audio",
        "ogg" | "opus" => "small, open",
        "txt" => "plain text",
        "md" => "Markdown",
        "html" => "web page",
        "docx" => "Word",
        "csv" => "table",
        "json" => "data",
        "svg" => "vector",
        "hevc" => "small, 4K",
        "av1" => "smallest",
        "avi" => "older PCs",
        "apng" => "animation",
        "aiff" => "raw audio",
        "alac" => "lossless",
        "wma" => "Windows",
        "srt" => "universal",
        "ass" => "styled",
        "vtt" => "web",
        "cbz" => "comic",
        "odt" | "ods" | "odp" => "LibreOffice",
        "rtf" => "rich text",
        "xlsx" => "Excel",
        "tsv" => "tabs",
        "pptx" => "PowerPoint",
        "ppt" => "older PCs",
        "yaml" | "toml" => "config",
        "xml" => "data",
        "jsonl" => "data lines",
        "ttf" => "desktop",
        "woff" | "woff2" => "web",
        "glb" => "web 3D",
        "stl" => "3D print",
        "obj" | "ply" | "off" => "3D model",
        "archive:extract" => "here",
        _ => "",
    }
}

pub fn tools_for(paths: &[PathBuf]) -> Vec<&'static str> {
    let kind = kind_of_all(paths);
    let any_dir = paths.iter().any(|p| p.is_dir());
    TOOLS
        .iter()
        .filter(|t| {
            let tk = t.id.split(':').next().unwrap_or("");
            let fits = match tk {
                "any" => true,
                "file" => !any_dir,
                k => k == kind,
            };
            fits && paths.len() >= t.min_files
        })
        .map(|t| t.id)
        .collect()
}

/// Most-used first, so a favourite settles at the top; ties keep order.
pub fn by_use(mut items: Vec<&'static str>, usage: &BTreeMap<String, u32>) -> Vec<&'static str> {
    items.sort_by_key(|i| std::cmp::Reverse(usage.get(*i).copied().unwrap_or(0)));
    items
}

pub fn tool(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.id == id)
}

/// Dial text: "WEBP" for a format, "Trim" for a tool.
pub fn label_for(item: &str) -> String {
    tool(item).map_or_else(|| item.to_ascii_uppercase(), |t| t.label.to_string())
}

/// The dial's items: formats or tools Swift can run, most-used first.
pub fn dial_items(
    paths: &[PathBuf],
    tools: bool,
    usage: &BTreeMap<String, u32>,
) -> Vec<&'static str> {
    let all = if tools {
        tools_for(paths)
    } else {
        formats_for(paths)
    };
    let kind = kind_of_all(paths);
    // Offering the format the files already have is pointless on the dial.
    let same = common_ext(paths);
    by_use(
        all.into_iter()
            .filter(|i| available(kind, i))
            .filter(|f| !same.as_deref().is_some_and(|e| same_format(e, f)))
            .collect(),
        usage,
    )
}

// ---------------------------------------------------------------------------
// Jobs.

#[derive(Debug)]
pub enum Error {
    Cancelled,
    /// Shown to the user as is.
    Msg(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Msg(e.to_string())
    }
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Msg(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::Msg(s.to_string())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => write!(f, "Cancelled"),
            Error::Msg(m) => write!(f, "{m}"),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Progress (0..1 and a stage line), the cancel flag, and text the job
/// wants copied when it's done (a hash). Shared with the UI.
#[derive(Default)]
pub struct Ctx {
    pub progress: Mutex<(f32, String)>,
    pub cancel: AtomicBool,
    pub clipboard: Mutex<Option<String>>,
    /// An answer to show instead of files ("Same?", "In use by").
    pub message: Mutex<Option<String>>,
}

impl Ctx {
    pub fn report(&self, fraction: f32, stage: &str) {
        if let Ok(mut p) = self.progress.lock() {
            *p = (fraction.clamp(0.0, 1.0), stage.to_string());
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Relaxed) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn fraction(&self) -> f32 {
        self.progress.lock().map_or(0.0, |p| p.0)
    }

    pub fn stage(&self) -> String {
        self.progress
            .lock()
            .map(|p| p.1.clone())
            .unwrap_or_default()
    }
}

/// Tool settings ("start" -> "1.5", "mode" -> "percent").
pub type Params = BTreeMap<String, String>;

pub fn num(p: &Params, key: &str, default: f64) -> f64 {
    p.get(key)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// Run a dial item on `paths`. Returns the files it made.
pub fn run(paths: &[PathBuf], item: &str, params: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    if !available(kind_of_all(paths), item) {
        return Err(Error::Msg(format!(
            "{} isn't in Swift yet",
            label_for(item)
        )));
    }
    if item.contains(':') {
        if !tools_for(paths).contains(&item) {
            return Err(Error::Msg(format!(
                "{} doesn't apply to these files",
                label_for(item)
            )));
        }
        let (kind, _) = item.split_once(':').unwrap_or_default();
        return match kind {
            "image" => image::tool(paths, item, params, ctx),
            "video" | "audio" => media::tool(paths, item, params, ctx),
            "pdf" => pdf::tool(paths, item, params, ctx),
            "file" | "any" => files::tool(paths, item, params, ctx),
            _ => Err(Error::Msg(format!(
                "{} runs in Swift's own file operations",
                label_for(item)
            ))),
        };
    }
    if !formats_for(paths).contains(&item) {
        return Err(Error::Msg(format!(
            "Can't convert these files to {}",
            item.to_ascii_uppercase()
        )));
    }
    match kind_of_all(paths) {
        "image" if item == "pdf" => pdf::images_to_pdf(paths, ctx),
        "image" => image::convert(paths, item, ctx),
        "pdf" => pdf::convert(paths, item, ctx),
        "video" | "audio" => media::convert(paths, item, ctx),
        "subtitle" => media::convert_subs(paths, item, ctx),
        "data" => data::convert(paths, item, ctx),
        "document" | "spreadsheet" | "slides" => office::convert(paths, item, ctx),
        _ => Err(Error::Msg(format!(
            "{} runs in Swift's own file operations",
            item.to_ascii_uppercase()
        ))),
    }
}

/// Items Swift's existing file operations handle (archives, rename...):
/// the UI routes these to its own commands instead of `run`.
pub fn is_file_op(item: &str) -> bool {
    matches!(
        item,
        "zip" | "7z" | "tar.gz" | "archive:extract" | "folder:zip" | "folder:7z" | "any:rename"
    )
}

/// A job on a worker thread: shared progress and the final result.
pub struct Job {
    pub item: String,
    pub ctx: Arc<Ctx>,
    pub result: Arc<Mutex<Option<Result<Vec<PathBuf>>>>>,
}

/// At most two conversions run at once (ffmpeg is already multi-threaded).
static RUNNING: Mutex<usize> = Mutex::new(0);
static FREED: std::sync::Condvar = std::sync::Condvar::new();

impl Job {
    /// Start on a worker; `wake` is called when it finishes (repaint).
    pub fn start(
        paths: Vec<PathBuf>,
        item: &str,
        params: Params,
        wake: impl Fn() + Send + 'static,
    ) -> Job {
        let ctx = Arc::new(Ctx::default());
        ctx.report(0.0, &format!("Waiting · {}", label_for(item)));
        let result = Arc::new(Mutex::new(None));
        let job = Job {
            item: item.to_string(),
            ctx: ctx.clone(),
            result: result.clone(),
        };
        let item = item.to_string();
        let _ = std::thread::Builder::new()
            .name("convert".into())
            .spawn(move || {
                {
                    let mut n = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
                    while *n >= 2 && !ctx.cancel.load(Relaxed) {
                        // With a timeout: a cancel may land just before the wait.
                        n = FREED
                            .wait_timeout(n, std::time::Duration::from_millis(300))
                            .unwrap_or_else(|e| e.into_inner())
                            .0;
                    }
                    *n += 1;
                }
                let finish = Arc::new(move |r: Result<Vec<PathBuf>>| {
                    {
                        let mut n = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
                        *n = n.saturating_sub(1);
                        FREED.notify_all();
                    }
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(r);
                    }
                    wake();
                });
                let r = if ctx.cancel.load(Relaxed) {
                    Err(Error::Cancelled)
                } else {
                    let failed = finish.clone();
                    crate::jobs::guard(
                        || run(&paths, &item, &params, &ctx),
                        move || {
                            failed(Err(
                                "This file is damaged or unusual; Swift can't convert it".into(),
                            ))
                        },
                    )
                };
                finish(r);
            });
        job
    }

    pub fn finished(&self) -> bool {
        self.result.lock().is_ok_and(|r| r.is_some())
    }

    pub fn take(&self) -> Option<Result<Vec<PathBuf>>> {
        self.result.lock().ok().and_then(|mut r| r.take())
    }

    pub fn cancel(&self) {
        self.ctx.cancel.store(true, Relaxed);
        FREED.notify_all();
    }
}

// ---------------------------------------------------------------------------
// Output naming.

/// Settings › "Put results in a Converted subfolder".
pub static USE_SUBFOLDER: AtomicBool = AtomicBool::new(false);
pub const SUBFOLDER: &str = "Converted";

fn out_dir(folder: &Path) -> PathBuf {
    if !USE_SUBFOLDER.load(Relaxed) || folder.file_name().is_some_and(|n| n == SUBFOLDER) {
        return folder.to_path_buf();
    }
    let sub = folder.join(SUBFOLDER);
    let _ = std::fs::create_dir(&sub);
    sub
}

/// "a.tar.gz" -> ("a", "tar.gz"); "photo.png" -> ("photo", "png").
pub fn split_ext(name: &str) -> (String, String) {
    if name.to_ascii_lowercase().ends_with(".tar.gz") && name.len() > 7 {
        return (name[..name.len() - 7].to_string(), "tar.gz".into());
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i + 1..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

/// A name for temporary files that no other running job uses.
pub fn scratch(what: &str) -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "swift-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Relaxed)
    )
}

pub fn tmp_for(final_path: &Path) -> PathBuf {
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = split_ext(&name);
    final_path.with_file_name(format!("{stem}.tmp.{ext}"))
}

/// First of "stem.ext", "stem (1).ext", ... where neither it nor its tmp exists.
pub fn unique_path(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut n = 0;
    loop {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let p = folder.join(format!("{stem}{suffix}.{ext}"));
        if !p.exists() && !tmp_for(&p).exists() {
            return p;
        }
        n += 1;
    }
}

/// One output file: write to `tmp`, then `commit`. Dropped uncommitted
/// (error, cancel), the tmp file is deleted.
pub struct Output {
    folder: PathBuf,
    stem: String,
    ext: String,
    pub final_path: PathBuf,
    pub tmp: PathBuf,
    done: bool,
}

impl Output {
    pub fn new(folder: &Path, stem: &str, ext: &str) -> Output {
        let folder = out_dir(folder);
        let final_path = unique_path(&folder, stem, ext);
        let tmp = tmp_for(&final_path);
        Output {
            folder,
            stem: stem.to_string(),
            ext: ext.to_string(),
            final_path,
            tmp,
            done: false,
        }
    }

    pub fn next_to(src: &Path, ext: &str) -> Output {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = src.parent().unwrap_or(Path::new("."));
        Output::new(folder, &split_ext(&name).0, ext)
    }

    /// Rename the finished tmp file into place (never over an existing file).
    pub fn commit(mut self) -> Result<PathBuf> {
        if !self.tmp.exists() {
            return Err(Error::Msg(format!(
                "Nothing was written for {}",
                self.final_path.display()
            )));
        }
        loop {
            if !self.final_path.exists() {
                match std::fs::rename(&self.tmp, &self.final_path) {
                    Ok(()) => {
                        self.done = true;
                        return Ok(self.final_path.clone());
                    }
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                        return Err(e.into());
                    }
                    Err(_) => {}
                }
            }
            self.final_path = unique_path(&self.folder, &self.stem, &self.ext);
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn kinds_and_formats() {
        assert_eq!(kind_of(&p("a.PNG")), "image");
        assert_eq!(kind_of(&p("a.tar.gz")), "archive");
        assert_eq!(kind_of(&p("a.cr2")), "image");
        assert_eq!(kind_of_all(&[p("a.png"), p("b.jpg")]), "image");
        assert_eq!(kind_of_all(&[p("a.png"), p("b.mp3")]), "mixed");
        let f = formats_for(&[p("a.png")]);
        assert_eq!(f.first(), Some(&"png"));
        assert_eq!(
            f.last(),
            Some(&"zip"),
            "10 image formats: only zip is added"
        );
        let a = formats_for(&[p("a.srt")]);
        assert!(a.ends_with(&["zip", "7z", "tar.gz"]));
        assert_eq!(formats_for(&[p("x.zip")])[0], "archive:extract");
    }

    #[test]
    fn tools_respect_kind_and_counts() {
        let t = tools_for(&[p("a.mp4")]);
        assert!(t.contains(&"video:trim") && t.contains(&"file:hash") && t.contains(&"any:rename"));
        assert!(!t.contains(&"file:same"), "needs two files");
        assert!(tools_for(&[p("a.mp4"), p("b.mp4")]).contains(&"file:same"));
    }

    #[test]
    fn usage_orders_and_filters() {
        let mut usage = BTreeMap::new();
        usage.insert("webp".to_string(), 3);
        let items = dial_items(&[p("a.png")], false, &usage);
        assert_eq!(items[0], "webp");
        assert!(!items.contains(&"png"), "no png -> png on the dial");
        assert!(!dial_items(&[p("a.JPEG")], false, &usage).contains(&"jpg"));
        assert_eq!(
            items.contains(&"avif"),
            ffmpeg::exe().is_some(),
            "avif needs ffmpeg"
        );
    }

    #[test]
    fn every_format_has_a_hint() {
        for f in FORMATS.iter().flat_map(|(_, f)| f.iter()).chain(&ARCHIVES) {
            assert!(!hint_for(f).is_empty(), "{f}");
        }
    }

    #[test]
    fn names() {
        assert_eq!(split_ext("a.tar.gz"), ("a".into(), "tar.gz".into()));
        assert_eq!(split_ext(".bashrc"), (".bashrc".into(), String::new()));
        assert_eq!(tmp_for(&p("/x/photo.png")), p("/x/photo.tmp.png"));
        assert_eq!(label_for("video:trim"), "Trim");
        assert_eq!(label_for("webp"), "WEBP");
    }

    #[test]
    fn output_never_overwrites_and_cleans_up() {
        let d = std::env::temp_dir().join(format!("swift-conv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.png"), "x").unwrap();
        let out = Output::next_to(&d.join("a.jpg"), "png");
        assert_eq!(out.final_path, d.join("a (1).png"));
        std::fs::write(&out.tmp, "y").unwrap();
        assert_eq!(out.commit().unwrap(), d.join("a (1).png"));
        // Dropped without commit: the tmp file goes.
        let out = Output::next_to(&d.join("b.jpg"), "png");
        std::fs::write(&out.tmp, "z").unwrap();
        let tmp = out.tmp.clone();
        drop(out);
        assert!(!tmp.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every dial item for every kind of file, for real. Slow and needs
    /// ffmpeg, so it is run by hand: `cargo test every_item -- --ignored`.
    #[test]
    #[ignore]
    fn every_item_runs() {
        let d = crate::fs::paths::test_dir("every-item");
        let ff = |args: &str, out: &str| {
            let ok = std::process::Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y"])
                .args(args.split(' '))
                .arg(d.join(out))
                .status()
                .is_ok_and(|s| s.success());
            assert!(ok, "ffmpeg couldn't make {out}");
        };
        ff(
            "-f lavfi -i testsrc=d=1:s=321x241 -f lavfi -i sine=d=1 -shortest",
            "50% clip.mp4",
        );
        ff("-f lavfi -i testsrc=d=1:s=64x48", "100%d odd.webm");
        ff("-f lavfi -i sine=d=1", "tone, 'a'.mp3");
        ff("-f lavfi -i sine=d=1", "tone.wav");
        ff(
            "-f lavfi -i testsrc=d=1:s=33x21 -frames:v 1 -update 1",
            "50% off %03d.png",
        );
        ff(
            "-f lavfi -i testsrc=d=1:s=33x21 -frames:v 1 -update 1",
            "p#1.jpg",
        );
        std::fs::write(d.join("s.srt"), "1\n00:00:00,000 --> 00:00:01,000\nHé\n").unwrap();
        std::fs::write(d.join("d.json"), r#"[{"a":1,"b":"x"},{"a":2}]"#).unwrap();
        std::fs::write(d.join("y.yaml"), "a: 1\nb: [1, 2]\n").unwrap();
        std::fs::write(d.join("t.csv"), "a,a,\n1,2,3\n").unwrap();
        let ctx = Ctx::default();
        let one = |p: &str| vec![d.join(p)];
        let pdf = run(
            &[d.join("p#1.jpg"), d.join("50% off %03d.png")],
            "pdf",
            &Params::new(),
            &ctx,
        )
        .unwrap()
        .remove(0);
        std::fs::rename(&pdf, d.join("two.pdf")).unwrap();
        let mut bad = Vec::new();
        let mut n = 0;
        for name in [
            "50% clip.mp4",
            "100%d odd.webm",
            "tone, 'a'.mp3",
            "tone.wav",
            "50% off %03d.png",
            "p#1.jpg",
            "s.srt",
            "d.json",
            "y.yaml",
            "t.csv",
            "two.pdf",
        ] {
            let paths = one(name);
            let kind = kind_of_all(&paths);
            let mut items = formats_for(&paths);
            items.extend(tools_for(&paths));
            for item in items {
                if !available(kind, item)
                    || is_file_op(item)
                    || item == "file:locks"
                    || matches!(
                        (kind, item),
                        ("spreadsheet", "pdf" | "ods" | "html") | ("pdf", "docx")
                    )
                    || matches!(
                        (name, item),
                        ("100%d odd.webm", "mp3") | (_, "video:subs" | "pdf:unlock")
                    )
                {
                    continue;
                }
                let mut p = Params::new();
                for (k, v) in [
                    ("box", "0.1,0.1,0.9,0.9"),
                    ("start", "0.2"),
                    ("end", "0.6"),
                    ("pages", "1"),
                    ("password", "x"),
                    ("width", "20"),
                    ("height", if kind == "video" { "240" } else { "20" }),
                ] {
                    p.insert(k.into(), v.into());
                }
                let ctx = Ctx::default();
                n += 1;
                match run(&paths, item, &p, &ctx) {
                    Ok(out) => {
                        for o in &out {
                            if std::fs::metadata(o).map_or(0, |m| m.len()) == 0 {
                                bad.push(format!("{name} {item}: empty {}", o.display()));
                            }
                            let _ = std::fs::remove_file(o).or_else(|_| std::fs::remove_dir_all(o));
                        }
                        if out.is_empty() && ctx.message.lock().unwrap().is_none() {
                            bad.push(format!("{name} {item}: no output"));
                        }
                    }
                    Err(e) => bad.push(format!("{name} {item}: {e}")),
                }
            }
        }
        let left = std::fs::read_dir(&d).unwrap().count();
        assert!(
            bad.is_empty(),
            "{n} run, {} failed:\n{}",
            bad.len(),
            bad.join("\n")
        );
        assert_eq!(left, 11, "temporary files left behind");
        eprintln!("{n} conversions ran");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Damaged files must give an error or a guarded panic, never a hang.
    #[test]
    #[ignore]
    fn damaged_files() {
        let dir = std::env::var("SWIFT_FUZZ_DIR").unwrap();
        let d = crate::fs::paths::test_dir("damaged");
        let mut seed = 1u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let mut tally = BTreeMap::<String, (u32, u32, u128)>::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let src = e.path();
            let orig = std::fs::read(&src).unwrap();
            let ext = ext_of(&src);
            for round in 0..60 {
                let mut b = orig.clone();
                if round % 4 == 0 {
                    b.truncate(rnd() % b.len().max(1));
                } else {
                    for _ in 0..(1 + round / 4) {
                        let i = rnd() % b.len();
                        b[i] = rnd() as u8;
                    }
                }
                let f = d.join(format!("x{round}.{ext}"));
                std::fs::write(&f, b).unwrap();
                let t = std::time::Instant::now();
                let (f2, e2) = (f.clone(), ext.clone());
                let r = crate::jobs::isolated(move || {
                    let _ = crate::thumbs::decode(&f2, 256);
                    let _ = crate::fs::archive_view::read_items(&f2);
                    let _ = crate::meta::read(&f2);
                    if e2 == "pdf" {
                        let _ = run(
                            std::slice::from_ref(&f2),
                            "png",
                            &Params::new(),
                            &Ctx::default(),
                        );
                        let _ = run(
                            std::slice::from_ref(&f2),
                            "txt",
                            &Params::new(),
                            &Ctx::default(),
                        );
                    }
                });
                let t = t.elapsed().as_millis();
                let s = tally.entry(ext.clone()).or_default();
                s.0 += 1;
                s.1 += u32::from(r.is_none());
                s.2 = s.2.max(t);
                let _ = std::fs::remove_file(&f);
            }
        }
        for (k, v) in &tally {
            println!(
                "{k}: {} files, {} panics caught, slowest {} ms",
                v.0, v.1, v.2
            );
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
