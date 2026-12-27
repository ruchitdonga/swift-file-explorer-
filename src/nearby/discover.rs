//! Finding other PCs: a question to everybody on the local network, sent
//! only while the "Send to another PC" window is open. Only PCs that have
//! receiving switched on answer, with their name.

use super::store::clean_name;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASK: &[u8; 9] = b"SWIFTNB1?";
const HERE: &[u8; 9] = b"SWIFTNB1!";

/// The port for questions and for connections. (Tests use others.)
pub fn port() -> u16 {
    std::env::var("SWIFT_NEARBY_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(47_821)
}

/// Only PCs on a local network: nothing here is meant for the internet.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(),
        IpAddr::V6(_) => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub addr: SocketAddrV4,
}

fn answer(nonce: &[u8], port: u16, id: &str, name: &str) -> Vec<u8> {
    let mut m = HERE.to_vec();
    m.extend_from_slice(nonce);
    m.extend_from_slice(&port.to_le_bytes());
    m.extend_from_slice(id.as_bytes());
    m.extend_from_slice(name.as_bytes());
    m
}

fn read_answer(m: &[u8], nonce: &[u8; 8], from: Ipv4Addr) -> Option<Peer> {
    let m = m.strip_prefix(HERE)?.strip_prefix(nonce)?;
    let (port, m) = m.split_at_checked(2)?;
    let (id, name) = m.split_at_checked(32)?;
    let id = std::str::from_utf8(id).ok()?;
    if !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let name = clean_name(&String::from_utf8_lossy(name));
    Some(Peer {
        id: id.to_string(),
        name: if name.is_empty() { "PC".into() } else { name },
        addr: SocketAddrV4::new(from, u16::from_le_bytes(port.try_into().ok()?)),
    })
}

