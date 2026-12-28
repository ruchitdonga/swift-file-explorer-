//! Designs: how Swift is laid out and shaped. A design decides whether
//! panels float or touch, how tabs, bars, rows and selections look and which
//! icon style is used; the colours come from the theme (`themes`), so any
//! design goes with any theme.

use super::art::{self, Place};
use super::theme::{self, Pal, mix};
use crate::platform::DriveKind;
use eframe::egui::{
    self, Color32, CornerRadius, Mesh, Painter, Rect, Shape, Stroke, StrokeKind, pos2, vec2,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tabs {
    /// A raised button with an accent line under it.
    Button,
    /// Grows out of the bar below, like File Explorer's.
    Joined,
    /// Panes of glass, the open one brighter.
    Glass,
    /// Flat and square, with an accent line on top.
    Line,
    /// Fully round.
    Capsule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icons {
    /// Coloured pictures.
    Picture,
    /// Outlines in the accent colour.
    Outline,
    /// Outlines in the text's colour.
    Plain,
    /// White on coloured tiles.
    Tile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    /// An accent tint with a bar on the left.
    Bar,
    /// A tint alone.
    Tint,
    Glass,
    /// Filled with the accent.
    Solid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Only shows on hover.
    Bare,
    Boxed,
    Pill,
}

#[derive(Debug)]
pub struct Design {
    /// Saved in the settings.
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Corners of buttons and rows; of cards and menus; of the panels.
    pub radius: u8,
    pub card: u8,
    pub pane: u8,
    /// Space around the panels. 0: they touch, with lines between them.
    pub gap: i8,
    /// The sidebar is a panel too, not part of the window.
    pub side_boxed: bool,
    /// Height of a sidebar row, and what is added to the list's.
    pub side_row: f32,
    pub row_more: f32,
    /// Space left and right of a row's highlight, and above and below it.
    pub row_pad: egui::Vec2,
    pub stripes: bool,
    pub tabs: Tabs,
    pub icons: Icons,
    pub select: Select,
    /// The address bar.
    pub field: Field,
    /// Names next to the command icons, and "New" in the accent colour.
    pub labels: bool,
    /// Headings in small capitals.
    pub caps: bool,
    /// The commands are inside the file panel, not across the window.
    pub inner_bar: bool,
}

pub const DESIGNS: [Design; 5] = [
    Design {
        id: "",
        name: "Swift",
        about: "Floating rounded panels",
        radius: 6,
        card: 8,
        pane: 10,
        gap: 8,
        side_boxed: true,
        side_row: 36.0,
        row_more: 0.0,
        row_pad: vec2(6.0, 1.5),
        stripes: false,
        tabs: Tabs::Button,
        icons: Icons::Picture,
        select: Select::Bar,
        field: Field::Bare,
        labels: true,
        caps: true,
        inner_bar: false,
    },
    Design {
        id: "explorer",
        name: "File Explorer",
        about: "Like Windows 11: edge to edge, tabs joined to the bar",
        radius: 4,
        card: 8,
        pane: 0,
        gap: 0,
        side_boxed: false,
        side_row: 32.0,
        row_more: -4.0,
        row_pad: vec2(4.0, 0.5),
        stripes: false,
        tabs: Tabs::Joined,
        icons: Icons::Picture,
        select: Select::Tint,
        field: Field::Boxed,
        labels: false,
        caps: false,
        inner_bar: false,
    },
    Design {
        id: "glass",
        name: "Glass",
        about: "See-through panels, outline icons, bright edges",
        radius: 9,
        card: 12,
        pane: 10,
        gap: 8,
        side_boxed: false,
        side_row: 34.0,
        row_more: -2.0,
        row_pad: vec2(6.0, 1.0),
        stripes: false,
        tabs: Tabs::Glass,
        icons: Icons::Outline,
        select: Select::Glass,
        field: Field::Pill,
        labels: false,
        caps: false,
        inner_bar: true,
    },
    Design {
        id: "bubble",
        name: "Bubble",
        about: "Big round shapes, tile icons, solid colour",
        radius: 13,
        card: 16,
        pane: 20,
        gap: 12,
        side_boxed: true,
        side_row: 38.0,
        row_more: 2.0,
        row_pad: vec2(8.0, 2.0),
        stripes: false,
        tabs: Tabs::Capsule,
        icons: Icons::Tile,
        select: Select::Solid,
        field: Field::Pill,
        labels: true,
        caps: false,
        inner_bar: false,
    },
    Design {
        id: "studio",
        name: "Studio",
        about: "Square and dense, striped rows, the most files on screen",
        radius: 1,
        card: 3,
        pane: 0,
        gap: 0,
        side_boxed: true,
        side_row: 27.0,
        row_more: -9.0,
        row_pad: vec2(0.0, 0.0),
        stripes: true,
        tabs: Tabs::Line,
        icons: Icons::Plain,
        select: Select::Bar,
        field: Field::Boxed,
        labels: false,
        caps: true,
        inner_bar: false,
    },
];

static NOW: AtomicUsize = AtomicUsize::new(0);

/// The design in use.
pub fn now() -> &'static Design {
    &DESIGNS[NOW.load(Ordering::Relaxed).min(DESIGNS.len() - 1)]
}

/// Use design `id` (Swift's own if there is none like it).
pub fn set(id: &str) -> &'static Design {
    let i = DESIGNS.iter().position(|d| d.id == id).unwrap_or(0);
    NOW.store(i, Ordering::Relaxed);
    now()
}

