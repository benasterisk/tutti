//! Tutti wire protocol. Every datagram starts with `MAGIC`, then a type byte.
//! All integers are little-endian. Audio is 48 kHz mono, signed 16-bit PCM.
//!
//! client -> server
//!   HELLO  : flags u8 | room_len u8 | room | name_len u8 | name | group u32 | instrument u8
//!            | gate [8]
//!            (group, instrument and gate are optional; the gate is what a protected
//!             room asks of those who enter, see FLAG_KNOCK)
//!   AUDIO  : token u32 | ts u32 | pcm i16...
//!   OPUS   : token u32 | ts u32 | prev_len u16 | prev | cur
//!            (two Opus packets: the frame before `ts`, repeated, and the frame at `ts`;
//!             prev_len is 0 when nothing is repeated)
//!   EAUDIO : token u32 | ts u32 | sealed (an AUDIO or OPUS body, encrypted between musicians)
//!   SIGNAL : token u32 | to u8 | data   (a small message for one member, 0 = all members)
//!   PING   : token u32 | t u64 | loss u8
//!            (loss, optional: what this client failed to receive lately, in half percents)
//!   BYE    : token u32
//!   CHAT   : token u32 | msg u16 | text (UTF-8, at most MAX_CHAT bytes)
//!   ROOMINFO: token u32 | flags u8 | comment (UTF-8, at most MAX_COMMENT bytes)
//!            (from the room's master, on a public relay: ROOM_PUBLIC lists the room in
//!             the public directory, with this comment)
//! server -> client
//!   WELCOME: id u8 | token u32
//!   RELAY  : id u8 | ts u32 | pcm i16...
//!   ORELAY : id u8 | ts u32 | prev_len u16 | prev | cur
//!   ERELAY : id u8 | ts u32 | sealed
//!   SIGNALED: from u8 | data
//!   INFO   : text "public lan" (how to reach this relay: from the Internet and from its
//!            own network; "-" for what it does not know). Used to write invitations.
//!   ROOMSTATE: flags u8 | master u8 | comment
//!            (flags: RELAY_PUBLIC, ROOM_PUBLIC; master: the id of the musician who has been
//!             in the room the longest, the only one who may send ROOMINFO)
//!   PONG   : t u64 | worst u8
//!            (worst: the highest loss reported by the others in the room)
//!   SAID   : id u8 | msg u16 | text   (a CHAT relayed to the whole room, sender included)
//!   ROSTER : count u8 | (id u8 | instrument u8 | name_len u8 | name)...
//!
//! `ts` is the index of the first sample of the datagram in the sender's
//! stream. A datagram may repeat samples already sent (redundancy): the
//! receiver places samples by `ts`, so repeats and reordering are harmless.
//!
//! An AUDIO datagram is laid out so the server can turn it into a RELAY
//! datagram in place: bytes 3..6 are overwritten with the RELAY header and
//! the slice starting at byte 3 is sent as is.

pub const MAGIC: u8 = b'T';
pub const DEFAULT_PORT: u16 = 4800;
pub const SAMPLE_RATE: u32 = 48_000;

pub const HELLO: u8 = 1;
pub const WELCOME: u8 = 2;
pub const AUDIO: u8 = 3;
pub const RELAY: u8 = 4;
pub const PING: u8 = 5;
pub const PONG: u8 = 6;
pub const ROSTER: u8 = 7;
pub const BYE: u8 = 8;
pub const CHAT: u8 = 9;
pub const SAID: u8 = 10;
pub const MAX_CHAT: usize = 400;
pub const OPUS: u8 = 14;
pub const ORELAY: u8 = 15;
pub const EAUDIO: u8 = 16;
pub const ERELAY: u8 = 17;
pub const SIGNAL: u8 = 18;
pub const SIGNALED: u8 = 19;
pub const MAX_SIGNAL: usize = 200;
pub const INFO: u8 = 20;
/// The public directory checks that a relay is reached from the Internet:
///   PROBE  anyone -> relay: nonce [8]
///   PROBED relay -> sender: nonce [8]   (only from a relay declared public)
pub const PROBE: u8 = 21;
pub const PROBED: u8 = 22;
pub const ROOMINFO: u8 = 23;
pub const ROOMSTATE: u8 = 24;
pub const MAX_COMMENT: usize = 160;
/// ROOMINFO and ROOMSTATE flag: the room is listed in the public directory.
pub const ROOM_PUBLIC: u8 = 1;
/// ROOMSTATE flag: the relay is declared public, so its rooms may be.
pub const RELAY_PUBLIC: u8 = 2;
/// Where the public directory is, unless TUTTI_DIRECTORY says otherwise.
pub const DIRECTORY: &str = "tutti.openmindlab.fr:80/annuaire";

