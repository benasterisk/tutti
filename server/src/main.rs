//! Tutti relay server.
//!
//! One blocking UDP socket, one thread, no decoding: an audio datagram is
//! forwarded to the other members of the room as soon as it is read. The
//! server holds no audio buffer, so it adds no latency beyond the network hop.
//!
//! A second thread serves the administration page over HTTP (see `admin`).

mod admin;
mod directory;
mod net;

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tutti_proto as proto;

const PEER_TIMEOUT: Duration = Duration::from_secs(5);
const ROSTER_EVERY: Duration = Duration::from_secs(1);
const MAX_PEERS_PER_ROOM: usize = 16;
const MAX_PEERS: usize = 256;
// Limits that keep one stranger from filling or flooding a relay open to everybody.
/// Connections from one address: a band behind one router, each with several inputs.
const MAX_PEERS_PER_IP: usize = 24;
const MAX_ROOMS: usize = 64;
/// HELLO datagrams taken from one address in a second.
const MAX_HELLOS_PER_IP: u32 = 30;
/// Audio datagrams relayed for one musician in a second (the smallest frame makes 750).
const MAX_AUDIO_PER_PEER: u32 = 1600;
/// Chat lines, signals and room settings taken from one musician in a second.
const MAX_TALK_PER_PEER: u32 = 12;
/// How long an exclusion or a closed room lasts.
pub const BLOCK_FOR: Duration = Duration::from_secs(600);

pub struct Peer {
    pub id: u8,
    token: u32,
    pub room: String,
    pub name: String,
    pub echo: bool,
    pub send_only: bool,
    pub group: u32,
    pub instrument: u8,
    /// Set once the peer has proved it receives at its address (sent its token back).
    pub active: bool,
    last_seen: Instant,
    pub since: Instant,
    pub packets: u64,
    pub bytes: u64,
    tick_packets: u32,
    tick_bytes: u32,
    /// Rates over the last second.
    pub pps: u32,
    pub bps: u32,
    next_ts: Option<u32>,
    /// Samples that never reached the server (holes in the timestamps).
    pub lost_samples: u64,
    pub samples: u64,
    /// Waiting at the door of a protected room: hears nothing, may only signal.
    pub knocking: bool,
    /// Its audio is encrypted between the musicians.
    pub sealed: bool,
    /// Sends Opus rather than PCM.
    pub opus: bool,
    /// What it reports losing on reception, in half percents, and when it said so.
    pub rx_loss: u8,
    rx_loss_at: Option<Instant>,
    /// Where this musician receives video, once its client has said so.
    pub video_addr: Option<SocketAddr>,
    /// Video bytes accepted from it during the current second.
    video_tick: u32,
    /// Chat lines, signals and room settings during the current second.
    talk_tick: u32,
}

pub struct State {
    pub peers: HashMap<SocketAddr, Peer>,
    pub banned: HashMap<IpAddr, Instant>,
    pub closed_rooms: HashMap<String, Instant>,
    /// What each protected room asks of those who enter; set by the first member.
    pub gates: HashMap<String, [u8; 8]>,
    pub started: Instant,
    pub relayed: u64,
    pub port: u16,
    /// How this relay is reached from outside (see `net`).
    pub net: net::Net,
    /// Whether this relay is in the public directory, and under what name.
    pub listing: directory::Listing,
    /// What the masters of the rooms have said about them (public rooms only matter).
    pub rooms: HashMap<String, directory::RoomInfo>,
    /// HELLO datagrams per address during the current second.
    hellos: HashMap<IpAddr, u32>,
}

fn random_token() -> u32 {
    loop {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(0x7475_7474_69);
        let t = h.finish() as u32;
        if t != 0 {
            return t;
        }
    }
}

