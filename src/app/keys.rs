//! Keyboard shortcuts and list navigation.

use super::App;
use super::pane::Pane;
use crate::model::Row;
use crate::settings::IconSize;
use eframe::egui::{self, Event, Key, Modifiers};
use std::time::{Duration, Instant};

/// Move the cursor by `delta` rows (skipping group headers), Explorer style:
/// Shift extends from the anchor, Ctrl moves focus only.
pub fn move_cursor(pane: &mut Pane, delta: isize, mods: Modifiers) {
    let n = pane.rows.len();
    if n == 0 {
        return;
    }
    let cur = pane
        .cursor
        .map(|c| c as isize)
        .unwrap_or(if delta > 0 { -1 } else { n as isize });
    let mut target = (cur + delta).clamp(0, n as isize - 1) as usize;
    // Skip headers in the direction of travel, then the other way.
    let step: isize = if delta >= 0 { 1 } else { -1 };
    let mut t = target as isize;
    while t >= 0 && (t as usize) < n && matches!(pane.rows[t as usize], Row::Header(_)) {
        t += step;
    }
    if t < 0 || t as usize >= n {
        t = target as isize;
        while t >= 0 && (t as usize) < n && matches!(pane.rows[t as usize], Row::Header(_)) {
            t -= step;
        }
    }
    if t < 0 || t as usize >= n {
        return;
    }
    target = t as usize;
    if mods.shift {
        let anchor = pane.anchor.unwrap_or(target);
        pane.anchor = Some(anchor);
        pane.select_range(anchor, target, mods.command);
        pane.cursor = Some(target);
    } else if mods.command {
        pane.cursor = Some(target);
    } else {
        pane.select_only_row(target);
    }
    pane.scroll_to_row = Some(target);
    pane.key_moved = Some(Instant::now());
}

/// Type-ahead: jump to the first entry whose name starts with the typed text.
pub fn type_ahead(pane: &mut Pane, text: &str) {
    if pane.typeahead_at.elapsed() > Duration::from_millis(900) {
        pane.typeahead.clear();
    }
    pane.typeahead_at = Instant::now();
    pane.typeahead.push_str(&text.to_lowercase());
    let needle = pane.typeahead.clone();
    // Repeating one letter cycles through entries starting with it.
    let first = needle.chars().next();
    let single = needle.chars().all(|c| Some(c) == first);
    let (needle, start) = if single {
        let c: String = needle.chars().take(1).collect();
        (c, pane.cursor.map_or(0, |c| c + 1))
    } else {
        (needle, pane.cursor.unwrap_or(0))
    };
    let n = pane.rows.len();
    for k in 0..n {
        let r = (start + k) % n;
        if let Row::Item(i) = pane.rows[r]
            && pane.list.entries[i as usize]
                .name
                .to_lowercase()
                .starts_with(&needle)
        {
            pane.select_only_row(r);
            pane.scroll_to_row = Some(r);
            return;
        }
    }
}

