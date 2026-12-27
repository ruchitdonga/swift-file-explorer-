//! The encrypted connection between two PCs.
//!
//! 1. The sender commits to its key: `MAGIC`, hash(its public key, 32
//!    random bytes).
//! 2. The receiver sends its public key and 32 random bytes.
//! 3. The sender shows what it committed to.
//!
//! Both derive the keys from the shared secret and from everything that was
//! said. Six digits derived in the same way are shown on both screens:
//! somebody in the middle has two different connections, and so two
//! different codes; because of the commitment they can't try keys until the
//! codes match, and have one chance in a million. PCs that remember each
//! other prove it with a secret from an earlier, checked connection instead.
//!
//! After that: messages of a 4-byte length and AES-256-GCM data, numbered,
//! with a key for each direction. The first byte of the content is its kind.

use super::crypto::{Cipher, PublicKey, Secret, TAG, random, same};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"SWIFTNB1";
/// Longest message content.
pub const MAX: usize = 512 * 1024;

pub type Result<T> = std::result::Result<T, String>;

const LOST: &str = "The other device stopped, or the connection was lost";
const WRONG: &str = "The other device sent something unexpected";

/// Reads exactly `buf`, giving up at `until` (a slow drip of bytes counts
/// as nothing).
pub fn read_full(s: &mut TcpStream, buf: &mut [u8], until: Instant) -> Result<()> {
    let mut at = 0;
    while at < buf.len() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("The other device doesn't answer".into());
        }
        s.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .map_err(|_| LOST)?;
        match s.read(&mut buf[at..]) {
            Ok(0) => return Err(LOST.into()),
            Ok(n) => at += n,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(LOST.into()),
        }
    }
    Ok(())
}

pub struct Tx {
    s: TcpStream,
    c: Cipher,
}

pub struct Rx {
    s: TcpStream,
    c: Cipher,
}

impl Tx {
    pub fn send(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        if body.len() >= MAX {
            return Err("Too much for one message".into());
        }
        let mut m = Vec::with_capacity(body.len() + 1 + TAG);
        m.push(kind);
        m.extend_from_slice(body);
        self.c.seal(&mut m).ok_or("Encryption failed")?;
        let mut out = Vec::with_capacity(m.len() + 4);
        out.extend_from_slice(&(m.len() as u32).to_le_bytes());
        out.append(&mut m);
        self.s.write_all(&out).map_err(|_| LOST.to_string())
    }

    /// Ends both directions, so that a waiting reader wakes up.
    pub fn close(&self) {
        let _ = self.s.shutdown(std::net::Shutdown::Both);
    }
}

impl Rx {
    /// Has the other end hung up? (Data that waits doesn't count.)
    pub fn gone(&self) -> bool {
        let _ = self.s.set_read_timeout(Some(Duration::from_millis(1)));
        match self.s.peek(&mut [0]) {
            Ok(n) => n == 0,
            Err(e) => !matches!(
                e.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ),
        }
    }

    /// Ends both directions, so that a waiting writer wakes up.
    pub fn close(&self) {
        let _ = self.s.shutdown(std::net::Shutdown::Both);
    }

    /// The next message: its kind and content.
    pub fn next(&mut self, wait: Duration) -> Result<(u8, Vec<u8>)> {
        let until = Instant::now() + wait;
        let mut len = [0u8; 4];
        read_full(&mut self.s, &mut len, until)?;
        let len = u32::from_le_bytes(len) as usize;
        if !(TAG + 1..=MAX + TAG).contains(&len) {
            return Err(WRONG.into());
        }
        let mut m = vec![0u8; len];
        read_full(&mut self.s, &mut m, until)?;
        self.c
            .open(&mut m)
            .ok_or("The data was changed on the way: stopped")?;
        let kind = m.first().copied().ok_or(WRONG)?;
        m.remove(0);
        Ok((kind, m))
    }
}

pub struct Session {
    pub tx: Tx,
    pub rx: Rx,
    /// Shown on both screens.
    pub code: String,
    /// Names this very connection; both ends have the same.
    bind: [u8; 32],
    /// For `remember`: both ends have the same, nobody else.
    pair: [u8; 32],
    sender: bool,
}

/// All parts have fixed lengths, so no two inputs look the same.
fn commitment(key: &PublicKey, nonce: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_derive_key("swift nearby 1 commitment");
    h.update(key).update(nonce);
    *h.finalize().as_bytes()
}