impl Design {
    /// Panels touch, with lines between them.
    pub fn flat(&self) -> bool {
        self.gap == 0
    }

    /// A small heading over a group or column.
    pub fn heading(&self, text: &str) -> String {
        if self.caps {
            text.to_uppercase()
        } else {
            text.to_string()
        }
    }

    /// Its size and the space between its letters.
    pub fn heading_font(&self) -> (egui::FontId, f32) {
        if self.caps {
            (theme::semibold(10.5), 0.6)
        } else {
            (theme::semibold(12.0), 0.0)
        }
    }

    pub fn corner(&self) -> CornerRadius {
        CornerRadius::same(self.radius)
    }

    /// Corners of an address or search field this high.
    pub fn field_corner(&self, height: f32) -> CornerRadius {
        CornerRadius::same(match self.field {
            Field::Pill => (height / 2.0) as u8,
            _ => (self.radius + 2).min(8),
        })
    }

    /// Behind the bars at the top. With joined tabs they are one surface
    /// with the tab.
    pub fn bar_fill(&self, p: &Pal) -> Color32 {
        match self.tabs {
            Tabs::Joined | Tabs::Line => p.chrome,
            Tabs::Glass => Color32::TRANSPARENT,
            _ => p.gap,
        }
    }

    pub fn window_fill(&self, p: &Pal) -> Color32 {
        if self.tabs == Tabs::Glass {
            Color32::TRANSPARENT // painted once, by `backdrop`
        } else {
            p.gap
        }
    }

    pub fn side_fill(&self, p: &Pal) -> Color32 {
        match self.tabs {
            Tabs::Glass => Color32::TRANSPARENT,
            Tabs::Joined => p.content,
            _ => p.chrome,
        }
    }

    pub fn list_fill(&self, p: &Pal) -> Color32 {
        if self.tabs == Tabs::Glass {
            // Light falls on the pane, so it stands out on black too.
            if p.dark {
                mix(p.content, p.text, 0.05).gamma_multiply(0.6)
            } else {
                p.content.gamma_multiply(0.72)
            }
        } else {
            p.content
        }
    }

    /// Address, search and other fields on the window.
    pub fn field_fill(&self, p: &Pal, hovered: bool) -> Color32 {
        match (self.tabs, hovered) {
            (Tabs::Glass, _) if p.dark => {
                Color32::WHITE.gamma_multiply(if hovered { 0.1 } else { 0.065 })
            }
            (Tabs::Glass, _) => Color32::WHITE.gamma_multiply(if hovered { 0.85 } else { 0.6 }),
            (_, true) => p.field_hover,
            _ => p.field,
        }
    }

    pub fn field_line(&self, p: &Pal) -> Stroke {
        let c = match self.tabs {
            Tabs::Glass => p.text.gamma_multiply(0.14),
            _ => p.field_stroke,
        };
        Stroke::new(1.0, c)
    }

