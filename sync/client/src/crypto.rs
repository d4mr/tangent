//! Section 3: keys and encryption.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::wire::{Blob, Bytes};

pub type Secret = Zeroizing<[u8; 32]>;

/// What was sealed doesn't open: a wrong key, a changed byte, or another item's contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoesNotOpen;

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system has no random numbers");
    bytes
}

fn hkdf(key: &[u8], salt: &[u8], label: &str) -> Secret {
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(salt), key)
        .expand(label.as_bytes(), out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}

pub fn seal(key: &[u8; 32], context: &[u8], text: &[u8]) -> Vec<u8> {
    seal_with(key, random(), context, text)
}

/// Only known-value tests choose a nonce. Using one twice with the same key breaks the encryption.
pub(crate) fn seal_with(key: &[u8; 32], nonce: [u8; 12], context: &[u8], text: &[u8]) -> Vec<u8> {
    let body = Aes256Gcm::new(key.into())
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: text, aad: context })
        .expect("records are far below the AES-GCM size limit");
    [&nonce[..], &body].concat()
}

pub fn open(key: &[u8; 32], context: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, DoesNotOpen> {
    let (nonce, body) = sealed.split_at_checked(12).ok_or(DoesNotOpen)?;
    Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), Payload { msg: body, aad: context })
        .map(Zeroizing::new)
        .map_err(|_| DoesNotOpen)
}

/// The account's master key and its number.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop, PartialEq)]
pub struct Master {
    pub number: u32,
    key: Bytes<32>,
}

impl Master {
    pub fn new(number: u32) -> Self {
        Self::from_bytes(number, random())
    }

    pub fn from_bytes(number: u32, key: [u8; 32]) -> Self {
        Self { number, key: Bytes(key) }
    }

    pub fn ids(&self) -> Secret {
        hkdf(&self.key.0, b"", "tangent-sync/1/ids")
    }

    pub fn record(&self, id: &[u8; 16]) -> Secret {
        hkdf(&self.key.0, id, "tangent-sync/1/record")
    }

    /// Shows the server that this device has the master key.
    pub fn proof(&self) -> Bytes<32> {
        Bytes(*hkdf(&self.key.0, b"", "tangent-sync/1/key-proof"))
    }

    /// Seals [`Local`]. It never leaves the device.
    fn local(&self) -> Secret {
        hkdf(&self.key.0, b"", "tangent-sync/1/local")
    }

    pub(crate) fn old_keys(&self) -> Secret {
        hkdf(&self.key.0, b"", "tangent-sync/1/old-keys")
    }

    /// An earlier master key, kept under this one so that backups stay readable (5.6).
    pub fn keep_old(&self, account: &[u8; 16], old: &Master) -> Blob {
        Blob(seal(&self.old_keys(), &old_key_context(account, old.number), &old.key.0))
    }

    pub fn open_old(&self, account: &[u8; 16], number: u32, sealed: &[u8]) -> Result<Master, DoesNotOpen> {
        master(number, open(&self.old_keys(), &old_key_context(account, number), sealed)?)
    }
}

impl std::fmt::Debug for Master {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Master({})", self.number)
    }
}

fn master(number: u32, key: Zeroizing<Vec<u8>>) -> Result<Master, DoesNotOpen> {
    Ok(Master::from_bytes(number, key.as_slice().try_into().map_err(|_| DoesNotOpen)?))
}

pub(crate) fn old_key_context(account: &[u8; 16], number: u32) -> Vec<u8> {
    [b"tangent-sync/1/old-key", &account[..], &number.to_be_bytes()].concat()
}

/// This device's own key, for digests that only mean something here. Item IDs depend on the master key, so they change when that's replaced. This
/// one stays, and is sealed under whichever master key is the current one.
pub(crate) struct Local(Secret);

impl Local {
    pub fn new() -> Self {
        Self(Zeroizing::new(random()))
    }

    pub fn seal(&self, account: &[u8; 16], master: &Master) -> Vec<u8> {
        seal(&master.local(), account, &self.0[..])
    }

    pub fn open(account: &[u8; 16], master: &Master, sealed: &[u8]) -> Result<Self, DoesNotOpen> {
        let key = open(&master.local(), account, sealed)?;
        Ok(Self(Zeroizing::new(key.as_slice().try_into().map_err(|_| DoesNotOpen)?)))
    }

    pub fn cookie_key(&self) -> Secret {
        hkdf(&self.0[..], b"", "tangent-sync/1/local-cookie-events")
    }

