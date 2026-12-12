//! Small helpers: size/date formatting, a byte-budgeted LRU cache and
//! natural ("file2 < file10") string comparison. No external crates.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// Format a byte count the way Explorer does (KB/MB/GB with one decimal).
pub fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} {}", if bytes == 1 { "byte" } else { UNITS[0] });
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Explorer-style size column: always in KB, rounded up.
pub fn fmt_size_kb(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    let s = kb.to_string();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out.push_str(" KB");
    out
}

pub fn fmt_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's algorithm.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) -> days since 1970-01-01.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Current unix time in seconds.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Offset of local time from UTC in seconds at the given instant.
#[cfg(unix)]
pub fn local_offset_secs(t: i64) -> i64 {
    // struct tm on glibc/musl (64-bit): 9 ints, then long tm_gmtoff, then char* tm_zone.
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: std::ffi::c_long,
        tm_zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    // SAFETY: localtime_r only writes into the provided struct.
    let r = unsafe { localtime_r(&t, &mut tm) };
    if r.is_null() { 0 } else { tm.tm_gmtoff as i64 }
}

#[cfg(windows)]
pub fn local_offset_secs(t: i64) -> i64 {
    crate::platform::windows::local_offset_secs(t)
}

#[cfg(not(any(unix, windows)))]
pub fn local_offset_secs(_t: i64) -> i64 {
    0
}

/// Broken-down local date/time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

pub fn to_local(t: i64) -> DateTime {
    to_datetime(t + local_offset_secs(t))
}

pub fn to_datetime(t: i64) -> DateTime {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    DateTime {
        year,
        month,
        day,
        hour: secs / 3600,
        minute: (secs / 60) % 60,
        second: secs % 60,
    }
}

/// "2026-12-12 14:05" in local time; empty for unknown times.
pub fn fmt_time(t: i64) -> String {
    if t == i64::MIN || t == 0 {
        return String::new();
    }
    let d = to_local(t);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        d.year, d.month, d.day, d.hour, d.minute
    )
}

pub fn fmt_time_full(t: i64) -> String {
    if t == i64::MIN || t == 0 {
        return "—".into();
    }
    let d = to_local(t);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        d.year, d.month, d.day, d.hour, d.minute, d.second
    )
}

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Case-insensitive "natural" comparison: digit runs compare numerically,
/// like Windows Explorer's StrCmpLogicalW.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    // Fast path for pure ASCII names, which is nearly every file.
    if a.is_ascii() && b.is_ascii() {
        let (mut i, mut j) = (0, 0);
        while i < ab.len() && j < bb.len() {
            let (ca, cb) = (ab[i], bb[j]);
            if ca.is_ascii_digit() && cb.is_ascii_digit() {
                let si = i;
                while i < ab.len() && ab[i].is_ascii_digit() {
                    i += 1;
                }
                let sj = j;
                while j < bb.len() && bb[j].is_ascii_digit() {
                    j += 1;
                }
                let o = cmp_digit_runs(&ab[si..i], &bb[sj..j]);
                if o != Ordering::Equal {
                    return o;
                }
                continue;
            }
            let o = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
            if o != Ordering::Equal {
                return o;
            }
            i += 1;
            j += 1;
        }
        return (ab.len() - i).cmp(&(bb.len() - j)).then_with(|| a.cmp(b));
    }
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut ra = Vec::new();
                    while let Some(c) = ia.peek().copied().filter(char::is_ascii_digit) {
                        ra.push(c as u8);
                        ia.next();
                    }
                    let mut rb = Vec::new();
                    while let Some(c) = ib.peek().copied().filter(char::is_ascii_digit) {
                        rb.push(c as u8);
                        ib.next();
                    }
                    let o = cmp_digit_runs(&ra, &rb);
                    if o != Ordering::Equal {
                        return o;
                    }
                } else {
                    let la = ca.to_lowercase().next().unwrap_or(ca);
                    let lb = cb.to_lowercase().next().unwrap_or(cb);
                    let o = la.cmp(&lb);
                    if o != Ordering::Equal {
                        return o;
                    }
                    ia.next();
                    ib.next();
                }
            }
        }
    }
}

