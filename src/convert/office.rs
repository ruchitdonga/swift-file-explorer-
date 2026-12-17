//! Documents, spreadsheets and slides through the office suite already on
//! the PC (ported from Shiftdial's office.py): Microsoft Office through the
//! same PowerShell/COM script, else LibreOffice's command line. CSV/TSV to
//! JSON, XLSX, CSV and TSV need neither.

use super::{Ctx, Error, Output, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

const SCRIPT: &str = r#"
param([string]$app, [string]$src, [string]$out, [int]$fmt)
$ErrorActionPreference = "Stop"
if ($app -eq "word") {
    # Opening a PDF makes Word ask "convert to an editable document?" even when hidden, which would
    # hang. Switch that one prompt off for this run, then put your setting back exactly as it was.
    $key = "HKCU:\Software\Microsoft\Office\16.0\Word\Options"
    $isPdf = $src.ToLower().EndsWith(".pdf")
    if ($isPdf) {
        $old = (Get-ItemProperty $key -Name DisableConvertPdfWarning -ErrorAction SilentlyContinue).DisableConvertPdfWarning
        New-Item $key -Force -ErrorAction SilentlyContinue | Out-Null
        Set-ItemProperty $key -Name DisableConvertPdfWarning -Value 1 -Type DWord
    }
    try {
        $a = New-Object -ComObject Word.Application
        $a.DisplayAlerts = 0
        $d = $a.Documents.Open($src, $false, $true, $false)
        try { $d.SaveAs2($out, $fmt) } finally { $d.Close(0) }
        if ($a.Documents.Count -eq 0) { $a.Quit() }
    } finally {
        if ($isPdf) {
            if ($null -eq $old) { Remove-ItemProperty $key -Name DisableConvertPdfWarning -ErrorAction SilentlyContinue }
            else { Set-ItemProperty $key -Name DisableConvertPdfWarning -Value $old -Type DWord }
        }
    }
} elseif ($app -eq "excel") {
    $a = New-Object -ComObject Excel.Application
    $a.DisplayAlerts = $false
    $w = $a.Workbooks.Open($src, 0, $true)
    try { if ($fmt -lt 0) { $w.ExportAsFixedFormat(0, $out) } else { $w.SaveAs($out, $fmt) } }
    finally { $w.Close($false) }
    if ($a.Workbooks.Count -eq 0) { $a.Quit() }
} else {
    $a = New-Object -ComObject PowerPoint.Application
    $p = $a.Presentations.Open($src, -1, 0, 0)
    try { $p.SaveAs($out, $fmt) } finally { $p.Close() }
    if ($a.Presentations.Count -eq 0) { $a.Quit() }
}
"#;

/// Office SaveAs codes (Excel PDF uses ExportAsFixedFormat, marked -1).
fn code(app: &str, fmt: &str) -> Option<i32> {
    Some(match (app, fmt) {
        ("word", "pdf") => 17,
        ("word", "docx") => 16,
        ("word", "odt") => 23,
        ("word", "rtf") => 6,
        ("word", "txt") => 7, // UTF-16 text, re-encoded after
        ("word", "html") => 10,
        ("excel", "pdf") => -1,
        ("excel", "xlsx") => 51,
        ("excel", "ods") => 60,
        ("excel", "csv") => 62, // CSV UTF-8
        ("excel", "tsv") => 42, // UTF-16 tab-separated, re-encoded after
        ("excel", "html") => 44,
        ("powerpoint", "pdf") => 32,
        ("powerpoint", "pptx") => 24,
        ("powerpoint", "ppt") => 1,
        ("powerpoint", "odp") => 35,
        ("powerpoint", "png") => 18,
        ("powerpoint", "jpg") => 17,
        _ => return None,
    })
}

fn app_for(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "document" => ("word", "Word.Application"),
        "spreadsheet" => ("excel", "Excel.Application"),
        _ => ("powerpoint", "PowerPoint.Application"),
    }
}

/// Is this Office app installed (its COM class registered)?
pub fn has_app(progid: &str) -> bool {
    #[cfg(windows)]
    {
        winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT)
            .open_subkey(format!(r"{progid}\CLSID"))
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = progid;
        false
    }
}

