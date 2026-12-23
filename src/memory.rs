//! Memory (RAM) use and cleaning, for the Memory page.
//!
//! Cleaning asks Windows to take back memory that isn't in use right now;
//! nothing is closed and no data is lost. Trimming the user's own apps needs
//! no rights. The system areas need an administrator, so a second Swift
//! (`--clean-memory`) does them once, after Windows' own prompt, and ends.
//! It takes nothing but the areas and app names, and reports through its
//! exit code.

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub total: u64,
    /// Can be given to an app right away.
    pub free: u64,
    /// Memory promised to apps, and the most there can be (RAM + page file).
    pub commit: u64,
    pub commit_max: u64,
}

impl Usage {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        self.used() as f32 / self.total as f32
    }
}

/// All processes of one program.
#[derive(Clone, Debug, PartialEq)]
pub struct AppUse {
    pub name: String,
    pub bytes: u64,
    pub count: u32,
}

pub const APPS: u32 = 1;
pub const FILE_CACHE: u32 = 1 << 1;
pub const WRITES: u32 = 1 << 2;
pub const MODIFIED: u32 = 1 << 3;
pub const STANDBY_LOW: u32 = 1 << 4;
pub const STANDBY: u32 = 1 << 5;
pub const COMBINE: u32 = 1 << 6;
pub const REGISTRY: u32 = 1 << 7;
/// Everything but the full standby list: dropping that makes apps and files
/// open slower for a while.
pub const DEFAULT_AREAS: u32 =
    APPS | FILE_CACHE | WRITES | MODIFIED | STANDBY_LOW | COMBINE | REGISTRY;

pub struct Area {
    pub bit: u32,
    pub name: &'static str,
    pub what: &'static str,
}

pub const AREAS: [Area; 8] = [
    Area {
        bit: APPS,
        name: "Apps",
        what: "Memory that open apps hold but aren't using right now",
    },
    Area {
        bit: FILE_CACHE,
        name: "System file cache",
        what: "Files Windows itself keeps in memory",
    },
    Area {
        bit: WRITES,
        name: "Waiting file changes",
        what: "Saves changes still in memory to your drives",
    },
    Area {
        bit: MODIFIED,
        name: "Modified pages",
        what: "Writes changed memory to disk so it can be reused",
    },
    Area {
        bit: STANDBY_LOW,
        name: "Old cached files",
        what: "The least useful part of what Windows keeps ready",
    },
    Area {
        bit: STANDBY,
        name: "All cached files",
        what: "Apps and files open slower for a while afterwards",
    },
    Area {
        bit: COMBINE,
        name: "Duplicate memory",
        what: "Joins identical pieces of memory into one",
    },
    Area {
        bit: REGISTRY,
        name: "Registry cache",
        what: "Settings Windows keeps in memory. Nothing in the registry changes",
    },
];

/// Marks an exit code as the helper's own (a crash gives something else).
const RAN: u32 = 0x4000;
const FLAG: &str = "--clean-memory";

#[derive(Clone, Debug, PartialEq)]
pub struct Cleaned {
    pub freed: u64,
    /// Areas Windows refused.
    pub failed: u32,
    /// Swift did it by itself.
    pub auto: bool,
}

impl Cleaned {
    pub fn text(&self) -> String {
        let mut s = match (self.auto, self.freed) {
            (_, f) if f < 1024 * 1024 => "Memory cleaned. There was almost nothing to free".into(),
            (true, f) => format!(
                "Memory cleaned automatically: {} freed",
                crate::util::fmt_size(f)
            ),
            (false, f) => format!("Memory cleaned: {} freed", crate::util::fmt_size(f)),
        };
        let failed: Vec<&str> = AREAS
            .iter()
            .filter(|a| self.failed & a.bit != 0)
            .map(|a| a.name)
            .collect();
        if !failed.is_empty() {
            s += &format!(". Windows didn't allow: {}", failed.join(", "));
        }
        s
    }
}

/// Names are compared without case; quotes can't be in a file name.
pub fn is_kept(keep: &[String], name: &str) -> bool {
    keep.iter().any(|k| k.eq_ignore_ascii_case(name))
}