    /// Menus, dialogs, tips, messages: what floats over the window.
    pub fn float_fill(&self, p: &Pal) -> Color32 {
        match self.tabs {
            Tabs::Glass if p.dark => mix(glass_base(p), p.text, 0.035),
            Tabs::Glass => mix(glass_base(p), Color32::WHITE, 0.55),
            Tabs::Joined | Tabs::Capsule if p.dark => mix(p.chrome, p.text, 0.045),
            Tabs::Joined | Tabs::Capsule => p.content,
            _ => p.chrome,
        }
    }

    pub fn float_line(&self, p: &Pal) -> Stroke {
        let c = match self.tabs {
            Tabs::Glass => p.text.gamma_multiply(if p.dark { 0.2 } else { 0.14 }),
            // Its shadow is enough.
            Tabs::Capsule if p.dark => mix(p.chrome, p.text, 0.07),
            Tabs::Line => mix(p.card_stroke, p.text, 0.14),
            _ => p.card_stroke,
        };
        Stroke::new(1.0, c)
    }

    /// `big`: a window or dialog, not a menu.
    pub fn float_shadow(&self, dark: bool, big: bool) -> egui::Shadow {
        let (y, blur, strong) = match self.tabs {
            Tabs::Line => (2, 6, 1.1),
            Tabs::Capsule => (10, 34, 1.0),
            Tabs::Glass => (8, 30, 0.9),
            _ if big => (8, 24, 1.0),
            _ => (4, 16, 0.75),
        };
        let a = strong * if dark { 140.0 } else { 46.0 };
        egui::Shadow {
            offset: [0, y],
            blur,
            spread: 0,
            color: Color32::from_black_alpha(a as u8),
        }
    }

    /// Corners of a big floating thing, like the preview.
    pub fn float_corner(&self) -> u8 {
        if self.flat() {
            self.card
        } else {
            self.pane.max(self.card)
        }
    }

    /// Behind the Settings window's pages.
    pub fn page_fill(&self, p: &Pal) -> Color32 {
        if self.tabs == Tabs::Glass {
            Color32::TRANSPARENT
        } else if self.flat() {
            p.chrome
        } else {
            p.gap
        }
    }

    /// A group of settings: always a step lighter than the page.
    pub fn card(&self, r: Rect, p: &Pal) -> Shape {
        let round = CornerRadius::same(self.card);
        if self.tabs == Tabs::Glass {
            return if p.dark {
                glass(r, round, p, 0.75)
            } else {
                egui::epaint::RectShape::new(
                    r,
                    round,
                    Color32::WHITE.gamma_multiply(0.62),
                    Stroke::new(1.0, p.text.gamma_multiply(0.1)),
                    StrokeKind::Inside,
                )
                .into()
            };
        }
        let fill = if p.dark {
            mix(self.page_fill(p), p.text, 0.05)
        } else {
            p.content
        };
        let line = if self.tabs == Tabs::Capsule {
            Stroke::NONE
        } else {
            Stroke::new(1.0, p.card_stroke)
        };
        egui::epaint::RectShape::new(r, round, fill, line, StrokeKind::Inside).into()
    }

    /// The line around a panel (between panels when they touch).
    pub fn pane_line(&self, p: &Pal) -> Stroke {
        let c = match self.tabs {
            Tabs::Glass => p.text.gamma_multiply(0.13),
            _ if self.flat() => p.card_stroke,
            _ => p.divider,
        };
        Stroke::new(1.0, c)
    }

    /// A place's icon, `r` being the size of a picture.
    pub fn place_icon(&self, p: &Painter, r: Rect, w: Place, pal: &Pal) {
        match self.icons {
            Icons::Picture => art::place(p, r, w),
            Icons::Tile => art::tile(p, r.expand(r.width() * 0.06), w),
            _ => self.outline(p, r, w.line(), pal),
        }
    }

    pub fn drive_icon(&self, p: &Painter, r: Rect, kind: DriveKind, google: bool, pal: &Pal) {
        match self.icons {
            // The Google Drive triangle says more than any outline.
            _ if google => art::drive(p, r, kind, true),
            Icons::Picture => art::drive(p, r, kind, false),
            Icons::Tile => art::drive_tile(p, r.expand(r.width() * 0.06), kind),
            _ => self.outline(p, r, art::drive_line(kind), pal),
        }
    }

