//! Rebindable keyboard shortcuts.
//!
//! The built-in keys live in `keys.rs` / `ops_ui.rs`. A user override in
//! `Settings::shortcuts` (action id -> "Ctrl+Shift+N", or "" for none)
//! takes over the new key and frees the old one.

use super::App;
use super::ops_ui::Cmd;
use eframe::egui::{self, Key, Modifiers};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Palette,
    AddressBar,
    Search,
    NewTab,
    CloseTab,
    ReopenTab,
    Refresh,
    DualPane,
    Preview,
    Back,
    Forward,
    Up,
    QuickLook,
    SelectAll,
    Properties,
    Copy,
    Cut,
    Paste,
    Duplicate,
    CopyPath,
    Rename,
    Delete,
    NewFolder,
    Undo,
    Redo,
}

/// Every rebindable action, in the order shown in Settings.
pub const ALL: [Act; 25] = [
    Act::Palette,
    Act::AddressBar,
    Act::Search,
    Act::NewTab,
    Act::CloseTab,
    Act::ReopenTab,
    Act::Refresh,
    Act::DualPane,
    Act::Preview,
    Act::Back,
    Act::Forward,
    Act::Up,
    Act::QuickLook,
    Act::SelectAll,
    Act::Properties,
    Act::Copy,
    Act::Cut,
    Act::Paste,
    Act::Duplicate,
    Act::CopyPath,
    Act::Rename,
    Act::Delete,
    Act::NewFolder,
    Act::Undo,
    Act::Redo,
];

impl Act {
    /// Stable id stored in settings.
    pub fn id(self) -> &'static str {
        match self {
            Act::Palette => "palette",
            Act::AddressBar => "address_bar",
            Act::Search => "search",
            Act::NewTab => "new_tab",
            Act::CloseTab => "close_tab",
            Act::ReopenTab => "reopen_tab",
            Act::Refresh => "refresh",
            Act::DualPane => "dual_pane",
            Act::Preview => "preview",
            Act::Back => "back",
            Act::Forward => "forward",
            Act::Up => "up",
            Act::QuickLook => "quick_look",
            Act::SelectAll => "select_all",
            Act::Properties => "properties",
            Act::Copy => "copy",
            Act::Cut => "cut",
            Act::Paste => "paste",
            Act::Duplicate => "duplicate",
            Act::CopyPath => "copy_path",
            Act::Rename => "rename",
            Act::Delete => "delete",
            Act::NewFolder => "new_folder",
            Act::Undo => "undo",
            Act::Redo => "redo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Act::Palette => "Command palette",
            Act::AddressBar => "Edit address",
            Act::Search => "Search",
            Act::NewTab => "New tab",
            Act::CloseTab => "Close tab",
            Act::ReopenTab => "Reopen closed tab",
            Act::Refresh => "Refresh",
            Act::DualPane => "Dual pane",
            Act::Preview => "Inspector panel",
            Act::Back => "Back",
            Act::Forward => "Forward",
            Act::Up => "Up one level",
            Act::QuickLook => "Quick Look",
            Act::SelectAll => "Select all",
            Act::Properties => "Properties",
            Act::Copy => "Copy",
            Act::Cut => "Cut",
            Act::Paste => "Paste",
            Act::Duplicate => "Duplicate",
            Act::CopyPath => "Copy as path",
            Act::Rename => "Rename",
            Act::Delete => "Delete (Recycle Bin)",
            Act::NewFolder => "New folder",
            Act::Undo => "Undo",
            Act::Redo => "Redo",
        }
    }

    /// The built-in key.
    pub fn default_binding(self) -> Binding {
        let c = Binding::ctrl;
        match self {
            Act::Palette => c(Key::K),
            Act::AddressBar => c(Key::L),
            Act::Search => c(Key::F),
            Act::NewTab => c(Key::T),
            Act::CloseTab => c(Key::W),
            Act::ReopenTab => Binding {
                shift: true,
                ..c(Key::T)
            },
            Act::Refresh => Binding::plain(Key::F5),
            Act::DualPane => Binding::plain(Key::F3),
            Act::Preview => Binding {
                alt: true,
                ..Binding::plain(Key::P)
            },
            Act::Back => Binding {
                alt: true,
                ..Binding::plain(Key::ArrowLeft)
            },
            Act::Forward => Binding {
                alt: true,
                ..Binding::plain(Key::ArrowRight)
            },
            Act::Up => Binding {
                alt: true,
                ..Binding::plain(Key::ArrowUp)
            },
            Act::QuickLook => Binding::plain(Key::Space),
            Act::SelectAll => c(Key::A),
            Act::Properties => Binding {
                alt: true,
                ..Binding::plain(Key::Enter)
            },
            Act::Copy => c(Key::C),
            Act::Cut => c(Key::X),
            Act::Paste => c(Key::V),
            Act::Duplicate => c(Key::D),
            Act::CopyPath => Binding {
                shift: true,
                ..c(Key::C)
            },
            Act::Rename => Binding::plain(Key::F2),
            Act::Delete => Binding::plain(Key::Delete),
            Act::NewFolder => Binding {
                shift: true,
                ..c(Key::N)
            },
            Act::Undo => c(Key::Z),
            Act::Redo => c(Key::Y),
        }
    }

    /// Runs even while a text field has focus.
    fn global(self) -> bool {
        matches!(
            self,
            Act::Palette
                | Act::AddressBar
                | Act::Search
                | Act::NewTab
                | Act::CloseTab
                | Act::ReopenTab
                | Act::Refresh
                | Act::DualPane
                | Act::Preview
                | Act::Back
                | Act::Forward
                | Act::Up
        )
    }
}

