//! Quick search on Windows: the hotkey and the list of installed apps.
//!
//! While the setting is on, `swift --quick-agent` waits for the hotkey
//! (`RegisterHotKey`, no hooks) and opens the window, which is a process of
//! its own (`swift --quick-search`). The hotkey is part of the agent's
//! sign-in entry; without that entry the agent quits.

use super::hotkey::{current_program, named_mutex_pub};
use crate::quick::{Found, Target};
use std::process::Child;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

pub const AGENT: &str = "--quick-agent";
pub const RUN_VALUE: &str = "SwiftQuickSearch";
pub const AGENT_MUTEX: &str = r"Local\SwiftQuickAgent";
const ACTIVE_MUTEX: &str = r"Local\SwiftQuickActive";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const HK_QUICK: i32 = 3;
const VK_SPACE: u32 = 0x20;

pub const KEYS: [&str; 1] = [
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run  (value SwiftQuickSearch: swift.exe --quick-agent --key=…)",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hotkey {
    Alt,
    CtrlAlt,
    CtrlShift,
}

impl Hotkey {
    pub const ALL: [Hotkey; 3] = [Hotkey::Alt, Hotkey::CtrlAlt, Hotkey::CtrlShift];

    pub fn label(self) -> &'static str {
        match self {
            Hotkey::Alt => "Alt+Space",
            Hotkey::CtrlAlt => "Ctrl+Alt+Space",
            Hotkey::CtrlShift => "Ctrl+Shift+Space",
        }
    }

    fn arg(self) -> &'static str {
        match self {
            Hotkey::Alt => "--key=alt",
            Hotkey::CtrlAlt => "--key=ctrl-alt",
            Hotkey::CtrlShift => "--key=ctrl-shift",
        }
    }

    fn mods(self) -> HOT_KEY_MODIFIERS {
        MOD_NOREPEAT
            | match self {
                Hotkey::Alt => MOD_ALT,
                Hotkey::CtrlAlt => MOD_CONTROL | MOD_ALT,
                Hotkey::CtrlShift => MOD_CONTROL | MOD_SHIFT,
            }
    }

    /// From the sign-in entry's command line.
    fn of(command: &str) -> Option<Self> {
        if !command.contains(AGENT) {
            return None;
        }
        let word = command.split_whitespace().next_back()?;
        Some(
            Self::ALL
                .into_iter()
                .find(|k| k.arg() == word)
                .unwrap_or(Hotkey::Alt),
        )
    }
}

/// The hotkey, when quick search is switched on.
pub fn wanted() -> Option<Hotkey> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .ok()
        .and_then(|v| Hotkey::of(&v))
}

/// Switch on with a hotkey, or off. Only on click.
pub fn set(exe: &std::path::Path, key: Option<Hotkey>) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Some(key) = key {
        let (run, _) = hkcu.create_subkey(RUN)?;
        run.set_value(
            RUN_VALUE,
            &format!("\"{}\" {AGENT} {}", exe.display(), key.arg()),
        )?;
        // One that runs already notices the new hotkey, and this one quits.
        let _ = std::process::Command::new(exe).arg(AGENT).spawn();
    } else if let Ok(run) = hkcu.open_subkey_with_flags(RUN, winreg::enums::KEY_ALL_ACCESS) {
        let _ = run.delete_value(RUN_VALUE);
    }
    Ok(())
}

/// Does the agent hold its hotkey? No when another program has it.
pub fn active() -> bool {
    super::helpers::mutex_exists(ACTIVE_MUTEX)
}

/// `swift --quick-agent`. Returns when the setting is turned off.
pub fn run_agent() {
    let Some(one) = named_mutex_pub(AGENT_MUTEX) else {
        return;
    };
    // SAFETY: reads this thread's last error, set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    let watch = super::helpers::Watch::new(AGENT, one);
    let mut held: Option<(Hotkey, windows::Win32::Foundation::HANDLE)> = None;
    let mut window: Option<Child> = None;
    while let Some(key) = wanted() {
        if held.is_some_and(|(k, _)| k != key) {
            release(&mut held);
        }
        if held.is_none() {
            // SAFETY: registers for this thread's queue.
            let ok = unsafe { RegisterHotKey(None, HK_QUICK, key.mods(), VK_SPACE) }.is_ok();
            if ok {
                held = named_mutex_pub(ACTIVE_MUTEX).map(|m| (key, m));
            }
        }
        if super::hotkey::wait_hotkey(2000) == Some(HK_QUICK) {
            toggle(&mut window);
        }
        if let Some(w) = &mut window
            && !matches!(w.try_wait(), Ok(None))
        {
            window = None;
            super::helpers::trim();
        }
        if watch.replaced() {
            break;
        }
    }
    release(&mut held);
}

fn release(held: &mut Option<(Hotkey, windows::Win32::Foundation::HANDLE)>) {
    if let Some((_, m)) = held.take() {
        // SAFETY: undoes our registration; the handle is ours.
        unsafe {
            let _ = UnregisterHotKey(None, HK_QUICK);
            let _ = windows::Win32::Foundation::CloseHandle(m);
        }
    }
}

