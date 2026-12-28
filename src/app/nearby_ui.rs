//! "Send to another PC": the window that finds PCs, the questions on both
//! sides, the progress card, and the settings page. The work itself is in
//! `crate::nearby`.

use super::settings_ui::{Page, card, row, rule, switch_row};
use super::vector::draw;
use super::{App, ToastKind, fx, icons, theme};
use crate::nearby::discover::{Peer, Search, port};
use crate::nearby::{Answer, Config, Receiving, Stage, Transfer, View, store};
use crate::util::fmt_size;
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct NearbyUi {
    receiving: Option<Receiving>,
    /// The settings it was started with, or failed with.
    config: Option<Config>,
    error: Option<String>,
    /// Requests from other PCs, put here by their threads.
    fresh: Arc<Mutex<Vec<Arc<Transfer>>>>,
    cards: Vec<Card>,
    window: Option<Window>,
    /// Read when the settings page opens.
    known: Option<Vec<store::Known>>,
    /// This PC's addresses, looked up now and then while they are shown.
    addresses: Option<(Instant, String)>,
}

struct Card {
    t: Arc<Transfer>,
    remember: bool,
    /// When it was over (cards go by themselves after a while).
    over: Option<Instant>,
    closed: bool,
    n: u64,
}

struct Window {
    paths: Vec<PathBuf>,
    search: Search,
    address: String,
    bad: bool,
    opened: Instant,
    known: Vec<String>,
}

/// `192.168.1.20` or `192.168.1.20:47821`.
fn parse_address(s: &str) -> Option<SocketAddrV4> {
    let s = s.trim();
    s.parse()
        .ok()
        .or_else(|| Some(SocketAddrV4::new(s.parse().ok()?, port())))
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `a.txt, b.txt and 3 more · 12 MB`.
fn what(v: &View) -> String {
    let more = v.tops.saturating_sub(v.names.len());
    let mut s = v.names.join(", ");
    if more > 0 {
        s = format!("{s} and {more} more");
    }
    format!("{s}  ·  {}, {}", count(v.files, "file"), fmt_size(v.bytes))
}

/// `about 2 min left`, from the average so far.
fn left(v: &View) -> Option<(f64, String)> {
    let s = v.started?.elapsed().as_secs_f64();
    if s < 1.0 || v.done == 0 {
        return None;
    }
    let speed = v.done as f64 / s;
    let secs = v.bytes.saturating_sub(v.done) as f64 / speed;
    let t = if secs < 60.0 {
        format!("{} s left", secs.ceil() as u64)
    } else if secs < 3600.0 {
        format!("{} min left", (secs / 60.0).ceil() as u64)
    } else {
        format!("{:.1} h left", secs / 3600.0)
    };
    Some((speed, t))
}

fn main_button(ui: &mut Ui, text: &str) -> bool {
    let pal = theme::pal(ui);
    ui.add(
        egui::Button::new(RichText::new(text).color(pal.on_accent))
            .fill(pal.accent)
            .min_size(vec2(110.0, 30.0)),
    )
    .clicked()
}

fn plain_button(ui: &mut Ui, text: &str) -> bool {
    ui.add(egui::Button::new(text).min_size(vec2(84.0, 30.0)))
        .clicked()
}

/// A PC (or a phone) in a round field.
fn pc_badge(ui: &Ui, c: egui::Pos2, r: f32, color: Color32, phone: bool) {
    let p = ui.painter();
    p.circle_filled(c, r, color.gamma_multiply(0.18));
    draw(
        p,
        Rect::from_center_size(c, vec2(r * 1.05, r * 1.05)),
        if phone {
            icons::line::PHONE
        } else {
            icons::line::PC
        },
        color,
    );
}

/// The code in big digits, each in its own box.
fn code_ui(ui: &mut Ui, code: &str) {
    let pal = theme::pal(ui);
    let (w, h, gap) = (38.0, 50.0, 6.0);
    let n = code.chars().count() as f32;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, code));
    let mut x = r.center().x - (n * (w + gap) - gap) / 2.0;
    for c in code.chars() {
        let b = Rect::from_min_size(pos2(x, r.top()), vec2(w, h));
        if c != ' ' {
            ui.painter().rect_filled(b, 10.0, pal.field);
            ui.painter().text(
                b.center(),
                egui::Align2::CENTER_CENTER,
                c,
                theme::semibold(26.0),
                pal.text,
            );
        }
        x += w + gap;
    }
}

