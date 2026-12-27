//! The two pieces of cryptography that sending needs, from the system
//! (Windows' CNG) or from `ring` elsewhere (already in Swift for torrents):
//! an ECDH key exchange on P-256 and AES-256-GCM. Hashing and key
//! derivation are BLAKE3. Nothing here is home-made; what is ours is the
//! order in which `wire` uses it.

pub type PublicKey = [u8; 65];
pub const TAG: usize = 16;

/// Fresh random bytes from the system.
pub fn random<const N: usize>() -> Option<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).ok()?;
    Some(b)
}

/// Nonces count up; each direction has its own key.
fn nonce(n: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[4..].copy_from_slice(&n.to_be_bytes());
    b
}

/// Equal? Without telling by the time it takes.
pub fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    blake3::Hash::from(*a) == blake3::Hash::from(*b)
}

#[cfg(not(windows))]
mod sys {
    use super::PublicKey;
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};

    pub struct Secret(EphemeralPrivateKey);

    impl Secret {
        pub fn new() -> Option<(Self, PublicKey)> {
            let rng = ring::rand::SystemRandom::new();
            let k = EphemeralPrivateKey::generate(&ECDH_P256, &rng).ok()?;
            let p = k.compute_public_key().ok()?;
            Some((Self(k), p.as_ref().try_into().ok()?))
        }
        /// `None` when the other key isn't a point on the curve.
        pub fn agree(self, peer: &PublicKey) -> Option<[u8; 32]> {
            let peer = UnparsedPublicKey::new(&ECDH_P256, peer);
            agree_ephemeral(self.0, &peer, |s| s.try_into().ok()).ok()?
        }
    }

    pub struct Key(LessSafeKey);

    impl Key {
        pub fn new(k: &[u8; 32]) -> Option<Self> {
            Some(Self(LessSafeKey::new(
                UnboundKey::new(&AES_256_GCM, k).ok()?,
            )))
        }
        pub fn seal(&self, n: [u8; 12], data: &mut Vec<u8>) -> Option<()> {
            self.0
                .seal_in_place_append_tag(Nonce::assume_unique_for_key(n), Aad::empty(), data)
                .ok()
        }
        pub fn open(&self, n: [u8; 12], data: &mut Vec<u8>) -> Option<()> {
            let len = self
                .0
                .open_in_place(Nonce::assume_unique_for_key(n), Aad::empty(), data)
                .ok()?
                .len();
            data.truncate(len);
            Some(())
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::{PublicKey, TAG};
    use windows::Win32::Security::Cryptography::*;

    struct KeyHandle(BCRYPT_KEY_HANDLE);
    // SAFETY: CNG key handles may be used from any thread.
    unsafe impl Send for KeyHandle {}

    impl Drop for KeyHandle {
        fn drop(&mut self) {
            // SAFETY: our own handle, destroyed once.
            unsafe {
                let _ = BCryptDestroyKey(self.0);
            }
        }
    }

    pub struct Secret(KeyHandle);

    /// `BCRYPT_ECCKEY_BLOB`: magic, length of a coordinate, X, Y.
    const HEAD: usize = 8;

    impl Secret {
        pub fn new() -> Option<(Self, PublicKey)> {
            let mut k = BCRYPT_KEY_HANDLE::default();
            let mut blob = [0u8; HEAD + 64];
            let mut n = 0u32;
            // SAFETY: outputs are valid for the calls; the handle is owned
            // by `KeyHandle` as soon as it exists.
            unsafe {
                BCryptGenerateKeyPair(BCRYPT_ECDH_P256_ALG_HANDLE, &mut k, 256, 0)
                    .ok()
                    .ok()?;
                let k = KeyHandle(k);
                BCryptFinalizeKeyPair(k.0, 0).ok().ok()?;
                BCryptExportKey(k.0, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut n, 0)
                    .ok()
                    .ok()?;
                if n as usize != blob.len() {
                    return None;
                }
                let mut p = [4u8; 65];
                p[1..].copy_from_slice(&blob[HEAD..]);
                Some((Self(k), p))
            }
        }

        /// `None` when the other key isn't a point on the curve (Windows
        /// checks that when it takes the key in).
        pub fn agree(self, peer: &PublicKey) -> Option<[u8; 32]> {
            if peer[0] != 4 {
                return None;
            }
            let mut blob = [0u8; HEAD + 64];
            blob[..4].copy_from_slice(&BCRYPT_ECDH_PUBLIC_P256_MAGIC.to_le_bytes());
            blob[4..8].copy_from_slice(&32u32.to_le_bytes());
            blob[HEAD..].copy_from_slice(&peer[1..]);
            let mut k = BCRYPT_KEY_HANDLE::default();
            let mut s = BCRYPT_SECRET_HANDLE::default();
            let mut out = [0u8; 32];
            let mut n = 0u32;
            // SAFETY: inputs and outputs are valid for the calls; both
            // handles are destroyed below.
            unsafe {
                BCryptImportKeyPair(
                    BCRYPT_ECDH_P256_ALG_HANDLE,
                    None,
                    BCRYPT_ECCPUBLIC_BLOB,
                    &mut k,
                    &blob,
                    0,
                )
                .ok()
                .ok()?;
                let k = KeyHandle(k);
                BCryptSecretAgreement(self.0.0, k.0, &mut s, 0).ok().ok()?;
                let r = BCryptDeriveKey(s, BCRYPT_KDF_RAW_SECRET, None, Some(&mut out), &mut n, 0);
                let _ = BCryptDestroySecret(s);
                r.ok().ok()?;
            }
            if n != 32 {
                return None;
            }
            // Windows gives the number back to front.
            out.reverse();
            Some(out)
        }
    }

    pub struct Key(KeyHandle);

    fn info(n: &mut [u8; 12], tag: &mut [u8; TAG]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
            cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
            dwInfoVersion: 1,
            pbNonce: n.as_mut_ptr(),
            cbNonce: 12,
            pbTag: tag.as_mut_ptr(),
            cbTag: TAG as u32,
            ..Default::default()
        }
    }

    impl Key {
        pub fn new(key: &[u8; 32]) -> Option<Self> {
            let mut k = BCRYPT_KEY_HANDLE::default();
            // SAFETY: the output is valid for the call.
            unsafe {
                BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut k, None, key, 0)
                    .ok()
                    .ok()?;
            }
            Some(Self(KeyHandle(k)))
        }

        pub fn seal(&self, mut n: [u8; 12], data: &mut Vec<u8>) -> Option<()> {
            let mut tag = [0u8; TAG];
            let i = info(&mut n, &mut tag);
            let mut out = vec![0u8; data.len()];
            let mut done = 0u32;
            // SAFETY: `i` and what it points to outlive the call, `out` is
            // as long as the input.
            unsafe {
                BCryptEncrypt(
                    self.0.0,
                    Some(data),
                    Some((&raw const i).cast()),
                    None,
                    Some(&mut out),
                    &mut done,
                    BCRYPT_FLAGS(0),
                )
                .ok()
                .ok()?;
            }
            if done as usize != data.len() {
                return None;
            }
            out.extend_from_slice(&tag);
            *data = out;
            Some(())
        }

        pub fn open(&self, mut n: [u8; 12], data: &mut Vec<u8>) -> Option<()> {
            let len = data.len().checked_sub(TAG)?;
            let mut tag: [u8; TAG] = data[len..].try_into().ok()?;
            let i = info(&mut n, &mut tag);
            let mut out = vec![0u8; len];
            let mut done = 0u32;
            // SAFETY: as above.
            unsafe {
                BCryptDecrypt(
                    self.0.0,
                    Some(&data[..len]),
                    Some((&raw const i).cast()),
                    None,
                    Some(&mut out),
                    &mut done,
                    BCRYPT_FLAGS(0),
                )
                .ok()
                .ok()?;
            }
            if done as usize != len {
                return None;
            }
            *data = out;
            Some(())
        }
    }
}

