//! Vector icons painted with egui shapes (no image assets, no disk access).
//! On Windows real shell icons replace these where available.

use super::vector::El;
use crate::model::Kind;
use eframe::egui::{
    self, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2,
};

/// Square icon rect of size `s` centred in `r`.
pub fn icon_rect(r: Rect, s: f32) -> Rect {
    Rect::from_center_size(r.center(), vec2(s, s))
}

pub fn folder(p: &Painter, r: Rect) {
    super::art::place(p, r, super::art::Place::Folder);
}

pub fn entry(p: &Painter, r: Rect, kind: Kind, ext: &str) {
    match kind {
        Kind::Folder => folder(p, r),
        Kind::Archive => super::art::archive(p, r, ext),
        _ => super::art::file(p, r, kind, ext),
    }
}

/// Cloud glyph (online-only badge, cloud drives).
pub fn cloud(p: &Painter, r: Rect, color: Color32) {
    let w = r.width();
    let h = r.height();
    let base = r.top() + h * 0.70;
    p.circle_filled(pos2(r.left() + w * 0.32, base - h * 0.08), w * 0.20, color);
    p.circle_filled(pos2(r.left() + w * 0.55, base - h * 0.22), w * 0.26, color);
    p.circle_filled(pos2(r.left() + w * 0.76, base - h * 0.06), w * 0.17, color);
    p.rect_filled(
        Rect::from_min_max(
            pos2(r.left() + w * 0.14, base - h * 0.10),
            pos2(r.right() - w * 0.08, base + h * 0.10),
        ),
        CornerRadius::same((h * 0.1) as u8),
        color,
    );
}

/// Small badge drawn in the bottom-left corner of an icon.
pub fn cloud_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.55).clamp(9.0, 22.0);
    let r = Rect::from_min_size(
        pos2(icon.left() - s * 0.15, icon.bottom() - s * 0.75),
        vec2(s, s),
    );
    cloud(p, r, Color32::from_rgb(0x25, 0x63, 0xEB));
}

pub fn pin_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.40).clamp(7.0, 16.0);
    let c = Pos2::new(icon.left() + s * 0.35, icon.bottom() - s * 0.35);
    p.circle_filled(c, s * 0.5, Color32::from_rgb(0x16, 0xA3, 0x4A));
    p.line_segment(
        [c + vec2(-s * 0.22, 0.0), c + vec2(-s * 0.05, s * 0.18)],
        Stroke::new(1.5, Color32::WHITE),
    );
    p.line_segment(
        [c + vec2(-s * 0.05, s * 0.18), c + vec2(s * 0.25, -s * 0.18)],
        Stroke::new(1.5, Color32::WHITE),
    );
}

pub fn link_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.40).clamp(7.0, 14.0);
    let r = Rect::from_min_size(pos2(icon.left(), icon.bottom() - s), vec2(s, s));
    p.rect(
        r,
        CornerRadius::same(1),
        Color32::WHITE,
        Stroke::new(1.0, Color32::from_rgb(0x2B, 0x6C, 0xB0)),
        StrokeKind::Inside,
    );
    p.arrow(
        pos2(r.left() + s * 0.25, r.bottom() - s * 0.25),
        vec2(s * 0.5, -s * 0.5),
        Stroke::new(1.2, Color32::from_rgb(0x2B, 0x6C, 0xB0)),
    );
}

/// Toolbar glyphs, painted as strokes so they never depend on font coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Back,
    Forward,
    Up,
    Refresh,
    Details,
    List,
    Grid,
    Search,
    Close,
    Plus,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    NewFolder,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    Sort,
    Preview,
    Dual,
    Settings,
    Group,
    /// Three dots ("See more").
    More,
}