fn bar(ui: &mut Ui, f: f32) {
    let pal = theme::pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(r, 3.0, pal.field);
    let w = r.width() * f.clamp(0.0, 1.0);
    ui.painter().rect_filled(
        Rect::from_min_size(r.min, vec2(w.max(6.0), 6.0)),
        3.0,
        pal.accent,
    );
}

impl App {
    fn nearby_config(&self) -> Config {
        let s = &self.settings;
        let name = store::clean_name(&s.nearby_name);
        Config {
            name: if name.is_empty() {
                store::pc_name()
            } else {
                name
            },
            folder: crate::platform::downloads_folder()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(std::env::temp_dir),
            auto: s.nearby_auto,
        }
    }

    /// Receiving follows the settings; new requests become cards.
    pub(super) fn nearby_tick(&mut self, ctx: &egui::Context) {
        if self.opts.pick.is_some() || self.opts.bench_startup {
            return;
        }
        // Read again when the settings page is opened anew.
        if !self.settings_ui.open || self.settings_ui.page != Page::Nearby {
            self.nearby.known = None;
        }
        if !self.settings.nearby_receive {
            if self.nearby.config.is_some() {
                self.nearby.receiving = None;
                self.nearby.config = None;
                self.nearby.error = None;
            }
        } else if self
            .nearby
            .config
            .as_ref()
            .is_none_or(|c| c.auto != self.settings.nearby_auto)
        {
            let c = self.nearby_config();
            if let Some(r) = &self.nearby.receiving {
                r.configure(c.clone());
            } else {
                let fresh = self.nearby.fresh.clone();
                let (a, b) = (ctx.clone(), ctx.clone());
                let r = Receiving::start(
                    port(),
                    c.clone(),
                    move |t| {
                        if let Ok(mut f) = fresh.lock() {
                            f.push(t);
                        }
                        a.request_repaint();
                    },
                    move || b.request_repaint(),
                );
                match r {
                    Ok(r) => self.nearby.receiving = Some(r),
                    Err(e) => self.nearby.error = Some(e),
                }
            }
            self.nearby.config = Some(c);
        }
        let fresh = match self.nearby.fresh.lock() {
            Ok(mut f) => std::mem::take(&mut *f),
            Err(_) => Vec::new(),
        };
        for t in fresh {
            self.nearby_card(t);
            // Swift may be behind other windows.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    /// Swift closes: tell the other PCs, and give a receiving end the moment
    /// it needs to clear away what is half done.
    pub(super) fn nearby_close(&mut self) {
        self.nearby.window = None;
        self.nearby.receiving = None;
        let open = |c: &&Card| !c.t.view().over();
        for c in self.nearby.cards.iter().filter(open) {
            c.t.cancel();
        }
        let t = Instant::now();
        while self.nearby.cards.iter().any(|c| open(&c)) && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn nearby_card(&mut self, t: Arc<Transfer>) {
        let n = self.nearby.cards.last().map_or(0, |c| c.n + 1);
        self.nearby.cards.push(Card {
            t,
            remember: false,
            over: None,
            closed: false,
            n,
        });
    }

    pub(super) fn open_nearby(&mut self, paths: Vec<PathBuf>) {
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_absolute()).collect();
        if paths.is_empty() {
            self.toast(ToastKind::Info, "Select the files to send first");
            return;
        }
        let own = store::load();
        let ctx = self.ctx.clone();
        self.nearby.window = Some(Window {
            paths,
            search: Search::new(own.id, move || ctx.request_repaint()),
            address: String::new(),
            bad: false,
            opened: Instant::now(),
            known: own.known.into_iter().map(|k| k.id).collect(),
        });
    }

    pub(super) fn nearby_ui(&mut self, ctx: &egui::Context) {
        self.nearby_window(ctx);
        self.nearby_questions(ctx);
        self.nearby_cards_ui(ctx);
    }

    /// Finding the other PC.
    fn nearby_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.nearby.window else {
            return;
        };
        let mut to: Option<(SocketAddrV4, String)> = None;
        let mut close = false;
        let mut settings = false;
        let m = egui::Modal::new(egui::Id::unique("nearby-send"))
            .frame(super::theme::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(440.0);
                let pal = theme::pal(ui);
                let title = match w.paths.as_slice() {
                    [one] => format!(
                        "Send {}",
                        one.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    many => format!("Send {}", count(many.len(), "item")),
                };
                ui.add(egui::Label::new(RichText::new(title).heading()).truncate());
                ui.add_space(8.0);
                let peers = w.search.peers();
                let (r, _) = ui.allocate_exact_size(vec2(440.0, 180.0), Sense::hover());
                ui.painter()
                    .rect_filled(r, CornerRadius::same(14), pal.field.gamma_multiply(0.6));
                let p = ui.painter().with_clip_rect(r);
                // Rings run outwards while it looks.
                let c = if peers.is_empty() {
                    r.center() - vec2(0.0, 14.0)
                } else {
                    pos2(r.center().x, r.bottom() + 10.0)
                };
                let t = w.opened.elapsed().as_secs_f32();
                let moving = fx::enabled(ctx);
                for i in 0..3 {
                    let f = if moving {
                        (t / 3.2 + i as f32 / 3.0).fract()
                    } else {
                        (i + 1) as f32 / 3.5
                    };
                    let a = (1.0 - f) * (f * 6.0).min(1.0) * 0.55;
                    p.circle_stroke(
                        c,
                        24.0 + f * if peers.is_empty() { 44.0 } else { 190.0 },
                        Stroke::new(1.5, pal.accent.gamma_multiply(a)),
                    );
                }
                if moving {
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
                if peers.is_empty() {
                    pc_badge(ui, c, 24.0, pal.accent, false);
                    ui.painter().text(
                        pos2(r.center().x, r.bottom() - 26.0),
                        egui::Align2::CENTER_CENTER,
                        "Looking for PCs in your network…",
                        egui::FontId::proportional(13.0),
                        pal.text2,
                    );
                } else {
                    let mut c = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(r.shrink2(vec2(14.0, 12.0)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(&mut c, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                for p in &peers {
                                    if peer_tile(ui, p, w.known.contains(&p.id)) {
                                        to = Some((p.addr, p.name.clone()));
                                    }
                                }
                            });
                        });
                }
                ui.add_space(8.0);
                if peers.is_empty() && t > 5.0 {
                    ui.label(
                    RichText::new(
                        "On the other PC, open Swift and switch on \"Receive files\" in Settings › \
                         Send over Wi-Fi. Both have to be in the same network, and its firewall \
                         has to let Swift through.",
                    )
                    .small()
                    .color(pal.text2),
                );
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Or its address").color(pal.text2));
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut w.address)
                            .hint_text("192.168.1.20")
                            .desired_width(150.0),
                    );
                    if r.changed() {
                        w.bad = false;
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let filled = !w.address.trim().is_empty();
                    if ui
                        .add_enabled(filled, egui::Button::new("Connect"))
                        .clicked()
                        || enter && filled
                    {
                        match parse_address(&w.address) {
                            Some(a) => to = Some((a, a.ip().to_string())),
                            None => w.bad = true,
                        }
                    }
                    if w.bad {
                        ui.colored_label(pal.danger, "Not an address");
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    settings = ui.link("Receive files here…").clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = plain_button(ui, "Cancel");
                    });
                });
            });
        close |= m.should_close();
        if let Some((addr, name)) = to {
            let paths = std::mem::take(&mut w.paths);
            let own = self.nearby_config().name;
            let c = ctx.clone();
            let t = crate::nearby::send(addr, &name, own, paths, move || c.request_repaint());
            self.nearby_card(t);
            close = true;
        }
        if settings {
            self.settings_ui.page = Page::Nearby;
            self.settings_ui.open = true;
            close = true;
        }
        if close {
            self.nearby.window = None;
        }
    }

    /// The code and the question, in the middle of the window.
    fn nearby_questions(&mut self, ctx: &egui::Context) {
        let Some(c) = self
            .nearby
            .cards
            .iter_mut()
            .find(|c| matches!(c.t.view().stage, Stage::Check | Stage::Asked))
        else {
            return;
        };
        let v = c.t.view();
        // Nothing to decide: that is a card in the corner.
        if v.sending && v.stage == Stage::Asked {
            return;
        }
        let folder = crate::platform::downloads_folder()
            .and_then(|p| p.file_name())
            .map_or("Downloads".into(), |n| n.to_string_lossy());
        egui::Modal::new(egui::Id::unique("nearby-ask"))
            .frame(super::theme::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                let pal = theme::pal(ui);
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    let (r, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
                    pc_badge(ui, r.center(), 30.0, pal.accent, v.phone);
                    ui.add_space(6.0);
                    let title = if v.sending {
                        format!("Is this {}?", v.peer)
                    } else if v.stage == Stage::Check {
                        format!("{} wants to send you files", v.peer)
                    } else {
                        format!("{} sends you", v.peer)
                    };
                    ui.label(RichText::new(title).heading());
                    if v.stage == Stage::Asked {
                        ui.add_space(4.0);
                        ui.label(what(&v));
                    }
                    ui.add_space(8.0);
                    if !v.code.is_empty() {
                        code_ui(ui, &v.code);
                        ui.add_space(8.0);
                    }
                    let text = match (v.sending, &v.stage) {
                        (true, _) => format!(
                            "Look at {}: it shows a code too. Go on only if both are the same.",
                            v.peer
                        ),
                        (_, Stage::Check) => format!(
                            "The same code has to be on {}. Waiting until it is confirmed there…",
                            v.peer
                        ),
                        _ if v.trusted => format!("You remember it. The files go to {folder}."),
                        _ => format!(
                            "Accept only if {} shows the same code. The files go to {folder}.",
                            v.peer
                        ),
                    };
                    ui.label(RichText::new(text).color(pal.text2));
                });
                ui.add_space(8.0);
                let decide = v.sending || v.stage == Stage::Asked;
                if decide && !v.trusted {
                    let what = if v.phone { "phone" } else { "PC" };
                    let text = format!("Remember this {what} (no code next time)");
                    ui.checkbox(&mut c.remember, text)
                        .on_hover_text("Has to be ticked on both sides");
                    ui.add_space(4.0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if decide {
                        let yes = if v.sending { "It's the same" } else { "Accept" };
                        if main_button(ui, yes) {
                            c.t.reply(Answer::Yes {
                                remember: c.remember,
                            });
                        }
                    }
                    if plain_button(ui, if v.sending { "Cancel" } else { "Decline" }) {
                        if v.stage == Stage::Asked {
                            c.t.reply(Answer::No);
                        } else {
                            c.t.cancel();
                        }
                        c.closed = true;
                    }
                });
            });
    }

    /// Progress and results in the corner.
    fn nearby_cards_ui(&mut self, ctx: &egui::Context) {
        let mut show: Option<Vec<PathBuf>> = None;
        for c in &mut self.nearby.cards {
            if c.over.is_none() && c.t.view().over() {
                c.over = Some(Instant::now());
            }
        }
        self.nearby.cards.retain(|c| {
            let v = c.t.view();
            let time = match v.stage {
                Stage::Done if v.sending => 8,
                Stage::Done => 60,
                _ => 20,
            };
            let done = c.over.is_some_and(|t| t.elapsed().as_secs() >= time);
            !(done || c.closed && v.over())
        });
        for c in self.nearby.cards.iter_mut().filter(|c| !c.closed) {
            let v = c.t.view();
            let asks = v.stage == Stage::Check || v.stage == Stage::Asked && !v.sending;
            if asks {
                continue;
            }
            if c.over.is_some() {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
            let r = egui::Area::new(egui::Id::unique(("nearby-card", c.n)))
                .anchor(
                    egui::Align2::RIGHT_BOTTOM,
                    vec2(-16.0, super::corner_y(ctx)),
                )
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(300.0);
                            card_ui(ui, c, &v, &mut show);
                        });
                });
            super::corner_take(ctx, r.response.rect.height());
        }
        if let Some(paths) = show {
            self.nearby_reveal(paths);
        }
    }

    fn nearby_reveal(&mut self, paths: Vec<PathBuf>) {
        let Some(dir) = paths.first().and_then(|p| p.parent()) else {
            return;
        };
        self.open_tab(super::Location::Folder(dir.to_path_buf()), true);
        self.pane_mut().pending_select = paths
            .iter()
            .filter_map(|p| Some(p.file_name()?.to_string_lossy().into()))
            .collect();
    }

    /// Settings › Send over Wi-Fi.
    pub(super) fn nearby_page(&mut self, ui: &mut Ui) {
        let mut dirty = false;
        card(ui, Some("Receive"), |ui| {
            switch_row(
                ui,
                &mut dirty,
                &mut self.settings.nearby_receive,
                "Receive files",
                Some(
                    "Your phone and other PCs in your network can find this one and send it files, \
                     while Swift is open. You are asked every time. Windows' firewall may ask once: allow \
                     private networks.",
                ),
            );
            let pal = theme::pal(ui);
            if self.settings.nearby_receive {
                let (text, color) = match (&self.nearby.error, &self.nearby.receiving) {
                    (Some(e), _) => (e.clone(), pal.danger),
                    (_, Some(_)) => ("On: others can find this PC".into(), pal.accent),
                    _ => ("Starting…".into(), pal.text2),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(text).color(color));
                    if self.nearby.error.is_some() && ui.button("Try again").clicked() {
                        self.nearby.error = None;
                        self.nearby.config = None;
                    }
                });
                if self.nearby.receiving.is_some() {
                    let old = &mut self.nearby.addresses;
                    if old
                        .as_ref()
                        .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(5))
                    {
                        let v = crate::nearby::discover::addresses();
                        let v: Vec<String> = v.iter().map(|a| a.to_string()).collect();
                        *old = Some((Instant::now(), v.join("  or  ")));
                    }
                    if let Some((_, a)) = &self.nearby.addresses
                        && !a.is_empty()
                    {
                        let t = format!("If it isn't found, type its address there: {a}");
                        ui.label(RichText::new(t).color(pal.text2));
                    }
                }
            }
            rule(ui);
            row(ui, "This PC's name", Some("What the others see."), |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.settings.nearby_name)
                        .hint_text(store::pc_name())
                        .char_limit(40)
                        .desired_width(180.0),
                );
                if r.lost_focus() && self.nearby.config.is_some() {
                    // A new name: start again.
                    let old = self.nearby.config.as_ref().map(|c| c.name.clone());
                    if old != Some(self.nearby_config().name) {
                        self.nearby.receiving = None;
                        self.nearby.config = None;
                    }
                }
                dirty |= r.changed();
            });
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut self.settings.nearby_auto,
                "Accept from remembered devices without asking",
                Some("Only those where you ticked \"Remember\" on both sides."),
            );
        });
        let known = self
            .nearby
            .known
            .get_or_insert_with(|| store::load().known)
            .clone();
        card(ui, Some("Remembered PCs and phones"), |ui| {
            let pal = theme::pal(ui);
            if known.is_empty() {
                ui.label(
                    RichText::new("None yet. Tick \"Remember\" when you send or receive.")
                        .color(pal.text2),
                );
            }
            for (i, k) in known.iter().enumerate() {
                if i > 0 {
                    rule(ui);
                }
                row(ui, &k.name, None, |ui| {
                    if ui.button("Forget").clicked() {
                        store::forget(&k.id);
                        self.nearby.known = None;
                    }
                });
            }
        });
        card(ui, Some("From your phone"), |ui| {
            let pal = theme::pal(ui);
            ui.label(
                RichText::new(
                    "With the Swift app for Android you share photos, videos and files to this PC. \
                     Download Swift-Phone.apk on the phone and open it; Android asks once whether \
                     your browser may install apps.",
                )
                .color(pal.text2),
            );
            let page = format!("https://github.com/{}/releases/latest", crate::update::REPO);
            ui.hyperlink_to("Get the app: open this page on the phone", &page);
            ui.label(RichText::new(page).color(pal.text2).small());
        });
        card(ui, Some("How it works"), |ui| {
            let pal = theme::pal(ui);
            ui.label(
                RichText::new(
                    "Select files, right-click, \"Send to another PC…\". They go straight from PC to \
                     PC, encrypted, without the internet or an account. Both screens show a \
                     code: if it is the same, nobody is in between. Files arrive in Downloads \
                     and never replace anything.",
                )
                .color(pal.text2),
            );
        });
        self.settings_dirty |= dirty;
    }
}