/// Open the window, or close it when it is open.
fn toggle(window: &mut Option<Child>) {
    if let Some(w) = window
        && matches!(w.try_wait(), Ok(None))
    {
        if let Some(h) = super::helpers::window_of(w.id()) {
            // SAFETY: a plain message to our own window.
            unsafe {
                let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    *window = std::process::Command::new(current_program(&exe))
        .arg(crate::quick::ARG)
        .spawn()
        .ok();
    if let Some(w) = window {
        // We just got the hotkey, so we may hand the foreground on.
        super::helpers::front_when_open(w.id());
    }
}

fn name(item: &IShellItem, how: SIGDN) -> Option<String> {
    // SAFETY: the returned string is owned by us and freed right after.
    unsafe {
        let p = item.GetDisplayName(how).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Everything in Windows' own "Applications" folder: the Start menu's
/// programs and the Store's apps. Worker only (COM initialised).
pub fn apps() -> Vec<Found> {
    let mut out = Vec::new();
    // SAFETY: plain COM calls on live items; the buffer outlives each call.
    unsafe {
        let Ok(all) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return out;
        };
        let Ok(en) = all.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return out;
        };
        while out.len() < 5000 {
            let mut buf = [None];
            let mut got = 0u32;
            if en.Next(&mut buf, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = buf[0].take() else { continue };
            let (Some(n), Some(id)) = (
                name(&item, SIGDN_NORMALDISPLAY),
                name(&item, SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            // Start menu links to web pages and uninstallers.
            let low = n.to_lowercase();
            if id.starts_with("http") || low.starts_with("uninstall") || n.is_empty() {
                continue;
            }
            out.push(Found {
                name: n,
                detail: "App".into(),
                target: Target::App(format!(r"shell:AppsFolder\{id}")),
                icon: None,
            });
        }
    }
    out
}

/// Keeps the window looking round where the graphics driver can't make it
/// see-through: what should be clear is black there. Until that is known
/// the window is cut to the card's shape, plus one pixel in a corner to
/// look at.
#[derive(Default)]
pub struct Shape {
    hwnd: isize,
    since: Option<std::time::Instant>,
    /// 0 = not known, 1 = see-through works, 2 = it doesn't.
    state: std::sync::Arc<std::sync::atomic::AtomicU8>,
    asked: bool,
    last: Option<[i32; 5]>,
}

impl Shape {
    /// Call every frame with the card's place (in points).
    pub fn follow(
        &mut self,
        card: eframe::egui::Rect,
        corner: f32,
        scale: f32,
        ctx: &eframe::egui::Context,
    ) {
        use std::sync::atomic::Ordering::Relaxed;
        use windows::Win32::Graphics::Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HGDIOBJ, RGN_OR,
            SetWindowRgn,
        };
        if self.hwnd == 0 {
            self.hwnd = super::helpers::window_of(std::process::id()).unwrap_or(0);
            if self.hwnd == 0 {
                ctx.request_repaint();
                return;
            }
            super::titlebar::plain(self.hwnd);
            self.since = Some(std::time::Instant::now());
        }
        let h = HWND(self.hwnd as *mut _);
        if self.state.load(Relaxed) == 1 {
            // All of it but the outermost pixels: Windows draws a thin edge
            // there, a square around nothing.
            let full = ctx.content_rect();
            let px = |v: f32| (v * scale).round() as i32;
            let now = [2, 2, px(full.right()) - 2, px(full.bottom()) - 2, 0];
            if self.last != Some(now) {
                self.last = Some(now);
                // SAFETY: Windows owns the region once it is set.
                unsafe {
                    let rgn = CreateRectRgn(now[0], now[1], now[2], now[3]);
                    if SetWindowRgn(h, Some(rgn), true) == 0 {
                        let _ = DeleteObject(HGDIOBJ(rgn.0));
                    }
                }
            }
            return;
        }
        // Give it time to be on the screen before looking.
        if !self.asked {
            ctx.request_repaint();
            if self.since.is_some_and(|t| t.elapsed().as_millis() > 120) {
                self.asked = true;
                let (hwnd, state, ctx) = (self.hwnd, self.state.clone(), ctx.clone());
                std::thread::spawn(move || {
                    state.store(if corner_is_clear(hwnd) { 1 } else { 2 }, Relaxed);
                    ctx.request_repaint();
                });
            }
        }
        let px = |v: f32| (v * scale).round() as i32;
        let now = [
            px(card.left()),
            px(card.top()),
            px(card.right()) + 1,
            px(card.bottom()) + 1,
            px(corner * 2.0),
        ];
        if self.last == Some(now) {
            return;
        }
        self.last = Some(now);
        // SAFETY: plain region calls; Windows owns the region once it is set.
        unsafe {
            let rgn = CreateRoundRectRgn(now[0], now[1], now[2], now[3], now[4], now[4]);
            let dot = CreateRectRgn(0, 0, 2, 2);
            let _ = CombineRgn(Some(rgn), Some(rgn), Some(dot), RGN_OR);
            let _ = DeleteObject(HGDIOBJ(dot.0));
            if SetWindowRgn(h, Some(rgn), true) == 0 {
                let _ = DeleteObject(HGDIOBJ(rgn.0));
            }
        }
    }
}

/// Does what is behind the window show in its corner? (Black behind it
/// counts as no, which only costs the shadow.)
fn corner_is_clear(hwnd: isize) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT::default();
    // SAFETY: plain calls with a valid RECT; the screen's DC is released.
    unsafe {
        if GetWindowRect(HWND(hwnd as *mut _), &mut r).is_err() {
            return false;
        }
        let dc = GetDC(None);
        let c = GetPixel(dc, r.left, r.top).0;
        ReleaseDC(None, dc);
        c != 0 && c != u32::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_from_entry() {
        assert_eq!(
            Hotkey::of(r#""C:\a b\swift.exe" --quick-agent --key=ctrl-alt"#),
            Some(Hotkey::CtrlAlt)
        );
        assert_eq!(
            Hotkey::of(r#""C:\swift.exe" --quick-agent"#),
            Some(Hotkey::Alt)
        );
        assert_eq!(Hotkey::of(r#""C:\swift.exe" --win-e-agent"#), None);
    }

    #[test]
    fn lists_apps() {
        crate::platform::com_init();
        let v = apps();
        assert!(!v.is_empty(), "no installed apps found");
    }
}