/// The line icons, on a 24×24 grid (see `vector`).
fn glyph_els(g: Glyph) -> &'static [El] {
    use El::*;
    match g {
        Glyph::Back => &[Path("M19 12H5 M12 19l-7-7 7-7")],
        Glyph::Forward => &[Path("M5 12h14 M12 5l7 7-7 7")],
        Glyph::Up => &[Path("M12 19V5 M5 12l7-7 7 7")],
        Glyph::Refresh => &[Path("M21 12a9 9 0 1 1-2.64-6.36 M21 3v6h-6")],
        Glyph::Details => &[Path("M3 6h18 M3 12h18 M3 18h18")],
        Glyph::List => &[
            Path("M9 6h12 M9 12h12 M9 18h12"),
            Dot(4.5, 6.0, 1.4),
            Dot(4.5, 12.0, 1.4),
            Dot(4.5, 18.0, 1.4),
        ],
        Glyph::Grid => &[
            Rect(3.0, 3.0, 7.5, 7.5, 1.8),
            Rect(13.5, 3.0, 7.5, 7.5, 1.8),
            Rect(3.0, 13.5, 7.5, 7.5, 1.8),
            Rect(13.5, 13.5, 7.5, 7.5, 1.8),
        ],
        Glyph::Search => &[Circle(10.5, 10.5, 6.5), Path("M20 20l-4.8-4.8")],
        Glyph::Close => &[Path("M18 6 6 18 M6 6l12 12")],
        Glyph::Plus => &[Path("M5 12h14 M12 5v14")],
        Glyph::Cut => &[
            Circle(6.0, 6.0, 3.0),
            Circle(6.0, 18.0, 3.0),
            Path("M20 4 8.12 15.88 M14.47 14.48 20 20 M8.12 8.12 12 12"),
        ],
        Glyph::Copy => &[
            Rect(8.0, 8.0, 13.0, 13.0, 2.5),
            Path("M4 16c-1.1 0-2-.9-2-2V5c0-1.7 1.3-3 3-3h9c1.1 0 2 .9 2 2"),
        ],
        Glyph::Paste => &[
            Rect(8.0, 2.0, 8.0, 4.0, 1.2),
            Path("M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"),
        ],
        Glyph::Rename => &[Path(
            "M12 20h9 M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z",
        )],
        Glyph::Delete => &[Path(
            "M3 6h18 M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6 \
             M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M10 11v6 M14 11v6",
        )],
        Glyph::ChevronDown => &[Path("M6 9l6 6 6-6")],
        Glyph::ChevronUp => &[Path("M6 15l6-6 6 6")],
        Glyph::ChevronRight => &[Path("M9 18l6-6-6-6")],
        Glyph::Sort => &[Path("M3 8l4-4 4 4 M7 4v16 M21 16l-4 4-4-4 M17 20V4")],
        Glyph::More => &[
            Dot(5.0, 12.0, 1.7),
            Dot(12.0, 12.0, 1.7),
            Dot(19.0, 12.0, 1.7),
        ],
        Glyph::Group => &[Path("M3 5h6 M3 14h6 M8 9.5h13 M8 18.5h13")],
        Glyph::Preview => &[Rect(3.0, 3.0, 18.0, 18.0, 2.5), Path("M15 3v18")],
        Glyph::Dual => &[Rect(3.0, 3.0, 18.0, 18.0, 2.5), Path("M12 3v18")],
        Glyph::Settings => &[
            Path(
                "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08\
                 a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51\
                 a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08\
                 a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18\
                 a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39\
                 a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09\
                 a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25\
                 a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z",
            ),
            Circle(12.0, 12.0, 3.0),
        ],
        Glyph::NewFolder => &[],
    }
}

pub fn glyph(p: &Painter, r: Rect, g: Glyph, color: Color32) {
    glyph_turned(p, r, g, color, 0.0);
}

/// The same, turned clockwise by `angle` radians.
pub fn glyph_turned(p: &Painter, r: Rect, g: Glyph, color: Color32, angle: f32) {
    if g == Glyph::NewFolder {
        // Coloured: a folder with a green plus.
        let c = r.center();
        let u = r.width().min(r.height()) * 0.5 * 0.62;
        folder(
            p,
            Rect::from_center_size(c - vec2(u * 0.2, 0.0), vec2(u * 1.8, u * 1.8)),
        );
        let pc = c + vec2(u * 0.65, u * 0.55);
        p.circle_filled(pc, u * 0.45, Color32::from_rgb(0x16, 0xA3, 0x4A));
        let w = Stroke::new(1.4, Color32::WHITE);
        p.line_segment([pc - vec2(u * 0.25, 0.0), pc + vec2(u * 0.25, 0.0)], w);
        p.line_segment([pc - vec2(0.0, u * 0.25), pc + vec2(0.0, u * 0.25)], w);
        return;
    }
    // The 24-grid icons fill ~75 % of their box; the old glyphs used ~62 %
    // of `r`, so draw them in a box a bit smaller than `r`.
    let side = r.width().min(r.height()) * 0.84;
    super::vector::draw_turned(
        p,
        Rect::from_center_size(r.center(), vec2(side, side)),
        glyph_els(g),
        color,
        angle,
    );
}

