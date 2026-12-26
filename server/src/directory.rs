//! The public directory.
//!
//! Two halves live here. A relay declared public by its keeper announces itself
//! to the directory once a minute, with its rooms declared public by their
//! masters (`spawn`). And the directory itself, a small HTTP service that one
//! machine runs for everybody (`run`, started with TUTTI_DIRECTORY_LISTEN):
//!
//!   POST /announce   a relay says it is there (text lines, see `announce_body`)
//!   POST /leave      a relay withdraws at once
//!   GET  /list       what the applications show: relays and their public rooms
//!
//! A relay is listed under the address its announce came from, and only after
//! it has answered a PROBE sent to that address: what is listed can be reached.
//! Nothing is stored on disk; a relay that stops announcing is forgotten.

use crate::admin::json;
use crate::State;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tutti_proto as proto;

pub const MAX_RELAY_NAME: usize = 40;
pub const MAX_ABOUT: usize = 200;
const ANNOUNCE_EVERY: Duration = Duration::from_secs(60);
const FORGET_AFTER: Duration = Duration::from_secs(150);
const VERIFY_EVERY: Duration = Duration::from_secs(300);
const MAX_ROOMS: usize = 16;
const MAX_RELAYS: usize = 400;

// ───────────────────────── the relay's side ─────────────────────────

/// What the keeper of this relay has decided, and what the directory answered.
pub struct Listing {
    pub public: bool,
    pub name: String,
    pub about: String,
    /// "" (private), "pending", "listed", "unreachable", "refused" or "offline" (no directory).
    pub status: &'static str,
    /// Set when the keeper changes something: the next announce does not wait.
    pub dirty: bool,
    /// Rooms the keeper keeps open for everybody, with their comment: listed
    /// even when empty, and no musician speaks for them (`room=` lines of the
    /// settings file, name and comment separated by a tab or " | ").
    pub fixed: Vec<(String, String)>,
    /// The relay installs a new version by itself when nobody is in (`autoupdate=` line).
    pub auto_update: bool,
    file: Option<String>,
}

/// What the master of a room has said about it.
pub struct RoomInfo {
    pub public: bool,
    pub about: String,
}

impl Listing {
    /// From the settings file if there is one (TUTTI_SETTINGS), else from
    /// TUTTI_PUBLIC, TUTTI_NAME and TUTTI_ABOUT.
    pub fn load() -> Listing {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let mut l = Listing {
            public: env("TUTTI_PUBLIC") == "1",
            name: proto::tidy(&env("TUTTI_NAME"), MAX_RELAY_NAME),
            about: proto::tidy(&env("TUTTI_ABOUT"), MAX_ABOUT),
            status: "",
            dirty: false,
            fixed: Vec::new(),
            auto_update: true,
            file: std::env::var("TUTTI_SETTINGS").ok().filter(|f| !f.is_empty()),
        };
        if let Some(text) = l.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                match line.split_once('=') {
                    Some(("public", v)) => l.public = v == "1",
                    Some(("name", v)) => l.name = proto::tidy(v, MAX_RELAY_NAME),
                    Some(("about", v)) => l.about = proto::tidy(v, MAX_ABOUT),
                    Some(("autoupdate", v)) => l.auto_update = v != "0",
                    Some(("room", v)) => {
                        let (name, about) = v.split_once('\t').or_else(|| v.split_once(" | ")).unwrap_or((v, ""));
                        let name = proto::tidy(name, 64);
                        if !name.is_empty() && !name.starts_with(proto::PROTECTED) && l.fixed.len() < MAX_ROOMS {
                            l.fixed.push((name, proto::tidy(about, proto::MAX_COMMENT)));
                        }
                    }
                    _ => {}
                }
            }
        }
        if l.public {
            l.status = "pending";
        }
        l
    }

    pub fn fixed(&self, room: &str) -> bool {
        self.fixed.iter().any(|(name, _)| name == room)
    }

    pub fn set(&mut self, public: bool, name: &str, about: &str) {
        self.public = public;
        self.name = proto::tidy(name, MAX_RELAY_NAME);
        self.about = proto::tidy(about, MAX_ABOUT);
        self.status = if public { "pending" } else { "" };
        self.dirty = true;
        self.save();
    }

    pub fn set_auto_update(&mut self, on: bool) {
        self.auto_update = on;
        self.save();
    }

    fn save(&self) {
        if let Some(file) = &self.file {
            let mut text = format!("public={}\nname={}\nabout={}\nautoupdate={}\n", self.public as u8, self.name, self.about, self.auto_update as u8);
            for (name, about) in &self.fixed {
                text.push_str(&format!("room={name} | {about}\n"));
            }
            if let Err(e) = std::fs::write(file, text) {
                println!("directory: settings not saved in {file}: {e}");
            }
        }
    }
}