    fn outline(&self, p: &Painter, r: Rect, els: &[super::vector::El], pal: &Pal) {
        let c = if self.icons == Icons::Outline {
            pal.accent
        } else {
            pal.text2
        };
        super::vector::draw(p, r.shrink(r.width() * 0.08), els, c);
    }
}

/// The window behind everything: only glass has something to show, two soft
/// lights that meet in the middle, never plain black. `round`: its corners.
pub fn backdrop(p: &Painter, r: Rect, round: f32, d: &Design, pal: &Pal) {
    if d.tabs == Tabs::Glass && r.is_positive() {
        p.add(lit(r, round, pal, glass_base(pal), 1.0));
    }
}

/// The accent's opposite on the colour wheel, for depth.
fn cool(pal: &Pal) -> Color32 {
    let [cr, cg, cb, _] = pal.accent.to_array();
    Color32::from_rgb(cb, cg.max(cr / 2), cr)
}

fn glass_base(pal: &Pal) -> Color32 {
    mix(
        mix(pal.gap, pal.text, if pal.dark { 0.07 } else { 0.0 }),
        cool(pal),
        if pal.dark { 0.05 } else { 0.07 },
    )
}

/// A rounded surface of colour `base` with the two lights on it. As round as
/// it is wide, it is a disc.
pub fn lit(r: Rect, round: f32, pal: &Pal, base: Color32, alpha: f32) -> Shape {
    let cool = cool(pal);
    let (warm, cold) = if pal.dark { (0.13, 0.15) } else { (0.22, 0.20) };
    let light = |x: f32, y: f32| {
        let t = (1.0 - vec2(x, y).length() / 1.15).max(0.0);
        t * t * (3.0 - 2.0 * t)
    };
    let shade = |x: f32, y: f32| {
        let c = mix(base, cool, cold * light(x, y));
        mix(c, pal.accent, warm * light(1.0 - x, 1.0 - y)).gamma_multiply(alpha)
    };
    // A grid of colours, blended by the graphics card. Its rows follow the
    // rounded corners.
    const COLS: u32 = 14;
    const ROWS: u32 = 10;
    let round = round.min(r.width().min(r.height()) / 2.0);
    let bends = ((round / 6.0) as u32).clamp(8, 32);
    let mut ys: Vec<f32> = Vec::with_capacity(32);
    let arc =
        |k: u32| round * (1.0 - (std::f32::consts::FRAC_PI_2 * k as f32 / bends as f32).cos());
    // From the edge (the angle's sine) so the steps are finest there.
    if round > 0.0 {
        ys.extend((0..bends).map(arc));
    }
    let middle = r.height() - 2.0 * round;
    let rows = if middle > 0.5 { ROWS } else { 0 };
    ys.extend((0..=rows).map(|k| round + middle * k as f32 / ROWS as f32));
    if round > 0.0 {
        ys.extend((0..bends).rev().map(|k| r.height() - arc(k)));
    }
    let mut m = Mesh::default();
    for y in &ys {
        let to_edge = round - y.min(r.height() - y);
        let inset = if to_edge > 0.0 {
            round - (round * round - to_edge * to_edge).max(0.0).sqrt()
        } else {
            0.0
        };
        for x in 0..=COLS {
            let x = inset + (r.width() - 2.0 * inset) * x as f32 / COLS as f32;
            let c = shade(x / r.width(), y / r.height());
            m.colored_vertex(r.min + vec2(x, *y), c);
        }
    }
    let w = COLS + 1;
    for row in 0..ys.len() as u32 - 1 {
        for x in 0..COLS {
            let i = row * w + x;
            m.add_triangle(i, i + 1, i + w);
            m.add_triangle(i + 1, i + w + 1, i + w);
        }
    }
    Shape::mesh(m)
}