/// The helper's command line for these areas.
#[cfg_attr(not(windows), allow(dead_code))]
fn helper_args(areas: u32, keep: &[String]) -> String {
    let mut s = format!("{FLAG} {areas}");
    for k in keep
        .iter()
        .filter(|k| !k.is_empty() && !k.contains(['"', '\\']))
    {
        s += &format!(" \"{k}\"");
    }
    s
}

/// `--clean-memory <areas> [apps to skip]`: clean and give the exit code.
pub fn helper_main(args: &[String]) -> Option<i32> {
    let (flag, rest) = args.split_first()?;
    if flag != FLAG {
        return None;
    }
    let areas = rest.first().and_then(|a| a.parse::<u32>().ok())?;
    Some((RAN | sys::clean(areas & 0xFF, rest.get(1..)?, 0)) as i32)
}

/// Clean `areas` and wait for it. Asks for administrator rights only when
/// an area other than the user's own apps is chosen.
pub fn clean(areas: u32, keep: &[String]) -> Result<Cleaned, String> {
    let before = sys::usage().ok_or("Could not read the memory use")?;
    let failed = if areas & !APPS == 0 {
        sys::clean(areas, keep, 0)
    } else {
        let code = sys::run_elevated(&helper_args(areas, keep))?;
        if code & !0xFF != RAN {
            return Err(format!("Cleaning stopped early (code {code:#x})"));
        }
        code & 0xFF
    };
    // Windows needs a moment to hand the pages back.
    std::thread::sleep(Duration::from_millis(400));
    let after = sys::usage().unwrap_or(before);
    Ok(Cleaned {
        freed: after.free.saturating_sub(before.free),
        failed,
        auto: false,
    })
}

/// When Swift cleans by itself (the apps area only: no prompt can pop up).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Auto {
    /// Clean when less than this percentage is free (0 = off).
    pub below: u32,
    /// Clean every so many hours (0 = off).
    pub hours: u32,
    pub keep: Vec<String>,
}

impl Auto {
    pub fn on(&self) -> bool {
        self.below > 0 || self.hours > 0
    }

    /// Time to clean? `since`: how long ago the last cleaning was.
    fn due(&self, u: &Usage, since: Duration, cleaned_once: bool) -> bool {
        // Low memory: at most every 10 minutes, or apps would be slowed
        // down over and over without a gain.
        let rested = !cleaned_once || since >= Duration::from_secs(600);
        let low = self.below > 0
            && u.total > 0
            && u.free * 100 < u.total * u64::from(self.below)
            && rested;
        low || (self.hours > 0 && since >= Duration::from_secs(u64::from(self.hours) * 3600))
    }
}