fn peer_tile(ui: &mut Ui, p: &Peer, known: bool) -> bool {
    let pal = theme::pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(200.0, 60.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &p.name));
    let hov = fx::fade(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    ui.painter().rect(
        r,
        CornerRadius::same(12),
        theme::mix(pal.chrome, pal.hover, hov),
        Stroke::new(1.0, pal.accent.gamma_multiply(0.15 + 0.6 * hov)),
        egui::StrokeKind::Inside,
    );
    pc_badge(
        ui,
        pos2(r.left() + 32.0, r.center().y),
        19.0,
        pal.accent,
        false,
    );
    let x = r.left() + 60.0;
    let line = |y: f32, h: f32| Rect::from_min_max(pos2(x, y), pos2(r.right() - 8.0, y + h));
    super::view::paint_text(
        ui.painter(),
        line(r.top() + 11.0, 18.0),
        &p.name,
        theme::semibold(13.5),
        pal.text,
        false,
    );
    let sub = if known {
        "Remembered".to_string()
    } else {
        p.addr.ip().to_string()
    };
    super::view::paint_text(
        ui.painter(),
        line(r.top() + 31.0, 16.0),
        &sub,
        egui::FontId::proportional(11.5),
        pal.text2,
        false,
    );
    resp.clicked()
}

