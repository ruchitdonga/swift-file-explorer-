//! Colour themes: the built-in ones, and the user's own `theme.toml` files
//! in the `themes` folder next to Swift's settings.
//!
//! The file format is the one RustyFiles uses (`[dark]` and `[light]` tables
//! of `#RRGGBB` or `#RRGGBBAA` colours), so its themes work here too. Keys
//! Swift has no use for are ignored.

use super::theme::{Pal, base_palette, mix, rgb};
use eframe::egui::Color32;
use std::path::{Path, PathBuf};

/// Settings value of a theme from the themes folder: this plus its name.
pub const OWN: &str = "file:";
const MAX_FILE: u64 = 64 * 1024;
const MAX_OWN: usize = 300;

/// Colours of one mode, as 0xRRGGBB: window, panels, file list, lines,
/// text, second text, third text, accent, danger.
type Seeds = [u32; 9];

pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    dark: Option<Seeds>,
    light: Option<Seeds>,
}

const fn both(id: &'static str, name: &'static str, dark: Seeds, light: Seeds) -> Builtin {
    Builtin {
        id,
        name,
        dark: Some(dark),
        light: Some(light),
    }
}

const fn dark(id: &'static str, name: &'static str, dark: Seeds) -> Builtin {
    Builtin {
        id,
        name,
        dark: Some(dark),
        light: None,
    }
}

