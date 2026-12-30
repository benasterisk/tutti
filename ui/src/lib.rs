//! The user interface of Tutti is a web page (`web/`), the same on every
//! platform. This crate serves it on 127.0.0.1 together with a small JSON API
//! that drives the engine. The audio never goes through the page: the page
//! only draws the console and sends the musician's gestures.
//!
//! The API is reachable from this machine only, and every call must carry the
//! session key given in the page's address, so another program's web page
//! cannot drive the engine.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tutti_core::{proto, Config, Engine, InputCfg, Shared};

const INDEX: &str = include_str!("../web/index.html");
const CSS: &str = include_str!("../web/app.css");
const JS: &str = include_str!("../web/app.js");
const FONTS: &str = include_str!("../web/fonts.css");
const LANG: &str = include_str!("../web/lang.js");

pub struct Ui {
    pub port: u16,
    pub key: String,
}

impl Ui {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?k={}", self.port, self.key)
    }
}

enum Cmd {
    Join(Box<Config>, Sender<Result<(), String>>),
    Leave(Sender<()>),
}

struct Live {
    shared: Arc<Shared>,
    config: Config,
    host: String,
    input: String,
    output: String,
}

struct Hub {
    tx: Mutex<Sender<Cmd>>,
    live: Mutex<Option<Live>>,
    key: String,
    platform: String,
    /// When the detached video window last asked for pictures.
    video_seen: Mutex<Option<std::time::Instant>>,
    /// A request to enter a protected room, while it is pending.
    knock: Mutex<Option<tutti_core::knock::Knocker>>,
}

/// Starts the local server and the engine thread. `platform` is "desktop" or
/// "android"; the page adapts its audio settings to it.
pub fn start(preferred_port: u16, platform: &str) -> std::io::Result<Ui> {
    // A fixed port keeps the page's saved settings from one launch to the next.
    let listener = TcpListener::bind(("127.0.0.1", preferred_port)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    let port = listener.local_addr()?.port();
    let key = random_key();
    // Looks for a new version, now and then; the join screen offers it.
    tutti_update::watch();
    let (tx, rx) = channel::<Cmd>();
    let hub = Arc::new(Hub { tx: Mutex::new(tx), live: Mutex::new(None), key: key.clone(), platform: platform.into(), video_seen: Mutex::new(None), knock: Mutex::new(None) });

    // The engine lives on its own thread: audio streams must stay on the thread that opened them.
    let engine_hub = hub.clone();
    std::thread::Builder::new().name("tutti-engine".into()).spawn(move || {
        let mut engine: Option<Engine> = None;
        for cmd in rx {
            match cmd {
                Cmd::Join(config, reply) => {
                    *engine_hub.live.lock().unwrap() = None;
                    engine = None;
                    let result = Engine::start(*config).map(|e| {
                        *engine_hub.live.lock().unwrap() = Some(Live {
                            shared: e.shared.clone(),
                            config: e.config.clone(),
                            host: e.host_name.clone(),
                            input: e.input_name.clone(),
                            output: e.output_name.clone(),
                        });
                        engine = Some(e);
                    });
                    let _ = reply.send(result);
                }
                Cmd::Leave(reply) => {
                    *engine_hub.live.lock().unwrap() = None;
                    engine = None;
                    let _ = reply.send(());
                }
            }
        }
        drop(engine);
    })?;

    std::thread::Builder::new().name("tutti-ui".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &hub);
            });
        }
    })?;
    Ok(Ui { port, key })
}

fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for _ in 0..2 {
        let h = std::collections::hash_map::RandomState::new().build_hasher().finish();
        out.push_str(&format!("{h:016x}"));
    }
    out
}