impl App {
    /// Global and list shortcuts. Text fields keep their own keys.
    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.ops.modal() || self.settings_ui.recording.is_some() {
            return; // the dialog handles its own keys
        }
        if self.keys_elsewhere(ctx) {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input() || self.ops.rename.is_some();
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        let cmd = |m: &Modifiers| m.command && !m.alt;
        // The modifiers held when each key went down: by the end of the
        // frame Alt may be up again, and Alt+P must not type a "p".
        let mut held = mods;
        for ev in events {
            if let Event::Key {
                pressed: true,
                modifiers,
                ..
            } = &ev
            {
                held = *modifiers;
            }
            match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } => self.on_key(ctx, key, m, typing),
                Event::Text(t)
                    if !typing
                        && !cmd(&held)
                        && !held.alt
                        && t.chars().all(|c| !c.is_control())
                        && !t.trim().is_empty() =>
                {
                    type_ahead(self.pane_mut(), &t);
                }
                _ => {}
            }
        }
    }

    /// True when the keys belong to something in front of the file list: a
    /// menu, a dialog, or a window (until the list is clicked again). Delete
    /// must not reach a file behind it. Escape closes the front window.
    fn keys_elsewhere(&mut self, ctx: &egui::Context) -> bool {
        let windows = [
            ("settings", self.settings_ui.open),
            ("rules", self.rules.open),
            ("convert-tool", self.dial.tool_win.is_some()),
            ("checksums", self.checksum.is_some()),
            ("locks", self.locks.is_some()),
            ("diff", self.diff.is_some()),
            ("properties", self.props.is_some()),
        ];
        let n = windows.iter().filter(|w| w.1).count();
        if n > self.windows_open {
            self.window_keys = true;
        }
        self.windows_open = n;
        if ctx.input(|i| i.pointer.any_pressed())
            && let Some(at) = ctx.input(|i| i.pointer.interact_pos())
            && let Some(l) = ctx.layer_id_at(at)
        {
            self.window_keys = l.order != egui::Order::Background;
        }
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if self.ops.menu.is_some() {
            if escape {
                self.escape();
            }
            return true;
        }
        let modal = ctx.memory(|m| m.top_modal_layer().is_some());
        if modal || egui::Popup::is_any_open(ctx) || super::ctl::panel_open(ctx) {
            return true;
        }
        if n == 0 || !self.window_keys || self.palette.open || self.ops.rename.is_some() {
            return false;
        }
        if escape {
            let layers: Vec<egui::Id> = ctx.memory(|m| m.layer_ids().map(|l| l.id).collect());
            let front = windows
                .iter()
                .filter(|w| w.1)
                .max_by_key(|w| layers.iter().position(|l| *l == egui::Id::unique(w.0)));
            match front.map(|w| w.0) {
                Some("settings") => self.settings_ui.open = false,
                Some("rules") => self.rules.open = false,
                Some("convert-tool") => self.dial.tool_win = None,
                Some("checksums") => self.checksum = None,
                Some("locks") => self.locks = None,
                Some("diff") => self.diff = None,
                _ => self.props = None,
            }
        }
        true
    }

    fn on_key(&mut self, ctx: &egui::Context, key: Key, m: Modifiers, typing: bool) {
        let ctrl = m.command && !m.alt;
        if !typing && self.quicklook_key(key, m) {
            return;
        }
        if self.custom_shortcut(ctx, key, m, typing) {
            return;
        }
        if !typing && self.commander_key(ctx, key, m) {
            return;
        }
        // Shortcuts that work even while a text field has focus.
        match key {
            Key::L if ctrl => {
                self.begin_path_edit();
                return;
            }
            Key::K if ctrl => {
                self.open_palette();
                return;
            }
            Key::P if ctrl && m.shift => {
                self.open_palette();
                return;
            }
            Key::F if ctrl => {
                self.focus_search = true;
                return;
            }
            Key::N if ctrl && !m.shift => {
                let ctx2 = ctx.clone();
                self.run_cmd(&ctx2, super::ops_ui::Cmd::NewWindow);
                return;
            }
            Key::T if ctrl && m.shift => {
                self.reopen_tab();
                return;
            }
            Key::T if ctrl => {
                self.new_tab_here();
                return;
            }
            Key::W if ctrl => {
                let a = self.active;
                self.close_tab(a);
                return;
            }
            Key::Tab if ctrl => {
                let n = self.tabs.len();
                self.active = if m.shift {
                    (self.active + n - 1) % n
                } else {
                    (self.active + 1) % n
                };
                return;
            }
            Key::F5 => {
                self.refresh();
                return;
            }
            // Ctrl+1..9: the first nine Quick access folders.
            Key::Num1
            | Key::Num2
            | Key::Num3
            | Key::Num4
            | Key::Num5
            | Key::Num6
            | Key::Num7
            | Key::Num8
            | Key::Num9
                if ctrl && !m.shift =>
            {
                let n = key.name().parse::<usize>().unwrap_or(1);
                match self.settings.pinned.get(n - 1).cloned() {
                    Some(p) => self.navigate(super::pane::Location::Folder(p)),
                    None => self.toast(
                        super::ToastKind::Info,
                        format!("Pin a folder to Quick access to use Ctrl+{n}"),
                    ),
                }
                return;
            }
            Key::F3 => {
                self.toggle_dual();
                return;
            }
            Key::U if ctrl && !m.shift => {
                self.swap_panes();
                return;
            }
            Key::P if m.alt => {
                self.toggle_preview();
                return;
            }
            Key::ArrowLeft if m.alt => {
                self.go_back();
                return;
            }
            Key::ArrowRight if m.alt => {
                self.go_forward();
                return;
            }
            Key::ArrowUp if m.alt => {
                self.go_up();
                return;
            }
            _ => {}
        }
        if typing {
            return;
        }
        let grid = matches!(
            self.pane().view,
            crate::settings::ViewMode::Grid | crate::settings::ViewMode::Tiles
        );
        let photos = self.pane().view == crate::settings::ViewMode::Photos;
        let columns = super::columns::on(self.pane());
        if photos && matches!(key, Key::ArrowDown | Key::ArrowUp) {
            let p = self.pane_mut();
            if let Some(cur) = p.cursor
                && let Some(to) = super::photos::up_down(p, cur, key == Key::ArrowDown)
            {
                move_cursor(p, to as isize - cur as isize, m);
                return;
            }
        }
        let grid = grid || photos;
        let cols = if photos {
            1
        } else {
            self.pane().grid_cols.max(1) as isize
        };
        let page = ((self.pane().vs.view_h / super::view::row_h()) as isize).max(1);
        match key {
            Key::ArrowDown => move_cursor(self.pane_mut(), if grid { cols } else { 1 }, m),
            Key::ArrowUp => move_cursor(self.pane_mut(), if grid { -cols } else { -1 }, m),
            Key::ArrowRight if grid => move_cursor(self.pane_mut(), 1, m),
            Key::ArrowLeft if grid => move_cursor(self.pane_mut(), -1, m),
            Key::ArrowRight if columns => self.column_in(),
            Key::ArrowLeft if columns => {
                if self.pane().path().is_some_and(|p| p.parent().is_some()) {
                    self.go_up();
                }
            }
            Key::PageDown => move_cursor(self.pane_mut(), page, m),
            Key::PageUp => move_cursor(self.pane_mut(), -page, m),
            Key::Home => move_cursor(self.pane_mut(), -(isize::MAX / 2), m),
            Key::End => move_cursor(self.pane_mut(), isize::MAX / 2, m),
            Key::A if ctrl => self.pane_mut().select_all(),
            Key::Num6 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::Details),
            Key::Num5 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::List),
            // With Shift held, 1 arrives as "!".
            Key::Num1 | Key::Exclamationmark if ctrl && m.shift => {
                self.set_icon_view(IconSize::ExtraLarge)
            }
            Key::Num2 if ctrl && m.shift => self.set_icon_view(IconSize::Large),
            Key::Num3 if ctrl && m.shift => self.set_icon_view(IconSize::Medium),
            Key::Num4 if ctrl && m.shift => self.set_icon_view(IconSize::Small),
            Key::Num7 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::Tiles),
            Key::Num8 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::Content),
            Key::Num9 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::Photos),
            Key::Num0 if ctrl && m.shift => self.set_view(crate::settings::ViewMode::Columns),
            // A space inside a name being typed ("new f") is part of it.
            Key::Space
                if !m.any()
                    && !self.pane().typeahead.is_empty()
                    && self.pane().typeahead_at.elapsed() < Duration::from_millis(900) =>
            {
                type_ahead(self.pane_mut(), " ")
            }
            Key::Space if !ctrl && !m.shift && !m.alt => self.open_quicklook(),
            Key::Space if ctrl => {
                let p = self.pane_mut();
                if let Some(i) = p.focused_entry() {
                    p.sel.toggle(i);
                }
            }
            Key::Enter if m.alt => self.show_properties(),
            Key::Enter => self.open_selection(),
            Key::Backspace => self.go_up(),
            Key::Escape => self.escape(),
            _ => self.on_key_ops(ctx, key, m),
        }
    }

    /// Enter: open the selection (folders navigate, files open).
    pub(super) fn open_selection(&mut self) {
        if self.pane().loc == super::pane::Location::RecycleBin {
            return;
        }
        let id = self.pane().id;
        let mut sel = self.pane().selected();
        if sel.is_empty()
            && let Some(f) = self.pane().focused_entry()
        {
            sel.push(f);
        }
        if sel.len() == 1 {
            self.open_entry(id, sel[0]);
            return;
        }
        // Several items: open files, ignore folders (like Explorer).
        let paths: Vec<_> = sel
            .iter()
            .filter(|&&i| !self.pane().list.entries[i as usize].is_dir())
            .filter_map(|&i| self.pane().list.path_of(i))
            .take(32)
            .collect();
        for p in paths {
            self.open_file(p);
        }
    }

    pub(super) fn escape(&mut self) {
        if self.ops.menu.take().is_some()
            || self.ops.drag.take().is_some()
            || self.props.take().is_some()
        {
            return;
        }
        if self.pathbar.editing {
            self.pathbar.editing = false;
            return;
        }
        if self.cancel_search() {
            return;
        }
        let p = self.pane_mut();
        p.sel.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Entry, flags};

    fn pane_with(names: &[&str]) -> Pane {
        let s = crate::settings::Settings::default();
        let mut p = Pane::new(1, super::super::pane::Location::Home, &s);
        let entries: Vec<Entry> = names
            .iter()
            .map(|n| Entry {
                name: (*n).into(),
                size: 0,
                mtime: 0,
                dir: 0,
                flags: if n.ends_with('/') { flags::DIR } else { 0 },
            })
            .collect();
        p.list.push_batch(entries);
        p.rows = (0..names.len() as u32).map(Row::Item).collect();
        p
    }

    #[test]
    fn cursor_moves_and_extends() {
        let mut p = pane_with(&["a", "b", "c", "d"]);
        move_cursor(&mut p, 1, Modifiers::NONE);
        assert_eq!(p.cursor, Some(0));
        move_cursor(&mut p, 2, Modifiers::SHIFT);
        assert_eq!(p.selected(), vec![0, 1, 2]);
        move_cursor(&mut p, 10, Modifiers::NONE);
        assert_eq!(p.cursor, Some(3));
        assert_eq!(p.selected(), vec![3]);
    }

    #[test]
    fn cursor_skips_headers() {
        let mut p = pane_with(&["a", "b"]);
        p.rows = vec![Row::Header(0), Row::Item(0), Row::Header(1), Row::Item(1)];
        move_cursor(&mut p, 1, Modifiers::NONE);
        assert_eq!(p.cursor, Some(1));
        move_cursor(&mut p, 1, Modifiers::NONE);
        assert_eq!(p.cursor, Some(3));
        move_cursor(&mut p, -1, Modifiers::NONE);
        assert_eq!(p.cursor, Some(1));
    }

    #[test]
    fn type_ahead_jumps_and_cycles() {
        let mut p = pane_with(&["apple", "banana", "blueberry", "cherry"]);
        type_ahead(&mut p, "b");
        assert_eq!(p.cursor, Some(1));
        type_ahead(&mut p, "l");
        assert_eq!(p.cursor, Some(2), "'bl' -> blueberry");
        p.typeahead.clear();
        type_ahead(&mut p, "b");
        assert_eq!(p.cursor, Some(1), "single letter cycles to the next b*");
        type_ahead(&mut p, "b");
        assert_eq!(p.cursor, Some(2), "'bb' keeps cycling");
    }
}
