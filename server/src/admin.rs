//! Administration page: a small HTTP server on its own thread.
//!
//! Enabled only when `TUTTI_ADMIN_PASSWORD` is set. HTTP Basic authentication
//! (user `admin`); put it behind a TLS reverse proxy before exposing it
//! outside the local network. Changes go through POST with an `X-Tutti`
//! header, which another site cannot send on the visitor's behalf.

use crate::{State, BLOCK_FOR};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("admin.html");
// The texts of the page in every language, built by tools/relay_i18n.py.
pub const LANG: &str = include_str!("admin_lang.js");

fn page() -> String {
    PAGE.replace("/*TUTTI_RELAY_LANG*/", LANG)
}

pub fn spawn(state: Arc<Mutex<State>>) {
    let Some(password) = std::env::var("TUTTI_ADMIN_PASSWORD").ok().filter(|p| !p.is_empty()) else {
        println!("admin page disabled (TUTTI_ADMIN_PASSWORD not set)");
        return;
    };
    let port: u16 = std::env::var("TUTTI_ADMIN_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(4880);
    let bind = std::env::var("TUTTI_ADMIN_BIND").unwrap_or_else(|_| "0.0.0.0".into());
    let listener = match TcpListener::bind((bind.as_str(), port)) {
        Ok(l) => l,
        Err(e) => {
            println!("admin page unavailable on {bind}:{port}: {e}");
            return;
        }
    };
    println!("admin page on http://{bind}:{port}/ (user: admin)");
    let password = Arc::new(password);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (state, password) = (state.clone(), password.clone());
            std::thread::spawn(move || {
                let _ = serve(stream, &state, &password);
            });
        }
    });
}

fn serve(mut s: TcpStream, state: &Mutex<State>, password: &str) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut buf = vec![0u8; 8192];
    let mut len = 0;
    while !buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
        if len == buf.len() {
            return respond(&mut s, "431 Request Header Fields Too Large", "text/plain", "", "");
        }
        match s.read(&mut buf[len..])? {
            0 => return Ok(()),
            n => len += n,
        }
    }
    let head = String::from_utf8_lossy(&buf[..len]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let header = |name: &str| -> Option<&str> {
        head.split("\r\n").skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    };

    let authorized = header("authorization")
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(base64_decode)
        .map(|d| same(&d, format!("admin:{password}").as_bytes()))
        .unwrap_or(false);
    // The page itself holds no information: it is given to anyone, and asks for the
    // password when it reads the relay's state. (The relay's own window gives it for the user.)
    if method == "GET" && target.split('?').next() == Some("/") {
        return respond(&mut s, "200 OK", "text/html; charset=utf-8", "", &page());
    }
    if !authorized {
        if header("authorization").is_some() {
            std::thread::sleep(Duration::from_millis(700));
        }
        return respond(
            &mut s,
            "401 Unauthorized",
            "text/plain; charset=utf-8",
            "WWW-Authenticate: Basic realm=\"Tutti\", charset=\"UTF-8\"\r\n",
            "Mot de passe requis.",
        );
    }

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let param = |name: &str| -> Option<String> {
        query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| percent_decode(v))
        })
    };
    match (method, path) {
        ("GET", "/") => respond(&mut s, "200 OK", "text/html; charset=utf-8", "", &page()),
        ("GET", "/api/state") => {
            let body = snapshot(&state.lock().unwrap());
            respond(&mut s, "200 OK", "application/json", "", &body)
        }
        ("POST", _) if header("x-tutti").is_none() => {
            respond(&mut s, "403 Forbidden", "text/plain", "", "")
        }
        ("POST", "/api/kick") => {
            // Excludes every connection coming from the address of this musician.
            let (room, id) = (param("room").unwrap_or_default(), param("id").and_then(|i| i.parse::<u8>().ok()));
            let mut st = state.lock().unwrap();
            let ip = st.peers.iter().find(|(_, p)| p.room == room && Some(p.id) == id).map(|(a, _)| a.ip());
            if let Some(ip) = ip {
                st.peers.retain(|a, _| a.ip() != ip);
                st.banned.insert(ip, Instant::now() + BLOCK_FOR);
                println!("admin: excluded {ip}");
            }
            respond(&mut s, "200 OK", "application/json", "", "{}")
        }
        ("POST", "/api/close") => {
            let room = param("room").unwrap_or_default();
            let mut st = state.lock().unwrap();
            st.peers.retain(|_, p| p.room != room);
            st.closed_rooms.insert(room.clone(), Instant::now() + BLOCK_FOR);
            println!("admin: closed room '{room}'");
            respond(&mut s, "200 OK", "application/json", "", "{}")
        }
        ("POST", "/api/listing") => {
            // The keeper declares the relay public or private, with a name and a few words.
            let mut st = state.lock().unwrap();
            let public = param("public").as_deref() == Some("1");
            st.listing.set(public, &param("name").unwrap_or_default(), &param("about").unwrap_or_default());
            println!("admin: relay declared {}", if public { "public" } else { "private" });
            respond(&mut s, "200 OK", "application/json", "", "{}")
        }
        ("POST", "/api/update") => {
            match param("auto") {
                // "Check now".
                _ if param("check").is_some() => tutti_update::check_now(),
                // The keeper lets the relay update itself when it is empty, or not.
                Some(auto) => state.lock().unwrap().listing.set_auto_update(auto == "1"),
                // The keeper asks for the new version now, musicians or not.
                None => match tutti_update::status().1 {
                    "auto" => {
                        println!("admin: update asked");
                        std::thread::spawn(|| {
                            // Already in place (musicians were in when it arrived), or fetched now.
                            if tutti_update::status().2 == "done" || tutti_update::apply() {
                                std::thread::sleep(std::time::Duration::from_millis(1200));
                                tutti_update::restart();
                            }
                        });
                    }
                    // In the relay's own window the page cannot open a browser; this program can.
                    "manual" if std::env::var("TUTTI_KEEPER").is_ok() => tutti_update::open_link(),
                    _ => {}
                },
            }
            respond(&mut s, "200 OK", "application/json", "", "{}")
        }
        ("POST", "/api/unblock") => {
            let mut st = state.lock().unwrap();
            if let Some(ip) = param("ip").and_then(|i| i.parse::<IpAddr>().ok()) {
                st.banned.remove(&ip);
            }
            if let Some(room) = param("room") {
                st.closed_rooms.remove(&room);
            }
            respond(&mut s, "200 OK", "application/json", "", "{}")
        }
        _ => respond(&mut s, "404 Not Found", "text/plain", "", ""),
    }
}