/// A text shown to strangers: no control characters, no more than `max` bytes.
pub fn tidy(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.trim().chars().map(|c| if c.is_control() { ' ' } else { c }) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// The little HTTP that the directory needs, over plain TCP.
pub mod http {
    use std::io::{Read, Write};
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    /// (host, port, path prefix) of the public directory.
    pub fn directory() -> (String, u16, String) {
        let text = std::env::var("TUTTI_DIRECTORY").ok().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| super::DIRECTORY.to_string());
        let text = text.trim().trim_start_matches("http://");
        let (hostport, prefix) = match text.split_once('/') {
            Some((h, p)) => (h, format!("/{}", p.trim_end_matches('/'))),
            None => (text, String::new()),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().unwrap_or(80)),
            None => (hostport.to_string(), 80),
        };
        (host, port, if prefix == "/" { String::new() } else { prefix })
    }

    /// One request; returns the status and the body.
    pub fn request(host: &str, port: u16, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
        let addr = (host, port).to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(6))).ok()?;
        s.set_write_timeout(Some(Duration::from_secs(6))).ok()?;
        write!(
            s,
            "{method} {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: tutti\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut answer = Vec::new();
        let _ = s.take(512 * 1024).read_to_end(&mut answer);
        let answer = String::from_utf8_lossy(&answer).into_owned();
        let (head, body) = answer.split_once("\r\n\r\n")?;
        let status = head.split(' ').nth(1)?.parse().ok()?;
        Some((status, body.to_string()))
    }
}
/// Rooms whose name starts with this are protected: the first to enter sets the gate.
pub const PROTECTED: char = '~';
/// In a ROSTER entry, added to the instrument of someone who is knocking.
pub const KNOCKING: u8 = 0x80;
/// Offset of `prev_len` in an OPUS datagram, and in an ORELAY one.
pub const OPUS_BODY: usize = 10;
pub const ORELAY_BODY: usize = 7;

/// Samples (48 kHz) in an Opus packet made by Tutti (one CELT frame), from its first byte.
pub fn opus_samples(toc: u8) -> u32 {
    match toc >> 3 {
        c @ 16..=31 => 120 << (c & 3),
        _ => 960,
    }
}

/// Splits the body of an OPUS or ORELAY datagram into (previous frame, current frame).
pub fn opus_parts(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let n = u16::from_le_bytes([*body.first()?, *body.get(1)?]) as usize;
    let prev = body.get(2..2 + n)?;
    let cur = body.get(2 + n..)?;
    (!cur.is_empty()).then_some((prev, cur))
}

// Video travels on its own port (audio port + 1) and its own threads, so that
// it can never delay a single audio datagram. A picture is one JPEG, cut into
// chunks:
//   VHELLO c->s: token u32                       (tells the server our video address)
//   VFRAME c->s: token u32 | frame u16 | index u8 | count u8 | data
//   VRELAY s->c: id u8 | frame u16 | index u8 | count u8 | data
pub const VHELLO: u8 = 11;
pub const VFRAME: u8 = 12;
pub const VRELAY: u8 = 13;
pub const VIDEO_CHUNK: usize = 1100;
/// Largest picture accepted, in bytes.
pub const VIDEO_MAX: usize = 60_000;

/// DSCP "expedited forwarding" (46) as an IP TOS byte: the class routers and
/// Wi-Fi access points reserve for voice.
pub const TOS_VOICE: u32 = 46 << 2;