pub fn soffice() -> Option<PathBuf> {
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(var) {
            let exe = PathBuf::from(base)
                .join("LibreOffice")
                .join("program")
                .join("soffice.exe");
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    crate::platform::which("soffice", &[]).or_else(|| crate::platform::which("libreoffice", &[]))
}

/// Can this PC convert office files at all?
pub fn available() -> bool {
    soffice().is_some()
        || [
            "Word.Application",
            "Excel.Application",
            "PowerPoint.Application",
        ]
        .iter()
        .any(|p| has_app(p))
}

/// A hidden office app stuck on a dialog must not hang the job forever.
const TIMEOUT: Duration = Duration::from_secs(600);

fn run(mut cmd: Command, ctx: &Ctx) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let log = std::env::temp_dir().join(format!(
        "swift-office-{}-{:?}.log",
        std::process::id(),
        std::thread::current().id()
    ));
    let f = std::fs::File::create(&log)?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(f.try_clone()?)
        .stderr(f)
        .spawn()
        .map_err(|e| Error::Msg(format!("Couldn't start the office app: {e}")))?;
    let start = Instant::now();
    let status = loop {
        if ctx.cancel.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&log);
            return Err(Error::Cancelled);
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&log);
            return Err(Error::Msg(
                "The office app stopped responding (a dialog may be open); try again".into(),
            ));
        }
        match child.try_wait()? {
            Some(s) => break s,
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let text = super::media::read_text(&std::fs::read(&log).unwrap_or_default());
    let _ = std::fs::remove_file(&log);
    if !status.success() {
        let last = text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        return Err(Error::Msg(format!(
            "Conversion failed: {}",
            if last.is_empty() {
                status.to_string()
            } else {
                last
            }
        )));
    }
    Ok(())
}

fn office_save(app: &str, src: &Path, out: &Path, code: i32, ctx: &Ctx) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("swift-office-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let script = dir.join("office.ps1");
    std::fs::write(&script, SCRIPT)?;
    let src = std::path::absolute(src)?;
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script)
    .arg(app)
    .arg(&src)
    .arg(out)
    .arg(code.to_string());
    run(cmd, ctx)
}

