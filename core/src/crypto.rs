//! Protected rooms.
//!
//! A protected room has a random 128-bit secret that only its members hold;
//! it travels in the invitation link, never through the relay. From it come:
//!   - the room's name on the wire ("~" + 16 hex digits), so the relay does
//!     not learn the name the musicians see;
//!   - the gate, a value the relay compares to let someone in or not;
//!   - the media key: sound, chat and pictures are sealed with
//!     ChaCha20-Poly1305 between the musicians; the relay only copies them.
//!
//! Someone without the secret can knock: an X25519 exchange with the room's
//! creator, who sends the secret sealed for that one device once accepted.

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, Tag};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

pub const SECRET_LEN: usize = 16;
pub const PREFIX_LEN: usize = 6;
pub const TAG_LEN: usize = 16;
/// Bytes a sealed payload adds to its plain form.
pub const OVERHEAD: usize = PREFIX_LEN + TAG_LEN;

/// What a nonce is used for: the same counter never serves two purposes.
pub const D_AUDIO: u8 = 1;
pub const D_CHAT: u8 = 2;
pub const D_VIDEO: u8 = 3;
pub const D_ADMIT: u8 = 4;

/// First byte of a SIGNAL payload.
pub const SIG_KNOCK: u8 = 1;
pub const SIG_ADMIT: u8 = 2;
pub const SIG_DENY: u8 = 3;

pub fn random(buf: &mut [u8]) {
    if getrandom::getrandom(buf).is_err() {
        // No system generator: better a weak value than a crash; never seen in practice.
        use std::hash::{BuildHasher, Hasher};
        for chunk in buf.chunks_mut(8) {
            let h = std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes();
            chunk.copy_from_slice(&h[..chunk.len()]);
        }
    }
}

fn derive(secret: &[u8], label: &[u8], out: &mut [u8]) {
    Hkdf::<Sha256>::new(Some(b"tutti-v1"), secret).expand(label, out).expect("length");
}

/// Everything derived from a room's secret.
#[derive(Clone)]
pub struct RoomKey {
    pub secret: [u8; SECRET_LEN],
    /// The room's name for the relay.
    pub wire_room: String,
    pub gate: [u8; 8],
    media: [u8; 32],
}

impl RoomKey {
    pub fn new(secret: [u8; SECRET_LEN]) -> RoomKey {
        let (mut id, mut gate, mut media) = ([0u8; 8], [0u8; 8], [0u8; 32]);
        derive(&secret, b"room", &mut id);
        derive(&secret, b"gate", &mut gate);
        derive(&secret, b"media", &mut media);
        let wire_room = format!("~{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>());
        RoomKey { secret, wire_room, gate, media }
    }

    /// From the text form used in invitations (22 characters of URL-safe base64).
    pub fn parse(text: &str) -> Option<RoomKey> {
        let bytes = unbase64(text.trim())?;
        Some(RoomKey::new(bytes.try_into().ok()?))
    }

    pub fn text(&self) -> String {
        base64(&self.secret)
    }

    pub fn cipher(&self) -> Cipher {
        Cipher(ChaCha20Poly1305::new(Key::from_slice(&self.media)))
    }

    /// A sealer for one sent stream; each gets its own random prefix.
    pub fn sealer(&self) -> Sealer {
        let mut prefix = [0u8; PREFIX_LEN];
        random(&mut prefix);
        Sealer { cipher: self.cipher(), prefix }
    }
}

#[derive(Clone)]
pub struct Cipher(ChaCha20Poly1305);

fn nonce(prefix: &[u8], domain: u8, counter: u32) -> Nonce {
    let mut n = [0u8; 12];
    n[..PREFIX_LEN].copy_from_slice(prefix);
    n[PREFIX_LEN] = domain;
    n[8..].copy_from_slice(&counter.to_le_bytes());
    Nonce::from(n)
}

impl Cipher {
    /// `sealed` is prefix | ciphertext | tag. Appends the plain text to `out`.
    pub fn open(&self, domain: u8, counter: u32, sealed: &[u8], out: &mut Vec<u8>) -> bool {
        if sealed.len() < OVERHEAD {
            return false;
        }
        let (prefix, rest) = sealed.split_at(PREFIX_LEN);
        let (ct, tag) = rest.split_at(rest.len() - TAG_LEN);
        let at = out.len();
        out.extend_from_slice(ct);
        let ok = self.0.decrypt_in_place_detached(&nonce(prefix, domain, counter), &[], &mut out[at..], Tag::from_slice(tag)).is_ok();
        if !ok {
            out.truncate(at);
        }
        ok
    }
}

pub struct Sealer {
    cipher: Cipher,
    prefix: [u8; PREFIX_LEN],
}

impl Sealer {
    /// Appends prefix | ciphertext | tag to `out`. `(domain, counter)` must never repeat
    /// for this sealer with a different text.
    pub fn seal(&self, domain: u8, counter: u32, plain: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&self.prefix);
        let at = out.len();
        out.extend_from_slice(plain);
        match self.cipher.0.encrypt_in_place_detached(&nonce(&self.prefix, domain, counter), &[], &mut out[at..]) {
            Ok(tag) => out.extend_from_slice(&tag),
            Err(_) => out.truncate(at - PREFIX_LEN),
        }
    }
}