/// The first one is Swift's own look (its colours are in `theme.rs`).
#[rustfmt::skip]
pub const BUILTIN: &[Builtin] = &[
    Builtin { id: "", name: "Swift", dark: None, light: None },
    dark("oled", "OLED black",
        [0x000000, 0x0A0A0B, 0x000000, 0x252528, 0xEDEDED, 0xB8B8BA, 0x8E8E92, 0xFF8A1F, 0xFF6B6B]),
    both("ocean", "Ocean",
        [0x0B141C, 0x101D28, 0x12212E, 0x1D3343, 0xDCE9F2, 0xA9C0D0, 0x7F98AA, 0x2FB8C6, 0xFF6B6B],
        [0xDDEAF0, 0xEAF3F7, 0xFAFDFE, 0xCBDDE6, 0x14303F, 0x36566A, 0x5B7888, 0x0E7C93, 0xC42B1C]),
    both("nord", "Nord",
        [0x272C36, 0x2E3440, 0x323845, 0x434C5E, 0xECEFF4, 0xD8DEE9, 0xA3ADBF, 0x88C0D0, 0xE0838B],
        [0xE5E9F0, 0xECEFF4, 0xF8F9FB, 0xD8DEE9, 0x2E3440, 0x434C5E, 0x616E88, 0x5E81AC, 0xB3404A]),
    both("dracula", "Dracula",
        [0x21222C, 0x282A36, 0x2B2D3A, 0x44475A, 0xF8F8F2, 0xC6C9DC, 0x9AA3C7, 0xBD93F9, 0xFF5555],
        [0xEFEBDA, 0xFAF6E6, 0xFFFDF5, 0xDEDCCF, 0x1F1F1F, 0x44475A, 0x6C664B, 0x644AC9, 0xCB3A2A]),
    both("catppuccin", "Catppuccin",
        [0x11111B, 0x181825, 0x1E1E2E, 0x313244, 0xCDD6F4, 0xBAC2DE, 0x9399B2, 0xCBA6F7, 0xF38BA8],
        [0xDCE0E8, 0xE6E9EF, 0xEFF1F5, 0xCCD0DA, 0x4C4F69, 0x5C5F77, 0x6C6F85, 0x8839EF, 0xD20F39]),
    both("tokyo-night", "Tokyo Night",
        [0x16161E, 0x1A1B26, 0x1F202E, 0x292E42, 0xC0CAF5, 0xA9B1D6, 0x868CB0, 0x7AA2F7, 0xF7768E],
        [0xD0D5E3, 0xE1E2E7, 0xEFF0F5, 0xC4C8DA, 0x343B58, 0x4C5372, 0x5F6A9A, 0x2E7DE9, 0xC2184B]),
    both("rose-pine", "Rosé Pine",
        [0x191724, 0x1F1D2E, 0x232136, 0x403D52, 0xE0DEF4, 0xBDB9D6, 0x908CAA, 0xEBBCBA, 0xEB6F92],
        [0xF2E9E1, 0xFAF4ED, 0xFFFAF3, 0xDFDAD9, 0x575279, 0x6E6A86, 0x797593, 0xD7827E, 0xB4637A]),
    both("gruvbox", "Gruvbox",
        [0x1D2021, 0x282828, 0x2C2A29, 0x504945, 0xEBDBB2, 0xD5C4A1, 0xA89984, 0xFE8019, 0xFB4934],
        [0xEBDBB2, 0xF2E5BC, 0xFBF1C7, 0xD5C4A1, 0x3C3836, 0x504945, 0x7C6F64, 0xAF3A03, 0x9D0006]),
    both("everforest", "Everforest",
        [0x232A2E, 0x2D353B, 0x2F383E, 0x475258, 0xD3C6AA, 0xBDB79E, 0x9DA9A0, 0xA7C080, 0xE67E80],
        [0xEFEBD4, 0xF4F0D9, 0xFDF6E3, 0xE0DCC7, 0x5C6A72, 0x66767D, 0x74836F, 0x8DA101, 0xC9302C]),
    both("solarized", "Solarized",
        [0x00212B, 0x073642, 0x002B36, 0x17505F, 0x93A1A1, 0x839496, 0x6C828A, 0x268BD2, 0xDC322F],
        [0xE6DFC8, 0xEEE8D5, 0xFDF6E3, 0xDDD6C1, 0x586E75, 0x657B83, 0x7B8C8F, 0x268BD2, 0xDC322F]),
    both("one", "One",
        [0x1B1E23, 0x21252B, 0x282C34, 0x3A3F4B, 0xD0D5DE, 0xABB2BF, 0x8B929E, 0x61AFEF, 0xE06C75],
        [0xEAEAEB, 0xF2F2F3, 0xFAFAFA, 0xDBDBDC, 0x383A42, 0x575962, 0x6F7178, 0x4078F2, 0xCA3B2E]),
    both("github", "GitHub",
        [0x010409, 0x0D1117, 0x11161D, 0x30363D, 0xE6EDF3, 0xB1BAC4, 0x8B949E, 0x2F81F7, 0xF85149],
        [0xEFF2F5, 0xF6F8FA, 0xFFFFFF, 0xD1D9E0, 0x1F2328, 0x424A53, 0x656D76, 0x0969DA, 0xD1242F]),
    both("kanagawa", "Kanagawa",
        [0x16161D, 0x1F1F28, 0x23232E, 0x363646, 0xDCD7BA, 0xC8C093, 0x9A9680, 0x7E9CD8, 0xE46876],
        [0xE7DBA0, 0xF2ECBC, 0xF9F4D6, 0xD5CEA3, 0x43436C, 0x545464, 0x716E61, 0x4D699B, 0xC84053]),
    dark("monokai", "Monokai",
        [0x1E1F1C, 0x272822, 0x2B2C26, 0x45443A, 0xF8F8F2, 0xCFCFC2, 0x9C9B8C, 0xA6E22E, 0xF92672]),
    both("contrast", "High contrast",
        [0x000000, 0x000000, 0x000000, 0x8A8A8A, 0xFFFFFF, 0xFFFFFF, 0xD6D6D6, 0xFFD400, 0xFF7B7B],
        [0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0x6A6A6A, 0x000000, 0x000000, 0x333333, 0x0037DA, 0xB00000]),
];

/// The colours of a theme. A mode it doesn't have keeps Swift's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    dark: Option<Pal>,
    light: Option<Pal>,
}

impl Look {
    pub fn pal(&self, dark: bool) -> Pal {
        let p = if dark { self.dark } else { self.light };
        p.unwrap_or_else(|| base_palette(dark))
    }

    /// The only mode this theme is made for (`true` = dark).
    pub fn only(&self) -> Option<bool> {
        match (self.dark, self.light) {
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            _ => None,
        }
    }
}

impl Builtin {
    pub fn look(&self) -> Look {
        Look {
            dark: self.dark.map(|s| from_seeds(true, s)),
            light: self.light.map(|s| from_seeds(false, s)),
        }
    }
}