impl Session {
    /// The key exchange. `sender` is the end that opened the connection.
    pub fn new(mut s: TcpStream, sender: bool) -> Result<Self> {
        let until = Instant::now() + Duration::from_secs(10);
        let _ = s.set_nodelay(true);
        s.set_write_timeout(Some(Duration::from_secs(30)))
            .map_err(|_| LOST)?;
        const NO: &str = "Encryption isn't available";
        let (secret, own) = Secret::new().ok_or(NO)?;
        let nonce: [u8; 32] = random().ok_or(NO)?;
        let mut said = blake3::Hasher::new_derive_key("swift nearby 1 transcript");
        let write = |s: &mut TcpStream, b: &[u8]| s.write_all(b).map_err(|_| LOST.to_string());
        let mut hello = [0u8; 97];
        hello[..65].copy_from_slice(&own);
        hello[65..].copy_from_slice(&nonce);
        let mut theirs = [0u8; 97];
        let mut first = [0u8; 40];
        if sender {
            first[..8].copy_from_slice(MAGIC);
            first[8..].copy_from_slice(&commitment(&own, &nonce));
            write(&mut s, &first)?;
            read_full(&mut s, &mut theirs, until)?;
            write(&mut s, &hello)?;
            said.update(&first).update(&theirs).update(&hello);
        } else {
            read_full(&mut s, &mut first, until)?;
            if first[..8] != *MAGIC {
                return Err("The other side isn't Swift, or a newer version".into());
            }
            write(&mut s, &hello)?;
            read_full(&mut s, &mut theirs, until)?;
            said.update(&first).update(&hello).update(&theirs);
        }
        let split = |b: &[u8; 97]| -> Option<(PublicKey, [u8; 32])> {
            Some((b[..65].try_into().ok()?, b[65..].try_into().ok()?))
        };
        let (peer, peer_nonce) = split(&theirs).ok_or(WRONG)?;
        if !sender {
            let promised: [u8; 32] = first[8..].try_into().map_err(|_| WRONG)?;
            if !same(&promised, &commitment(&peer, &peer_nonce)) {
                return Err("The other device changed its key: stopped".into());
            }
        }
        let shared = secret
            .agree(&peer)
            .ok_or("The other device sent a bad key: stopped")?;
        let derive = |what: &str| -> [u8; 32] {
            let mut h = blake3::Hasher::new_derive_key(what);
            h.update(&shared).update(said.finalize().as_bytes());
            *h.finalize().as_bytes()
        };
        let there = Cipher::new(&derive("swift nearby 1 key sender to receiver")).ok_or(NO)?;
        let back = Cipher::new(&derive("swift nearby 1 key receiver to sender")).ok_or(NO)?;
        let (tx, rx) = if sender { (there, back) } else { (back, there) };
        let c = derive("swift nearby 1 code");
        let n = c[..8].iter().fold(0u64, |n, b| n << 8 | u64::from(*b)) % 1_000_000;
        let s2 = s.try_clone().map_err(|_| LOST)?;
        Ok(Self {
            tx: Tx { s, c: tx },
            rx: Rx { s: s2, c: rx },
            code: format!("{:03} {:03}", n / 1000, n % 1000),
            bind: derive("swift nearby 1 binding"),
            pair: derive("swift nearby 1 pair"),
            sender,
        })
    }

    /// The secret both ends keep when they remember each other.
    pub fn pair_secret(&self) -> [u8; 32] {
        self.pair
    }

    fn proof_by(&self, secret: &[u8; 32], sender: bool) -> [u8; 32] {
        let mut h = blake3::Hasher::new_keyed(secret);
        h.update(b"swift nearby 1 proof")
            .update(&[u8::from(sender)])
            .update(&self.bind);
        *h.finalize().as_bytes()
    }

    /// Shows that we know `secret`, for this connection only.
    pub fn proof(&self, secret: &[u8; 32]) -> [u8; 32] {
        self.proof_by(secret, self.sender)
    }

    /// Does the other end know it?
    pub fn proves(&self, secret: &[u8; 32], proof: &[u8]) -> bool {
        <[u8; 32]>::try_from(proof).is_ok_and(|p| same(&p, &self.proof_by(secret, !self.sender)))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::net::TcpListener;

    pub fn wires() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (a, l.accept().unwrap().0)
    }