/// The musician who has been in the room the longest: its master.
pub fn master(peers: &HashMap<SocketAddr, crate::Peer>, room: &str) -> Option<u8> {
    peers
        .values()
        .filter(|p| p.active && !p.knocking && !p.send_only && p.room == room)
        .min_by_key(|p| (p.since, p.id))
        .map(|p| p.id)
}

fn announce_body(st: &State) -> String {
    let mut body = format!("port={}\nversion={}\nname={}\nabout={}\n", st.port, env!("CARGO_PKG_VERSION"), st.listing.name, st.listing.about);
    if let Some(ip) = st.net.external.as_deref().filter(|_| !st.net.shared || st.net.source != "upnp") {
        body.push_str(&format!("public={ip}\n"));
    }
    let inside = |room: &str| st.peers.values().filter(|p| p.active && !p.knocking && !p.send_only && p.room == room).count();
    body.push_str(&format!("musicians={}\n", st.peers.values().filter(|p| p.active && !p.knocking && !p.send_only).count()));
    let mut rooms: Vec<_> = st.rooms.iter().filter(|(_, r)| r.public).collect();
    rooms.sort_by(|a, b| a.0.cmp(b.0));
    for (name, info) in rooms.into_iter().take(MAX_ROOMS) {
        let n = inside(name);
        if n > 0 || st.listing.fixed(name) {
            body.push_str(&format!("room={n}\t{}\t{}\n", name.replace(['\t', '\n'], " "), info.about));
        }
    }
    body
}

/// Announces this relay while its keeper wants it public.
pub fn spawn(state: Arc<Mutex<State>>) {
    std::thread::spawn(move || {
        let (host, port, prefix) = proto::http::directory();
        let mut last: Option<Instant> = None;
        let mut announced = false;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (public, body, dirty) = {
                let mut st = state.lock().unwrap();
                let dirty = std::mem::take(&mut st.listing.dirty);
                (st.listing.public, announce_body(&st), dirty)
            };
            let due = last.map(|t| t.elapsed() >= ANNOUNCE_EVERY).unwrap_or(true);
            if !public {
                if announced {
                    let _ = proto::http::request(&host, port, "POST", &format!("{prefix}/leave"), &body);
                    announced = false;
                    println!("directory: withdrawn");
                }
                last = None;
                continue;
            }
            if !(due || dirty) {
                continue;
            }
            last = Some(Instant::now());
            let status = match proto::http::request(&host, port, "POST", &format!("{prefix}/announce"), &body) {
                Some((200, answer)) => match answer.trim() {
                    "listed" => "listed",
                    "unreachable" => "unreachable",
                    _ => "refused",
                },
                Some((403, _)) => "refused",
                _ => "offline",
            };
            announced = true;
            let mut st = state.lock().unwrap();
            if st.listing.public && st.listing.status != status {
                println!("directory: {status}");
                st.listing.status = status;
            }
        }
    });
}

// ───────────────────────── the directory itself ─────────────────────────

struct Entry {
    /// The address musicians are given.
    host: IpAddr,
    port: u16,
    name: String,
    about: String,
    version: String,
    musicians: u32,
    rooms: Vec<(u32, String, String)>,
    seen: Instant,
    verified: Option<Instant>,
    reachable: bool,
    last_announce: Instant,
}

type Entries = Arc<Mutex<HashMap<(IpAddr, u16), Entry>>>;

fn private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1])) || *v4 == Ipv4Addr::UNSPECIFIED
        }
        IpAddr::V6(_) => false,
    }
}

/// Sends a PROBE and waits for its PROBED: the relay is reached at this address.
fn probe(to: SocketAddr) -> bool {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return false };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(900)));
    let nonce = {
        use std::hash::{BuildHasher, Hasher};
        std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes()
    };
    let mut out = vec![proto::MAGIC, proto::PROBE];
    out.extend_from_slice(&nonce);
    let mut buf = [0u8; 64];
    for _ in 0..3 {
        if sock.send_to(&out, to).is_err() {
            return false;
        }
        while let Ok((len, from)) = sock.recv_from(&mut buf) {
            if from == to && len == 10 && buf[0] == proto::MAGIC && buf[1] == proto::PROBED && buf[2..10] == nonce {
                return true;
            }
        }
    }
    false
}