/// Everything that floats over the window (menus, dialogs, tips, messages)
/// has `float_fill` behind it. With glass, that plain colour becomes a pane
/// with the window's lights on it. Run when the frame is drawn.
pub fn glaze(ctx: &egui::Context) {
    if now().tabs != Tabs::Glass {
        return;
    }
    let pal = theme::pal_ctx(ctx);
    let fill = now().float_fill(&pal);
    let layers: Vec<egui::LayerId> = ctx.memory(|m| {
        m.layer_ids()
            .filter(|l| l.order != egui::Order::Background)
            .collect()
    });
    ctx.graphics_mut(|g| {
        for l in layers {
            let Some(list) = g.get_mut(l) else { continue };
            for i in 0..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                    glaze_shape(&mut s.shape, fill, &pal)
                });
            }
        }
    });
}

fn glaze_shape(s: &mut Shape, fill: Color32, pal: &Pal) {
    match s {
        Shape::Vec(v) => v.iter_mut().for_each(|s| glaze_shape(s, fill, pal)),
        Shape::Rect(b) => {
            // It may be fading: then it is the same colour, thinner.
            let alpha = f32::from(b.fill.a()) / 255.0;
            let want = fill.gamma_multiply(alpha).to_array();
            let same = b
                .fill
                .to_array()
                .iter()
                .zip(want)
                .all(|(a, b)| a.abs_diff(b) <= 1);
            if alpha < 0.02 || !same || !b.rect.is_positive() || b.brush.is_some() {
                return;
            }
            let round = f32::from(b.corner_radius.nw);
            let mut edge = b.clone();
            edge.fill = Color32::TRANSPARENT;
            *s = Shape::Vec(vec![
                lit(b.rect.shrink(0.5), round, pal, fill, alpha),
                edge.into(),
            ]);
        }
        _ => {}
    }
}

/// The highlighted row of a menu or list on a floating surface. `chosen`: it
/// is what Enter opens, not only under the pointer. Returns its text colour.
pub fn menu_pick(p: &Painter, r: Rect, pal: &Pal, chosen: bool) -> Color32 {
    let d = now();
    let round = CornerRadius::same(d.radius.min((r.height() / 2.0) as u8));
    let base = d.float_fill(pal);
    let c = match (d.select, chosen) {
        (Select::Glass, _) => {
            p.add(pane(r, round, pal, if chosen { 1.9 } else { 1.2 }));
            return pal.text;
        }
        (Select::Solid, true) => {
            p.rect_filled(r, round, pal.accent);
            return pal.on_accent;
        }
        (Select::Solid, false) => mix(base, pal.accent, 0.2),
        (_, true) => mix(base, pal.accent, 0.22),
        _ => mix(base, pal.text, 0.07),
    };
    p.rect_filled(r, round, c);
    if chosen && d.select == Select::Bar {
        let bar = Rect::from_center_size(
            pos2(r.left() + 2.5, r.center().y),
            vec2(3.0, (r.height() - 14.0).max(10.0)),
        );
        p.rect_filled(bar, CornerRadius::same(d.radius.min(2)), pal.accent);
    }
    pal.text
}

/// A piece of glass at strength `t`: light, with a bright top edge.
pub fn glass(r: Rect, corner: CornerRadius, pal: &Pal, t: f32) -> Shape {
    let light = if pal.dark {
        Color32::WHITE
    } else {
        mix(pal.accent, Color32::BLACK, 0.25)
    };
    let body = egui::epaint::RectShape::new(
        r,
        corner,
        light.gamma_multiply(0.075 * t),
        Stroke::new(1.0, light.gamma_multiply(0.16 * t)),
        StrokeKind::Inside,
    );
    // The light catches the top edge in the middle.
    let side = f32::from(corner.nw).max(3.0);
    let (x0, x1, y) = (r.left() + side, r.right() - side, r.top());
    let c = light.gamma_multiply(if pal.dark { 0.2 } else { 0.22 } * t);
    let mut m = Mesh::default();
    for (x, c) in [
        (x0, Color32::TRANSPARENT),
        ((x0 + x1) / 2.0, c),
        (x1, Color32::TRANSPARENT),
    ] {
        m.colored_vertex(pos2(x, y), c);
        m.colored_vertex(pos2(x, y + 1.0), c);
    }
    for i in [0, 2] {
        m.add_triangle(i, i + 1, i + 2);
        m.add_triangle(i + 1, i + 3, i + 2);
    }
    Shape::Vec(vec![body.into(), Shape::mesh(m)])
}

