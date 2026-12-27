//! Paste as a file: a copied picture or some text, saved in the folder.

use super::ops::{OpResult, Undo};
use super::paths::{describe_io_error, unique_path};
use crate::platform::clipboard::Loose;
use std::io::Write;
use std::path::Path;

/// Save what was copied into `dir` as a new file (never over another one).
pub fn save(what: Loose, dir: &Path) -> OpResult {
    let day = crate::util::fmt_time(crate::util::now_secs())
        .replace([':', '/', '\\'], ".")
        .replace("  ", " ");
    let (name, data) = match what {
        Loose::Text(t) => {
            // Notepad's line ends on Windows.
            let t = if cfg!(windows) {
                t.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                t
            };
            (format!("Pasted text {day}.txt"), Ok(t.into_bytes()))
        }
        Loose::Image {
            width,
            height,
            rgba,
        } => (
            format!("Pasted picture {day}.png"),
            png(width, height, rgba),
        ),
    };
    let fail = |e: String| OpResult {
        errors: vec![e],
        ..Default::default()
    };
    let data = match data {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let path = unique_path(dir, &name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| {
            f.write_all(&data).inspect_err(|_| {
                // Ours, and only half there.
                let _ = std::fs::remove_file(&path);
            })
        });
    if let Err(e) = written {
        return fail(describe_io_error(&e, &path));
    }
    OpResult {
        undo: Some(Undo::New(path.clone())),
        changed: vec![dir.to_path_buf()],
        created: vec![path],
        ..Default::default()
    }
}

fn png(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return Err("The copied picture could not be read".into());
    }
    // Some programs leave the transparency at zero: that isn't an empty
    // picture. And a picture without any is smaller saved without it.
    let clear = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    if clear {
        rgba.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p[3] = 255);
    }
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .map(image::DynamicImage::ImageRgba8)
        .ok_or("The copied picture could not be read")?;
    let solid = img
        .as_rgba8()
        .is_some_and(|i| i.pixels().all(|p| p[3] == 255));
    let img = if solid {
        image::DynamicImage::ImageRgb8(img.into_rgb8())
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("Could not save the picture: {e}"))?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_picture_become_files() {
        let d = crate::fs::paths::test_dir("paste");
        let r = save(Loose::Text("hello\nthere".into()), &d);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let t = std::fs::read_to_string(&r.created[0]).unwrap();
        assert_eq!(t.replace("\r\n", "\n"), "hello\nthere");
        // The same minute again: another name, the first stays.
        let r2 = save(Loose::Text("two".into()), &d);
        assert_ne!(r.created, r2.created);
        assert!(r.created[0].exists() && r2.undo.is_some());
        let r = save(
            Loose::Image {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 0, 0, 255, 0, 0],
            },
            &d,
        );
        let i = image::open(&r.created[0]).unwrap().into_rgba8();
        assert_eq!(i.get_pixel(1, 0).0, [0, 255, 0, 255]);
        // Nonsense from another program is an error, not a crash.
        let bad = Loose::Image {
            width: 9,
            height: 9,
            rgba: vec![0; 3],
        };
        assert_eq!(save(bad, &d).errors.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