/// Runs the directory; never returns unless the port cannot be opened.
pub fn run(listen: &str) -> std::io::Result<()> {
    let listener = TcpListener::bind(listen)?;
    // Behind a reverse proxy, the caller's address is the one the proxy reports.
    let proxied = std::env::var("TUTTI_DIRECTORY_PROXY").map(|v| v == "1").unwrap_or(false);
    println!("tutti directory {} on http://{listen}/ ({})", env!("CARGO_PKG_VERSION"), if proxied { "behind a proxy" } else { "direct" });
    let entries: Entries = Arc::new(Mutex::new(HashMap::new()));
    for stream in listener.incoming().flatten() {
        let entries = entries.clone();
        std::thread::spawn(move || {
            let _ = serve(stream, &entries, proxied);
        });
    }
    Ok(())
}

fn respond(s: &mut TcpStream, status: &str, kind: &str, body: &str) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn serve(mut s: TcpStream, entries: &Entries, proxied: bool) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.set_write_timeout(Some(Duration::from_secs(4)))?;
    let mut buf = vec![0u8; 16 * 1024];
    let mut len = 0;
    let head_end = loop {
        if let Some(at) = buf[..len].windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if len == buf.len() {
            return respond(&mut s, "431 Request Header Fields Too Large", "text/plain", "");
        }
        match s.read(&mut buf[len..])? {
            0 => return Ok(()),
            n => len += n,
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let path = target.split('?').next().unwrap_or("");
    let header = |name: &str| -> Option<&str> {
        head.split("\r\n").skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    };
    let want = header("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    if head_end + want > buf.len() {
        return respond(&mut s, "413 Payload Too Large", "text/plain", "");
    }
    while len < head_end + want {
        match s.read(&mut buf[len..head_end + want])? {
            0 => break,
            n => len += n,
        }
    }
    let body = String::from_utf8_lossy(&buf[head_end..len.min(head_end + want)]).into_owned();
    let caller = if proxied {
        header("x-forwarded-for").and_then(|v| v.rsplit(',').next()).and_then(|v| v.trim().parse::<IpAddr>().ok())
    } else {
        s.peer_addr().ok().map(|a| a.ip())
    };
    let caller = caller.map(|ip| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    });

    match (method, path) {
        ("GET", "/list") => {
            let body = list(&mut entries.lock().unwrap());
            respond(&mut s, "200 OK", "application/json", &body)
        }
        ("POST", "/announce") => {
            let Some(caller) = caller.filter(|ip| ip.is_ipv4()) else {
                return respond(&mut s, "403 Forbidden", "text/plain", "refused");
            };
            let answer = announce(entries, caller, &body);
            respond(&mut s, if answer == "refused" { "403 Forbidden" } else { "200 OK" }, "text/plain", answer)
        }
        ("POST", "/leave") => {
            if let Some(caller) = caller {
                let port = field(&body, "port").and_then(|p| p.parse::<u16>().ok()).unwrap_or(proto::DEFAULT_PORT);
                entries.lock().unwrap().remove(&(caller, port));
            }
            respond(&mut s, "200 OK", "text/plain", "ok")
        }
        ("GET", "/") => respond(&mut s, "200 OK", "text/plain; charset=utf-8", "Tutti: public directory. See /list."),
        _ => respond(&mut s, "404 Not Found", "text/plain", ""),
    }
}

fn field<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    body.lines().find_map(|l| l.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// Addresses the keeper of the directory has shut out: one per line in the file
/// named by TUTTI_DIRECTORY_BLOCK, read again at every announce.
fn blocked(ip: &IpAddr) -> bool {
    std::env::var("TUTTI_DIRECTORY_BLOCK")
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|text| text.lines().any(|l| l.trim().parse::<IpAddr>().ok().as_ref() == Some(ip)))
        .unwrap_or(false)
}