fn card_ui(ui: &mut Ui, c: &mut Card, v: &View, show: &mut Option<Vec<PathBuf>>) {
    let pal = theme::pal(ui);
    let title = match (&v.stage, v.sending) {
        (Stage::Connecting, _) => format!("Connecting to {}…", v.peer),
        (Stage::Asked, _) => format!("Waiting for {}", v.peer),
        (Stage::Moving, true) => format!("Sending to {}", v.peer),
        (Stage::Moving, false) => format!("Receiving from {}", v.peer),
        (Stage::Done, true) => format!("Sent to {}", v.peer),
        (Stage::Done, false) => format!("Received from {}", v.peer),
        (_, true) => format!("Not sent to {}", v.peer),
        (_, false) => format!("Nothing received from {}", v.peer),
    };
    ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(13.5))).truncate());
    let small = |ui: &mut Ui, s: String, c: Color32| {
        ui.add(egui::Label::new(RichText::new(s).small().color(c)).truncate());
    };
    match &v.stage {
        Stage::Failed(e) => {
            ui.label(RichText::new(e).small().color(pal.danger));
        }
        Stage::Asked => small(ui, "It has to be accepted there.".into(), pal.text2),
        _ if !v.names.is_empty() => small(ui, what(v), pal.text2),
        _ => {}
    }
    if v.stage == Stage::Moving {
        ui.add_space(4.0);
        let f = v.done as f32 / v.bytes.max(1) as f32;
        bar(ui, fx::glide(ui.ctx(), ui.scope_id().with("bar"), f, 0.15));
        ui.add_space(2.0);
        let s = match left(v) {
            Some((speed, t)) => format!(
                "{} of {}  ·  {}/s  ·  {t}",
                fmt_size(v.done),
                fmt_size(v.bytes),
                fmt_size(speed as u64)
            ),
            None => format!("{} of {}", fmt_size(v.done), fmt_size(v.bytes)),
        };
        small(ui, s, pal.text2);
    }
    if v.skipped > 0 {
        let s = format!("{} couldn't be read and left out", count(v.skipped, "file"));
        small(ui, s, pal.danger);
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if v.over() {
            if !v.saved.is_empty() && ui.button("Show in folder").clicked() {
                *show = Some(v.saved.clone());
                c.closed = true;
            }
            if ui.button("Close").clicked() {
                c.closed = true;
            }
        } else if ui.button("Cancel").clicked() {
            c.t.cancel();
        }
    });
}

#[test]
fn addresses_and_texts() {
    let a = parse_address(" 192.168.1.20 ").unwrap();
    assert_eq!(a.to_string(), format!("192.168.1.20:{}", port()));
    assert_eq!(parse_address("10.0.0.1:5").unwrap().port(), 5);
    assert!(parse_address("my-pc").is_none() && parse_address("::1").is_none());
    assert_eq!(count(1, "file"), "1 file");
}