fn serve(mut s: TcpStream, hub: &Hub) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_nodelay(true).ok();
    let mut buf = vec![0u8; 65536];
    let mut len = 0;
    let head_end = loop {
        if let Some(i) = buf[..len].windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if len == buf.len() {
            return respond(&mut s, "431 Too Large", "text/plain", "");
        }
        match s.read(&mut buf[len..])? {
            0 => return Ok(()),
            n => len += n,
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let header = |name: &str| -> Option<&str> {
        head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    };
    // Only this machine, addressed as itself (defeats DNS rebinding).
    let host = header("host").unwrap_or("");
    if !(host.starts_with("127.0.0.1") || host.starts_with("localhost")) {
        return respond(&mut s, "403 Forbidden", "text/plain", "");
    }
    let want: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    // Only an authorised track upload may be large.
    let upload = path == "/api/track/load" && header("x-tutti-key") == Some(hub.key.as_str());
    if want > if upload { 400 << 20 } else { 64 << 10 } {
        return respond(&mut s, "413 Too Large", "text/plain", "");
    }
    let mut body = buf[head_end..len].to_vec();
    body.reserve(want.saturating_sub(body.len()));
    let mut chunk = vec![0u8; 256 << 10];
    while body.len() < want {
        match s.read(&mut chunk)? {
            0 => break,
            n => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(want);

    // Set TUTTI_UI_DIR to a folder holding the three files to edit the page without rebuilding.
    let asset = |name: &str, built_in: &str| -> String {
        std::env::var("TUTTI_UI_DIR")
            .ok()
            .and_then(|d| std::fs::read_to_string(std::path::Path::new(&d).join(name)).ok())
            .unwrap_or_else(|| built_in.to_string())
    };
    match (method, path) {
        ("GET", "/") => return respond(&mut s, "200 OK", "text/html; charset=utf-8", &asset("index.html", INDEX)),
        ("GET", "/app.css") => return respond(&mut s, "200 OK", "text/css; charset=utf-8", &asset("app.css", CSS)),
        ("GET", "/fonts.css") => return respond(&mut s, "200 OK", "text/css; charset=utf-8", &asset("fonts.css", FONTS)),
        ("GET", "/lang.js") => return respond(&mut s, "200 OK", "text/javascript; charset=utf-8", &asset("lang.js", LANG)),
        ("GET", "/app.js") => return respond(&mut s, "200 OK", "text/javascript; charset=utf-8", &asset("app.js", JS)),
        _ => {}
    }
    if !path.starts_with("/api/") {
        return respond(&mut s, "404 Not Found", "text/plain", "");
    }
    if header("x-tutti-key") != Some(hub.key.as_str()) {
        return respond(&mut s, "403 Forbidden", "text/plain", "");
    }
    let param = |name: &str| -> Option<String> {
        query.split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=')).map(percent_decode)
    };
    // Camera pictures: raw JPEG in, raw JPEG out.
    if (method, path) == ("POST", "/api/video") {
        if let Some(live) = hub.live.lock().unwrap().as_ref() {
            live.shared.send_video(body);
        }
        return respond(&mut s, "200 OK", "application/json", "{}");
    }
    if (method, path) == ("GET", "/api/video") {
        let id = param("id").and_then(|i| i.parse::<u8>().ok()).unwrap_or(0);
        let frame = hub.live.lock().unwrap().as_ref().and_then(|l| l.shared.video_of(id));
        return match frame {
            Some((_, jpeg)) => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    jpeg.len()
                );
                s.write_all(head.as_bytes())?;
                s.write_all(&jpeg)
            }
            None => respond(&mut s, "404 Not Found", "text/plain", ""),
        };
    }
    if (method, path) == ("GET", "/api/videos") {
        // For the detached video window: who has a picture. Unlike /api/state this
        // reads no meter, so it takes nothing away from the console.
        *hub.video_seen.lock().unwrap() = Some(std::time::Instant::now());
        let mut tiles: Vec<Value> = Vec::new();
        if let Some(live) = hub.live.lock().unwrap().as_ref() {
            let s = &live.shared;
            let mut names: Vec<(u8, String)> = s.peers.lock().unwrap().iter().map(|(id, p)| (*id, p.name.clone())).collect();
            names.sort();
            for (id, name) in names {
                if let Some((n, _)) = s.video_of(id) {
                    tiles.push(json!({"id": id, "name": name, "video": n}));
                }
            }
            if let Some((n, _)) = s.video_of(0) {
                tiles.push(json!({"id": 0, "name": s.inputs[0].name, "video": n}));
            }
        }
        return respond(&mut s, "200 OK", "application/json", &json!({"tiles": tiles}).to_string());
    }
    if (method, path) == ("GET", "/api/qr") {
        // An invitation as a picture, for a phone to scan.
        let text = param("text").unwrap_or_default();
        return match qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L) {
            Ok(code) if text.len() <= 600 => {
                let svg = code.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).quiet_zone(true).build();
                respond(&mut s, "200 OK", "image/svg+xml", &svg)
            }
            _ => respond(&mut s, "400 Bad Request", "text/plain", ""),
        };
    }
    if (method, path) == ("POST", "/api/track/load") {
        // The file itself is the body: decode it to 48 kHz mono, then put it on the deck.
        let name = param("name").unwrap_or_else(|| "piste".into());
        let shared = hub.live.lock().unwrap().as_ref().map(|l| l.shared.clone());
        let out = match shared {
            None => json!({"ok": false, "error": "Rejoignez d'abord un salon."}),
            Some(shared) => match tutti_core::track::decode(body, &name) {
                Ok(pcm) => {
                    let title: String = name.rsplit_once('.').map(|(n, _)| n).unwrap_or(&name).chars().take(22).collect();
                    shared.load_track(title, pcm);
                    json!({"ok": true})
                }
                Err(e) => json!({"ok": false, "error": e}),
            },
        };
        return respond(&mut s, "200 OK", "application/json", &out.to_string());
    }
    let input: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let out = match (method, path) {
        ("GET", "/api/state") => state(hub),
        ("GET", "/api/devices") => {
            let host = param("host").filter(|h| !h.is_empty());
            let input = param("input").filter(|h| !h.is_empty());
            let output = param("output").filter(|h| !h.is_empty());
            let (inputs, outputs) = tutti_core::devices(host.as_deref());
            let (in_names, out_names) = tutti_core::channel_names(host.as_deref(), input.as_deref());
            json!({
                "in_names": in_names,
                "out_names": out_names,
                "out_channels": tutti_core::output_channels(host.as_deref(), output.as_deref()),
                "hosts": tutti_core::hosts(),
                "inputs": inputs,
                "outputs": outputs,
                "channels": tutti_core::input_channels(host.as_deref(), input.as_deref()),
            })
        }
        ("POST", "/api/knock") => {
            // Ask to enter a protected room whose secret we do not hold; "cancel" gives up.
            let mut knock = hub.knock.lock().unwrap();
            *knock = None;
            if input["cancel"].as_bool() == Some(true) {
                json!({"ok": true})
            } else {
                let text = |k: &str| input[k].as_str().unwrap_or("").trim().to_string();
                let name = Some(text("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Musicien".into());
                match tutti_core::knock::Knocker::start(&text("server"), &text("door"), &name) {
                    Ok(k) => {
                        *knock = Some(k);
                        json!({"ok": true})
                    }
                    Err(e) => json!({"ok": false, "error": e}),
                }
            }
        }
        ("POST", "/api/admit") => {
            if let (Some(live), Some(id)) = (hub.live.lock().unwrap().as_ref(), input["id"].as_u64()) {
                live.shared.answer_knock(id as u8, input["accept"].as_bool() == Some(true));
            }
            json!({"ok": true})
        }
        ("POST", "/api/join") => {
            *hub.knock.lock().unwrap() = None;
            let (reply, wait) = channel();
            let _ = hub.tx.lock().unwrap().send(Cmd::Join(Box::new(config_from(&input)), reply));
            match wait.recv_timeout(Duration::from_secs(20)) {
                Ok(Ok(())) => json!({"ok": true}),
                Ok(Err(e)) => json!({"ok": false, "error": e}),
                Err(_) => json!({"ok": false, "error": "Le moteur audio ne répond pas."}),
            }
        }
        ("POST", "/api/leave") => {
            let (reply, wait) = channel();
            let _ = hub.tx.lock().unwrap().send(Cmd::Leave(reply));
            let _ = wait.recv_timeout(Duration::from_secs(5));
            json!({"ok": true})
        }
        ("POST", "/api/peer") => {
            if let (Some(live), Some(id)) = (hub.live.lock().unwrap().as_ref(), input["id"].as_u64()) {
                live.shared.with_peer(id as u8, |p| {
                    if let Some(v) = input["gain"].as_f64() {
                        p.gain = (v as f32).clamp(0.0, 2.0);
                    }
                    if let Some(v) = input["pan"].as_f64() {
                        p.pan = (v as f32).clamp(-1.0, 1.0);
                    }
                    if let Some(v) = input["mute"].as_bool() {
                        p.mute = v;
                    }
                    if let Some(v) = input["solo"].as_bool() {
                        p.solo = v;
                    }
                });
            }
            json!({"ok": true})
        }
        ("POST", "/api/input") => {
            if let Some(live) = hub.live.lock().unwrap().as_ref() {
                if let (Some(i), Some(m)) = (input["index"].as_u64(), input["mute"].as_bool()) {
                    if let Some(x) = live.shared.inputs.get(i as usize) {
                        x.mute.store(m, Relaxed);
                    }
                }
            }
            json!({"ok": true})
        }
        ("POST", "/api/track") => {
            if let Some(live) = hub.live.lock().unwrap().as_ref() {
                if input["action"].as_str() == Some("unload") {
                    live.shared.unload_track();
                } else {
                    let mut t = live.shared.track.lock().unwrap();
                    match input["action"].as_str() {
                        Some("play") => t.playing = !t.pcm.is_empty(),
                        Some("pause") => t.playing = false,
                        Some("stop") => {
                            t.playing = false;
                            t.pos = 0;
                        }
                        _ => {}
                    }
                    if let Some(v) = input["loop"].as_bool() {
                        t.looping = v;
                    }
                    if let Some(v) = input["gain"].as_f64() {
                        t.gain = (v as f32).clamp(0.0, 2.0);
                    }
                    if let Some(v) = input["seek"].as_f64() {
                        t.pos = ((v.max(0.0) * 48_000.0) as usize).min(t.pcm.len().saturating_sub(1));
                    }
                }
            }
            json!({"ok": true})
        }
        ("GET", "/api/directory") => {
            // The public relays and rooms, read from the directory by this program:
            // the page itself talks to nobody but this program.
            let (host, port, prefix) = proto::http::directory();
            match proto::http::request(&host, port, "GET", &format!("{prefix}/list"), "") {
                Some((200, body)) => serde_json::from_str::<Value>(&body)
                    .ok()
                    .filter(|v| v["relays"].is_array())
                    .map(|v| json!({"ok": true, "relays": v["relays"]}))
                    .unwrap_or_else(|| json!({"ok": false})),
                _ => json!({"ok": false}),
            }
        }
        ("POST", "/api/update") => {
            // One click: the new version is fetched, checked against its signed
            // manifest, put in place, and the program starts again. Where it cannot
            // replace itself, the person's browser opens on the file instead.
            match tutti_update::status().1 {
                // "Check now" in the updates drawer.
                _ if input["check"].as_bool() == Some(true) => tutti_update::check_now(),
                "auto" => {
                    std::thread::spawn(|| {
                        if tutti_update::apply() {
                            std::thread::sleep(Duration::from_millis(1200));
                            tutti_update::restart();
                        }
                    });
                }
                "manual" => tutti_update::open_link(),
                _ => {}
            }
            json!({"ok": true})
        }
        ("POST", "/api/room") => {
            // The room's master lists it in the public directory, or takes it out.
            if let Some(live) = hub.live.lock().unwrap().as_ref() {
                live.shared.set_room(input["public"].as_bool().unwrap_or(false), input["about"].as_str().unwrap_or(""));
            }
            json!({"ok": true})
        }
        ("POST", "/api/say") => {
            if let (Some(live), Some(text)) = (hub.live.lock().unwrap().as_ref(), input["text"].as_str()) {
                live.shared.say(text);
            }
            json!({"ok": true})
        }
        ("POST", "/api/mix") => {
            if let Some(live) = hub.live.lock().unwrap().as_ref() {
                if let Some(v) = input["master"].as_f64() {
                    live.shared.set_master((v as f32).clamp(0.0, 2.0));
                }
                if let Some(v) = input["monitor"].as_f64() {
                    live.shared.set_monitor((v as f32).clamp(0.0, 2.0));
                }
                if let Some(v) = input["jitter_auto"].as_bool() {
                    live.shared.jitter_auto.store(v, Relaxed);
                }
                if let Some(v) = input["jitter_ms"].as_f64() {
                    live.shared.jitter_manual.store((v.clamp(1.0, 100.0) * 48.0) as u32, Relaxed);
                }
            }
            json!({"ok": true})
        }
        _ => return respond(&mut s, "404 Not Found", "text/plain", ""),
    };
    respond(&mut s, "200 OK", "application/json", &out.to_string())
}