/// HELLO flag: the server also sends the sender's own audio back to it.
pub const FLAG_ECHO: u8 = 1;
/// HELLO flag: this address only sends; the server relays nothing to it.
/// Used for the extra inputs of one sound card.
pub const FLAG_SEND_ONLY: u8 = 2;
/// HELLO flag: no gate to show; wait at the door of a protected room. Such a peer
/// hears nothing and can only exchange SIGNAL messages with the members.
pub const FLAG_KNOCK: u8 = 4;

/// What a musician plays; drives how the others draw its channel strip.
pub const INSTRUMENTS: [&str; 7] = ["voix", "guitare", "basse", "batterie", "clavier", "autre", "piste"];
pub const INSTRUMENT_OTHER: u8 = 5;
/// A backing track played from a file by one of the musicians.
pub const INSTRUMENT_TRACK: u8 = 6;
pub const INSTRUMENT_MAX: u8 = 6;

pub const MAX_NAME: usize = 32;
pub const MAX_DATAGRAM: usize = 1400;
/// Offset of `ts` in an AUDIO datagram, and of the samples.
pub const AUDIO_TS: usize = 6;
pub const AUDIO_PCM: usize = 10;
/// Offset of the samples in a RELAY datagram.
pub const RELAY_PCM: usize = 7;

/// `group` ties together the inputs of one sound card: members of a group are
/// in the same physical room and are not relayed to each other (0 = no group).
pub fn hello(flags: u8, room: &str, name: &str, group: u32, instrument: u8, gate: Option<[u8; 8]>) -> Vec<u8> {
    let room = clip(room);
    let name = clip(name);
    let mut p = vec![MAGIC, HELLO, flags, room.len() as u8];
    p.extend_from_slice(room);
    p.push(name.len() as u8);
    p.extend_from_slice(name);
    p.extend_from_slice(&group.to_le_bytes());
    p.push(instrument);
    if let Some(gate) = gate {
        p.extend_from_slice(&gate);
    }
    p
}

/// The gate shown in a HELLO, if any.
pub fn hello_gate(p: &[u8]) -> Option<[u8; 8]> {
    let rl = *p.get(3)? as usize;
    let nl = *p.get(4 + rl)? as usize;
    p.get(10 + rl + nl..18 + rl + nl)?.try_into().ok()
}

/// Returns (flags, room, name, group, instrument).
pub fn parse_hello(p: &[u8]) -> Option<(u8, String, String, u32, u8)> {
    let flags = *p.get(2)?;
    let rl = *p.get(3)? as usize;
    let room = p.get(4..4 + rl)?;
    let nl = *p.get(4 + rl)? as usize;
    let name = p.get(5 + rl..5 + rl + nl)?;
    if rl > MAX_NAME || nl > MAX_NAME {
        return None;
    }
    Some((
        flags,
        String::from_utf8_lossy(room).into_owned(),
        String::from_utf8_lossy(name).into_owned(),
        u32_at(p, 5 + rl + nl).unwrap_or(0),
        p.get(9 + rl + nl).copied().filter(|i| *i <= INSTRUMENT_MAX).unwrap_or(INSTRUMENT_OTHER),
    ))
}

pub fn token_of(p: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(p.get(2..6)?.try_into().ok()?))
}

pub fn u32_at(p: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(p.get(at..at + 4)?.try_into().ok()?))
}

pub fn u64_at(p: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(p.get(at..at + 8)?.try_into().ok()?))
}

/// Parses a ROSTER datagram into (id, instrument, name) entries.
pub fn parse_roster(p: &[u8]) -> Vec<(u8, u8, String)> {
    let mut out = Vec::new();
    let n = p.get(2).copied().unwrap_or(0) as usize;
    let mut at = 3;
    for _ in 0..n {
        let (Some(&id), Some(&ins), Some(&len)) = (p.get(at), p.get(at + 1), p.get(at + 2)) else { break };
        let Some(name) = p.get(at + 3..at + 3 + len as usize) else { break };
        out.push((id, ins, String::from_utf8_lossy(name).into_owned()));
        at += 3 + len as usize;
    }
    out
}

fn clip(s: &str) -> &[u8] {
    let mut end = s.len().min(MAX_NAME);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}