/// How well `a` can be told from `b` (WCAG: 1 to 21; text needs 4.5).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let f = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    };
    let (a, b) = (lum(a), lum(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `c`, moved towards white or black until it can be read on every `bg`.
pub fn readable(c: Color32, bg: &[Color32], min: f32) -> Color32 {
    let worst = |c| {
        let all = bg.iter().map(|b| contrast(c, *b));
        all.fold(f32::MAX, f32::min)
    };
    let to = if worst(Color32::WHITE) > worst(Color32::BLACK) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    (0..=20)
        .map(|i| mix(c, to, i as f32 / 20.0))
        .find(|c| worst(*c) >= min)
        .unwrap_or(to)
}

/// Black or white text for an accent fill, whichever reads better.
pub fn text_on(c: Color32) -> Color32 {
    let (d, l) = (rgb(0x18191B), rgb(0xFFFFFF));
    if contrast(d, c) >= contrast(l, c) {
        d
    } else {
        l
    }
}

fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn from_seeds(dark: bool, s: Seeds) -> Pal {
    let [
        gap,
        chrome,
        content,
        line,
        text,
        text2,
        text3,
        accent,
        danger,
    ] = s.map(rgb);
    finish(Pal {
        dark,
        chrome,
        content,
        gap,
        card_stroke: line,
        field: if dark {
            mix(chrome, gap, 0.35)
        } else {
            content
        },
        field_hover: mix(if dark { chrome } else { content }, text, 0.03),
        field_stroke: line,
        button: if dark {
            mix(chrome, text, 0.04)
        } else {
            content
        },
        text,
        text2,
        text3,
        accent,
        on_accent: text_on(accent),
        hover: alpha(text, if dark { 14 } else { 12 }),
        pressed: alpha(text, if dark { 8 } else { 22 }),
        selected: mix(content, accent, if dark { 0.14 } else { 0.16 }),
        selected_hover: mix(content, accent, if dark { 0.2 } else { 0.22 }),
        divider: mix(content, line, 0.75),
        danger,
    })
}

/// Whatever a theme sets, everything can be read: a surface its text can't
/// be read on takes the colour of the file list, and faint text gets clearer.
fn finish(mut p: Pal) -> Pal {
    // Black or white, the clearest text there can be.
    let most = readable(p.text, &[p.content], 22.0);
    for bg in [&mut p.gap, &mut p.chrome, &mut p.field, &mut p.button] {
        if contrast(most, *bg) < 6.0 {
            *bg = p.content;
        }
    }
    let bg = [p.gap, p.chrome, p.content, p.field, p.button];
    p.text = readable(p.text, &bg, 6.0);
    p.text2 = readable(p.text2, &bg, 4.5);
    p.text3 = readable(p.text3, &bg, 3.6);
    p.accent = readable(p.accent, &[p.chrome, p.content], 2.6);
    p.danger = readable(p.danger, &[p.chrome, p.content], 3.6);
    if contrast(p.text, p.selected) < 4.5 {
        p.selected = mix(p.content, p.accent, 0.12);
        p.selected_hover = mix(p.content, p.accent, 0.17);
    }
    if contrast(p.text, p.selected_hover) < 4.2 {
        p.selected_hover = p.selected;
    }
    if contrast(p.on_accent, p.accent) < 3.0 {
        p.on_accent = text_on(p.accent);
    }
    p
}

/// `#RGB`, `#RRGGBB` or `#RRGGBBAA`.
fn hex(s: &str) -> Option<[u8; 4]> {
    let s = s.trim().strip_prefix('#')?;
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    match s.len() {
        3 => {
            let [_, a, b] = [0, v >> 8, v >> 4 & 15].map(|n| n as u8 * 17);
            Some([a, b, (v & 15) as u8 * 17, 255])
        }
        6 => Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]),
        8 => Some(v.to_be_bytes()),
        _ => None,
    }
}