fn main() -> std::io::Result<()> {
    // This program is also the public directory, on the one machine that runs it.
    if let Ok(listen) = std::env::var("TUTTI_DIRECTORY_LISTEN") {
        return directory::run(&listen);
    }
    let port = std::env::var("TUTTI_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(proto::DEFAULT_PORT);
    let sock = UdpSocket::bind(("0.0.0.0", port))?;
    sock.set_read_timeout(Some(Duration::from_millis(250)))?;
    // TUTTI_QOS=0 leaves the packets unmarked, for networks whose Wi-Fi handles the voice class badly.
    if std::env::var("TUTTI_QOS").map(|v| v != "0").unwrap_or(true) {
        mark_voice(&sock);
    } else {
        println!("packets are not marked as voice traffic (TUTTI_QOS=0)");
    }
    println!("tutti-server {} listening on udp/{port}", env!("CARGO_PKG_VERSION"));
    tutti_update::watch();

    let state = Arc::new(Mutex::new(State {
        peers: HashMap::new(),
        banned: HashMap::new(),
        closed_rooms: HashMap::new(),
        gates: HashMap::new(),
        started: Instant::now(),
        relayed: 0,
        port,
        net: net::Net::new(),
        listing: directory::Listing::load(),
        rooms: HashMap::new(),
        hellos: HashMap::new(),
    }));
    admin::spawn(state.clone());
    net::spawn(state.clone(), port);
    directory::spawn(state.clone());
    match UdpSocket::bind(("0.0.0.0", port + 1)) {
        Ok(video) => {
            println!("video relay on udp/{}", port + 1);
            let state = state.clone();
            std::thread::spawn(move || video_loop(video, state));
        }
        Err(e) => println!("video relay unavailable: {e}"),
    }

    let mut buf = [0u8; 2048];
    let mut last_roster = Instant::now();
    let mut update_tried: Option<Instant> = None;
    // Scratch list of destinations, reused for every datagram.
    let mut dests: Vec<SocketAddr> = Vec::with_capacity(MAX_PEERS_PER_ROOM);

    loop {
        let got = sock.recv_from(&mut buf);
        let now = Instant::now();
        // Uncontended except while the administration page reads a snapshot.
        let mut st = state.lock().unwrap();
        let st = &mut *st;

        if let Ok((len, from)) = got {
            if len >= 2 && buf[0] == proto::MAGIC {
                match buf[1] {
                    kind @ (proto::AUDIO | proto::OPUS | proto::EAUDIO) if len > proto::AUDIO_PCM + 2 && len <= proto::MAX_DATAGRAM => {
                        let token = proto::token_of(&buf[..len]).unwrap_or(0);
                        dests.clear();
                        let mut sender = None;
                        if let Some(p) = st.peers.get_mut(&from) {
                            if p.token == token && !p.knocking && p.tick_packets < MAX_AUDIO_PER_PEER {
                                p.active = true;
                                p.last_seen = now;
                                p.packets += 1;
                                p.bytes += len as u64;
                                p.tick_packets += 1;
                                p.tick_bytes += len as u32;
                                p.sealed = kind == proto::EAUDIO;
                                if !p.sealed {
                                    account(p, &buf[..len], kind == proto::OPUS);
                                }
                                sender = Some((p.id, p.echo, p.group));
                            }
                        }
                        if let Some((id, echo, group)) = sender {
                            let room = &st.peers[&from].room;
                            for (addr, p) in st.peers.iter() {
                                let mate = group != 0 && p.group == group;
                                if p.active
                                    && !p.send_only
                                    && !p.knocking
                                    && &p.room == room
                                    && (echo || (*addr != from && !mate))
                                {
                                    dests.push(*addr);
                                }
                            }
                            // AUDIO -> RELAY (or OPUS -> ORELAY) in place (see tutti-proto).
                            buf[3] = proto::MAGIC;
                            buf[4] = match kind {
                                proto::OPUS => proto::ORELAY,
                                proto::EAUDIO => proto::ERELAY,
                                _ => proto::RELAY,
                            };
                            buf[5] = id;
                            for d in &dests {
                                let _ = sock.send_to(&buf[3..len], d);
                            }
                            st.relayed += dests.len() as u64;
                        }
                    }
                    proto::PING => {
                        if let (Some(token), Some(t)) =
                            (proto::token_of(&buf[..len]), proto::u64_at(&buf[..len], 6))
                        {
                            let mut known = None;
                            if let Some(p) = st.peers.get_mut(&from) {
                                if p.token == token {
                                    p.active = true;
                                    p.last_seen = now;
                                    if let Some(loss) = buf[..len].get(14) {
                                        p.rx_loss = *loss;
                                        p.rx_loss_at = Some(now);
                                    }
                                    known = Some((p.room.clone(), p.group));
                                }
                            }
                            if let Some((room, group)) = known {
                                // What the worst-served listener of this musician loses: its
                                // client lowers its bit rate when that climbs.
                                let worst = st
                                    .peers
                                    .iter()
                                    .filter(|(a, p)| {
                                        **a != from
                                            && p.active
                                            && !p.send_only
                                            && !p.knocking
                                            && p.room == room
                                            && !(group != 0 && p.group == group)
                                            && p.rx_loss_at.map(|t| now.duration_since(t) < Duration::from_secs(3)).unwrap_or(false)
                                    })
                                    .map(|(_, p)| p.rx_loss)
                                    .max()
                                    .unwrap_or(0);
                                let mut out = [proto::MAGIC, proto::PONG, 0, 0, 0, 0, 0, 0, 0, 0, worst];
                                out[2..10].copy_from_slice(&t.to_le_bytes());
                                let _ = sock.send_to(&out, from);
                            }
                        }
                    }
                    proto::HELLO => {
                        let hellos = st.hellos.entry(from.ip()).or_insert(0);
                        *hellos += 1;
                        let allowed = *hellos <= MAX_HELLOS_PER_IP;
                        if let Some((flags, room, name, group, instrument)) = proto::parse_hello(&buf[..len]).filter(|_| allowed) {
                            // Names are shown to strangers: no control characters, nothing empty.
                            let (room, name) = (proto::tidy(&room, proto::MAX_NAME), proto::tidy(&name, proto::MAX_NAME));
                            let blocked = room.is_empty()
                                || name.is_empty()
                                || st.banned.contains_key(&from.ip())
                                || st.closed_rooms.contains_key(&room);
                            if !blocked {
                                let gate = proto::hello_gate(&buf[..len]);
                                hello(&sock, &mut st.peers, &mut st.gates, from, flags, room, name, group, instrument, gate, now);
                            }
                        }
                    }
                    proto::CHAT if len >= 8 && len <= 8 + proto::MAX_CHAT => {
                        let token = proto::token_of(&buf[..len]);
                        let sender = st.peers.get_mut(&from).filter(|p| Some(p.token) == token && !p.knocking && p.talk_tick < MAX_TALK_PER_PEER).map(|p| {
                            p.talk_tick += 1;
                            (p.id, p.room.clone())
                        });
                        if let Some((id, room)) = sender {
                            // CHAT -> SAID in place: [.., T, SAID, id] then msg and text.
                            buf[3] = proto::MAGIC;
                            buf[4] = proto::SAID;
                            buf[5] = id;
                            for (addr, p) in st.peers.iter() {
                                if p.active && !p.send_only && !p.knocking && p.room == room {
                                    let _ = sock.send_to(&buf[3..len], addr);
                                }
                            }
                        }
                    }
                    proto::SIGNAL if len > 7 && len <= 7 + proto::MAX_SIGNAL => {
                        let token = proto::token_of(&buf[..len]);
                        let to = buf[6];
                        let sender = st.peers.get_mut(&from).filter(|p| Some(p.token) == token && p.talk_tick < MAX_TALK_PER_PEER).map(|p| {
                            p.talk_tick += 1;
                            p.active = true;
                            p.last_seen = now;
                            (p.id, p.room.clone(), p.knocking)
                        });
                        if let Some((id, room, knocking)) = sender {
                            // SIGNAL -> SIGNALED in place: [.., T, SIGNALED, from] then the data.
                            buf[4] = proto::MAGIC;
                            buf[5] = proto::SIGNALED;
                            buf[6] = id;
                            for (addr, p) in st.peers.iter() {
                                // Someone at the door speaks to the members only; a member
                                // speaks to whom it names, at the door or inside.
                                let wanted = if knocking { !p.knocking && !p.send_only } else if to == 0 { !p.knocking && !p.send_only } else { p.id == to };
                                if wanted && p.active && p.room == room && *addr != from {
                                    let _ = sock.send_to(&buf[4..len], addr);
                                }
                            }
                        }
                    }
                    proto::PROBE if len == 10 => {
                        // The directory checks that this relay is reached from outside.
                        if st.listing.public {
                            buf[1] = proto::PROBED;
                            let _ = sock.send_to(&buf[..10], from);
                        }
                    }
                    proto::ROOMINFO if len >= 7 && len <= 7 + proto::MAX_COMMENT => {
                        let token = proto::token_of(&buf[..len]);
                        let sender = st.peers.get_mut(&from).filter(|p| Some(p.token) == token && !p.knocking && p.talk_tick < MAX_TALK_PER_PEER).map(|p| {
                            p.talk_tick += 1;
                            (p.id, p.room.clone())
                        });
                        if let Some((id, room)) = sender {
                            // Only the room's master speaks for it, and only an open room on a public relay is listed.
                            if directory::master(&st.peers, &room) == Some(id) && !room.starts_with(proto::PROTECTED) && !st.listing.fixed(&room) {
                                let public = st.listing.public && buf[6] & proto::ROOM_PUBLIC != 0;
                                let about = proto::tidy(&String::from_utf8_lossy(&buf[7..len]), proto::MAX_COMMENT);
                                // The directory is told at once, not at the next minute.
                                st.listing.dirty |= st.rooms.get(&room).map(|r| r.public != public || r.about != about).unwrap_or(public);
                                st.rooms.insert(room, directory::RoomInfo { public, about });
                            }
                        }
                    }
                    proto::BYE => {
                        let token = proto::token_of(&buf[..len]);
                        if st.peers.get(&from).map(|p| Some(p.token) == token).unwrap_or(false) {
                            let p = st.peers.remove(&from).unwrap();
                            println!("- {} left '{}'", p.name, p.room);
                        }
                    }
                    _ => {}
                }
            }
        }

        if now.duration_since(last_roster) >= ROSTER_EVERY {
            last_roster = now;
            st.banned.retain(|_, until| *until > now);
            st.hellos.clear();
            st.closed_rooms.retain(|_, until| *until > now);
            st.peers.retain(|_, p| {
                let keep = now.duration_since(p.last_seen) < PEER_TIMEOUT;
                if !keep && !p.knocking {
                    println!("- {} timed out of '{}'", p.name, p.room);
                }
                keep
            });
            // A protected room forgets its gate when its last member leaves.
            let peers = &st.peers;
            st.gates.retain(|room, _| peers.values().any(|p| !p.knocking && &p.room == room));
            for p in st.peers.values_mut() {
                p.video_tick = 0;
                p.talk_tick = 0;
                p.pps = std::mem::take(&mut p.tick_packets);
                p.bps = std::mem::take(&mut p.tick_bytes) * 8;
            }
            send_rosters(&sock, &st.peers);
            // A room is forgotten with its last musician; a private relay has no public room.
            let relay_public = st.listing.public;
            let peers = &st.peers;
            st.rooms.retain(|room, _| peers.values().any(|p| !p.knocking && &p.room == room));
            for info in st.rooms.values_mut() {
                info.public &= relay_public;
            }
            // The keeper's own rooms are there even empty, public as long as the relay is.
            for (name, about) in st.listing.fixed.clone() {
                if st.rooms.get(&name).map(|r| r.public != relay_public).unwrap_or(true) {
                    st.listing.dirty = true;
                }
                st.rooms.insert(name, directory::RoomInfo { public: relay_public, about });
            }
            let mut names: Vec<&str> = st.peers.values().filter(|p| p.active && !p.knocking).map(|p| p.room.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            for room in names {
                let info = st.rooms.get(room);
                let flags = if relay_public { proto::RELAY_PUBLIC } else { 0 } | if info.map(|i| i.public).unwrap_or(false) { proto::ROOM_PUBLIC } else { 0 };
                let mut out = vec![proto::MAGIC, proto::ROOMSTATE, flags, if st.listing.fixed(room) { 0 } else { directory::master(&st.peers, room).unwrap_or(0) }];
                out.extend_from_slice(info.map(|i| i.about.as_bytes()).unwrap_or(b""));
                for (addr, p) in st.peers.iter() {
                    if p.active && !p.send_only && !p.knocking && p.room == room {
                        let _ = sock.send_to(&out, addr);
                    }
                }
            }
            // A new version is out and nobody is in: the relay takes it and starts again.
            if st.listing.auto_update && st.peers.is_empty() {
                match tutti_update::status() {
                    // The files are in place: this is the moment.
                    (Some(_), "auto", "done", _) => tutti_update::restart(),
                    (Some(_), "auto", "" | "failed", _) if update_tried.map(|t| t.elapsed() > Duration::from_secs(3600)).unwrap_or(true) => {
                        update_tried = Some(Instant::now());
                        std::thread::spawn(tutti_update::apply);
                    }
                    _ => {}
                }
            }
            // Tell the clients how this relay is reached, for the invitations they write.
            let mut info = vec![proto::MAGIC, proto::INFO];
            info.extend_from_slice(st.net.info(st.port).as_bytes());
            for (addr, p) in st.peers.iter() {
                if p.active && !p.send_only && !p.knocking {
                    let _ = sock.send_to(&info, addr);
                }
            }
        }
    }
}

/// The video relay: its own socket and thread. It takes the shared state only
/// long enough to list the destinations, never while sending.
fn video_loop(sock: UdpSocket, state: Arc<Mutex<State>>) {
    /// Most video one musician may send per second (about 2.4 Mbit/s).
    const BUDGET: u32 = 300_000;
    let mut buf = [0u8; 1500];
    let mut dests: Vec<SocketAddr> = Vec::with_capacity(MAX_PEERS_PER_ROOM);
    loop {
        let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
        if len < 6 || buf[0] != proto::MAGIC {
            continue;
        }
        let token = proto::token_of(&buf[..len]).unwrap_or(0);
        let frame = buf[1] == proto::VFRAME && len > 10;
        dests.clear();
        let id;
        {
            let mut st = state.lock().unwrap();
            let Some(key) = st.peers.iter().find(|(_, p)| p.active && !p.knocking && p.token == token).map(|(a, _)| *a) else { continue };
            let me = st.peers.get_mut(&key).unwrap();
            me.video_addr = Some(from);
            if !frame {
                continue;
            }
            me.video_tick += len as u32;
            if me.video_tick > BUDGET {
                continue;
            }
            id = me.id;
            let (room, group) = (me.room.clone(), me.group);
            for (addr, p) in st.peers.iter() {
                let mate = group != 0 && p.group == group;
                if *addr != key && !mate && p.active && !p.knocking && p.room == room {
                    if let Some(v) = p.video_addr {
                        dests.push(v);
                    }
                }
            }
        }
        // VFRAME -> VRELAY in place, like the audio.
        buf[3] = proto::MAGIC;
        buf[4] = proto::VRELAY;
        buf[5] = id;
        for d in &dests {
            let _ = sock.send_to(&buf[3..len], d);
        }
    }
}

/// Marks what the server sends as voice traffic (DSCP EF), for the routers and
/// Wi-Fi access points that honour it.
#[cfg(unix)]
fn mark_voice(sock: &UdpSocket) {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const core::ffi::c_void, len: u32) -> i32;
    }
    let tos: i32 = proto::TOS_VOICE as i32;
    // IPPROTO_IP = 0; IP_TOS is 1 on Linux and 3 on macOS and the BSDs.
    let ip_tos = if cfg!(any(target_os = "linux", target_os = "android")) { 1 } else { 3 };
    let rc = unsafe { setsockopt(sock.as_raw_fd(), 0, ip_tos, &tos as *const i32 as *const _, 4) };
    if rc != 0 {
        println!("could not mark packets as voice traffic");
    }
}
#[cfg(not(unix))]
fn mark_voice(_sock: &UdpSocket) {}