fn announce(entries: &Entries, caller: IpAddr, body: &str) -> &'static str {
    if blocked(&caller) {
        entries.lock().unwrap().retain(|k, _| k.0 != caller);
        return "refused";
    }
    let Some(port) = field(body, "port").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p >= 1024) else { return "refused" };
    let key = (caller, port);
    let now = Instant::now();
    // A relay on the directory's own network is listed under the outside address it
    // says it has, and checked where it is: the router may not loop back.
    let local = private(&caller);
    // TUTTI_DIRECTORY_LAN=1: a directory for one network, which lists its relays where they are.
    let host = if local && std::env::var("TUTTI_DIRECTORY_LAN").map(|v| v == "1").unwrap_or(false) {
        caller
    } else if local {
        match field(body, "public").and_then(|v| v.parse::<IpAddr>().ok()).filter(|ip| ip.is_ipv4() && !private(ip)) {
            Some(ip) => ip,
            None => return "unreachable",
        }
    } else {
        caller
    };
    let rooms: Vec<(u32, String, String)> = body
        .lines()
        .filter_map(|l| l.strip_prefix("room="))
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let n = parts.next()?.parse::<u32>().ok()?.min(99);
            let name = proto::tidy(parts.next()?, 64);
            let about = proto::tidy(parts.next().unwrap_or(""), proto::MAX_COMMENT);
            (!name.is_empty() && !name.starts_with(proto::PROTECTED)).then_some((n, name, about))
        })
        .take(MAX_ROOMS)
        .collect();

    let verify = {
        let mut all = entries.lock().unwrap();
        all.retain(|_, e| now.duration_since(e.seen) < FORGET_AFTER);
        if let Some(e) = all.get(&key) {
            // Too eager: the earlier answer stands.
            if now.duration_since(e.last_announce) < Duration::from_secs(5) {
                return if e.reachable { "listed" } else { "unreachable" };
            }
        } else {
            let mine = all.keys().filter(|k| k.0 == caller).count();
            if all.len() >= MAX_RELAYS || mine >= if local { 8 } else { 2 } {
                return "refused";
            }
        }
        let e = all.entry(key).or_insert_with(|| Entry {
            host,
            port,
            name: String::new(),
            about: String::new(),
            version: String::new(),
            musicians: 0,
            rooms: Vec::new(),
            seen: now,
            verified: None,
            reachable: false,
            last_announce: now,
        });
        e.host = host;
        e.name = proto::tidy(field(body, "name").unwrap_or(""), MAX_RELAY_NAME);
        e.about = proto::tidy(field(body, "about").unwrap_or(""), MAX_ABOUT);
        e.version = proto::tidy(field(body, "version").unwrap_or(""), 16);
        e.musicians = field(body, "musicians").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0).min(999);
        e.rooms = rooms;
        e.seen = now;
        e.last_announce = now;
        e.verified.map(|t| now.duration_since(t) >= VERIFY_EVERY).unwrap_or(true) || !e.reachable
    };
    if verify {
        // Outside the lock: this waits for the relay's answer.
        // A relay on our own network: through the router if it loops back, else where it is.
        let ok = probe(SocketAddr::new(host, port)) || (local && probe(SocketAddr::new(caller, port)));
        if let Some(e) = entries.lock().unwrap().get_mut(&key) {
            e.reachable = ok;
            e.verified = Some(Instant::now());
        }
        return if ok { "listed" } else { "unreachable" };
    }
    "listed"
}

fn list(all: &mut HashMap<(IpAddr, u16), Entry>) -> String {
    let now = Instant::now();
    all.retain(|_, e| now.duration_since(e.seen) < FORGET_AFTER);
    let mut shown: Vec<&Entry> = all.values().filter(|e| e.reachable).collect();
    shown.sort_by(|a, b| (b.rooms.len().min(1), b.musicians, &a.name).cmp(&(a.rooms.len().min(1), a.musicians, &b.name)));
    let relays: Vec<String> = shown
        .iter()
        .map(|e| {
            let rooms: Vec<String> =
                e.rooms.iter().map(|(n, name, about)| format!("{{\"name\":{},\"about\":{},\"count\":{n}}}", json(name), json(about))).collect();
            format!(
                "{{\"host\":{},\"port\":{},\"name\":{},\"about\":{},\"version\":{},\"musicians\":{},\"rooms\":[{}]}}",
                json(&e.host.to_string()),
                e.port,
                json(&e.name),
                json(&e.about),
                json(&e.version),
                e.musicians,
                rooms.join(",")
            )
        })
        .collect();
    format!("{{\"relays\":[{}]}}", relays.join(","))
}