/// Icon button that stays highlighted while `on` (pane toggles).
pub fn toggle_button(ui: &mut egui::Ui, g: Glyph, on: bool, tip: &str) -> egui::Response {
    icon_button(ui, g, true, on, tip)
}

fn icon_button(ui: &mut egui::Ui, g: Glyph, enabled: bool, on: bool, tip: &str) -> egui::Response {
    let pal = super::theme::pal(ui);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 32.0), sense);
    let r = CornerRadius::same(super::theme::radius());
    let ctx = ui.ctx().clone();
    // Fill fades between off, hovered and on; pressing darkens it.
    let on_t = super::fx::fade(&ctx, resp.id.with("on"), on, 0.15);
    let hov_t = super::fx::fade(&ctx, resp.id.with("hov"), enabled && resp.hovered(), 0.12);
    if on_t > 0.0 {
        ui.painter()
            .rect_filled(rect, r, pal.selected.gamma_multiply(on_t));
    }
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, r, pal.pressed);
    } else if hov_t > 0.0 {
        ui.painter()
            .rect_filled(rect, r, pal.hover.gamma_multiply(hov_t));
    }
    let color = if !enabled {
        pal.text3.gamma_multiply(0.6)
    } else {
        super::theme::mix(pal.text, pal.accent, on_t)
    };
    glyph(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(20.0, 20.0)),
        g,
        color,
    );
    resp.on_hover_text(tip)
}

/// Line icons for the sidebar places (same 24-grid style as the toolbar).
pub mod line {
    use super::super::vector::El::{self, *};