/// Follows the timestamps of a sender to count what was lost on its way in.
fn account(p: &mut Peer, datagram: &[u8], opus: bool) {
    let Some(mut ts) = proto::u32_at(datagram, proto::AUDIO_TS) else { return };
    let n = if opus {
        // `ts` is the frame that is new; the repeated one, if any, comes before it.
        let Some((prev, cur)) = proto::opus_parts(&datagram[proto::OPUS_BODY..]) else { return };
        let (before, new) = (prev.first().map(|t| proto::opus_samples(*t)).unwrap_or(0), proto::opus_samples(cur[0]));
        ts = ts.wrapping_sub(before);
        before + new
    } else {
        ((datagram.len() - proto::AUDIO_PCM) / 2) as u32
    };
    p.opus = opus;
    let end = ts.wrapping_add(n);
    match p.next_ts {
        Some(expect) => {
            let hole = ts.wrapping_sub(expect) as i32;
            if hole > 0 && hole < 48_000 {
                p.lost_samples += hole as u64;
            }
            let fresh = end.wrapping_sub(expect) as i32;
            if fresh > 0 || fresh < -48_000 {
                p.samples += fresh.clamp(0, 48_000) as u64;
                p.next_ts = Some(end);
            }
        }
        None => p.next_ts = Some(end),
    }
}