pub use sys::Secret;

/// One direction of a connection: a key and the number of the next message.
pub struct Cipher {
    key: sys::Key,
    n: u64,
}

impl Cipher {
    pub fn new(key: &[u8; 32]) -> Option<Self> {
        Some(Self {
            key: sys::Key::new(key)?,
            n: 0,
        })
    }

    fn next(&mut self) -> Option<[u8; 12]> {
        let n = self.n;
        self.n = n.checked_add(1)?;
        Some(nonce(n))
    }

    /// Encrypts in place and adds the tag.
    pub fn seal(&mut self, data: &mut Vec<u8>) -> Option<()> {
        let n = self.next()?;
        self.key.seal(n, data)
    }

    /// `None`: changed on the way, repeated, left out or out of order.
    pub fn open(&mut self, data: &mut Vec<u8>) -> Option<()> {
        let n = self.next()?;
        self.key.open(n, data)
    }
}

/// Secrets kept on disk: on Windows only this user account can read them
/// (DPAPI); elsewhere the file's permissions do that.
#[cfg(windows)]
pub fn protect(data: &[u8], undo: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let i = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut o = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `i` points to `data`, which outlives the calls and is only
    // read; Windows allocates the output, which is copied and freed once.
    unsafe {
        let f = CRYPTPROTECT_UI_FORBIDDEN;
        if undo {
            CryptUnprotectData(&i, None, None, None, None, f, &mut o).ok()?;
        } else {
            CryptProtectData(&i, None, None, None, None, f, &mut o).ok()?;
        }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(o.pbData.cast())));
        Some(v)
    }
}

