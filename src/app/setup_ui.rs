//! The Swift Setup window (see `crate::setup`).

use super::theme;
use crate::setup::{self, Running};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Step {
    Ready,
    Working,
    Done { exe: PathBuf, still_open: bool },
    Failed(String),
}

struct SetupApp {
    desktop: bool,
    open_after: bool,
    /// (installed version, a Swift window is open), looked up in the
    /// background (Linux asks the installed program).
    info: Option<(Option<String>, bool)>,
    info_rx: Option<Receiver<(Option<String>, bool)>>,
    step: Step,
    rx: Option<Receiver<Result<(PathBuf, Running), String>>>,
    icon: Option<egui::TextureHandle>,
}

/// Show Setup (blocks until its window closes).
pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Swift {VERSION} Setup"))
            .with_app_id("swift-setup")
            .with_inner_size([520.0, 400.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: crate::icon_art::icon_rgba(64),
                width: 64,
                height: 64,
            })),
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };
    let r = eframe::run_native(
        "Swift Setup",
        options,
        Box::new(|cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, &crate::settings::Settings::load());
            cc.egui_ctx.set_zoom_factor(1.0);
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send((setup::installed_version(), setup::swift_running()));
            });
            Ok(Box::new(SetupApp {
                desktop: false,
                open_after: true,
                info: None,
                info_rx: Some(rx),
                step: Step::Ready,
                rx: None,
                icon: None,
            }))
        }),
    );
    if let Err(e) = r {
        eprintln!("swift setup: {e}");
    }
}

/// The path with the home folder as `~` (`%LOCALAPPDATA%` on Windows).
fn short_path(p: &std::path::Path) -> String {
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("LOCALAPPDATA")
        && let Ok(rest) = p.strip_prefix(&base)
    {
        return format!("%LOCALAPPDATA%\\{}", rest.display());
    }
    if let Some(home) = crate::platform::home_dir()
        && let Ok(rest) = p.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    p.display().to_string()
}

/// "Install", "Update", "Reinstall", plus a note about the installed copy.
fn plan(installed: Option<&str>) -> (&'static str, String) {
    match installed {
        None => ("Install", "Not installed yet".into()),
        Some(v) if v == VERSION => ("Reinstall", format!("Swift {v}, the same version")),
        Some(v) if crate::update::newer(v, VERSION) => (
            "Install anyway",
            format!("Swift {v}, newer than this Setup ({VERSION})"),
        ),
        Some(v) => ("Update", format!("Swift {v}, replaced by {VERSION}")),
    }
}