/// Most people waiting at the door of one room.
const MAX_KNOCKING: usize = 4;

#[allow(clippy::too_many_arguments)]
fn hello(
    sock: &UdpSocket,
    peers: &mut HashMap<SocketAddr, Peer>,
    gates: &mut HashMap<String, [u8; 8]>,
    from: SocketAddr,
    flags: u8,
    room: String,
    name: String,
    group: u32,
    instrument: u8,
    gate: Option<[u8; 8]>,
    now: Instant,
) {
    // A protected room lets in those who show its gate; the others may knock.
    let mut knocking = false;
    if room.starts_with(proto::PROTECTED) {
        let inhabited = peers.values().any(|p| !p.knocking && p.room == room);
        match (gates.get(&room), gate) {
            (Some(want), Some(shown)) if inhabited && *want == shown => {}
            (Some(_), _) if inhabited => {
                if flags & proto::FLAG_KNOCK == 0 {
                    return;
                }
                knocking = true;
            }
            (_, Some(shown)) if flags & proto::FLAG_KNOCK == 0 => {
                gates.insert(room.clone(), shown);
            }
            // Nobody inside to answer a knock, or nothing to set the gate with.
            _ => return,
        }
    } else if flags & proto::FLAG_KNOCK != 0 {
        return;
    }

    // A repeated HELLO (lost WELCOME) gets the same answer.
    if let Some(p) = peers.get_mut(&from) {
        if p.room == room && p.knocking == knocking {
            p.name = name;
            p.echo = flags & proto::FLAG_ECHO != 0;
            p.send_only = flags & proto::FLAG_SEND_ONLY != 0;
            p.group = group;
            p.instrument = instrument;
            p.last_seen = now;
            welcome(sock, from, p);
            return;
        }
        peers.remove(&from);
    }
    if peers.len() >= MAX_PEERS || peers.keys().filter(|a| a.ip() == from.ip()).count() >= MAX_PEERS_PER_IP {
        return;
    }
    // A new room, when the relay already holds as many as it takes.
    if !peers.values().any(|p| p.room == room) {
        let mut rooms: Vec<&str> = peers.values().map(|p| p.room.as_str()).collect();
        rooms.sort_unstable();
        rooms.dedup();
        if rooms.len() >= MAX_ROOMS {
            return;
        }
    }
    if knocking && peers.values().filter(|p| p.knocking && p.room == room).count() >= MAX_KNOCKING {
        return;
    }
    let used: Vec<u8> = peers.values().filter(|p| p.room == room).map(|p| p.id).collect();
    if !knocking && peers.values().filter(|p| !p.knocking && p.room == room).count() >= MAX_PEERS_PER_ROOM {
        return;
    }
    let id = (1..=255u8).find(|i| !used.contains(i)).unwrap();
    let p = Peer {
        id,
        token: random_token(),
        room,
        name,
        echo: flags & proto::FLAG_ECHO != 0,
        send_only: flags & proto::FLAG_SEND_ONLY != 0,
        group,
        instrument,
        active: false,
        last_seen: now,
        since: now,
        packets: 0,
        bytes: 0,
        tick_packets: 0,
        tick_bytes: 0,
        pps: 0,
        bps: 0,
        next_ts: None,
        lost_samples: 0,
        samples: 0,
        knocking,
        sealed: false,
        opus: false,
        rx_loss: 0,
        rx_loss_at: None,
        video_addr: None,
        video_tick: 0,
        talk_tick: 0,
    };
    if knocking {
        println!("? {} knocks at '{}' from {}", p.name, p.room, from);
    } else {
        println!("+ {} joined '{}' as #{} from {}", p.name, p.room, p.id, from);
    }
    welcome(sock, from, &p);
    peers.insert(from, p);
}

fn welcome(sock: &UdpSocket, to: SocketAddr, p: &Peer) {
    let mut out = [proto::MAGIC, proto::WELCOME, p.id, 0, 0, 0, 0];
    out[3..7].copy_from_slice(&p.token.to_le_bytes());
    let _ = sock.send_to(&out, to);
}

fn send_rosters(sock: &UdpSocket, peers: &HashMap<SocketAddr, Peer>) {
    let mut rooms: HashMap<&str, Vec<(&SocketAddr, &Peer)>> = HashMap::new();
    for (a, p) in peers.iter().filter(|(_, p)| p.active) {
        rooms.entry(p.room.as_str()).or_default().push((a, p));
    }
    for members in rooms.values() {
        let mut out = vec![proto::MAGIC, proto::ROSTER, members.len() as u8];
        for (_, p) in members {
            out.push(p.id);
            out.push(p.instrument | if p.knocking { proto::KNOCKING } else { 0 });
            out.push(p.name.len() as u8);
            out.extend_from_slice(p.name.as_bytes());
        }
        // Those at the door are not told who is inside.
        for (addr, _) in members.iter().filter(|(_, p)| !p.send_only && !p.knocking) {
            let _ = sock.send_to(&out, addr);
        }
    }
}