/// One mode of a theme file. Colours it leaves out follow from the others.
fn from_table(dark: bool, t: &toml::Table) -> Option<Pal> {
    let raw = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| t.get(*k).and_then(|v| v.as_str()).and_then(hex))
    };
    // See-through colours are laid over what's behind them.
    let over = |keys: &[&str], base: Color32| {
        raw(keys).map(|[r, g, b, a]| mix(base, Color32::from_rgb(r, g, b), f32::from(a) / 255.0))
    };
    let base = base_palette(dark);
    let known = [
        "window_bg",
        "titlebar_bg",
        "sidebar_bg",
        "card_bg",
        "content_bg",
        "text",
        "accent",
    ];
    raw(&known)?;
    let gap = over(&["window_bg", "titlebar_bg"], base.gap)
        .or_else(|| over(&["sidebar_bg", "content_bg"], base.gap))
        .unwrap_or(base.gap);
    let own_bg = raw(&known[..5]).is_some();
    let or = |own: Color32| if own_bg { gap } else { own };
    let content = over(&["content_bg"], gap).unwrap_or(or(base.content));
    let chrome = over(&["sidebar_bg", "card_bg"], gap).unwrap_or(or(base.chrome));
    let text = over(&["text"], content).unwrap_or(base.text);
    let accent = over(&["accent"], content).unwrap_or(base.accent);
    let line = over(&["border"], content).unwrap_or_else(|| mix(content, text, 0.13));
    let n = |c: Color32| u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
    let text2 = over(&["text_secondary"], content).unwrap_or_else(|| mix(content, text, 0.78));
    let text3 = over(&["text_tertiary"], content).unwrap_or_else(|| mix(content, text, 0.6));
    let danger = over(&["danger"], content).unwrap_or(base.danger);
    let mut p = from_seeds(
        dark,
        [
            gap, chrome, content, line, text, text2, text3, accent, danger,
        ]
        .map(n),
    );
    if let Some(c) = over(&["address_bar_bg"], gap) {
        p.field = c;
        p.field_hover = mix(c, text, 0.03);
    }
    if let Some(c) = over(&["tab_active"], gap) {
        p.button = c;
    }
    if let Some(c) = over(&["divider"], content) {
        p.divider = c;
    }
    if let Some(c) = over(&["accent_text"], accent) {
        p.on_accent = c;
    }
    if let Some(c) = over(&["selection"], content) {
        p.selected = c;
        p.selected_hover = mix(c, text, 0.05);
    }
    for (key, to) in [("hover", &mut p.hover), ("pressed", &mut p.pressed)] {
        if let Some([r, g, b, a]) = raw(&[key]) {
            // Laid over text, so never solid.
            *to = Color32::from_rgba_unmultiplied(r, g, b, a.min(90));
        }
    }
    Some(finish(p))
}

/// Read a theme file's text.
pub fn parse(text: &str) -> Result<Look, String> {
    let t: toml::Table = text
        .trim_start_matches('\u{feff}')
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_string())?;
    let mode = |key, dark| {
        let t = t.get(key)?.as_table()?;
        from_table(dark, t)
    };
    let l = Look {
        dark: mode("dark", true),
        light: mode("light", false),
    };
    if l.dark.is_none() && l.light.is_none() {
        return Err("it has no colours under [dark] or [light]".into());
    }
    Ok(l)
}

/// Where the user's own themes are.
pub fn dir() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("themes"))
}

fn read(file: &Path) -> Result<String, String> {
    let m = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() > MAX_FILE {
        return Err("it is not a theme file".into());
    }
    std::fs::read_to_string(file).map_err(|e| e.to_string())
}