/// A key plus modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    fn plain(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::plain(key)
        }
    }

    pub fn from_event(key: Key, m: Modifiers) -> Self {
        Self {
            key,
            ctrl: m.command,
            shift: m.shift,
            alt: m.alt,
        }
    }

    /// Keys that cannot be bound alone (they drive list navigation and typing).
    pub fn usable(&self) -> bool {
        let nav = matches!(
            self.key,
            Key::ArrowUp
                | Key::ArrowDown
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::PageUp
                | Key::PageDown
                | Key::Home
                | Key::End
                | Key::Enter
                | Key::Escape
                | Key::Tab
                | Key::Backspace
        );
        let fkey = self.key.name().starts_with('F') && self.key.name().len() > 1;
        let special = matches!(self.key, Key::Delete | Key::Insert | Key::Space);
        if self.ctrl || self.alt {
            return !matches!(self.key, Key::Escape | Key::Tab);
        }
        // Plain or Shift+: F-keys and a few specials only, never letters.
        !nav && (fkey || special)
    }

    pub fn text(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        s.push_str(self.key.name());
        s
    }

    pub fn parse(t: &str) -> Option<Self> {
        let mut b = Self::plain(Key::F1);
        let mut key = None;
        for part in t.split('+') {
            match part.trim() {
                "Ctrl" | "Cmd" => b.ctrl = true,
                "Alt" => b.alt = true,
                "Shift" => b.shift = true,
                k => key = Key::from_name(k),
            }
        }
        b.key = key?;
        Some(b)
    }
}

/// The key bound to `a` after overrides (`None` = unbound).
pub fn binding(map: &BTreeMap<String, String>, a: Act) -> Option<Binding> {
    match map.get(a.id()) {
        Some(t) if t.is_empty() => None,
        Some(t) => Binding::parse(t).or(Some(a.default_binding())),
        None => Some(a.default_binding()),
    }
}

/// Which action, if any, another action already uses `b` for.
pub fn conflict(map: &BTreeMap<String, String>, b: Binding, except: Act) -> Option<Act> {
    ALL.into_iter()
        .find(|&a| a != except && binding(map, a) == Some(b))
}