    fn pair() -> (Session, Session) {
        let (a, b) = wires();
        let t = std::thread::spawn(move || Session::new(b, false).unwrap());
        (Session::new(a, true).unwrap(), t.join().unwrap())
    }

    const W: Duration = Duration::from_secs(5);

    #[test]
    fn talk() {
        let (mut a, mut b) = pair();
        assert_eq!(a.code, b.code);
        assert_eq!(a.code.len(), 7);
        a.tx.send(7, b"hello").unwrap();
        assert_eq!(b.rx.next(W).unwrap(), (7, b"hello".to_vec()));
        b.tx.send(8, &vec![5; MAX - 1]).unwrap();
        assert_eq!(a.rx.next(W).unwrap().1.len(), MAX - 1);
        assert!(a.tx.send(1, &vec![0; MAX]).is_err());
        assert_eq!(a.pair_secret(), b.pair_secret());
        let (c, _d) = pair();
        assert_ne!(a.pair_secret(), c.pair_secret());
        let k = [9; 32];
        assert!(b.proves(&k, &a.proof(&k)) && a.proves(&k, &b.proof(&k)));
        assert!(!b.proves(&[8; 32], &a.proof(&k)), "another secret");
        assert!(!b.proves(&k, &b.proof(&k)), "our own, sent back");
        assert!(!b.proves(&k, &c.proof(&k)), "from another connection");
        drop(a);
        assert!(b.rx.next(W).is_err());
    }

    /// Somebody who sits between the two and speaks to each: the codes
    /// differ, so the people see it.
    #[test]
    fn man_in_the_middle() {
        let (a, m1) = wires();
        let (m2, b) = wires();
        let ts = [
            std::thread::spawn(move || Session::new(m1, false).unwrap().code),
            std::thread::spawn(move || Session::new(m2, true).unwrap().code),
            std::thread::spawn(move || Session::new(b, false).unwrap().code),
        ];
        let a = Session::new(a, true).unwrap().code;
        let [m1, m2, b] = ts.map(|t| t.join().unwrap());
        assert_eq!((&a, &m2), (&m1, &b));
        assert_ne!(a, b);
    }

    /// The sender shows another key than it promised.
    #[test]
    fn broken_promise() {
        let (mut a, b) = wires();
        let t = std::thread::spawn(move || Session::new(b, false).err());
        let mut first = MAGIC.to_vec();
        first.extend([1; 32]);
        a.write_all(&first).unwrap();
        read_full(&mut a, &mut [0; 97], Instant::now() + W).unwrap();
        let (_, key) = Secret::new().unwrap();
        a.write_all(&key).unwrap();
        a.write_all(&[0; 32]).unwrap();
        assert!(t.join().unwrap().unwrap().contains("changed its key"));
    }

    /// Bytes changed on the way, and a length that makes no sense.
    #[test]
    fn tampering() {
        for flip in [0usize, 4, 9] {
            let (a, m1) = wires();
            let (mut m2, b) = wires();
            let mut from = m1.try_clone().unwrap();
            let (mut back, mut to) = (m2.try_clone().unwrap(), m1);
            std::thread::spawn(move || std::io::copy(&mut back, &mut to));
            std::thread::spawn(move || {
                // The handshake: a promise, then (after the answer) the key.
                for n in [40, 97] {
                    let mut b = vec![0u8; n];
                    from.read_exact(&mut b).unwrap();
                    m2.write_all(&b).unwrap();
                }
                let mut d = vec![0u8; 4 + 1 + 5 + TAG];
                from.read_exact(&mut d).unwrap();
                d[flip] ^= 0x80;
                m2.write_all(&d).unwrap();
                std::thread::sleep(Duration::from_millis(300));
            });
            let t = std::thread::spawn(move || {
                let mut s = Session::new(b, false).unwrap();
                s.rx.next(Duration::from_secs(1)).is_err()
            });
            let mut s = Session::new(a, true).unwrap();
            s.tx.send(1, b"hello").unwrap();
            assert!(t.join().unwrap());
        }
    }

    #[test]
    fn strangers() {
        let (mut a, b) = wires();
        let t = std::thread::spawn(move || Session::new(b, false).err());
        a.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nAccept: everything\r\n\r\n")
            .unwrap();
        assert!(t.join().unwrap().unwrap().contains("isn't Swift"));
        let (mut a, _b) = wires();
        let t = Instant::now();
        assert!(read_full(&mut a, &mut [0; 4], t + Duration::from_millis(200)).is_err());
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