fn respond(s: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &str) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    )
}

fn snapshot(st: &State) -> String {
    let now = Instant::now();
    let mut peers: Vec<_> = st.peers.iter().collect();
    peers.sort_by(|a, b| (&a.1.room, a.1.id).cmp(&(&b.1.room, b.1.id)));
    let peers: Vec<String> = peers
        .iter()
        .map(|(addr, p)| {
            format!(
                "{{\"room\":{},\"id\":{},\"name\":{},\"instrument\":{},\"addr\":{},\"since\":{},\"pps\":{},\"kbps\":{},\
                 \"packets\":{},\"lost_ms\":{:.1},\"sent_ms\":{:.0},\"echo\":{},\"send_only\":{},\"group\":{},\"active\":{},\"opus\":{},\"rx_loss\":{:.1},\"sealed\":{},\"knocking\":{}}}",
                json(&p.room),
                p.id,
                json(&p.name),
                json(tutti_proto::INSTRUMENTS[p.instrument.min(tutti_proto::INSTRUMENT_MAX) as usize]),
                json(&addr.to_string()),
                now.duration_since(p.since).as_secs(),
                p.pps,
                p.bps / 1000,
                p.packets,
                p.lost_samples as f64 / 48.0,
                p.samples as f64 / 48.0,
                p.echo,
                p.send_only,
                p.group,
                p.active,
                p.opus,
                p.rx_loss as f32 / 2.0,
                p.sealed,
                p.knocking
            )
        })
        .collect();
    let left = |until: &Instant| until.saturating_duration_since(now).as_secs();
    let banned: Vec<String> =
        st.banned.iter().map(|(ip, u)| format!("{{\"ip\":{},\"left\":{}}}", json(&ip.to_string()), left(u))).collect();
    let closed: Vec<String> =
        st.closed_rooms.iter().map(|(r, u)| format!("{{\"room\":{},\"left\":{}}}", json(r), left(u))).collect();
    let listing = format!(
        "{{\"public\":{},\"name\":{},\"about\":{},\"status\":{}}}",
        st.listing.public,
        json(&st.listing.name),
        json(&st.listing.about),
        json(st.listing.status)
    );
    let rooms: Vec<String> = st
        .rooms
        .iter()
        .filter(|(_, r)| r.public)
        .map(|(name, r)| format!("{{\"room\":{},\"about\":{}}}", json(name), json(&r.about)))
        .collect();
    let net = &st.net;
    let address = net.local.or_else(crate::net::local_ip).map(|ip| ip.to_string());
    let (upnp, detail) = match &net.upnp {
        crate::net::Upnp::Off => ("off", String::new()),
        crate::net::Upnp::Searching => ("searching", String::new()),
        crate::net::Upnp::Open => ("open", String::new()),
        crate::net::Upnp::NoGateway => ("none", String::new()),
        crate::net::Upnp::Refused(why) => ("refused", why.clone()),
    };
    let text = |v: Option<String>| v.map(|s| json(&s)).unwrap_or_else(|| "null".into());
    let net_json = format!(
        "{{\"upnp\":{},\"detail\":{},\"external\":{},\"source\":{},\"gateway\":{},\"shared\":{}}}",
        json(upnp),
        json(&detail),
        text(net.external.clone()),
        json(net.source),
        text(net.gateway.map(|g| g.to_string())),
        net.shared
    );
    format!(
        "{{\"update\":{},\"auto_update\":{},\"listing\":{},\"rooms\":[{}],\"net\":{},\"addresses\":[{}],\"port\":{},\"version\":{},\"uptime\":{},\"relayed\":{},\"peers\":[{}],\"banned\":[{}],\"closed\":[{}]}}",
        tutti_update::status_json(),
        st.listing.auto_update,
        listing,
        rooms.join(","),
        net_json,
        address.map(|a| json(&a)).unwrap_or_default(),
        st.port,
        json(env!("CARGO_PKG_VERSION")),
        now.duration_since(st.started).as_secs(),
        st.relayed,
        peers.join(","),
        banned.join(","),
        closed.join(",")
    )
}

pub fn json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Comparison whose duration does not depend on where the inputs differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    diff == 0
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim().bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