/// A pane lying on the window itself. In light mode it is white, not a
/// shade darker (`glass` has to show on white lists).
pub fn pane(r: Rect, corner: CornerRadius, pal: &Pal, t: f32) -> Shape {
    if pal.dark {
        return glass(r, corner, pal, t);
    }
    egui::epaint::RectShape::new(
        r,
        corner,
        Color32::WHITE.gamma_multiply((0.48 * t).min(0.92)),
        Stroke::new(1.0, pal.text.gamma_multiply((0.07 * t).min(0.13))),
        StrokeKind::Inside,
    )
    .into()
}

/// The active tab's background. `floor`: where the bar below begins.
pub fn tab_shape(d: &Design, r: Rect, floor: f32, pal: &Pal) -> Shape {
    let round = |n| CornerRadius::same(n);
    let fill = |r, c, col| Shape::from(egui::epaint::RectShape::filled(r, c, col));
    let top = |n| CornerRadius {
        nw: n,
        ne: n,
        sw: 0,
        se: 0,
    };
    match d.tabs {
        Tabs::Button => {
            // An accent line along its bottom; both slide to the tab.
            let line = Rect::from_min_max(
                pos2(r.left() + 8.0, r.bottom() - 2.0),
                pos2(r.right() - 8.0, r.bottom()),
            );
            let border = if pal.dark {
                Stroke::NONE
            } else {
                Stroke::new(1.0, pal.field_stroke)
            };
            Shape::Vec(vec![
                egui::epaint::RectShape::new(r, round(7), pal.button, border, StrokeKind::Inside)
                    .into(),
                fill(line, round(1), pal.accent),
            ])
        }
        Tabs::Joined => {
            let body = r.with_max_y(floor);
            let mut v = vec![fill(body, top(8), pal.chrome)];
            // Its feet curve out into the bar.
            let f = 7.0;
            for (x, dir) in [(body.left(), -1.0f32), (body.right(), 1.0)] {
                let c = pos2(x + dir * f, floor - f);
                let mut pts = vec![pos2(x, floor)];
                for i in 0..=8 {
                    let a = std::f32::consts::FRAC_PI_2 * i as f32 / 8.0;
                    pts.push(c + vec2(-dir * a.cos(), a.sin()) * f);
                }
                let mut m = Mesh::default();
                for q in &pts {
                    m.colored_vertex(*q, pal.chrome);
                }
                for i in 1..pts.len() as u32 - 1 {
                    m.add_triangle(0, i, i + 1);
                }
                v.push(Shape::mesh(m));
            }
            Shape::Vec(v)
        }
        Tabs::Glass => pane(r, round(d.radius), pal, 1.7),
        Tabs::Line => {
            let body = r.with_max_y(floor);
            let line = Rect::from_min_max(body.min, pos2(body.right(), body.top() + 2.0));
            Shape::Vec(vec![
                fill(body, round(0), pal.chrome),
                fill(line, round(0), pal.accent),
            ])
        }
        Tabs::Capsule => fill(
            r,
            round((r.height() / 2.0) as u8),
            mix(pal.gap, pal.accent, 0.24),
        ),
    }
}