/// Answers questions until `stop`. Blocks; `nudge` wakes it up.
pub fn respond(s: &UdpSocket, tcp: u16, id: &str, name: &str, stop: &AtomicBool) {
    let mut b = [0u8; 64];
    while !stop.load(Relaxed) {
        match s.recv_from(&mut b) {
            Ok((n, from)) if is_local(from.ip()) => {
                if let Some(nonce) = b[..n].strip_prefix(ASK)
                    && nonce.len() == 8
                {
                    let _ = s.send_to(&answer(nonce, tcp, id, name), from);
                }
            }
            Ok(_) => {}
            // Windows reports here that an answer didn't arrive.
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Looks for PCs until it is dropped.
pub struct Search {
    stop: Arc<AtomicBool>,
    found: Arc<Mutex<Vec<(Peer, Instant)>>>,
}

impl Search {
    pub fn new(own: String, wake: impl Fn() + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let found = Arc::new(Mutex::new(Vec::new()));
        let (s2, f2) = (stop.clone(), found.clone());
        let _ = std::thread::Builder::new()
            .name("nearby-search".into())
            .spawn(move || search(&own, &s2, &f2, &wake));
        Self { stop, found }
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.found
            .lock()
            .map(|f| f.iter().map(|(p, _)| p.clone()).collect())
            .unwrap_or_default()
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// This PC's local addresses with the address that reaches their network.
fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    use network_interface::{NetworkInterface, NetworkInterfaceConfig};
    let mut v = Vec::new();
    // Tests: two Swifts on one machine.
    if std::env::var_os("SWIFT_NEARBY_PORT").is_some() {
        v.push((Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST));
    }
    for i in NetworkInterface::show().unwrap_or_default() {
        for a in &i.addr {
            let (IpAddr::V4(ip), b) = (a.ip(), a.broadcast()) else {
                continue;
            };
            if is_local(ip.into()) && !ip.is_loopback() {
                let b = match b {
                    Some(IpAddr::V4(b)) if !b.is_unspecified() => b,
                    _ => Ipv4Addr::BROADCAST,
                };
                v.push((ip, b));
            }
        }
    }
    v
}

/// This PC's addresses, for typing into the other device.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = networks().into_iter().map(|(ip, _)| ip).collect();
    v.retain(|ip| !ip.is_link_local());
    v.dedup();
    v
}

fn search(
    own: &str,
    stop: &AtomicBool,
    found: &Mutex<Vec<(Peer, Instant)>>,
    wake: &(dyn Fn() + Send),
) {
    let Some(nonce) = super::crypto::random::<8>() else {
        return;
    };
    let mut ask = ASK.to_vec();
    ask.extend_from_slice(&nonce);
    let mut socks: Vec<(UdpSocket, Ipv4Addr)> = Vec::new();
    let mut looked: Option<Instant> = None;
    let mut asked: Option<Instant> = None;
    while !stop.load(Relaxed) {
        // Wi-Fi may come and go while the window is open.
        if looked.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            looked = Some(Instant::now());
            socks = networks()
                .into_iter()
                .filter_map(|(ip, b)| {
                    let s = UdpSocket::bind((ip, 0)).ok()?;
                    s.set_broadcast(true).ok()?;
                    s.set_nonblocking(true).ok()?;
                    Some((s, b))
                })
                .collect();
            asked = None;
        }
        if asked.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
            asked = Some(Instant::now());
            for (s, b) in &socks {
                let _ = s.send_to(&ask, (*b, port()));
                if *b != Ipv4Addr::BROADCAST {
                    let _ = s.send_to(&ask, (Ipv4Addr::BROADCAST, port()));
                }
            }
        }
        let mut changed = false;
        let mut b = [0u8; 256];
        for (s, _) in &socks {
            while let Ok((n, SocketAddr::V4(from))) = s.recv_from(&mut b) {
                let Some(p) = read_answer(&b[..n], &nonce, *from.ip()) else {
                    continue;
                };
                if p.id == own {
                    continue;
                }
                let Ok(mut f) = found.lock() else { return };
                if let Some(old) = f.iter_mut().find(|(o, _)| o.id == p.id) {
                    // Reachable in two ways: stay with the first.
                    if old.0.addr == p.addr {
                        changed |= old.0 != p;
                        *old = (p, Instant::now());
                    }
                } else if f.len() < 50 {
                    f.push((p, Instant::now()));
                    changed = true;
                }
            }
        }
        if let Ok(mut f) = found.lock() {
            let n = f.len();
            f.retain(|(_, t)| t.elapsed() < Duration::from_secs(7));
            changed |= f.len() != n;
        }
        if changed {
            wake();
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let id = "0123456789abcdef0123456789abcdef";
        let n = [1u8; 8];
        let from = Ipv4Addr::new(192, 168, 1, 7);
        let m = answer(&n, 5000, id, "Büro\nPC");
        let p = read_answer(&m, &n, from).unwrap();
        assert_eq!((p.name.as_str(), p.addr.port()), ("BüroPC", 5000));
        assert!(read_answer(&m, &[2; 8], from).is_none(), "not our question");
        for i in 0..m.len().min(50) {
            let _ = read_answer(&m[..i], &n, from);
        }
        assert!(read_answer(&answer(&n, 1, &"é".repeat(16), ""), &n, from).is_none());
    }

    #[test]
    fn local_only() {
        let l = |s: &str| is_local(s.parse().unwrap());
        assert!(l("192.168.0.4") && l("10.1.2.3") && l("172.16.0.1") && l("169.254.3.3"));
        assert!(!l("8.8.8.8") && !l("172.32.0.1") && !l("::1") && !l("2001:db8::1"));
    }

    #[test]
    fn responds() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = s.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let id = "ab".repeat(16);
        let t = std::thread::spawn(move || respond(&s, 77, &id, "Me", &st));
        let me = UdpSocket::bind("127.0.0.1:0").unwrap();
        me.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        me.send_to(b"hello?", to).unwrap();
        me.send_to(b"SWIFTNB1?12345678", to).unwrap();
        let mut b = [0u8; 200];
        let n = me.recv(&mut b).unwrap();
        let p = read_answer(&b[..n], b"12345678", Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!((p.addr.port(), p.name.as_str()), (77, "Me"));
        stop.store(true, Relaxed);
        me.send_to(b"", to).unwrap();
        t.join().unwrap();
    }
}