fn respond(s: &mut TcpStream, status: &str, kind: &str, body: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body.as_bytes())
}

fn config_from(v: &Value) -> Config {
    let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let optional = |k: &str| Some(text(k)).filter(|s| !s.is_empty());
    let mut channels: Vec<InputCfg> = v["channels"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|c| InputCfg {
                    channel: c["channel"].as_u64().unwrap_or(0) as usize,
                    name: c["name"].as_str().unwrap_or("").trim().to_string(),
                    instrument: c["instrument"].as_u64().unwrap_or(proto::INSTRUMENT_OTHER as u64) as u8,
                })
                .collect()
        })
        .unwrap_or_default();
    if channels.is_empty() {
        channels = Config::default().channels;
    }
    Config {
        server: text("server"),
        room: Some(text("room")).filter(|s| !s.is_empty()).unwrap_or_else(|| "local".into()),
        name: Some(text("name")).filter(|s| !s.is_empty()).unwrap_or_else(|| "Musicien".into()),
        echo: v["echo"].as_bool().unwrap_or(false),
        frame: v["frame"].as_u64().unwrap_or(128) as usize,
        redundancy: v["redundancy"].as_bool().unwrap_or(true),
        host: optional("host"),
        input: optional("input"),
        output: optional("output"),
        out_pair: v["out_pair"].as_u64().unwrap_or(0) as usize,
        channels,
        buffer: v["buffer"].as_u64().filter(|b| *b > 0).map(|b| b as u32),
        codec: tutti_core::Codec::parse(v["codec"].as_str().unwrap_or("auto")),
        key: optional("key"),
        owner: v["owner"].as_bool().unwrap_or(false),
        room_wish: v["room_public"].as_bool().map(|public| (public, v["room_about"].as_str().unwrap_or("").to_string())),
    }
}