/// `<name>.toml`, or `<name>/theme.toml` as RustyFiles has them.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    // One plain name: never a way out of the folder or to a server.
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
        return None;
    }
    [
        dir.join(format!("{name}.toml")),
        dir.join(name).join("theme.toml"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// A theme from the themes folder.
#[derive(Clone, Debug)]
pub struct Own {
    pub name: String,
    pub look: Result<Look, String>,
}

/// All themes in the folder, by name (worker thread).
pub fn list(dir: &Path) -> Vec<Own> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(5000)
        .filter_map(|e| {
            let p = e.path();
            let n = if p.is_dir() {
                p.file_name()
            } else {
                p.extension().filter(|x| x.eq_ignore_ascii_case("toml"))?;
                p.file_stem()
            };
            Some(n?.to_string_lossy().into_owned())
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let one = |name: String| {
        let look = read(&find(dir, &name)?).and_then(|t| parse(&t));
        Some(Own { name, look })
    };
    names.into_iter().filter_map(one).take(MAX_OWN).collect()
}

/// The colours for the settings value `id`; Swift's own if it can't be read.
pub fn look(id: &str) -> Look {
    if let Some(name) = id.strip_prefix(OWN) {
        let file = dir().and_then(|d| find(&d, name));
        if let Some(Ok(l)) = file.map(|f| read(&f).and_then(|t| parse(&t))) {
            return l;
        }
    }
    let b = BUILTIN.iter().find(|b| b.id == id).unwrap_or(&BUILTIN[0]);
    b.look()
}

/// Copy a theme file into the themes folder. Returns its name there.
pub fn add(dir: &Path, file: &Path) -> Result<String, String> {
    let text = read(file)?;
    parse(&text)?;
    let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned());
    // RustyFiles calls every file theme.toml, in a folder with the name.
    let name = stem(file)
        .filter(|s| !s.eq_ignore_ascii_case("theme"))
        .or_else(|| file.parent().and_then(stem))
        .unwrap_or_else(|| "Theme".into());
    save(dir, name.trim_start_matches('.'), &text)
}

fn save(dir: &Path, name: &str, text: &str) -> Result<String, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = crate::downloads::safe_name(name).unwrap_or_else(|| "Theme".into());
    let free = |n: &str| !dir.join(n).exists() && !dir.join(format!("{n}.toml")).exists();
    let name = (1..1000)
        .map(|i| match i {
            1 => name.clone(),
            i => format!("{name} {i}"),
        })
        .find(|n| free(n))
        .ok_or("there are too many with this name")?;
    let mut f =
        std::fs::File::create_new(dir.join(format!("{name}.toml"))).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(name)
}

/// A copy of `l` in the themes folder, to change. Returns its name and file.
pub fn make_own(dir: &Path, l: &Look) -> Result<(String, PathBuf), String> {
    let name = save(dir, "My theme", &to_toml(l))?;
    let file = dir.join(format!("{name}.toml"));
    Ok((name, file))
}

fn to_toml(l: &Look) -> String {
    let mut s = String::from(
        "# A theme for Swift. Change the colours and save: Swift shows them when\n\
         # you come back to Settings > Appearance.\n",
    );
    for (key, dark) in [("dark", true), ("light", false)] {
        let p = l.pal(dark);
        s += &format!("\n[{key}]\n");
        for (k, c, note) in [
            ("window_bg", p.gap, "behind everything, tabs and toolbar"),
            ("sidebar_bg", p.chrome, "sidebar, menus and windows"),
            ("content_bg", p.content, "the files"),
            ("address_bar_bg", p.field, "text boxes"),
            ("tab_active", p.button, "the open tab and buttons"),
            ("border", p.card_stroke, ""),
            ("divider", p.divider, ""),
            ("text", p.text, ""),
            ("text_secondary", p.text2, ""),
            ("text_tertiary", p.text3, ""),
            ("accent", p.accent, ""),
            ("accent_text", p.on_accent, "text on the accent colour"),
            ("selection", p.selected, "selected files"),
            ("danger", p.danger, "errors"),
        ] {
            let c = format!("{k} = \"#{:02X}{:02X}{:02X}\"", c.r(), c.g(), c.b());
            s += &c;
            if !note.is_empty() {
                s += &format!("  # {note}");
            }
            s.push('\n');
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, p: &Pal) {
        for bg in [p.gap, p.chrome, p.content, p.field, p.button] {
            assert!(contrast(p.text, bg) >= 5.9, "{name}: text");
            assert!(contrast(p.text2, bg) >= 4.4, "{name}: text2");
            assert!(contrast(p.text3, bg) >= 3.5, "{name}: text3");
        }
        assert!(contrast(p.text, p.selected) >= 4.5, "{name}: selected");
        assert!(contrast(p.text, p.selected_hover) >= 4.0, "{name}: hover");
        assert!(contrast(p.on_accent, p.accent) >= 3.0, "{name}: on accent");
        assert!(contrast(p.accent, p.content) >= 2.5, "{name}: accent");
    }

    #[test]
    fn built_in_themes_are_readable() {
        let mut ids: Vec<_> = BUILTIN.iter().map(|b| b.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), BUILTIN.len());
        for b in &BUILTIN[1..] {
            for (dark, seeds) in [(true, b.dark), (false, b.light)] {
                if seeds.is_none() {
                    continue;
                }
                let p = b.look().pal(dark);
                check(b.name, &p);
                assert_eq!(p.dark, dark);
                // Really dark or light: the right set of the two.
                let white = contrast(p.content, Color32::WHITE);
                assert_eq!(white > 6.0, dark, "{}", b.name);
            }
        }
        assert_eq!(BUILTIN[1].look().only(), Some(true));
        assert_eq!(BUILTIN[2].look().only(), None);
    }

    #[test]
    fn theme_files() {
        let l = parse(
            "font = 'X'\n[dark]\nwindow_bg = '#073642'\ncontent_bg = '#002B3680'\n\
             text = '#93A1A1'\naccent = '#268BD2'\nhover = '#93A1A118'\nnew_key = 3\n\
             [[file_colors]]\nextensions = ['a']\ncolor = '#fff'",
        )
        .unwrap();
        assert_eq!(l.only(), Some(true));
        let p = l.pal(true);
        check("file", &p);
        assert_eq!(p.gap, rgb(0x073642));
        assert_eq!(p.content, mix(p.gap, rgb(0x002B36), 128.0 / 255.0));
        // Only an accent: the rest stays Swift's.
        let p = parse("[light]\naccent = '#00F'").unwrap().pal(false);
        assert_eq!(p.accent, rgb(0x0000FF));
        assert_eq!(p.content, base_palette(false).content);
        // Text in the colour of its background can still be read.
        let bad =
            "[dark]\nwindow_bg='#101010'\ncontent_bg='#101010'\ntext='#111'\nselection='#EEE'";
        check("bad", &parse(bad).unwrap().pal(true));
        for bad in [
            "",
            "[dark]",
            "[dark]\ntext='red'",
            "nonsense",
            "dark = 3",
            "[dark]\ntext='#é1'",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(hex("#1af"), Some([0x11, 0xAA, 0xFF, 255]));
        assert_eq!(hex("#+12345"), None);
    }

    #[test]
    fn themes_folder() {
        let d = crate::fs::paths::test_dir("themes");
        let dir = d.join("themes");
        assert!(list(&dir).is_empty());
        let l = BUILTIN[3].look();
        let (name, file) = make_own(&dir, &l).unwrap();
        assert_eq!(name, "My theme");
        assert_eq!(make_own(&dir, &l).unwrap().0, "My theme 2");
        // What's written reads back the same.
        let back = parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        for dark in [true, false] {
            let (a, b) = (l.pal(dark), back.pal(dark));
            assert_eq!((a.gap, a.chrome, a.content), (b.gap, b.chrome, b.content));
            assert_eq!(
                (a.text, a.accent, a.selected),
                (b.text, b.accent, b.selected)
            );
        }
        // RustyFiles: a folder with a theme.toml.
        std::fs::create_dir_all(d.join("Tide")).unwrap();
        let tide = d.join("Tide/theme.toml");
        std::fs::write(&tide, "\u{feff}[dark]\naccent='#3DD6C6'").unwrap();
        assert_eq!(add(&dir, &tide).unwrap(), "Tide");
        std::fs::create_dir_all(dir.join("Folder")).unwrap();
        std::fs::copy(&tide, dir.join("Folder/theme.toml")).unwrap();
        std::fs::write(dir.join("broken.toml"), "[dark").unwrap();
        std::fs::write(d.join("no.toml"), "a = 1").unwrap();
        assert!(add(&dir, &d.join("no.toml")).is_err());
        let all = list(&dir);
        let names: Vec<_> = all.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            ["broken", "Folder", "My theme", "My theme 2", "Tide"]
        );
        assert_eq!(all.iter().filter(|o| o.look.is_err()).count(), 1);
        for bad in ["..", "../no", "", "a:b", r"\\host\x"] {
            assert!(find(&dir, bad).is_none(), "{bad}");
        }
    }
}
