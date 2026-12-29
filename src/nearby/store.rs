//! Who this PC is to others, and the PCs it remembers. Kept in
//! `nearby.json` next to the settings, apart from them because it holds
//! secrets: on Windows encrypted for this user account, elsewhere readable
//! by the user only.

use super::crypto::{protect, random};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Known {
    pub id: String,
    pub name: String,
    /// Protected (`crypto::protect`), as hex.
    secret: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    /// Random; tells PCs of the same name apart.
    pub id: String,
    pub known: Vec<Known>,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

impl Known {
    pub fn secret(&self) -> Option<[u8; 32]> {
        protect(&unhex(&self.secret)?, true)?.try_into().ok()
    }
}

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> Option<PathBuf> {
    // Tests never touch the user's own.
    if cfg!(test) {
        let n = format!("swift-nearby-test-{}.json", std::process::id());
        return Some(std::env::temp_dir().join(n));
    }
    Some(crate::settings::config_dir()?.join("nearby.json"))
}

fn write(s: &Store) -> std::io::Result<()> {
    use std::io::Write;
    let f = file().ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = f.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut out = o.open(&tmp)?;
    out.write_all(&serde_json::to_vec_pretty(s).unwrap_or_default())?;
    drop(out);
    std::fs::rename(tmp, f)
}

fn read() -> Store {
    file()
        .and_then(|f| crate::keep::read(&f).ok().flatten())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The store; an id is made the first time.
pub fn load() -> Store {
    let _l = LOCK.lock();
    let mut s = read();
    if s.id.len() != 32 {
        s.id = hex(&random::<16>().unwrap_or_default());
        let _ = write(&s);
    }
    s
}

pub fn remember(id: &str, name: &str, secret: &[u8; 32]) {
    let Some(p) = protect(secret, false) else {
        return;
    };
    let _l = LOCK.lock();
    let mut s = read();
    s.known.retain(|k| k.id != id);
    s.known.push(Known {
        id: id.into(),
        name: name.into(),
        secret: hex(&p),
    });
    let _ = write(&s);
}

pub fn forget(id: &str) {
    let _l = LOCK.lock();
    let mut s = read();
    s.known.retain(|k| k.id != id);
    let _ = write(&s);
}

/// What others see as this PC's name.
pub fn pc_name() -> String {
    let n = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let n = clean_name(&n);
    if n.is_empty() { "PC".into() } else { n }
}

/// A name from another PC, safe to show: one short line without control
/// characters or marks that turn the writing around.
pub fn clean_name(s: &str) -> String {
    let ok = |c: &char| {
        !c.is_control()
            && !matches!(*c as u32, 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xFEFF)
    };
    let s: String = s.chars().filter(ok).take(40).collect();
    s.trim().to_string()
}

#[test]
fn names_and_hex() {
    assert_eq!(clean_name("  My\n PC\u{202e}x "), "My PCx");
    assert_eq!(clean_name(&"a".repeat(99)).len(), 40);
    assert_eq!(unhex(&hex(&[0, 255, 16])).unwrap(), [0, 255, 16]);
    assert!(unhex("abc").is_none() && unhex("é").is_none() && unhex("zz").is_none());
    let k = Known {
        id: "x".into(),
        name: "y".into(),
        secret: hex(&protect(&[7; 32], false).unwrap()),
    };
    assert_eq!(k.secret(), Some([7; 32]));
}