    pub fn digest(&self, parts: &[&str]) -> [u8; 16] {
        digest(&self.0, parts)
    }
}

/// Of some texts. Where one ends and the next begins counts too.
pub(crate) fn digest(key: &[u8; 32], parts: &[&str]) -> [u8; 16] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key");
    for part in parts {
        mac.update(&(part.len() as u32).to_be_bytes());
        mac.update(part.as_bytes());
    }
    mac.finalize().into_bytes()[..16].try_into().expect("SHA-256 has 32 bytes")
}

/// How a password is stretched. The server stores it and the client checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stretch {
    pub salt: Bytes<16>,
    pub memory: u32,
    pub passes: u32,
    pub lanes: u32,
}

const MEMORY: u32 = 65_536;
const PASSES: u32 = 3;
const LANES: u32 = 4;

impl Stretch {
    pub fn new() -> Self {
        Self { salt: Bytes(random()), memory: MEMORY, passes: PASSES, lanes: LANES }
    }

    /// A hostile server could ask for cheap settings, to guess the password more easily.
    fn acceptable(&self) -> bool {
        (self.memory, self.passes, self.lanes) == (MEMORY, PASSES, LANES)
    }
}

impl Default for Stretch {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeakSettings;

/// One way into the account: a password or a recovery key, split into the half the server sees and
/// the half it never does.
#[derive(Clone)]
pub struct Way {
    pub login: Bytes<32>,
    lock: Secret,
    context: Vec<u8>,
}

impl Way {
    pub fn password(password: &str, stretch: &Stretch) -> Result<Way, WeakSettings> {
        if !stretch.acceptable() {
            return Err(WeakSettings);
        }
        let text: Zeroizing<String> = Zeroizing::new(password.nfc().collect());
        let params = Params::new(stretch.memory, stretch.passes, stretch.lanes, Some(32)).map_err(|_| WeakSettings)?;
        let mut stretched = Zeroizing::new([0; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(text.as_bytes(), &stretch.salt.0, stretched.as_mut())
            .map_err(|_| WeakSettings)?;
        let mut settings = stretch.salt.0.to_vec();
        for n in [stretch.memory, stretch.passes, stretch.lanes] {
            settings.extend(n.to_be_bytes());
        }
        Ok(Way {
            login: Bytes(*hkdf(stretched.as_ref(), b"", "tangent-sync/1/password/login")),
            lock: hkdf(stretched.as_ref(), b"", "tangent-sync/1/password/lock"),
            context: settings,
        })
    }

    pub fn recovery(key: &RecoveryKey) -> Way {
        Way {
            login: Bytes(*hkdf(&key.0, b"", "tangent-sync/1/recovery/login")),
            lock: hkdf(&key.0, b"", "tangent-sync/1/recovery/lock"),
            context: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn lock_key(&self) -> &[u8; 32] {
        &self.lock
    }

    pub(crate) fn context(&self, account: &[u8; 16], number: u32) -> Vec<u8> {
        // Only a password has stretching settings, so this also tells the two kinds apart.
        let name: &[u8] = if self.context.is_empty() { b"tangent-sync/1/lock/recovery" } else { b"tangent-sync/1/lock/password" };
        [name, &account[..], &number.to_be_bytes(), &self.context].concat()
    }

    pub fn lock(&self, account: &[u8; 16], master: &Master) -> Blob {
        Blob(seal(&self.lock, &self.context(account, master.number), &master.key.0))
    }

    pub fn open(&self, account: &[u8; 16], number: u32, lock: &[u8]) -> Result<Master, DoesNotOpen> {
        master(number, open(&self.lock, &self.context(account, number), lock)?)
    }
}

/// 160 random bits that the person writes down (3.3).
#[derive(Clone, PartialEq, Zeroize, ZeroizeOnDrop)]
pub struct RecoveryKey([u8; 20]);

const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl RecoveryKey {
    pub fn new() -> Self {
        Self(random())
    }

    pub fn from_bytes(bytes: [u8; 20]) -> Self {
        Self(bytes)
    }

    pub fn text(&self) -> Zeroizing<String> {
        // 20 bytes are 32 letters. Three more bytes hold the 4 check letters, of which 20 bits count.
        let mut bytes = Zeroizing::new(self.0.to_vec());
        bytes.extend(&Sha256::digest(self.0)[..3]);
        let mut out = Zeroizing::new(String::with_capacity(44));
        for i in 0..36 {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            let bit = i * 5;
            let pair = u16::from_be_bytes([bytes[bit / 8], *bytes.get(bit / 8 + 1).unwrap_or(&0)]);
            out.push(LETTERS[(pair >> (11 - bit % 8)) as usize & 31] as char);
        }
        out
    }

    /// `None` if it was typed wrong.
    pub fn read(text: &str) -> Option<Self> {
        let mut bits = Zeroizing::new(Vec::with_capacity(180));
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let value = LETTERS.iter().position(|l| *l as char == c)?;
            bits.extend((0..5).rev().map(|b| (value >> b) as u8 & 1));
        }
        if bits.len() != 180 {
            return None;
        }
        let mut key = [0; 20];
        for (i, bit) in bits[..160].iter().enumerate() {
            key[i / 8] |= bit << (7 - i % 8);
        }
        let key = Self(key);
        let typed: String = text.chars().filter(|c| c.is_alphanumeric()).skip(32).collect();
        let check: String = key.text().chars().filter(|c| *c != '-').skip(32).collect();
        let same = typed.to_ascii_uppercase().replace('O', "0").replace(['I', 'L'], "1") == check;
        same.then_some(key)
    }
}

impl Default for RecoveryKey {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_key_survives_being_written_down() {
        for _ in 0..500 {
            let key = RecoveryKey::new();
            let text = key.text();
            assert_eq!(text.len(), 44);
            assert!(RecoveryKey::read(&text) == Some(key.clone()));
            let sloppy = text.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
            assert!(RecoveryKey::read(&sloppy) == Some(key));
        }
    }

    #[test]
    fn a_typing_mistake_is_noticed() {
        let text = RecoveryKey::from_bytes([7; 20]).text();
        let mut missed = 0;
        for i in (0..44).filter(|i| i % 5 != 4) {
            for letter in LETTERS {
                let mut wrong = text.as_bytes().to_vec();
                if wrong[i] != *letter {
                    wrong[i] = *letter;
                    missed += RecoveryKey::read(std::str::from_utf8(&wrong).unwrap()).is_some() as u32;
                }
            }
        }
        assert_eq!(missed, 0);
        assert!(RecoveryKey::read("").is_none() && RecoveryKey::read(&text[..40]).is_none());
    }

    #[test]
    fn a_lock_opens_only_for_its_own_account_number_and_secret() {
        let (account, master) = ([1; 16], Master::new(3));
        let stretch = Stretch::new();
        let way = Way::password("correct horse battery staple", &stretch).unwrap();
        let lock = way.lock(&account, &master).0;
        assert!(way.open(&account, 3, &lock) == Ok(master.clone()));
        assert!(way.open(&[2; 16], 3, &lock).is_err());
        assert!(way.open(&account, 4, &lock).is_err());
        assert!(Way::password("correct horse battery stapl", &stretch).unwrap().open(&account, 3, &lock).is_err());
        assert!(Way::recovery(&RecoveryKey::new()).open(&account, 3, &lock).is_err());
        for i in 0..lock.len() {
            let mut changed = lock.clone();
            changed[i] ^= 1;
            assert!(way.open(&account, 3, &changed).is_err());
        }
    }

    #[test]
    fn the_same_password_typed_on_two_systems_is_one_password() {
        let stretch = Stretch::new();
        let mac = Way::password("cafe\u{301} with fifteen letters", &stretch).unwrap();
        let android = Way::password("caf\u{e9} with fifteen letters", &stretch).unwrap();
        assert_eq!(mac.login, android.login);
    }

    #[test]
    fn cheap_settings_are_refused() {
        let good = Stretch::new();
        for bad in [
            Stretch { memory: 65_535, ..good },
            Stretch { memory: 65_537, ..good },
            Stretch { passes: 2, ..good },
            Stretch { passes: 4, ..good },
            Stretch { lanes: 1, ..good },
        ] {
            assert!(Way::password("correct horse battery staple", &bad).is_err());
        }
    }

    #[test]
    fn old_keys_stay_readable() {
        let (account, old, new) = ([5; 16], Master::new(1), Master::new(2));
        let kept = new.keep_old(&account, &old).0;
        assert!(new.open_old(&account, 1, &kept) == Ok(old.clone()));
        assert!(new.open_old(&account, 2, &kept).is_err());
        assert!(old.open_old(&account, 1, &kept).is_err());
    }
}