    pub const HOME: &[El] = &[Path(
        "M3 10.5 12 3l9 7.5 M5 9v11a1 1 0 0 0 1 1h4v-6h4v6h4a1 1 0 0 0 1-1V9",
    )];
    pub const IMAGE: &[El] = &[
        Rect(3.0, 3.0, 18.0, 18.0, 3.0),
        Circle(9.0, 9.0, 2.0),
        Path("M21 15l-5-5L5 21"),
    ];
    pub const PC: &[El] = &[Rect(3.0, 4.0, 18.0, 12.0, 2.0), Path("M1.5 20h21")];
    pub const MEMORY: &[El] = &[
        Rect(5.0, 5.0, 14.0, 14.0, 2.5),
        Rect(9.5, 9.5, 5.0, 5.0, 1.0),
        Path("M9 5V2 M15 5V2 M9 22v-3 M15 22v-3 M5 9H2 M5 15H2 M22 9h-3 M22 15h-3"),
    ];
    pub const NETWORK: &[El] = &[
        Circle(12.0, 5.0, 2.5),
        Circle(5.0, 19.0, 2.5),
        Circle(19.0, 19.0, 2.5),
        Path("M12 7.5v5 M12 12.5L6.5 17 M12 12.5l5.5 4.5"),
    ];
    pub const DESKTOP: &[El] = &[Rect(2.0, 3.0, 20.0, 14.0, 2.5), Path("M8 21h8 M12 17v4")];
    pub const DOWNLOAD: &[El] = &[Path("M12 3v12 M7 10l5 5 5-5 M5 21h14")];
    pub const DOCUMENT: &[El] = &[Path(
        "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z M14 2v6h6 M8 13h8 M8 17h5",
    )];
    pub const MUSIC: &[El] = &[
        Path("M9 18V5l12-2v13"),
        Circle(6.0, 18.0, 3.0),
        Circle(18.0, 16.0, 3.0),
    ];
    pub const VIDEO: &[El] = &[Rect(2.0, 4.0, 20.0, 16.0, 3.0), Path("M10 9l5 3-5 3z")];
    pub const VOLUME: &[El] = &[Path(
        "M11 5 6.5 9H3v6h3.5L11 19z M15 9a4 4 0 0 1 0 6 M18 6.5a8 8 0 0 1 0 11",
    )];
    pub const MUTED: &[El] = &[Path("M11 5 6.5 9H3v6h3.5L11 19z M16 9.5l5 5 M21 9.5l-5 5")];
    pub const REPEAT: &[El] = &[Path(
        "M17 2l4 4-4 4 M3 11V9a3 3 0 0 1 3-3h15 M7 22l-4-4 4-4 M21 13v2a3 3 0 0 1-3 3H3",
    )];
    pub const SLIDERS: &[El] = &[
        Path("M4 7h9 M19 7h1 M4 17h1 M11 17h9"),
        Circle(16.0, 7.0, 2.8),
        Circle(8.0, 17.0, 2.8),
    ];
    pub const PALETTE: &[El] = &[
        Path(
            "M12 3a9 9 0 0 0 0 18c1.4 0 2-.9 2-1.9 0-1.5-1.2-1.6-1.2-2.9 0-1 .8-1.7 1.8-1.7H17a4 4 0 0 0 4-4C21 6.3 17 3 12 3z",
        ),
        Dot(7.5, 11.5, 1.2),
        Dot(10.5, 7.5, 1.2),
        Dot(15.5, 8.0, 1.2),
    ];
    pub const COLUMNS: &[El] = &[Rect(3.0, 4.0, 18.0, 16.0, 3.0), Path("M12 4v16")];
    pub const KEYBOARD: &[El] = &[
        Rect(2.0, 5.0, 20.0, 14.0, 3.0),
        Path("M8 15h8"),
        Dot(6.8, 10.0, 1.1),
        Dot(10.3, 10.0, 1.1),
        Dot(13.7, 10.0, 1.1),
        Dot(17.2, 10.0, 1.1),
    ];
    pub const LINK: &[El] = &[Path(
        "M10 13.5a4.5 4.5 0 0 0 6.8.5l3-3a4.5 4.5 0 0 0-6.4-6.400l-1.7 1.7 M14 10.5a4.5 4.5 0 0 0-6.8-.5l-3 3a4.5 4.5 0 0 0 6.4 6.400l1.7-1.7",
    )];
    pub const UPLOAD: &[El] = &[Path("M12 15V3 M7 8l5-5 5 5 M5 21h14")];
    pub const WIFI: &[El] = &[
        Path("M2.5 9a14 14 0 0 1 19 0 M5.8 12.700a9 9 0 0 1 12.4 0 M9 16.300a4.3 4.3 0 0 1 6 0"),
        Dot(12.0, 19.8, 1.3),
    ];
    pub const FULL: &[El] = &[Path(
        "M8 3H5a2 2 0 0 0-2 2v3 M16 3h3a2 2 0 0 1 2 2v3 M8 21H5a2 2 0 0 1-2-2v-3 M16 21h3a2 2 0 0 0 2-2v-3",
    )];
    pub const FOLDER: &[El] = &[Path(
        "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    )];
    pub const TRASH: &[El] = &[Path(
        "M3 6h18 M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6 M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M10 11v6 M14 11v6",
    )];
    pub const SEARCH: &[El] = &[Circle(10.5, 10.5, 6.5), Path("M20 20l-4.8-4.8")];
    pub const DRIVE: &[El] = &[
        Path(
            "M22 13H2 M5.6 5.2 2 13v4.5a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V13l-3.6-7.8A2 2 0 0 0 16.6 4H7.4a2 2 0 0 0-1.8 1.2z",
        ),
        Dot(6.5, 16.3, 1.1),
        Dot(10.2, 16.3, 1.1),
    ];
    pub const USB: &[El] = &[Path(
        "M8 9V3h8v6 M6 9h12v10a3 3 0 0 1-3 3H9a3 3 0 0 1-3-3z M12 13v4",
    )];
    pub const PHONE: &[El] = &[Rect(6.0, 2.0, 12.0, 20.0, 2.8), Path("M10.5 18.5h3")];
    pub const CLOUD: &[El] = &[Path(
        "M17.5 19H8a6 6 0 1 1 1.6-11.8A6.5 6.5 0 0 1 20 11a4.2 4.2 0 0 1-2.5 8z",
    )];
    pub const DISC: &[El] = &[Circle(12.0, 12.0, 9.5), Circle(12.0, 12.0, 2.5)];
}