/// Paint `d` as a small window: its real shapes in the theme's colours.
pub fn preview(p: &Painter, pic: Rect, d: &Design, pal: &Pal) {
    let k = |n: u8| CornerRadius::same((f32::from(n) * 0.55).ceil() as u8);
    let g = f32::from(d.gap) * 0.6;
    let p = &p.with_clip_rect(p.clip_rect().intersect(pic));
    p.rect_filled(pic, CornerRadius::same(8), pal.gap);
    backdrop(p, pic.shrink(1.0), 7.0, d, pal);
    let bar = |r: Rect, c: Color32| {
        p.rect_filled(r, CornerRadius::same(2), c);
    };
    let floor = pic.top() + 20.0;
    // The bar under the tabs, down to the panels.
    let top = floor + if d.inner_bar { 14.0 } else { 25.0 };
    let bars = Rect::from_min_max(pos2(pic.left(), floor), pos2(pic.right(), top));
    p.rect_filled(bars, 0, d.bar_fill(pal));
    let tab = Rect::from_min_max(
        pos2(pic.left() + 9.0, pic.top() + 6.0),
        pos2(pic.left() + 66.0, floor - 2.0),
    );
    p.add(tab_shape(d, tab, floor, pal));
    let ic = |x: f32, y: f32| Rect::from_center_size(pos2(x, y), vec2(9.0, 9.0));
    d.place_icon(p, ic(tab.left() + 9.0, tab.center().y), Place::Folder, pal);
    let w = |x: f32, y: f32, w: f32| Rect::from_min_size(pos2(x, y - 1.5), vec2(w, 3.0));
    bar(w(tab.left() + 17.0, tab.center().y, 24.0), pal.text2);
    // Address and search.
    let y = floor + 7.5;
    let addr = Rect::from_min_max(
        pos2(pic.left() + 26.0, y - 4.5),
        pos2(pic.right() - 58.0, y + 4.5),
    );
    let find = Rect::from_min_max(
        pos2(pic.right() - 52.0, y - 4.5),
        pos2(pic.right() - 9.0, y + 4.5),
    );
    let fc = CornerRadius::same(if d.field == Field::Pill {
        5
    } else {
        d.radius.min(3)
    });
    let edge = d.field_line(pal);
    for (r, on) in [(addr, d.field != Field::Bare), (find, true)] {
        if on {
            p.rect(r, fc, d.field_fill(pal, false), edge, StrokeKind::Inside);
        }
    }
    for i in 0..2 {
        p.circle_filled(pos2(pic.left() + 12.0 + 7.0 * i as f32, y), 1.5, pal.text3);
    }
    bar(w(addr.left() + 7.0, y, 34.0), pal.text3);
    let commands = |x: f32, y: f32| {
        let mut x = x;
        if d.labels {
            let b = Rect::from_min_size(pos2(x, y - 4.0), vec2(20.0, 8.0));
            p.rect_filled(b, k(d.radius), pal.accent);
            x += 25.0;
        }
        for i in 0..5 {
            let r = if d.labels && i % 2 == 1 {
                w(x - 2.0, y, 10.0)
            } else {
                Rect::from_center_size(pos2(x + 2.0, y), vec2(4.0, 4.0))
            };
            bar(r, pal.text3);
            x += r.width() + 6.0;
        }
    };
    if !d.inner_bar {
        commands(pic.left() + 12.0, floor + 18.5);
    }
    // The panels.
    let area = Rect::from_min_max(
        pos2(pic.left() + g, top),
        pos2(pic.right() - g, pic.bottom() - g),
    );
    let edge = area.left() + area.width() * 0.32;
    let side = area.with_max_x(edge - g / 2.0);
    let list = area.with_min_x(edge + g / 2.0);
    let line = d.pane_line(pal);
    let none = Stroke::NONE;
    let side_line = if d.side_boxed && !d.flat() {
        line
    } else {
        none
    };
    p.rect(
        side,
        k(d.pane),
        d.side_fill(pal),
        side_line,
        StrokeKind::Inside,
    );
    let list_line = if d.flat() { none } else { line };
    p.rect(
        list,
        k(d.pane),
        d.list_fill(pal),
        list_line,
        StrokeKind::Inside,
    );
    if d.flat() {
        p.vline(list.left(), list.y_range(), line);
        p.hline(area.x_range(), area.top(), line);
    }
    let places = [
        Place::Home,
        Place::Pictures,
        Place::Music,
        Place::Videos,
        Place::Folder,
    ];
    let step = d.side_row * 0.38;
    for (i, pl) in places.into_iter().enumerate() {
        let y = side.top() + 10.0 + i as f32 * step;
        if y + 6.0 > side.bottom() {
            break;
        }
        let row = Rect::from_min_max(
            pos2(side.left() + 3.0, y - step / 2.0 + 0.5),
            pos2(side.right() - 3.0, y + step / 2.0 - 0.5),
        );
        if i == 1 {
            p.add(side_pill(row, k(d.radius), d, pal));
        }
        d.place_icon(p, ic(side.left() + 12.0, y), pl, pal);
        let c = if i == 1 { pal.text } else { pal.text3 };
        bar(
            w(side.left() + 20.0, y, [15.0, 20.0, 13.0, 17.0, 15.0][i]),
            c,
        );
    }
    let mut y = list.top() + 9.0;
    if d.inner_bar {
        commands(list.left() + 8.0, y);
        y += 8.0;
        p.hline(list.x_range(), y, line);
        y += 9.0;
    }
    let step = (34.0 + d.row_more) * 0.4;
    let mut i = 0;
    while y + 4.0 < list.bottom() {
        let pad = d.row_pad.x * 0.5;
        let row = Rect::from_min_max(
            pos2(list.left() + pad + 1.0, y - step / 2.0 + d.row_pad.y * 0.4),
            pos2(list.right() - pad - 1.0, y + step / 2.0 - d.row_pad.y * 0.4),
        );
        let on = i == 1;
        if on {
            selection(p, row, k(d.radius), d, pal, 1.0, false, true);
        } else if d.stripes && i % 2 == 1 {
            p.rect_filled(row, 0, pal.hover);
        }
        art::place(p, ic(list.left() + 12.0, y), Place::Folder);
        let solid = on && d.select == Select::Solid;
        let (a, b) = if solid {
            (pal.on_accent, pal.on_accent)
        } else {
            (pal.text2, pal.text3)
        };
        bar(w(list.left() + 20.0, y, [32.0, 44.0, 26.0, 38.0][i % 4]), a);
        bar(w(list.right() - 24.0, y, 15.0), b);
        y += step;
        i += 1;
    }
}