impl App {
    /// Handle a key through user overrides. Returns true when the key was
    /// consumed (ran a rebound action, or is a default key that was moved).
    pub(super) fn custom_shortcut(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        m: Modifiers,
        typing: bool,
    ) -> bool {
        let map = &self.settings.shortcuts;
        if map.is_empty() {
            return false;
        }
        let b = Binding::from_event(key, m);
        if let Some(a) = ALL
            .into_iter()
            .find(|&a| map.contains_key(a.id()) && binding(map, a) == Some(b))
        {
            if typing && !a.global() {
                return false;
            }
            self.run_act(ctx, a);
            return true;
        }
        // The old key of a rebound action no longer does anything.
        ALL.into_iter().any(|a| {
            map.contains_key(a.id()) && a.default_binding() == b && (!typing || a.global())
        })
    }

    fn run_act(&mut self, ctx: &egui::Context, a: Act) {
        match a {
            Act::Palette => self.open_palette(),
            Act::AddressBar => self.begin_path_edit(),
            Act::Search => self.focus_search = true,
            Act::NewTab => self.new_tab_here(),
            Act::CloseTab => {
                let i = self.active;
                self.close_tab(i);
            }
            Act::ReopenTab => self.reopen_tab(),
            Act::Refresh => self.refresh(),
            Act::DualPane => self.toggle_dual(),
            Act::Preview => self.toggle_preview(),
            Act::Back => self.go_back(),
            Act::Forward => self.go_forward(),
            Act::Up => self.go_up(),
            Act::QuickLook => self.open_quicklook(),
            Act::SelectAll => self.pane_mut().select_all(),
            Act::Properties => self.show_properties(),
            Act::Copy => self.run_cmd(ctx, Cmd::Copy),
            Act::Cut => self.run_cmd(ctx, Cmd::Cut),
            Act::Paste => self.run_cmd(ctx, Cmd::Paste),
            Act::Duplicate => self.run_cmd(ctx, Cmd::Duplicate),
            Act::CopyPath => self.run_cmd(ctx, Cmd::CopyPath),
            Act::Rename => self.run_cmd(ctx, Cmd::Rename),
            Act::Delete => self.run_cmd(ctx, Cmd::Trash),
            Act::NewFolder => self.run_cmd(ctx, Cmd::NewFolder),
            Act::Undo => self.run_cmd(ctx, Cmd::Undo),
            Act::Redo => self.run_cmd(ctx, Cmd::Redo),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_roundtrip() {
        for a in ALL {
            let b = a.default_binding();
            assert_eq!(Binding::parse(&b.text()), Some(b), "{}", b.text());
        }
        assert_eq!(
            Binding::parse("Ctrl+Shift+N").map(|b| b.text()),
            Some("Ctrl+Shift+N".into())
        );
        assert_eq!(Binding::parse("Ctrl+Nope"), None);
    }

    #[test]
    fn overrides_and_conflicts() {
        let mut map = BTreeMap::new();
        assert_eq!(binding(&map, Act::Rename), Some(Binding::plain(Key::F2)));
        map.insert("rename".into(), "Ctrl+R".into());
        assert_eq!(binding(&map, Act::Rename), Binding::parse("Ctrl+R"));
        map.insert("refresh".into(), String::new());
        assert_eq!(binding(&map, Act::Refresh), None);
        assert_eq!(
            conflict(&map, Binding::ctrl(Key::C), Act::Rename),
            Some(Act::Copy)
        );
        assert_eq!(conflict(&map, Binding::plain(Key::F5), Act::Rename), None);
    }

    #[test]
    fn letters_need_a_modifier() {
        assert!(!Binding::plain(Key::R).usable());
        assert!(Binding::ctrl(Key::R).usable());
        assert!(Binding::plain(Key::F7).usable());
        assert!(!Binding::plain(Key::ArrowDown).usable());
    }
}
