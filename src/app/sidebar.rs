//! Navigation sidebar: Home, Gallery, Quick Access, user folders, drives
//! (with capacity bars), Recycle Bin.

use super::pane::Location;
use super::{Action, App, icons};
use crate::platform::DriveInfo;
use crate::util;
use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, Sense, Ui, pos2, vec2};
use std::path::PathBuf;

pub enum SideIcon {
    /// A line icon on a tile tinted with its hue (J's coloured tiles).
    Line(&'static [super::vector::El], egui::Color32),
    Tag(u8),
}

/// A tile hue from 0xRRGGBB.
fn hue(v: u32) -> egui::Color32 {
    egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn paint_side_icon(p: &egui::Painter, r: Rect, icon: &SideIcon, ui: &Ui) {
    match icon {
        SideIcon::Line(els, hue) => {
            let pal = super::theme::pal(ui);
            let tile = r.expand(5.0);
            let (bg, ink) = if pal.dark {
                (
                    super::theme::mix(pal.chrome, *hue, 0.2),
                    super::theme::mix(*hue, egui::Color32::WHITE, 0.25),
                )
            } else {
                (
                    super::theme::mix(pal.chrome, *hue, 0.16),
                    super::theme::mix(*hue, egui::Color32::BLACK, 0.2),
                )
            };
            p.rect_filled(tile, CornerRadius::same(7), bg);
            super::vector::draw(p, r.shrink(1.5), els, ink);
        }
        SideIcon::Tag(t) => {
            p.circle_filled(r.center(), 5.0, crate::tags::color(*t));
        }
    }
}

/// One clickable sidebar row: rounded hover, and an accent pill when
/// selected (Windows 11 navigation style).
fn item(ui: &mut Ui, icon: SideIcon, label: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let p = ui.painter_at(rect);
    row_bg(&p, ui, rect, selected, &resp);
    let ir = Rect::from_min_size(
        pos2(rect.left() + 20.0, rect.center().y - 7.0),
        vec2(14.0, 14.0),
    );
    let pal = super::theme::pal(ui);
    paint_side_icon(&p, ir, &icon, ui);
    super::view::paint_text(
        &p,
        Rect::from_min_max(
            pos2(ir.right() + 10.0, rect.top()),
            pos2(rect.right() - 4.0, rect.bottom()),
        ),
        label,
        if selected {
            super::theme::semibold(13.0)
        } else {
            FontId::proportional(13.0)
        },
        if selected { pal.text } else { pal.text2 },
        false,
    );
    resp
}

/// Hover / selection background shared by sidebar rows.
pub(super) fn row_bg(
    p: &egui::Painter,
    ui: &Ui,
    rect: Rect,
    selected: bool,
    resp: &egui::Response,
) {
    let pal = super::theme::pal(ui);
    let pill = rect.shrink2(vec2(6.0, 1.0));
    let r = CornerRadius::same(super::theme::RADIUS);
    // Keyed by the row, not its position, so scrolling keeps the fade.
    let hov = super::fx::fade(ui.ctx(), resp.id.with("sidehov"), resp.hovered(), 0.12);
    if selected {
        // The pill and accent marker are drawn once per frame, gliding.
        // The first selected row wins (a folder can show up twice).
        ui.ctx().data_mut(|d| {
            let id = egui::Id::unique("swift-side-sel");
            if d.get_temp::<Option<Rect>>(id).flatten().is_none() {
                d.insert_temp(id, Some(pill));
            }
        });
    } else if hov > 0.0 {
        p.rect_filled(pill, r, pal.hover.gamma_multiply(hov));
    }
}

/// The selection marker: slides to the selected row.
fn paint_marker(ui: &Ui, view: Rect) {
    let pal = super::theme::pal(ui);
    let origin = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(egui::Id::unique("swift-side-origin")))
        .unwrap_or(0.0);
    let Some(target) = ui.ctx().data_mut(|d| {
        let id = egui::Id::unique("swift-side-sel");
        let v = d.get_temp::<Option<Rect>>(id).flatten();
        d.insert_temp::<Option<Rect>>(id, None);
        v
    }) else {
        return;
    };
    let y = origin
        + super::fx::glide(
            ui.ctx(),
            super::fx::id("side-marker-y"),
            target.center().y - origin,
            0.18,
        );
    let m = Rect::from_center_size(pos2(target.left() + 3.0, y), vec2(3.0, 16.0));
    if let Some(idx) = ui
        .ctx()
        .data(|d| d.get_temp::<egui::layers::ShapeIdx>(egui::Id::unique("swift-side-pill")))
        && view.contains(m.center())
    {
        let r = Rect::from_center_size(pos2(target.center().x, y), target.size());
        ui.painter().set(
            idx,
            egui::epaint::RectShape::filled(
                r,
                CornerRadius::same(super::theme::RADIUS),
                if pal.dark {
                    pal.button
                } else {
                    super::theme::mix(pal.chrome, pal.text, 0.07)
                },
            ),
        );
    }
    if view.contains(m.center()) {
        ui.painter_at(view)
            .rect_filled(m, CornerRadius::same(2), pal.accent);
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(12.0);
    section_label(ui, title);
}

fn section_label(ui: &mut Ui, title: &str) -> egui::Response {
    let pal = super::theme::pal(ui);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(title.to_uppercase())
                    .font(super::theme::semibold(10.5))
                    .extra_letter_spacing(0.6)
                    .color(pal.text3),
            )
            .sense(egui::Sense::click()),
        )
    })
    .inner
}

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        self.settings.sidebar_width = ui.available_width();
        let cur = self.pane().loc.clone();
        let mut nav: Option<Location> = None;
        let mut unpin: Option<PathBuf> = None;
        let mut run_saved: Option<usize> = None;
        let mut remove_saved: Option<usize> = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Room for the gliding selection pill, painted under the
                // rows and clipped to the scrolled view. The content's top
                // lets the pill glide in content space, so it moves with
                // the rows while scrolling instead of trailing behind.
                let pill = ui.painter().add(egui::Shape::Noop);
                let origin = ui.max_rect().top();
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::unique("swift-side-pill"), pill);
                    d.insert_temp(egui::Id::unique("swift-side-origin"), origin);
                });
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add_space(4.0);
                let dual = self.tabs[self.active].panes.len() > 1;
                self.shelf_ui(ui);
                if item(
                    ui,
                    SideIcon::Line(icons::line::HOME, hue(0xF07A0C)),
                    "Home",
                    cur == Location::Home,
                )
                .clicked()
                {
                    nav = Some(Location::Home);
                }
                if item(
                    ui,
                    SideIcon::Line(icons::line::IMAGE, hue(0x3DA86B)),
                    "Gallery",
                    cur == Location::Gallery,
                )
                .clicked()
                {
                    nav = Some(Location::Gallery);
                }

                section(ui, "Quick access");
                for (k, p) in self.settings.pinned.clone().into_iter().enumerate() {
                    let label = Location::Folder(p.clone()).title();
                    let sel = cur.path() == Some(p.as_path());
                    let r = item(
                        ui,
                        SideIcon::Line(icons::line::FOLDER, hue(0xE0A400)),
                        &label,
                        sel,
                    );
                    self.side_drop_row(ui, r.rect, &p);
                    if r.clicked() {
                        nav = Some(Location::Folder(p.clone()));
                    }
                    let tip = if k < 9 {
                        format!("{}\nCtrl+{}", crate::fs::paths::display(&p), k + 1)
                    } else {
                        crate::fs::paths::display(&p).to_string()
                    };
                    r.on_hover_text(tip).context_menu(|ui| {
                        other_pane_item(ui, &mut self.actions, &p, dual);
                        if ui.button("Unpin from Quick access").clicked() {
                            unpin = Some(p.clone());
                            ui.close();
                        }
                    });
                }
                let u = self.user.clone();
                let folders = [
                    ("Desktop", u.desktop, icons::line::DESKTOP, hue(0x7B6CF0)),
                    (
                        "Downloads",
                        u.downloads,
                        icons::line::DOWNLOAD,
                        hue(0x3B82F6),
                    ),
                    (
                        "Documents",
                        u.documents,
                        icons::line::DOCUMENT,
                        hue(0x3B82F6),
                    ),
                    ("Pictures", u.pictures, icons::line::IMAGE, hue(0x3DA86B)),
                    ("Music", u.music, icons::line::MUSIC, hue(0xA06CD5)),
                    ("Videos", u.videos, icons::line::VIDEO, hue(0xD94F70)),
                ];
                for (name, path, line, h) in folders {
                    let Some(path) = path else { continue };
                    let sel = cur.path() == Some(path.as_path());
                    let r = item(ui, SideIcon::Line(line, h), name, sel);
                    self.side_drop_row(ui, r.rect, &path);
                    if r.clicked() {
                        nav = Some(Location::Folder(path.clone()));
                    }
                    r.context_menu(|ui| other_pane_item(ui, &mut self.actions, &path, dual));
                }

                let tags = crate::tags::tag_counts();
                if !tags.is_empty() {
                    section(ui, "Tags");
                    for (t, n) in tags {
                        let sel = cur == Location::Tagged(t);
                        let label = format!("{}  ·  {n}", crate::tags::name(t));
                        if item(ui, SideIcon::Tag(t), &label, sel).clicked() {
                            nav = Some(Location::Tagged(t));
                        }
                    }
                }
                if !self.settings.saved_searches.is_empty() {
                    section(ui, "Saved searches");
                    for (i, s) in self.settings.saved_searches.clone().into_iter().enumerate() {
                        let r = item(
                            ui,
                            SideIcon::Line(icons::line::SEARCH, hue(0x14B8A6)),
                            &s.name,
                            false,
                        );
                        if r.clicked() {
                            run_saved = Some(i);
                        }
                        r.on_hover_text(format!(
                            "{}\nin {}",
                            s.text,
                            crate::fs::paths::display(&s.folder)
                        ))
                        .context_menu(|ui| {
                            if ui.button("Remove saved search").clicked() {
                                remove_saved = Some(i);
                                ui.close();
                            }
                        });
                    }
                }
                ui.add_space(10.0);
                let r = item(
                    ui,
                    SideIcon::Line(icons::line::PC, hue(0x3B82F6)),
                    "This PC",
                    cur == Location::ThisPc,
                );
                if r.clicked() {
                    nav = Some(Location::ThisPc);
                }
                if cfg!(windows) {
                    r.context_menu(|ui| {
                        if ui.button("Map network drive…").clicked() {
                            self.actions
                                .push(super::Action::Cmd(super::ops_ui::Cmd::MapDrive));
                            ui.close();
                        }
                        if ui.button("Disconnect network drive…").clicked() {
                            self.actions
                                .push(super::Action::Cmd(super::ops_ui::Cmd::DisconnectDrive));
                            ui.close();
                        }
                    });
                }
                let drives = self.drives.clone();
                for d in &drives {
                    if let Some(loc) = self.drive_item(ui, d, &cur) {
                        nav = Some(loc);
                    }
                    self.side_children(ui, &d.root, 0, &cur, &mut nav);
                }
                self.gdrive_sidebar_row(ui);
                if item(
                    ui,
                    SideIcon::Line(icons::line::NETWORK, hue(0x14B8A6)),
                    "Network",
                    cur == Location::Network,
                )
                .clicked()
                {
                    nav = Some(Location::Network);
                }
                if self.settings.downloads
                    && item(
                        ui,
                        SideIcon::Line(icons::line::DOWNLOAD, hue(0xF07A0C)),
                        "Download manager",
                        cur == Location::Downloads,
                    )
                    .clicked()
                {
                    nav = Some(Location::Downloads);
                }

                ui.add_space(6.0);
                if item(
                    ui,
                    SideIcon::Line(icons::line::TRASH, hue(0x8F9093)),
                    "Recycle Bin",
                    cur == Location::RecycleBin,
                )
                .clicked()
                {
                    nav = Some(Location::RecycleBin);
                }
            });
        paint_marker(ui, scroll.inner_rect);
        self.drag_drop_strip(ui, scroll.inner_rect);
        if let Some(p) = unpin {
            self.settings.pinned.retain(|x| *x != p);
            self.settings_dirty = true;
        }
        if let Some(loc) = nav {
            self.actions.push(Action::Navigate(loc));
        }
        if let Some(i) = remove_saved {
            self.settings.saved_searches.remove(i);
            self.settings_dirty = true;
        }
        if let Some(s) = run_saved.and_then(|i| self.settings.saved_searches.get(i).cloned()) {
            self.navigate(Location::Folder(s.folder));
            self.search_opts = s.filters;
            let p = self.pane_mut();
            p.search_text = s.text;
            p.search_dirty_at = Some(std::time::Instant::now());
        }
    }

    /// While dragging: "Drop here to pin" (folders only) and "Drop to put
    /// on shelf", floating over the bottom of the sidebar so the rows above
    /// never move when a drag starts.
    fn drag_drop_strip(&mut self, ui: &Ui, view: Rect) {
        self.ops.pin_zone = None;
        self.ops.shelf_zone = None;
        let Some(drag) = &self.ops.drag else { return };
        let folders = drag.paths.iter().take(16).any(|p| p.is_dir());
        let pal = super::theme::pal(ui);
        let n = if folders { 2.0 } else { 1.0 };
        let box_h = 34.0;
        let strip = Rect::from_min_max(
            pos2(view.left(), view.bottom() - n * (box_h + 6.0) - 8.0),
            view.max,
        );
        let p = ui.painter_at(view);
        p.rect_filled(strip, CornerRadius::ZERO, pal.chrome);
        p.hline(
            strip.x_range(),
            strip.top(),
            egui::Stroke::new(1.0, pal.divider),
        );
        let pos = ui.ctx().pointer_latest_pos();
        let mut y = strip.top() + 8.0;
        let mut boxes: Vec<(&str, bool)> = Vec::new();
        if folders {
            boxes.push(("Drop here to pin", true));
        }
        boxes.push(("Drop to put on shelf", false));
        for (label, pin) in boxes {
            let b =
                Rect::from_min_size(pos2(view.left() + 8.0, y), vec2(view.width() - 16.0, box_h));
            y += box_h + 6.0;
            let over = pos.is_some_and(|q| b.contains(q));
            p.rect(
                b,
                CornerRadius::same(super::theme::RADIUS),
                if over { pal.hover } else { pal.chrome },
                egui::Stroke::new(1.0, if over { pal.accent } else { pal.text3 }),
                egui::StrokeKind::Inside,
            );
            p.text(
                b.center(),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.5),
                if over { pal.accent } else { pal.text3 },
            );
            if pin {
                self.ops.pin_zone = Some(b);
            } else {
                self.ops.shelf_zone = Some(b);
            }
        }
        // Rows under the strip don't take drops.
        for (r, _) in &mut self.side_tree.zones {
            r.max.y = r.max.y.min(strip.top());
        }
        self.side_tree.zones.retain(|(r, _)| r.height() > 0.0);
    }

    fn drive_item(&mut self, ui: &mut Ui, d: &DriveInfo, cur: &Location) -> Option<Location> {
        let mut nav = None;
        // Google Drive: show the account's real storage (from rclone) rather
        // than what the mount reports, which can be the cache disk's size.
        // Without it, show no size: the drive letter reports the local
        // cache disk (e.g. "530 GB free of 913 GB"), not Google's storage.
        let with_quota;
        let d = if d.google_drive {
            self.gdrive_quota_tick();
            with_quota = match self.gdrive.quota {
                Some((total, free)) => DriveInfo {
                    total,
                    free,
                    has_capacity: true,
                    ..d.clone()
                },
                None => DriveInfo {
                    has_capacity: false,
                    ..d.clone()
                },
            };
            &with_quota
        } else {
            d
        };
        let sel = cur.path() == Some(d.root.as_path());
        let bar_row = d.has_capacity && d.total > 0;
        let h = if bar_row { 52.0 } else { 34.0 };
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        let p = ui.painter_at(rect);
        let v = ui.visuals().clone();
        row_bg(&p, ui, rect, sel, &resp);
        let mut resp_tip: Option<String> = None;
        // Same left edge for the icon as the other sidebar rows; the expand
        // arrow sits between it and the selection marker.
        let line_y = if bar_row {
            rect.top() + 16.0
        } else {
            rect.center().y
        };
        let ir = Rect::from_center_size(pos2(rect.left() + 38.0, line_y), vec2(16.0, 16.0));
        // A phone shows its own picture (with its wallpaper) when Windows
        // has one, like "This PC" in File Explorer.
        let phone_pic = (d.kind == crate::platform::DriveKind::Phone)
            .then(|| self.device_icons.get(ui.ctx(), &d.root))
            .flatten();
        if let Some(tex) = phone_pic {
            let sz = tex.resolution_vec2();
            let scale = (28.0 / sz.y.max(1.0)).min(22.0 / sz.x.max(1.0));
            let r = Rect::from_center_size(ir.center() + vec2(0.0, 2.0), sz * scale);
            p.image(
                tex.id(),
                r,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            icons::drive(&p, ir, d.kind, d.google_drive);
        }
        if d.google_drive {
            // Status dot on the icon's corner.
            let c = pos2(ir.right() - 1.0, ir.bottom() - 1.0);
            p.circle_filled(c, 4.0, v.panel_fill);
            p.circle_filled(c, 3.0, self.gdrive_drive_dot());
        }
        let eject_w = if d.ejectable() { 22.0 } else { 0.0 };
        let pal = super::theme::pal(ui);
        let text_r = Rect::from_min_max(
            pos2(ir.right() + 10.0, line_y - 10.0),
            pos2(rect.right() - 8.0 - eject_w, line_y + 10.0),
        );
        super::view::paint_text(
            &p,
            text_r,
            &d.label,
            if sel {
                super::theme::semibold(13.0)
            } else {
                FontId::proportional(13.0)
            },
            if sel { pal.text } else { pal.text2 },
            false,
        );
        if bar_row {
            let bar = Rect::from_min_max(
                pos2(text_r.left(), rect.top() + 29.0),
                pos2(rect.right() - 14.0, rect.top() + 33.0),
            );
            // A visible track, so the bar reads as a meter, not an underline.
            p.rect_filled(
                bar,
                CornerRadius::same(2),
                super::theme::mix(pal.chrome, pal.text, 0.14),
            );
            let used = Rect::from_min_max(
                bar.min,
                pos2(bar.left() + bar.width() * d.used_fraction(), bar.bottom()),
            );
            let col = if d.low_space() {
                Color32::from_rgb(0xDC, 0x26, 0x26)
            } else {
                super::theme::pal(ui).accent
            };
            p.rect_filled(used, CornerRadius::same(2), col);
            let full = format!(
                "{} free of {}",
                util::fmt_size(d.free),
                util::fmt_size(d.total)
            );
            let txt_r = Rect::from_min_max(
                pos2(text_r.left(), rect.top() + 35.0),
                pos2(rect.right() - 6.0, rect.bottom() - 2.0),
            );
            // Narrow sidebar: "913 GB / 5.00 TB" so the total is never cut off.
            let fits = p
                .layout_no_wrap(full.clone(), FontId::proportional(11.0), Color32::WHITE)
                .size()
                .x
                <= txt_r.width();
            let txt = if fits {
                full.clone()
            } else {
                format!("{} / {}", util::fmt_size(d.free), util::fmt_size(d.total))
            };
            resp_tip = Some(full);
            super::view::paint_text(
                &p,
                txt_r,
                &txt,
                FontId::proportional(11.0),
                if d.low_space() {
                    col
                } else {
                    v.weak_text_color()
                },
                false,
            );
        }
        let mut ejected = false;
        if d.ejectable() {
            let er = Rect::from_center_size(pos2(rect.right() - 16.0, line_y), vec2(20.0, 20.0));
            let eresp = ui.interact(er, ui.scope_id().with(("eject", &d.root)), Sense::click());
            let c = if eresp.hovered() {
                v.strong_text_color()
            } else {
                v.weak_text_color()
            };
            let tri = vec![
                pos2(er.center().x, er.top() + 4.0),
                pos2(er.right() - 4.0, er.center().y + 2.0),
                pos2(er.left() + 4.0, er.center().y + 2.0),
            ];
            p.add(egui::Shape::convex_polygon(tri, c, egui::Stroke::NONE));
            p.rect_filled(
                Rect::from_min_max(
                    pos2(er.left() + 4.0, er.center().y + 4.0),
                    pos2(er.right() - 4.0, er.center().y + 6.0),
                ),
                CornerRadius::ZERO,
                c,
            );
            if eresp.on_hover_text("Eject").clicked() {
                ejected = true;
                self.eject(d.root.clone());
            }
        }
        let shell_only = d.shell_only();
        let chev = !shell_only && self.side_chevron(ui, pos2(rect.left() + 19.0, line_y), &d.root);
        if !shell_only {
            self.side_drop_row(ui, rect, &d.root);
        }
        if resp.clicked() && !ejected && !chev {
            if shell_only {
                #[cfg(windows)]
                if let Err(e) = crate::platform::windows::devices::open(&d.root) {
                    self.toast(super::ToastKind::Error, e);
                }
            } else {
                nav = Some(Location::Folder(d.root.clone()));
            }
        }
        let mut tip = if shell_only {
            format!("{}\nOpens in File Explorer", d.label)
        } else {
            format!("{} ({})", crate::fs::paths::display(&d.root), d.fs)
        };
        if let Some(t) = resp_tip {
            tip = format!("{tip}\n{t}");
        } else if d.google_drive {
            tip.push_str(
                "\nGoogle storage size: connect Google Drive with rclone in Settings to show it here.",
            );
        }
        resp.on_hover_text(tip);
        nav
    }

    /// Eject a removable drive / unmount an image, on a worker.
    pub(super) fn eject(&mut self, root: PathBuf) {
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("eject".into())
            .spawn(move || {
                let r = crate::platform::eject(&root);
                let msg = match r {
                    Ok(()) => (
                        super::ToastKind::Info,
                        format!("Ejected {}", crate::fs::paths::display(&root)),
                    ),
                    Err(e) => (
                        super::ToastKind::Error,
                        format!("Could not eject {}: {e}", crate::fs::paths::display(&root)),
                    ),
                };
                out.send(super::Msg::Toast(msg.0, msg.1));
            });
    }
}

/// Sidebar folder menu entry: show this folder in the other pane.
pub(super) fn other_pane_item(
    ui: &mut egui::Ui,
    actions: &mut Vec<super::Action>,
    path: &std::path::Path,
    dual: bool,
) {
    let label = if dual {
        "Open in other pane"
    } else {
        "Open in dual pane"
    };
    if ui.button(label).clicked() {
        actions.push(super::Action::OpenOther(Location::Folder(
            path.to_path_buf(),
        )));
        ui.close();
    }
}