/// The selected sidebar row's background.
pub fn side_pill(r: Rect, corner: CornerRadius, d: &Design, pal: &Pal) -> Shape {
    let c = match d.select {
        Select::Glass => return pane(r, corner, pal, 1.2),
        Select::Solid => mix(pal.chrome, pal.accent, 0.24),
        _ if pal.dark && !d.flat() => pal.button,
        _ => mix(d.side_fill(pal), pal.text, 0.08),
    };
    egui::epaint::RectShape::filled(r, corner, c).into()
}

/// A selected row or tile at strength `t` (0..1, it fades).
#[allow(clippy::too_many_arguments)]
pub fn selection(
    p: &Painter,
    r: Rect,
    corner: CornerRadius,
    d: &Design,
    pal: &Pal,
    t: f32,
    hovered: bool,
    focused: bool,
) {
    if d.select == Select::Glass {
        let more = if hovered { 1.35 } else { 1.0 };
        p.add(glass(
            r,
            corner,
            pal,
            t * more * if focused { 1.0 } else { 0.6 },
        ));
        return;
    }
    let solid = d.select == Select::Solid;
    // Swift's own: in dark mode a soft glow around it.
    if d.select == Select::Bar && !d.flat() && pal.dark && focused {
        let glow = egui::epaint::Shadow {
            offset: [0, 0],
            blur: 14,
            spread: 0,
            color: pal.accent.gamma_multiply(0.14 * t),
        };
        p.add(glow.as_shape(r, corner));
    }
    let c = match (focused, hovered) {
        (true, _) if solid => mix(pal.accent, pal.on_accent, if hovered { 0.08 } else { 0.0 }),
        (true, true) => pal.selected_hover,
        (true, false) => pal.selected,
        (false, _) => mix(pal.content, pal.accent, if solid { 0.18 } else { 0.3 }),
    };
    p.rect_filled(r, corner, c.gamma_multiply(t));
}

/// A line between groups of buttons (Swift's own design leaves a space).
pub fn separator(ui: &mut egui::Ui) {
    let d = now();
    let (r, _) = ui.allocate_exact_size(vec2(12.0, 18.0), egui::Sense::hover());
    if !d.labels {
        let c = theme::pal(ui).text.gamma_multiply(0.16);
        ui.painter()
            .vline(r.center().x, r.y_range(), Stroke::new(1.0, c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designs_are_all_different() {
        for (i, a) in DESIGNS.iter().enumerate() {
            for b in &DESIGNS[i + 1..] {
                assert!(
                    a.id != b.id && a.name != b.name && a.tabs != b.tabs,
                    "{}",
                    a.name
                );
            }
        }
        assert_eq!(DESIGNS[0].id, "", "Swift's own is the default");
    }
}
