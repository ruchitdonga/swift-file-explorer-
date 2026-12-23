//! The Memory page: how full the RAM is, which apps use it, and cleaning.

use super::settings_ui::{card, row, rule, segmented, switch, switch_row};
use super::{App, Msg, ToastKind, theme};
use crate::memory::{self, AREAS, AppUse, Cleaned, Usage};
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Ui, pos2, vec2};
use std::time::{Duration, Instant};

/// Apps listed on the page.
const SHOWN: usize = 12;

#[derive(Default)]
pub struct MemState {
    usage: Option<Usage>,
    apps: Vec<AppUse>,
    loading: bool,
    at: Option<Instant>,
    cleaning: bool,
    last: Option<Cleaned>,
    /// The watcher for automatic cleaning, while it's switched on.
    auto: Option<crossbeam_channel::Sender<memory::Auto>>,
}

impl App {
    /// Read the numbers again on a worker when they are older than 2 s.
    fn memory_refresh(&mut self) {
        let old = self
            .mem
            .at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if self.mem.loading || !old {
            return;
        }
        let out = self.out.clone();
        self.mem.loading = std::thread::Builder::new()
            .name("memory-info".into())
            .spawn(move || {
                out.send(Msg::MemoryInfo(memory::usage(), memory::apps()));
            })
            .is_ok();
    }

    pub(super) fn on_memory_info(&mut self, usage: Option<Usage>, apps: Vec<AppUse>) {
        self.mem.usage = usage;
        self.mem.apps = apps;
        self.mem.loading = false;
        self.mem.at = Some(Instant::now());
    }

    pub(super) fn on_memory_cleaned(&mut self, r: Result<Cleaned, String>) {
        match r {
            Ok(c) => {
                self.mem.cleaning &= c.auto;
                self.toast(ToastKind::Info, c.text());
                self.mem.last = Some(c);
            }
            Err(e) => {
                self.mem.cleaning = false;
                self.toast(ToastKind::Error, e);
            }
        }
        self.mem.at = None;
    }

    pub(super) fn clean_memory(&mut self) {
        if self.mem.cleaning {
            return;
        }
        if !memory::can_clean() {
            self.toast(ToastKind::Info, "Cleaning memory works on Windows only");
            return;
        }
        let (areas, keep) = (
            self.settings.memory_areas,
            self.settings.memory_keep.clone(),
        );
        if areas == 0 {
            self.toast(ToastKind::Info, "Choose what to clean first");
            return;
        }
        let out = self.out.clone();
        self.mem.cleaning = std::thread::Builder::new()
            .name("memory-clean".into())
            .spawn(move || {
                out.send(Msg::MemoryCleaned(memory::clean(areas, &keep)));
            })
            .is_ok();
    }

    /// Start, update or stop automatic cleaning to match the settings.
    pub(super) fn memory_auto_changed(&mut self) {
        let s = &self.settings;
        let cfg = memory::Auto {
            below: s.memory_auto_below,
            hours: s.memory_auto_hours,
            keep: s.memory_keep.clone(),
        };
        if !cfg.on() || !cfg!(windows) || self.opts.pick.is_some() {
            self.mem.auto = None;
            return;
        }
        if let Some(tx) = &self.mem.auto
            && tx.send(cfg.clone()).is_ok()
        {
            return;
        }
        let out = self.out.clone();
        self.mem.auto = memory::watch(cfg, move |c| {
            out.send(Msg::MemoryCleaned(Ok(c)));
        });
    }