impl SetupApp {
    fn start(&mut self) {
        let (tx, rx) = channel();
        let desktop = self.desktop;
        std::thread::spawn(move || {
            let _ = tx.send(setup::install(desktop));
        });
        self.rx = Some(rx);
        self.step = Step::Working;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.info_rx
            && let Ok(i) = rx.try_recv()
        {
            self.info = Some(i);
            self.info_rx = None;
        }
        if let Some(rx) = &self.rx
            && let Ok(r) = rx.try_recv()
        {
            self.rx = None;
            self.step = match r {
                Ok((exe, closed)) => {
                    let still_open = closed == Running::StillOpen;
                    if self.open_after && !still_open && setup::launch(&exe).is_ok() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Step::Done { exe, still_open }
                }
                Err(e) => Step::Failed(e),
            };
        }
        if self.info_rx.is_some() || self.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn header(&mut self, ui: &mut Ui, pal: &theme::Pal) {
        let tex = self.icon.get_or_insert_with(|| {
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [128, 128],
                &crate::icon_art::icon_rgba(128),
            );
            ui.ctx()
                .load_texture("setup-icon", img, crate::thumbs::SMOOTH)
        });
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((tex.id(), egui::vec2(56.0, 56.0))));
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("Swift").font(theme::semibold(24.0)));
                ui.label(
                    RichText::new(format!("A fast file explorer  ·  version {VERSION}"))
                        .color(pal.text2),
                );
            });
        });
    }

    fn card(ui: &mut Ui, pal: &theme::Pal, add: impl FnOnce(&mut Ui)) {
        egui::Frame::new()
            .fill(pal.field)
            .stroke(Stroke::new(1.0, pal.field_stroke))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui)
            });
    }

    fn primary(ui: &mut Ui, pal: &theme::Pal, text: &str) -> bool {
        ui.add(
            egui::Button::new(RichText::new(text).color(pal.on_accent).strong())
                .fill(pal.accent)
                .min_size(egui::vec2(110.0, 32.0)),
        )
        .clicked()
    }

    fn ready(&mut self, ui: &mut Ui, pal: &theme::Pal) {
        let dir = setup::install_dir()
            .map(|d| short_path(&d))
            .unwrap_or_else(|| "(unknown)".into());
        let (action, note) = match &self.info {
            Some((v, _)) => plan(v.as_deref()),
            None => ("Install", "Checking…".into()),
        };
        Self::card(ui, pal, |ui| {
            egui::Grid::new("where")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Install to").color(pal.text2));
                    ui.add(
                        egui::Label::new(RichText::new(&dir).font(theme::mono(12.0))).truncate(),
                    )
                    .on_hover_text(&dir);
                    ui.end_row();
                    ui.label(RichText::new("Installed").color(pal.text2));
                    ui.label(note);
                    ui.end_row();
                });
        });
        ui.add_space(10.0);
        super::ctl::check(ui, &mut self.desktop, "Add a desktop shortcut");
        super::ctl::check(ui, &mut self.open_after, "Open Swift when done");
        ui.add_space(6.0);
        let small = |t: &str, c: Color32| RichText::new(t).small().color(c);
        if self.info.as_ref().is_some_and(|i| i.1) {
            ui.label(small(
                "Swift is open. Setup closes it first; your tabs come back next time.",
                pal.text,
            ));
        }
        let what = if cfg!(windows) {
            "For your user only, no admin needed. Adds Swift to the Start menu and to \
             Settings › Apps (to uninstall). Your settings are kept."
        } else {
            "For your user only. Adds Swift to your app menu. Your settings are kept."
        };
        ui.label(small(what, pal.text2));
        if let Step::Failed(e) = &self.step {
            ui.add_space(4.0);
            ui.label(RichText::new(e).color(pal.danger));
        }
        let start = Self::buttons(ui, |ui| {
            let go = Self::primary(ui, pal, action);
            if ui.button("Cancel").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            go
        });
        if start {
            self.start();
        }
    }

    /// Buttons in the bottom-right corner (right to left).
    fn buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        let h = 40.0;
        let space = ui.available_height() - h;
        if space > 0.0 {
            ui.add_space(space);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    }

    fn done(ui: &mut Ui, pal: &theme::Pal, exe: PathBuf, still_open: bool) {
        Self::card(ui, pal, |ui| {
            ui.label(
                RichText::new(format!("✔  Swift {VERSION} is installed"))
                    .font(theme::semibold(16.0))
                    .color(pal.accent),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(RichText::new(short_path(&exe)).font(theme::mono(12.0)))
                    .truncate(),
            );
            ui.add_space(4.0);
            let how = if cfg!(windows) {
                "Start it from the Start menu. Updates install over this copy, and \
                 you can remove it in Settings › Apps."
            } else {
                "Start it from your app menu or with `swift`. Remove it with `swift --uninstall`."
            };
            ui.label(RichText::new(how).color(pal.text2));
            if still_open {
                ui.add_space(4.0);
                ui.label(
                    "An older Swift window is still open: close it, and the next start uses \
                     the new version.",
                );
            }
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new("You can delete this Setup file now.")
                .small()
                .color(pal.text2),
        );
        Self::buttons(ui, |ui| {
            if Self::primary(ui, pal, "Open Swift") {
                let _ = setup::launch(&exe);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if ui.button("Close").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

impl eframe::App for SetupApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let pal = theme::pal_ctx(&ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome)
                    .inner_margin(Margin::same(24)),
            )
            .show(ui, |ui| {
                self.header(ui, &pal);
                ui.add_space(18.0);
                match &self.step {
                    Step::Ready | Step::Failed(_) => self.ready(ui, &pal),
                    Step::Working => {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.spinner();
                            ui.add_space(8.0);
                            ui.label("Installing Swift…");
                        });
                    }
                    Step::Done { exe, still_open } => {
                        let (exe, still_open) = (exe.clone(), *still_open);
                        Self::done(ui, &pal, exe, still_open)
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_labels() {
        assert_eq!(plan(None).0, "Install");
        assert_eq!(plan(Some(VERSION)).0, "Reinstall");
        assert_eq!(plan(Some("0.0.1")).0, "Update");
        assert_eq!(plan(Some("999.0.0")).0, "Install anyway");
    }
}