/// Start the watcher. It ends when the sender is dropped.
pub fn watch(first: Auto, done: impl Fn(Cleaned) + Send + 'static) -> Option<Sender<Auto>> {
    let (tx, rx): (_, Receiver<Auto>) = crossbeam_channel::unbounded();
    std::thread::Builder::new()
        .name("memory".into())
        .spawn(move || {
            let mut cfg = first;
            let (mut last, mut once) = (Instant::now(), false);
            loop {
                match rx.recv_timeout(Duration::from_secs(20)) {
                    Ok(new) => {
                        cfg = new;
                        continue;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let Some(u) = sys::usage() else { continue };
                if !cfg.due(&u, last.elapsed(), once) {
                    continue;
                }
                // Not the app being used right now (a game would stutter).
                let failed = sys::clean(APPS, &cfg.keep, sys::front_process());
                std::thread::sleep(Duration::from_millis(400));
                let after = sys::usage().unwrap_or(u);
                (last, once) = (Instant::now(), true);
                done(Cleaned {
                    freed: after.free.saturating_sub(u.free),
                    failed,
                    auto: true,
                });
            }
        })
        .ok()?;
    Some(tx)
}

/// Memory per program, biggest first.
pub fn group(list: impl IntoIterator<Item = (String, u64)>) -> Vec<AppUse> {
    let mut v: Vec<AppUse> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for (name, bytes) in list {
        let i = *at.entry(name.to_lowercase()).or_insert_with(|| {
            v.push(AppUse {
                name,
                bytes: 0,
                count: 0,
            });
            v.len() - 1
        });
        v[i].bytes += bytes;
        v[i].count += 1;
    }
    v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    v
}

pub fn usage() -> Option<Usage> {
    sys::usage()
}

pub fn apps() -> Vec<AppUse> {
    group(sys::processes())
}

/// Can this system clean? (Debug builds can try the page anywhere.)
pub fn can_clean() -> bool {
    cfg!(windows) || (cfg!(debug_assertions) && std::env::var_os("SWIFT_FAKE_MEMORY").is_some())
}

#[cfg(windows)]
use crate::platform::windows::memory as sys;

#[cfg(not(windows))]
mod sys {
    use super::Usage;

    /// `MemTotal:  16314256 kB` lines of /proc/meminfo.
    pub fn parse(text: &str) -> Option<Usage> {
        let get = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
                .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        };
        let total = get("MemTotal")?;
        Some(Usage {
            total,
            free: get("MemAvailable")?,
            commit: get("Committed_AS").unwrap_or(0),
            commit_max: total + get("SwapTotal").unwrap_or(0),
        })
    }

    pub fn usage() -> Option<Usage> {
        parse(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub fn processes() -> Vec<(String, u64)> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
            .filter_map(|e| {
                let name = std::fs::read_to_string(e.path().join("comm")).ok()?;
                let m = std::fs::read_to_string(e.path().join("statm")).ok()?;
                let n: Vec<u64> = m
                    .split_whitespace()
                    .filter_map(|x| x.parse().ok())
                    .collect();
                // Resident without the shared part, in 4 KB pages.
                let own = n.get(1)?.saturating_sub(*n.get(2)?) * 4096;
                (own > 0).then(|| (name.trim().to_string(), own))
            })
            .collect()
    }

    pub fn clean(_: u32, _: &[String], _: u32) -> u32 {
        0
    }
    pub fn front_process() -> u32 {
        0
    }
    pub fn run_elevated(_: &str) -> Result<u32, String> {
        std::thread::sleep(std::time::Duration::from_secs(1));
        Ok(super::RAN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_command_line() {
        let keep = vec![
            "My Game.exe".to_string(),
            "a\" --x".into(),
            "b\\".into(),
            "".into(),
        ];
        assert_eq!(
            helper_args(APPS | STANDBY, &keep),
            "--clean-memory 33 \"My Game.exe\""
        );
        assert_eq!(helper_main(&["C:\\".into()]), None);
        assert_eq!(helper_main(&[FLAG.into()]), None);
        assert_eq!(helper_main(&[FLAG.into(), "x".into()]), None);
        // No area: nothing is touched, but it did run.
        assert_eq!(helper_main(&[FLAG.into(), "0".into()]), Some(RAN as i32));
    }

    #[test]
    fn when_to_clean() {
        let u = |free| Usage {
            total: 100,
            free,
            ..Default::default()
        };
        let min = |m: u64| Duration::from_secs(m * 60);
        let low = Auto {
            below: 20,
            ..Default::default()
        };
        assert!(low.due(&u(19), min(0), false));
        assert!(!low.due(&u(20), min(999), false));
        assert!(!low.due(&u(5), min(9), true), "not over and over");
        assert!(low.due(&u(5), min(10), true));
        let timed = Auto {
            hours: 2,
            ..Default::default()
        };
        assert!(!timed.due(&u(5), min(119), false));
        assert!(timed.due(&u(90), min(120), true));
        assert!(!Auto::default().on() && !Auto::default().due(&u(0), min(9999), false));
    }

    #[test]
    fn apps_are_grouped() {
        let g = group([
            ("a.exe".to_string(), 5),
            ("b.exe".into(), 7),
            ("A.EXE".into(), 4),
        ]);
        assert_eq!(
            (g[0].name.as_str(), g[0].bytes, g[0].count),
            ("a.exe", 9, 2)
        );
        assert_eq!(g[1].name, "b.exe");
        assert!(is_kept(&["Game.exe".into()], "GAME.EXE"));
    }

    #[test]
    fn reads_this_machine() {
        let u = usage().expect("memory use");
        assert!(u.total > 0 && u.free <= u.total);
        assert!(!apps().is_empty());
    }

    #[test]
    fn result_text() {
        let c = |freed, failed, auto| Cleaned {
            freed,
            failed,
            auto,
        };
        assert_eq!(c(2 << 30, 0, false).text(), "Memory cleaned: 2.00 GB freed");
        assert!(
            c(0, STANDBY, true)
                .text()
                .ends_with("allow: All cached files")
        );
    }
}