// ------------------------------------------------------------- admission

/// One side of the exchange that hands the room's secret to a newcomer.
pub struct Exchange {
    secret: StaticSecret,
    pub public: [u8; 32],
}

impl Default for Exchange {
    fn default() -> Self {
        Self::new()
    }
}

impl Exchange {
    pub fn new() -> Exchange {
        let mut bytes = [0u8; 32];
        random(&mut bytes);
        let secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&secret).to_bytes();
        Exchange { secret, public }
    }

    fn wrap_key(&self, other: &[u8; 32]) -> Sealer {
        let shared = self.secret.diffie_hellman(&PublicKey::from(*other));
        let mut key = [0u8; 32];
        derive(shared.as_bytes(), b"admit", &mut key);
        Sealer { cipher: Cipher(ChaCha20Poly1305::new(Key::from_slice(&key))), prefix: [0u8; PREFIX_LEN] }
    }
}

/// The four digits the newcomer reads out, so the creator knows who is knocking.
pub fn knock_code(knock_public: &[u8; 32]) -> String {
    let h = Sha256::digest(knock_public);
    format!("{:04}", u16::from_le_bytes([h[0], h[1]]) as u32 * 10_000 / 65_536)
}

/// The creator's answer to a knock: SIG_ADMIT | its public key | the sealed secret.
pub fn admit(room: &RoomKey, knock_public: &[u8; 32]) -> Vec<u8> {
    let mine = Exchange::new();
    let mut out = vec![SIG_ADMIT];
    out.extend_from_slice(&mine.public);
    mine.wrap_key(knock_public).seal(D_ADMIT, 0, &room.secret, &mut out);
    out
}

/// The newcomer reads the answer. `door` is the wire name it knocked at: a secret
/// that does not lead to that room is refused.
pub fn admitted(knock: &Exchange, answer: &[u8], door: &str) -> Option<RoomKey> {
    if answer.len() != 1 + 32 + OVERHEAD + SECRET_LEN || answer[0] != SIG_ADMIT {
        return None;
    }
    let host: [u8; 32] = answer[1..33].try_into().ok()?;
    let mut secret = Vec::new();
    if !knock.wrap_key(&host).cipher.open(D_ADMIT, 0, &answer[33..], &mut secret) {
        return None;
    }
    let room = RoomKey::new(secret.try_into().ok()?);
    (room.wire_room == door).then_some(room)
}

// ---------------------------------------------------------------- base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = B64.iter().position(|b| *b == c)? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_key_survives_its_text_form_and_names_its_room() {
        let room = RoomKey::new([7u8; 16]);
        let text = room.text();
        assert_eq!(text.len(), 22);
        let again = RoomKey::parse(&text).unwrap();
        assert_eq!(again.secret, room.secret);
        assert_eq!(again.wire_room, room.wire_room);
        assert!(room.wire_room.starts_with('~') && room.wire_room.len() == 17);
        assert_ne!(RoomKey::new([8u8; 16]).wire_room, room.wire_room);
        assert!(RoomKey::parse("trop-court").is_none());
    }

    #[test]
    fn sealed_data_opens_only_with_the_same_room_counter_and_purpose() {
        let room = RoomKey::new([1u8; 16]);
        let mut sealed = Vec::new();
        room.sealer().seal(D_AUDIO, 42, b"bonjour", &mut sealed);
        assert_eq!(sealed.len(), 7 + OVERHEAD);
        let mut out = Vec::new();
        assert!(room.cipher().open(D_AUDIO, 42, &sealed, &mut out));
        assert_eq!(out, b"bonjour");
        assert!(!room.cipher().open(D_AUDIO, 43, &sealed, &mut out));
        assert!(!room.cipher().open(D_CHAT, 42, &sealed, &mut out));
        assert!(!RoomKey::new([2u8; 16]).cipher().open(D_AUDIO, 42, &sealed, &mut out));
        sealed[8] ^= 1;
        assert!(!room.cipher().open(D_AUDIO, 42, &sealed, &mut out));
        assert_eq!(out, b"bonjour");
    }

    #[test]
    fn a_knock_gets_the_secret_and_nobody_else_can_read_the_answer() {
        let room = RoomKey::new([9u8; 16]);
        let knock = Exchange::new();
        let answer = admit(&room, &knock.public);
        let got = admitted(&knock, &answer, &room.wire_room).unwrap();
        assert_eq!(got.secret, room.secret);
        // Another device, or another door, gets nothing.
        assert!(admitted(&Exchange::new(), &answer, &room.wire_room).is_none());
        assert!(admitted(&knock, &answer, "~0000000000000000").is_none());
        assert_eq!(knock_code(&knock.public).len(), 4);
    }
}
