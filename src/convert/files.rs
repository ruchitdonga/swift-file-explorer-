//! Tools for any file (ported from Shiftdial's files.py): SHA-256, "Same?"
//! and "In use by". The last two answer with a message instead of a file.

use super::{Ctx, Error, Output, Params, Result};
use std::io::Read;
use std::path::{Path, PathBuf};

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn tool(paths: &[PathBuf], id: &str, _p: &Params, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    match id {
        "file:hash" => hash(paths, ctx),
        "file:same" => {
            *ctx.message.lock().map_err(|_| Error::Msg("busy".into()))? =
                Some(same_report(paths, ctx)?);
            Ok(Vec::new())
        }
        "file:locks" => {
            *ctx.message.lock().map_err(|_| Error::Msg("busy".into()))? = Some(locks_report(paths));
            Ok(Vec::new())
        }
        _ => Err(Error::Msg(format!("Unknown tool {id}"))),
    }
}

fn sha256(src: &Path, ctx: &Ctx, done: &mut u64, total: u64) -> Result<String> {
    let mut f = std::fs::File::open(src)?;
    let mut h = crate::hash::Sha256::default();
    let mut buf = vec![0u8; 1 << 20];
    let name = name_of(src);
    loop {
        ctx.check()?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        *done += n as u64;
        ctx.report(
            *done as f32 / total.max(1) as f32,
            &format!("Hashing {name}"),
        );
    }
    Ok(crate::hash::hex(&h.finish()))
}

/// SHA-256 of each file into "<file>.sha256" (sha256sum format), and onto
/// the clipboard.
fn hash(paths: &[PathBuf], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let total: u64 = paths
        .iter()
        .filter_map(|p| p.metadata().ok())
        .map(|m| m.len())
        .sum();
    let mut done = 0;
    let (mut outputs, mut lines) = (Vec::new(), Vec::new());
    for src in paths {
        let digest = sha256(src, ctx, &mut done, total)?;
        let name = name_of(src);
        let out = Output::new(src.parent().unwrap_or(Path::new(".")), &name, "sha256");
        std::fs::write(&out.tmp, format!("{digest} *{name}\n"))?;
        outputs.push(out.commit()?);
        lines.push(if paths.len() == 1 {
            digest
        } else {
            format!("{digest}  {name}")
        });
    }
    if let Ok(mut c) = ctx.clipboard.lock() {
        *c = Some(lines.join("\n"));
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

/// Which files have identical content (only equal sizes are hashed).
fn same_report(paths: &[PathBuf], ctx: &Ctx) -> Result<String> {
    let mut by_size: std::collections::BTreeMap<u64, Vec<&PathBuf>> = Default::default();
    for p in paths {
        by_size.entry(p.metadata()?.len()).or_default().push(p);
    }
    let total: u64 = paths
        .iter()
        .filter_map(|p| p.metadata().ok())
        .map(|m| m.len())
        .sum();
    let mut done = 0;
    let mut groups: Vec<Vec<String>> = Vec::new();
    for files in by_size.values().filter(|f| f.len() > 1) {
        let mut by_hash: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for f in files {
            by_hash
                .entry(sha256(f, ctx, &mut done, total)?)
                .or_default()
                .push(name_of(f));
        }
        groups.extend(by_hash.into_values().filter(|g| g.len() > 1));
    }
    Ok(if paths.len() == 2 {
        let (a, b) = (name_of(&paths[0]), name_of(&paths[1]));
        if groups.is_empty() {
            format!("{a} and {b} are different.")
        } else {
            format!("{a} and {b} are identical.")
        }
    } else if groups.first().is_some_and(|g| g.len() == paths.len()) {
        format!("All {} files are identical.", paths.len())
    } else if groups.is_empty() {
        format!("All {} files are different.", paths.len())
    } else {
        let list: Vec<String> = groups
            .iter()
            .map(|g| format!("• {}", g.join(", ")))
            .collect();
        format!(
            "Identical:\n{}\n\nThe others are all different.",
            list.join("\n")
        )
    })
}

fn locks_report(paths: &[PathBuf]) -> String {
    let mut names: Vec<String> = paths.iter().take(3).map(|p| name_of(p)).collect();
    if paths.len() > 3 {
        names.push("…".into());
    }
    let names = names.join(", ");
    match crate::locks::find(paths) {
        Err(e) => format!("Couldn't check {names}: {e}"),
        Ok(v) if v.is_empty() => format!("Nothing is using {names} right now."),
        Ok(v) => {
            let apps: Vec<String> = v
                .iter()
                .map(|l| format!("{}  (process {})", l.name, l.pid))
                .collect();
            format!(
                "{names} is open in:\n\n{}\n\nClose it there, then try again.",
                apps.join("\n")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_same() {
        let d = std::env::temp_dir().join(format!("swift-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, t) in [("a.txt", "abc"), ("b.txt", "abc"), ("c.txt", "xyz")] {
            std::fs::write(d.join(n), t).unwrap();
        }
        let ctx = Ctx::default();
        let out = tool(&[d.join("a.txt")], "file:hash", &Params::new(), &ctx).unwrap();
        assert_eq!(out, vec![d.join("a.txt.sha256")]);
        let line = std::fs::read_to_string(&out[0]).unwrap();
        assert_eq!(
            line,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *a.txt\n"
        );
        assert!(
            ctx.clipboard
                .lock()
                .unwrap()
                .as_deref()
                .unwrap()
                .starts_with("ba7816bf")
        );
        let ctx = Ctx::default();
        tool(
            &[d.join("a.txt"), d.join("b.txt")],
            "file:same",
            &Params::new(),
            &ctx,
        )
        .unwrap();
        assert_eq!(
            ctx.message.lock().unwrap().as_deref(),
            Some("a.txt and b.txt are identical.")
        );
        let ctx = Ctx::default();
        tool(
            &[d.join("a.txt"), d.join("b.txt"), d.join("c.txt")],
            "file:same",
            &Params::new(),
            &ctx,
        )
        .unwrap();
        let m = ctx.message.lock().unwrap().clone().unwrap();
        assert!(m.starts_with("Identical:\n• a.txt, b.txt"), "{m}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