fn libreoffice_save(src: &Path, out: &Path, fmt: &str, ctx: &Ctx) -> Result<()> {
    let exe = soffice().ok_or_else(|| {
        Error::Msg("This conversion needs Microsoft Office or LibreOffice installed".into())
    })?;
    let dir = std::env::temp_dir().join(format!(
        "swift-lo-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir)?;
    let mut cmd = Command::new(exe);
    // LibreOffice calls tab-separated text "csv" with a filter option.
    let target = if fmt == "tsv" {
        "csv:Text - txt - csv (StarCalc):9,34,76"
    } else {
        fmt
    };
    cmd.args(["--headless", "--convert-to", target, "--outdir"])
        .arg(&dir)
        .arg(std::path::absolute(src)?);
    let r = run(cmd, ctx);
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let made = std::fs::read_dir(&dir).ok().and_then(|mut it| {
        it.find_map(|e| {
            let p = e.ok()?.path();
            p.file_stem()
                .is_some_and(|s| s.to_string_lossy() == stem)
                .then_some(p)
        })
    });
    let moved = match (&r, made) {
        (Ok(()), Some(m)) => {
            std::fs::rename(&m, out).or_else(|_| std::fs::copy(&m, out).map(|_| ()))
        }
        _ => Ok(()),
    };
    let _ = std::fs::remove_dir_all(&dir);
    r?;
    moved?;
    if !out.exists() {
        return Err(Error::Msg(format!(
            "LibreOffice produced no {} for {}",
            fmt.to_ascii_uppercase(),
            src.display()
        )));
    }
    Ok(())
}

/// PDF -> DOCX: Word opens PDFs as editable documents; LibreOffice needs
/// its Writer PDF import.
pub fn pdf_to_docx(src: &Path, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let out = Output::next_to(src, "docx");
    ctx.report(0.1, &format!("{} → DOCX", src.display()));
    if has_app("Word.Application") {
        office_save("word", src, &out.tmp, 16, ctx)?;
    } else {
        let exe = soffice().ok_or_else(|| {
            Error::Msg("PDF to DOCX needs Microsoft Word or LibreOffice installed".into())
        })?;
        let dir = std::env::temp_dir().join(format!("swift-lo-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut cmd = Command::new(exe);
        cmd.args([
            "--headless",
            "--infilter=writer_pdf_import",
            "--convert-to",
            "docx:MS Word 2007 XML",
            "--outdir",
        ])
        .arg(&dir)
        .arg(std::path::absolute(src)?);
        let r = run(cmd, ctx);
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let made = dir.join(format!("{stem}.docx"));
        let moved = if r.is_ok() && made.exists() {
            std::fs::rename(&made, &out.tmp).or_else(|_| std::fs::copy(&made, &out.tmp).map(|_| ()))
        } else {
            Ok(())
        };
        let _ = std::fs::remove_dir_all(&dir);
        r?;
        moved?;
    }
    Ok(vec![out.commit()?])
}

fn utf16_to_utf8(path: &Path) -> Result<()> {
    let text = super::media::read_text(&std::fs::read(path)?);
    std::fs::write(path, text)?;
    Ok(())
}

pub fn convert(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("{name} → {}", fmt.to_ascii_uppercase()),
        );
        let kind = super::kind_of(src);
        let ext = super::ext_of(src);
        // CSV/TSV: tables Swift reads itself.
        if matches!(ext.as_str(), "csv" | "tsv") && matches!(fmt, "json" | "xlsx" | "csv" | "tsv") {
            let rows = super::data::read(src)?;
            let out = Output::next_to(src, fmt);
            if fmt == "tsv" {
                std::fs::write(&out.tmp, to_tsv(&rows))?;
            } else {
                super::data::write(&rows, &out.tmp, fmt)?;
            }
            outputs.push(out.commit()?);
            continue;
        }
        // Spreadsheet -> JSON: first sheet as CSV, then rows.
        if kind == "spreadsheet" && fmt == "json" {
            let csv =
                std::env::temp_dir().join(format!("swift-sheet-{}-{i}.csv", std::process::id()));
            let (app, progid) = app_for(kind);
            if has_app(progid) {
                office_save(app, src, &csv, 62, ctx)?;
            } else {
                libreoffice_save(src, &csv, "csv", ctx)?;
            }
            let rows = super::data::read(&csv);
            let _ = std::fs::remove_file(&csv);
            let out = Output::next_to(src, "json");
            super::data::write(&rows?, &out.tmp, "json")?;
            outputs.push(out.commit()?);
            continue;
        }
        let (app, progid) = app_for(kind);
        let code = code(app, fmt).ok_or_else(|| {
            Error::Msg(format!(
                "Can't make {} from {name}",
                fmt.to_ascii_uppercase()
            ))
        })?;
        let use_office = has_app(progid);
        if kind == "slides" && matches!(fmt, "png" | "jpg") {
            // A folder "<name> slides" with one picture per slide.
            let stem = super::split_ext(&name).0;
            let folder = src.parent().unwrap_or(Path::new("."));
            let tmp = folder.join(format!(".swift-slides-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            let r = (|| -> Result<()> {
                if use_office {
                    office_save(app, src, &tmp, code, ctx)
                } else {
                    // LibreOffice exports only the first slide.
                    std::fs::create_dir_all(&tmp)?;
                    libreoffice_save(src, &tmp.join(format!("Slide1.{fmt}")), fmt, ctx)
                }
            })();
            if let Err(e) = r {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(e);
            }
            let dest = crate::fs::paths::unique_path(folder, &format!("{stem} slides"));
            std::fs::rename(&tmp, &dest)?;
            outputs.push(dest);
            continue;
        }
        let out = Output::next_to(src, fmt);
        if use_office {
            office_save(app, src, &out.tmp, code, ctx)?;
            if matches!(fmt, "txt" | "tsv") {
                utf16_to_utf8(&out.tmp)?;
            }
        } else {
            libreoffice_save(src, &out.tmp, fmt, ctx)?;
        }
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

fn to_tsv(rows: &serde_json::Value) -> String {
    let empty = Vec::new();
    let list = rows.as_array().unwrap_or(&empty);
    let mut cols: Vec<String> = Vec::new();
    for r in list {
        if let Some(m) = r.as_object() {
            for k in m.keys() {
                if !cols.contains(k) {
                    cols.push(k.clone());
                }
            }
        }
    }
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = cols.iter().map(|c| clean(c)).collect::<Vec<_>>().join("\t") + "\r\n";
    for r in list {
        let line: Vec<String> = cols
            .iter()
            .map(|c| match r.get(c) {
                Some(serde_json::Value::String(s)) => clean(s),
                Some(serde_json::Value::Null) | None => String::new(),
                Some(v) => clean(&v.to_string()),
            })
            .collect();
        out += &(line.join("\t") + "\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_codes_cover_every_listed_format() {
        for f in ["pdf", "docx", "odt", "rtf", "txt", "html"] {
            assert!(code("word", f).is_some(), "word {f}");
        }
        for f in ["pdf", "xlsx", "ods", "csv", "tsv", "html"] {
            assert!(code("excel", f).is_some(), "excel {f}");
        }
        for f in ["pdf", "png", "jpg", "pptx", "ppt", "odp"] {
            assert!(code("powerpoint", f).is_some(), "ppt {f}");
        }
    }

    #[test]
    fn csv_tables_without_an_office_suite() {
        let d = std::env::temp_dir().join(format!("swift-office-t-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("t.csv");
        std::fs::write(&src, "name;n\nAna;1\n\"B;c\";2\n").unwrap();
        let ctx = Ctx::default();
        let out = convert(std::slice::from_ref(&src), "json", &ctx).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out[0]).unwrap()).unwrap();
        assert_eq!(v[1]["name"], "B;c");
        let out = convert(std::slice::from_ref(&src), "tsv", &ctx).unwrap();
        assert_eq!(
            std::fs::read_to_string(&out[0]).unwrap(),
            "name\tn\r\nAna\t1\r\nB;c\t2\r\n"
        );
        assert!(convert(&[src], "xlsx", &ctx).unwrap()[0].exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// End to end through LibreOffice (skipped when it isn't installed).
    #[test]
    fn converts_documents_and_sheets_with_libreoffice() {
        let Some(lo) = soffice() else { return };
        let d = std::env::temp_dir().join(format!("swift-office-lo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Make a DOCX and an XLSX with LibreOffice itself.
        std::fs::write(d.join("note.html"), "<h1>Hello</h1><p>Swift dial test</p>").unwrap();
        std::fs::write(d.join("sheet.csv"), "name,n\nAna,1\nBo,2\n").unwrap();
        for (src, to) in [
            ("note.html", "docx:MS Word 2007 XML"),
            ("sheet.csv", "xlsx"),
        ] {
            let ok = Command::new(&lo)
                .args(["--headless", "--convert-to", to, "--outdir"])
                .arg(&d)
                .arg(d.join(src))
                .output()
                .is_ok_and(|o| o.status.success());
            if !ok {
                return;
            }
        }
        let ctx = Ctx::default();
        let docx = d.join("note.docx");
        for f in ["pdf", "txt", "odt"] {
            let out = convert(std::slice::from_ref(&docx), f, &ctx)
                .unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(std::fs::metadata(&out[0]).unwrap().len() > 0, "{f}");
        }
        assert!(
            std::fs::read_to_string(d.join("note.txt"))
                .unwrap()
                .contains("Swift dial test")
        );
        assert!(
            std::fs::read(d.join("note.pdf"))
                .unwrap()
                .starts_with(b"%PDF")
        );
        // A real-world PDF (embedded subset fonts) through Swift's PDF engine.
        let t = super::super::pdf::convert(&[d.join("note.pdf")], "txt", &ctx).unwrap();
        let text = std::fs::read_to_string(&t[0]).unwrap();
        assert!(text.contains("Swift dial test"), "{text:?}");
        let png = super::super::pdf::convert(&[d.join("note.pdf")], "png", &ctx).unwrap();
        assert!(
            image::open(&png[0])
                .unwrap()
                .to_luma8()
                .pixels()
                .any(|p| p[0] < 100)
        );
        let docx = super::super::pdf::convert(&[d.join("note.pdf")], "docx", &ctx).unwrap();
        assert!(std::fs::metadata(&docx[0]).unwrap().len() > 1000);
        let out = convert(&[d.join("sheet.xlsx")], "json", &ctx).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out[0]).unwrap()).unwrap();
        assert_eq!(v[1]["name"], "Bo");
        // Nothing left behind but the inputs and the outputs.
        let names: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains(".tmp.")), "{names:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