    pub(super) fn memory_ui(&mut self, ui: &mut Ui) {
        self.memory_refresh();
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        let mut dirty = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(760.0));
                        self.memory_top(ui);
                        if memory::can_clean() {
                            dirty |= self.memory_options(ui);
                        }
                        dirty |= self.memory_apps(ui);
                    });
            });
        if dirty {
            self.settings_dirty = true;
            self.memory_auto_changed();
        }
    }

    fn memory_top(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        ui.label(
            RichText::new("Memory")
                .font(theme::semibold(24.0))
                .color(pal.text),
        );
        ui.add_space(12.0);
        let mut go = false;
        card(ui, None, |ui| {
            let u = self.mem.usage.unwrap_or_default();
            let f = u.used_fraction();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let big = if u.total > 0 {
                        format!("{:.0}% in use", f * 100.0)
                    } else {
                        "Reading…".to_string()
                    };
                    ui.label(
                        RichText::new(big)
                            .font(theme::semibold(20.0))
                            .color(pal.text),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} of {} used, {} free",
                            crate::util::fmt_size(u.used()),
                            crate::util::fmt_size(u.total),
                            crate::util::fmt_size(u.free)
                        ))
                        .color(pal.text2),
                    );
                });
                if memory::can_clean() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let busy = self.mem.cleaning;
                        let b = egui::Button::new(
                            RichText::new(if busy { "Cleaning…" } else { "Clean now" })
                                .font(theme::semibold(14.0))
                                .color(pal.on_accent),
                        )
                        .fill(pal.accent)
                        .min_size(vec2(120.0, 36.0));
                        go = ui.add_enabled(!busy, b).clicked();
                    });
                }
            });
            ui.add_space(8.0);
            bar(ui, f, 8.0, f > 0.9);
            ui.add_space(6.0);
            let mut note = format!(
                "With the page file: {} of {}",
                crate::util::fmt_size(u.commit),
                crate::util::fmt_size(u.commit_max)
            );
            if let Some(c) = &self.mem.last {
                note = format!(
                    "{note}   ·   Last cleaning freed {}",
                    crate::util::fmt_size(c.freed)
                );
            }
            ui.label(RichText::new(note).small().color(pal.text3));
        });
        if go {
            self.clean_memory();
        }
        if !memory::can_clean() {
            ui.label(RichText::new("Cleaning works on Windows only.").color(pal.text3));
            ui.add_space(10.0);
        }
    }

    fn memory_options(&mut self, ui: &mut Ui) -> bool {
        let pal = theme::pal(ui);
        let s = &mut self.settings;
        let mut dirty = false;
        card(ui, Some("What to clean"), |ui| {
            for (i, a) in AREAS.iter().enumerate() {
                if i > 0 {
                    rule(ui);
                }
                let mut on = s.memory_areas & a.bit != 0;
                switch_row(ui, &mut dirty, &mut on, a.name, Some(a.what));
                if on {
                    s.memory_areas |= a.bit;
                } else {
                    s.memory_areas &= !a.bit;
                }
            }
            ui.add_space(4.0);
            let note = if s.memory_areas & !memory::APPS == 0 {
                "Cleaning only apps needs no permission."
            } else {
                "Windows asks for permission each time, because these are system areas."
            };
            ui.label(RichText::new(note).small().color(pal.text3));
        });
        card(ui, Some("Clean automatically"), |ui| {
            row(
                ui,
                "When free memory is low",
                Some("At most every 10 minutes"),
                |ui| {
                    dirty |= segmented(
                        ui,
                        &mut s.memory_auto_below,
                        &[(0, "Off"), (10, "10%"), (20, "20%"), (30, "30%")],
                    );
                },
            );
            rule(ui);
            row(ui, "On a timer", None, |ui| {
                dirty |= segmented(
                    ui,
                    &mut s.memory_auto_hours,
                    &[(0, "Off"), (1, "1 hour"), (3, "3 hours"), (6, "6 hours")],
                );
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Works while Swift is open. It cleans only apps, so Windows never \
                     interrupts you, and leaves the app you're using alone.",
                )
                .small()
                .color(pal.text3),
            );
        });
        dirty
    }

    fn memory_apps(&mut self, ui: &mut Ui) -> bool {
        let pal = theme::pal(ui);
        let keep = &mut self.settings.memory_keep;
        let mut list: Vec<AppUse> = self.mem.apps.iter().take(SHOWN).cloned().collect();
        // Skipped apps always show, or they couldn't be switched back.
        for k in keep.iter() {
            if !list.iter().any(|a| a.name.eq_ignore_ascii_case(k)) {
                list.push(
                    self.mem
                        .apps
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(k))
                        .cloned()
                        .unwrap_or_else(|| AppUse {
                            name: k.clone(),
                            bytes: 0,
                            count: 0,
                        }),
                );
            }
        }
        if list.is_empty() {
            return false;
        }
        let max = list[0].bytes.max(1) as f32;
        let mut dirty = false;
        let clean = memory::can_clean();
        let title = if clean {
            "Apps using the most (switch off to never clean one)"
        } else {
            "Apps using the most"
        };
        card(ui, Some(title), |ui| {
            for (i, a) in list.iter().enumerate() {
                if i > 0 {
                    rule(ui);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    let w = ui.available_width();
                    let (r, _) = ui.allocate_exact_size(
                        vec2(w - if clean { 60.0 } else { 0.0 }, 34.0),
                        Sense::hover(),
                    );
                    let name = if a.count > 1 {
                        format!("{} ({})", a.name, a.count)
                    } else {
                        a.name.clone()
                    };
                    let name_w = (r.width() * 0.45).min(260.0);
                    super::view::paint_text(
                        ui.painter(),
                        Rect::from_min_size(r.min, vec2(name_w - 10.0, r.height())),
                        &name,
                        egui::FontId::proportional(13.5),
                        pal.text,
                        false,
                    );
                    let track = Rect::from_min_max(
                        pos2(r.left() + name_w, r.center().y - 3.0),
                        pos2(r.right() - 96.0, r.center().y + 3.0),
                    );
                    if track.width() > 20.0 {
                        paint_bar(ui, track, a.bytes as f32 / max, pal.accent);
                    }
                    let size = if a.count == 0 {
                        "not running".to_string()
                    } else {
                        crate::util::fmt_size(a.bytes)
                    };
                    ui.painter().text(
                        pos2(r.right() - 8.0, r.center().y),
                        egui::Align2::RIGHT_CENTER,
                        size,
                        egui::FontId::proportional(13.0),
                        pal.text2,
                    );
                    if clean {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut on = !memory::is_kept(keep, &a.name);
                            if switch(ui, &mut on).changed() {
                                dirty = true;
                                keep.retain(|k| !k.eq_ignore_ascii_case(&a.name));
                                if !on {
                                    keep.push(a.name.clone());
                                }
                            }
                        });
                    }
                });
            }
        });
        dirty
    }

    /// Line under the title of the card on This PC.
    pub(super) fn memory_summary(&mut self, ctx: &egui::Context) -> (String, f32) {
        self.memory_refresh();
        ctx.request_repaint_after(Duration::from_secs(2));
        match self.mem.usage {
            Some(u) => (
                format!(
                    "{} free of {}",
                    crate::util::fmt_size(u.free),
                    crate::util::fmt_size(u.total)
                ),
                u.used_fraction(),
            ),
            None => ("Reading…".into(), 0.0),
        }
    }
}

fn paint_bar(ui: &Ui, r: Rect, f: f32, col: Color32) {
    let pal = theme::pal(ui);
    let round = CornerRadius::same((r.height() / 2.0) as u8);
    ui.painter().rect_filled(r, round, pal.hover);
    let w = (r.width() * f.clamp(0.0, 1.0)).max(r.height());
    ui.painter()
        .rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), round, col);
}

fn bar(ui: &mut Ui, f: f32, h: f32, full: bool) {
    let pal = theme::pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let f = super::fx::glide(ui.ctx(), super::fx::id("memory-bar"), f, 0.4);
    let col = if full {
        Color32::from_rgb(0xDC, 0x26, 0x26)
    } else {
        pal.accent
    };
    paint_bar(ui, r, f, col);
}
