//! Lazy script fallback fonts. The bundled egui fonts cover Latin, Greek,
//! Cyrillic and emoji. When a listing contains names in other scripts, a
//! worker reads one matching OS font file and we add it as a fallback. Each
//! script is loaded at most once, so RAM only grows for scripts in use.

use std::path::PathBuf;

pub const CJK: u8 = 1;
pub const HANGUL: u8 = 2;
pub const RTL: u8 = 4;
pub const INDIC: u8 = 8;
pub const SEA: u8 = 16;
pub const OTHER: u8 = 32;

/// Which fallback scripts does `s` need? Cheap: ASCII returns immediately.
pub fn scripts_of(s: &str) -> u8 {
    if s.is_ascii() {
        return 0;
    }
    let mut m = 0;
    for c in s.chars() {
        let u = c as u32;
        m |= match u {
            0..=0x058F => 0, // Latin, Greek, Cyrillic, Armenian-ish: bundled
            0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF => RTL,
            0x0900..=0x0DFF => INDIC,
            0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF => SEA,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => HANGUL,
            0x2E80..=0x2FFF
            | 0x3000..=0x30FF
            | 0x3190..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF => CJK,
            0x10A0..=0x10FF | 0x1200..=0x139F | 0x2190..=0x23FF | 0x2460..=0x24FF => OTHER,
            _ => 0,
        };
    }
    m
}

fn candidates(script: u8) -> &'static [&'static str] {
    if cfg!(windows) {
        match script {
            CJK => &[
                "msyh.ttc",
                "msyh.ttf",
                "YuGothM.ttc",
                "meiryo.ttc",
                "simsun.ttc",
            ],
            HANGUL => &["malgun.ttf", "gulim.ttc"],
            RTL => &["segoeui.ttf", "arial.ttf", "tahoma.ttf"],
            INDIC => &["Nirmala.ttc", "Nirmala.ttf", "mangal.ttf"],
            SEA => &["LeelawUI.ttf", "leelawad.ttf", "tahoma.ttf"],
            _ => &["seguisym.ttf", "segoeui.ttf"],
        }
    } else {
        match script {
            CJK | HANGUL => &[
                "NotoSansCJK-Regular.ttc",
                "NotoSansCJKsc-Regular.otf",
                "NotoSansCJK-Regular.otc",
                "wqy-microhei.ttc",
                "wqy-zenhei.ttc",
                "DroidSansFallbackFull.ttf",
                "NanumGothic.ttf",
            ],
            RTL => &[
                "NotoSansArabic-Regular.ttf",
                "DejaVuSans.ttf",
                "FreeSans.ttf",
            ],
            INDIC => &[
                "NotoSansDevanagari-Regular.ttf",
                "Lohit-Devanagari.ttf",
                "FreeSans.ttf",
            ],
            SEA => &["NotoSansThai-Regular.ttf", "Garuda.ttf", "FreeSans.ttf"],
            _ => &[
                "DejaVuSans.ttf",
                "FreeSans.ttf",
                "NotoSansSymbols2-Regular.ttf",
            ],
        }
    }
}

fn font_dirs() -> Vec<PathBuf> {
    if cfg!(windows) {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let mut v = vec![windir.join("Fonts")];
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(l).join(r"Microsoft\Windows\Fonts"));
        }
        v
    } else {
        let mut v = vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ];
        if let Some(h) = directories::BaseDirs::new() {
            v.push(h.home_dir().join(".local/share/fonts"));
            v.push(h.home_dir().join(".fonts"));
        }
        v
    }
}

fn find_file(dirs: &[PathBuf], name: &str, depth: u32) -> Option<PathBuf> {
    for d in dirs {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
        if depth > 0
            && let Ok(rd) = std::fs::read_dir(d)
        {
            let subs: Vec<PathBuf> = rd
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect();
            if let Some(p) = find_file(&subs, name, depth - 1) {
                return Some(p);
            }
        }
    }
    None
}

/// Worker: load one font file for each script bit in `mask`.
/// Returns (script bit, font name, bytes).
pub fn load(mask: u8) -> Vec<(u8, String, Vec<u8>)> {
    let dirs = font_dirs();
    let mut out = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for bit in [CJK, HANGUL, RTL, INDIC, SEA, OTHER] {
        if mask & bit == 0 {
            continue;
        }
        for name in candidates(bit) {
            if used.iter().any(|u| u == name) {
                // Same file already covers this script.
                out.push((bit, String::new(), Vec::new()));
                break;
            }
            if let Some(p) = find_file(&dirs, name, 3)
                && let Ok(bytes) = std::fs::read(&p)
            {
                used.push(name.to_string());
                out.push((bit, name.to_string(), bytes));
                break;
            }
        }
    }
    out
}

pub fn install(ctx: &eframe::egui::Context, name: String, bytes: Vec<u8>) {
    use eframe::egui::{FontData, FontFamily};
    use eframe::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    if bytes.is_empty() {
        return;
    }
    ctx.add_font(FontInsert {
        name,
        data: FontData::from_owned(bytes),
        families: vec![
            InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            },
            InsertFontFamily {
                family: FontFamily::Monospace,
                priority: FontPriority::Lowest,
            },
        ],
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_scripts() {
        assert_eq!(scripts_of("hello.txt"), 0);
        assert_eq!(scripts_of("résumé ünï Привет"), 0);
        assert_eq!(scripts_of("報告書.docx"), CJK);
        assert_eq!(scripts_of("사진.jpg"), HANGUL);
        assert_eq!(scripts_of("ملف.pdf"), RTL);
        assert_eq!(scripts_of("नमस्ते"), INDIC);
        assert_eq!(scripts_of("日本 한국"), CJK | HANGUL);
    }
}