#[cfg(not(windows))]
pub fn protect(data: &[u8], _undo: bool) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn hex<const N: usize>(s: &str) -> [u8; N] {
        let mut b = [0u8; N];
        for (i, o) in b.iter_mut().enumerate() {
            *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        b
    }

    #[test]
    fn both_ends_agree() {
        for _ in 0..20 {
            let (a, pa) = Secret::new().unwrap();
            let (b, pb) = Secret::new().unwrap();
            let s = a.agree(&pb).unwrap();
            assert_eq!(s, b.agree(&pa).unwrap());
            assert_ne!(s, [0; 32]);
        }
    }

    #[test]
    fn bad_points_are_refused() {
        let (_, good) = Secret::new().unwrap();
        let mut off = good;
        off[64] ^= 1;
        let mut compressed = good;
        compressed[0] = 2;
        for bad in [off, compressed, [0; 65], [4; 65], {
            let mut zero = [0u8; 65];
            zero[0] = 4;
            zero
        }] {
            let (a, _) = Secret::new().unwrap();
            assert!(a.agree(&bad).is_none());
        }
    }

    /// Test case 16's sibling without extra data (McGrew & Viega, case 15):
    /// Windows and Linux have to speak the same AES-256-GCM.
    #[test]
    fn known_answer() {
        let key = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308");
        let k = sys::Key::new(&key).unwrap();
        let mut d = hex::<64>(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
             1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
        )
        .to_vec();
        let n = hex("cafebabefacedbaddecaf888");
        k.seal(n, &mut d).unwrap();
        assert_eq!(d[..8], hex::<8>("522dc1f099567d07"));
        assert_eq!(d[64..], hex::<16>("b094dac5d93471bdec1a502270e3cc6c"));
        k.open(n, &mut d).unwrap();
        assert_eq!(d[..4], hex::<4>("d9313225"));
    }

    #[test]
    fn changed_repeated_or_reordered_messages_fail() {
        let key = random().unwrap();
        let two = || (Cipher::new(&key).unwrap(), Cipher::new(&key).unwrap());
        let (mut s, mut r) = two();
        let mut a = b"one".to_vec();
        let mut b = b"two".to_vec();
        s.seal(&mut a).unwrap();
        s.seal(&mut b).unwrap();
        assert!(r.open(&mut b.clone()).is_none(), "order");
        let (_, mut r) = two();
        let mut ok = a.clone();
        r.open(&mut ok).unwrap();
        assert_eq!(ok, b"one");
        assert!(r.open(&mut a.clone()).is_none(), "again");
        for i in 0..a.len() {
            let (_, mut r) = two();
            let mut bad = a.clone();
            bad[i] ^= 0x40;
            assert!(r.open(&mut bad).is_none());
        }
        let (_, mut r) = two();
        assert!(r.open(&mut vec![1, 2, 3]).is_none(), "shorter than a tag");
        let (mut s, mut r) = two();
        let mut empty = Vec::new();
        s.seal(&mut empty).unwrap();
        r.open(&mut empty).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn secrets_come_back() {
        let p = protect(b"secret", false).unwrap();
        assert_eq!(protect(&p, true).unwrap(), b"secret");
        #[cfg(windows)]
        assert!(!p.windows(6).any(|w| w == b"secret"));
    }
}