fn state(hub: &Hub) -> Value {
    let guard = hub.live.lock().unwrap();
    let Some(live) = guard.as_ref() else {
        use tutti_core::knock::State;
        let knock = match hub.knock.lock().unwrap().as_ref().map(|k| k.state()) {
            None => Value::Null,
            Some(State::Waiting { code }) => json!({"state": "waiting", "code": code}),
            Some(State::Admitted { key }) => json!({"state": "admitted", "key": key}),
            Some(State::Denied) => json!({"state": "denied"}),
            Some(State::Failed(why)) => json!({"state": "failed", "error": why}),
        };
        let update = serde_json::from_str::<Value>(&tutti_update::status_json()).unwrap_or(Value::Null);
        return json!({"joined": false, "platform": hub.platform, "version": env!("CARGO_PKG_VERSION"), "knock": knock, "update": update});
    };
    let s = &live.shared;
    let inputs: Vec<Value> = s
        .inputs
        .iter()
        .enumerate()
        .map(|(i, x)| {
            json!({
                "index": i,
                "name": x.name,
                "channel": x.channel,
                "instrument": x.instrument,
                "peak": s.take_in_peak(i),
                "mute": x.mute.load(Relaxed),
            })
        })
        .collect();
    let peers: Vec<Value> = s
        .peer_views()
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id, "name": p.name, "instrument": p.instrument, "gain": p.gain, "pan": p.pan,
                "mute": p.mute, "solo": p.solo, "peak": p.peak, "buffer_ms": p.buffer_ms,
                "reserve_ms": p.reserve_ms, "underruns": p.underruns, "lost_ms": p.lost_ms, "mine": p.mine, "video": p.video,
            })
        })
        .collect();
    let track = if s.track_loaded() {
        let t = s.track.lock().unwrap();
        json!({
            "name": t.name, "pos": t.pos as f32 / 48_000.0, "duration": t.pcm.len() as f32 / 48_000.0,
            "playing": t.playing, "loop": t.looping, "gain": t.gain, "peak": s.take_track_peak(),
        })
    } else {
        Value::Null
    };
    let (tx_frame, tx_bitrate) = s.tx_params();
    let (relay_public, relay_lan) = s.relay_addrs();
    let (relay_listed, room_listed, room_master, room_about) = s.room_state();
    let lines = s.chat_lines();
    let chat: Vec<Value> = lines
        .iter()
        .skip(lines.len().saturating_sub(60))
        .map(|l| json!({"seq": l.seq, "name": l.name, "text": l.text, "mine": l.mine}))
        .collect();
    json!({
        "chat": chat,
        "track": track,
        "joined": true,
        "platform": hub.platform,
        "version": env!("CARGO_PKG_VERSION"),
        "update": serde_json::from_str::<Value>(&tutti_update::status_json()).unwrap_or(Value::Null),
        "connected": s.connected.load(Relaxed),
        "secure": s.secure(),
        "owner": s.host,
        "door": s.wire_room(),
        "relay_public": relay_public,
        "relay_lan": relay_lan,
        "relay_listed": relay_listed,
        "room_listed": room_listed,
        "room_master": room_master,
        "room_about": room_about,
        "key": live.config.key,
        "knocks": s.knock_list().iter().map(|k| json!({"id": k.id, "name": k.name, "code": k.code})).collect::<Vec<_>>(),
        "video_window": hub.video_seen.lock().unwrap().map(|t| t.elapsed() < Duration::from_millis(1500)).unwrap_or(false),
        "room": live.config.room,
        "server": live.config.server,
        "echo": live.config.echo,
        "host": live.host,
        "input": live.input,
        "output": live.output,
        "rtt_ms": s.rtt_ms(),
        "in_ms": s.in_block.load(Relaxed) as f32 / 48.0,
        "out_ms": s.out_block.load(Relaxed) as f32 / 48.0,
        "frame_ms": tx_frame as f32 / 48.0,
        "codec": match s.codec { tutti_core::Codec::Pcm => "pcm", tutti_core::Codec::Opus => "opus", tutti_core::Codec::Auto => "auto" },
        "kbps": tx_bitrate.map(|b| b / 1000).unwrap_or(768),
        "level": s.tx_level.load(Relaxed),
        "room_loss": s.room_loss.load(Relaxed) as f32 / 2.0,
        "my_loss": s.my_loss.load(Relaxed) as f32 / 2.0,
        "master": s.master(),
        "monitor": s.monitor(),
        "out_peak": s.take_out_peak(),
        "jitter_auto": s.jitter_auto.load(Relaxed),
        "jitter_ms": s.jitter_manual.load(Relaxed) as f32 / 48.0,
        "inputs": inputs,
        "peers": peers,
    })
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