fn cmp_digit_runs(a: &[u8], b: &[u8]) -> Ordering {
    let ta = trim_zeros(a);
    let tb = trim_zeros(b);
    ta.len()
        .cmp(&tb.len())
        .then_with(|| ta.cmp(tb))
        .then_with(|| a.len().cmp(&b.len()))
}

fn trim_zeros(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| c == b'0').count();
    &s[n.min(s.len().saturating_sub(1))..]
}

/// A cache bounded by a total "cost" (usually bytes) with least-recently-used
/// eviction. Lookups refresh recency.
pub struct Lru<K: Hash + Eq + Clone, V> {
    map: HashMap<K, (V, usize, u64)>,
    order: BTreeMap<u64, K>,
    tick: u64,
    cost: usize,
    limit: usize,
}

impl<K: Hash + Eq + Clone, V> Lru<K, V> {
    pub fn new(limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            cost: 0,
            limit,
        }
    }

    pub fn get(&mut self, k: &K) -> Option<&V> {
        let (_, _, t) = self.map.get_mut(k)?;
        self.order.remove(t);
        self.tick += 1;
        *t = self.tick;
        self.order.insert(self.tick, k.clone());
        self.map.get(k).map(|(v, _, _)| v)
    }

    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k).map(|(v, _, _)| v)
    }

    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    pub fn insert(&mut self, k: K, v: V, cost: usize) {
        self.remove(&k);
        self.tick += 1;
        self.order.insert(self.tick, k.clone());
        self.map.insert(k, (v, cost, self.tick));
        self.cost += cost;
        while self.cost > self.limit && self.map.len() > 1 {
            let Some((&t, _)) = self.order.iter().next() else {
                break;
            };
            if let Some(key) = self.order.remove(&t)
                && let Some((_, c, _)) = self.map.remove(&key)
            {
                self.cost -= c;
            }
        }
    }

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let (v, c, t) = self.map.remove(k)?;
        self.order.remove(&t);
        self.cost -= c;
        Some(v)
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.cost = 0;
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn cost(&self) -> usize {
        self.cost
    }

    pub fn retain(&mut self, mut f: impl FnMut(&K) -> bool) {
        let keys: Vec<K> = self.map.keys().filter(|k| !f(k)).cloned().collect();
        for k in keys {
            self.remove(&k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec![
            "file10.txt",
            "File2.txt",
            "file1.txt",
            "a",
            "B",
            "file02.txt",
        ];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            [
                "a",
                "B",
                "file1.txt",
                "File2.txt",
                "file02.txt",
                "file10.txt"
            ]
        );
        assert_eq!(natural_cmp("été", "Été"), "été".cmp("Été"));
        assert_eq!(natural_cmp("ä2", "ä10"), Ordering::Less);
    }

    #[test]
    fn civil_roundtrip() {
        for d in [-1000, 0, 1, 19_000, 20_434, 100_000] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(to_datetime(1_765_540_800).year, 2025);
    }

    #[test]
    fn sizes() {
        assert_eq!(fmt_size(0), "0 bytes");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size_kb(1), "1 KB");
        assert_eq!(fmt_size_kb(1_048_576 * 3), "3,072 KB");
        assert_eq!(fmt_count(1_234_567), "1,234,567");
    }

    #[test]
    fn lru_evicts_oldest() {
        let mut l = Lru::new(10);
        l.insert(1, "a", 4);
        l.insert(2, "b", 4);
        assert!(l.get(&1).is_some()); // 1 is now most recent
        l.insert(3, "c", 4); // over budget: evict 2
        assert!(l.contains(&1));
        assert!(!l.contains(&2));
        assert!(l.contains(&3));
        assert_eq!(l.cost(), 8);
    }
}
