//! Command-line companion: list devices, run the engine without a window,
//! or run a "bot" that needs no sound card and measures the network path.

use std::collections::HashMap;
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use tutti_core::{proto, Config, Engine, InputCfg};

fn opt(args: &[String], key: &str) -> Option<String> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1).cloned())
}
fn flag(args: &[String], key: &str) -> bool {
    args.iter().any(|a| a == key)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let server = opt(&args, "--server").unwrap_or_else(|| "127.0.0.1".into());
    let room = opt(&args, "--room").unwrap_or_else(|| "local".into());
    let name = opt(&args, "--name").unwrap_or_else(|| "cli".into());
    let secs: f32 = opt(&args, "--secs").and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let frame: usize = opt(&args, "--frame").and_then(|s| s.parse().ok()).unwrap_or(128);

    match args.first().map(String::as_str) {
        Some("devices") => {
            for h in tutti_core::hosts() {
                let (ins, outs) = tutti_core::devices(Some(&h));
                println!("[{h}]");
                ins.iter().for_each(|d| println!("  entrée : {d}"));
                outs.iter().for_each(|d| println!("  sortie : {d}"));
            }
        }
        // For the publisher: the key that signs the releases, and the signed manifest.
        Some("update-key") => {
            let Some(file) = args.get(1) else { return };
            if !std::path::Path::new(file).exists() {
                let (private, _) = tutti_update::new_key();
                std::fs::write(file, private).expect("key file");
            }
            let private = std::fs::read_to_string(file).unwrap_or_default();
            println!("{}", tutti_update::public_of(private.trim()).unwrap_or_default());
        }
        Some("sign") => {
            let (Some(key), Some(body), Some(out)) = (args.get(1), args.get(2), args.get(3)) else { return };
            let private = std::fs::read_to_string(key).unwrap_or_default();
            let text = tutti_update::sign(&std::fs::read_to_string(body).expect("manifest body"), private.trim()).expect("key");
            assert!(tutti_update::parse(&text, tutti_update::PUBLIC_KEY).is_some(), "this key is not the one the programs trust");
            std::fs::write(out, text).expect("manifest");
        }
        Some("newkey") => {
            // A fresh secret for a protected room, and the door (wire name) it leads to.
            let mut secret = [0u8; 16];
            tutti_core::crypto::random(&mut secret);
            let room = tutti_core::crypto::RoomKey::new(secret);
            println!("{} {}", room.text(), room.wire_room);
        }
        Some("knock") => {
            let door = opt(&args, "--door").unwrap_or_default();
            let k = tutti_core::knock::Knocker::start(&server, &door, &name).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1)
            });
            let t0 = Instant::now();
            let mut last = None;
            while t0.elapsed().as_secs_f32() < secs {
                let now = k.state();
                if last.as_ref() != Some(&now) {
                    println!("{now:?}");
                    last = Some(now.clone());
                }
                if !matches!(now, tutti_core::knock::State::Waiting { .. }) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Some("ui") => {
            // The console page without a window: open the printed address in a browser.
            let ui = tutti_ui::start(4811, &opt(&args, "--platform").unwrap_or_else(|| "desktop".into())).expect("serveur local");
            println!("{}", ui.url());
            std::thread::sleep(Duration::from_secs_f32(if secs == 10.0 { 86_400.0 } else { secs }));
        }
        Some("bot") => bot(&server, &room, &name, secs, frame, flag(&args, "--echo"), !flag(&args, "--no-redundancy"), opt(&args, "--instrument").and_then(|s| s.parse().ok()).unwrap_or(proto::INSTRUMENT_OTHER), opt(&args, "--file"), &args),
        Some("run") => {
            let cfg = Config {
                server,
                room,
                name,
                echo: flag(&args, "--echo"),
                frame,
                redundancy: !flag(&args, "--no-redundancy"),
                host: opt(&args, "--host"),
                input: opt(&args, "--input"),
                output: opt(&args, "--output"),
                out_pair: opt(&args, "--out-pair").and_then(|s| s.parse().ok()).unwrap_or(0),
                channels: opt(&args, "--channels")
                    .map(|v| {
                        v.split(',')
                            .filter_map(|c| {
                                let (n, label) = c.split_once(':').unwrap_or((c, ""));
                                Some(InputCfg {
                                    channel: n.trim().parse::<usize>().ok()?,
                                    name: label.to_string(),
                                    instrument: proto::INSTRUMENT_OTHER,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_else(|| Config::default().channels),
                buffer: opt(&args, "--buffer").and_then(|s| s.parse().ok()),
                codec: tutti_core::Codec::parse(&opt(&args, "--codec").unwrap_or_default()),
                key: opt(&args, "--key"),
                owner: flag(&args, "--owner"),
                room_wish: opt(&args, "--public").map(|about| (true, about)),
            };
            let engine = match Engine::start(cfg) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let s = &engine.shared;
            s.set_master(opt(&args, "--gain").and_then(|g| g.parse().ok()).unwrap_or(1.0));
            println!("{} | entrée : {} | sortie : {}", engine.host_name, engine.input_name, engine.output_name);
            let t0 = Instant::now();
            while t0.elapsed().as_secs_f32() < secs {
                std::thread::sleep(Duration::from_secs(1));
                println!(
                    "connecté={} ping={:?} ms | {:?} niveau {} pertes salon {} % | blocs entrée/sortie {}/{} éch. | envoyés {} reçus {} | entrées {:?}",
                    s.connected.load(Relaxed),
                    s.rtt_ms(),
                    s.tx_params(),
                    s.tx_level.load(Relaxed),
                    s.room_loss.load(Relaxed) as f32 / 2.0,
                    s.in_block.load(Relaxed),
                    s.out_block.load(Relaxed),
                    s.sent.load(Relaxed),
                    s.received.load(Relaxed),
                    (0..s.inputs.len()).map(|i| (s.inputs[i].name.clone(), (s.take_in_peak(i) * 100000.0).round() / 100000.0)).collect::<Vec<_>>()
                );
                for k in s.knock_list() {
                    println!("   ? {} demande à entrer (code {})", k.name, k.code);
                    if flag(&args, "--accept-all") {
                        s.answer_knock(k.id, true);
                    } else if flag(&args, "--refuse-all") {
                        s.answer_knock(k.id, false);
                    }
                }
                for p in s.peer_views() {
                    println!(
                        "   #{} {:<20} niveau {:.3} tampon {:.1} ms (réserve {:.1}) coupures {} perdu {:.0} ms",
                        p.id, p.name, p.peak, p.buffer_ms, p.reserve_ms, p.underruns, p.lost_ms
                    );
                }
            }
        }
        _ => {
            println!("tutti-cli devices");
            println!("tutti-cli ui [--platform android]   (affiche l'adresse de la console)");
            println!("tutti-cli run --server HOTE[:PORT] --room SALON --name NOM [--echo] [--secs N] [--gain G] [--host H] [--buffer N] [--channels 0:Basse,1:Guitare] [--codec auto|opus|pcm] [--key CLÉ [--owner [--accept-all|--refuse-all]]] [--public COMMENTAIRE]");
            println!("tutti-cli newkey   |   tutti-cli knock --server HOTE --door ~PORTE --name NOM [--secs N]");
            println!("tutti-cli bot --server HOTE[:PORT] --room SALON --name NOM [--echo] [--secs N] [--frame 64|128] [--instrument 0-6] [--file MORCEAU] [--codec opus] [--kbps N] [--drop P] [--report P]");
        }
    }
}

#[derive(Default)]
struct Source {
    packets: u64,
    last_arrival: Option<Instant>,
    gaps_us: Vec<u32>,
    next_ts: Option<u32>,
    lost_samples: u64,
    samples: u64,
    opus: bool,
    nonzero: bool,
}

/// Sends a 440 Hz tone (or, with --file, a song decoded to 48 kHz mono and looped) at the
/// exact packet rate and reports what comes back.
fn bot(server: &str, room: &str, name: &str, secs: f32, frame: usize, echo: bool, redundancy: bool, instrument: u8, file: Option<String>, args: &[String]) {
    // --codec pcm|opus (default pcm), --kbps N, --drop P (ignore P % of what arrives, to
    // play the part of a bad link), --report P (tell the server we lose P %).
    let opus = opt(args, "--codec").as_deref() == Some("opus");
    let kbps: u32 = opt(args, "--kbps").and_then(|s| s.parse().ok()).unwrap_or(112);
    let drop_pct: f32 = opt(args, "--drop").and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let report: Option<f32> = opt(args, "--report").and_then(|s| s.parse().ok());
    let frame = if opus { tutti_core::codec::opus_frame_for(frame) } else { frame };
    let mut tx = tutti_core::codec::Tx::new();
    let mut decoders: HashMap<u8, tutti_core::codec::Receiver> = HashMap::new();
    let mut decoded: Vec<i16> = Vec::new();
    let mut rng = 0x2545_F491u32;
    let (mut worst_seen, mut bytes_in) = (0u8, 0u64);
    let song: Option<Vec<i16>> = file.map(|f| {
        let bytes = std::fs::read(&f).expect("fichier illisible");
        tutti_core::track::decode(bytes, &f).expect("décodage")
    });
    let mut song_pos = 0usize;
    let target = if server.contains(':') { server.to_string() } else { format!("{server}:{}", proto::DEFAULT_PORT) };
    let addr = target.to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4())).expect("serveur introuvable");
    let sock = UdpSocket::bind("0.0.0.0:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    // --key SECRET: a protected room; everything is sealed like the engine does.
    let room_key = opt(args, "--key").map(|k| tutti_core::crypto::RoomKey::parse(&k).expect("clé illisible"));
    let (sealer, cipher) = (room_key.as_ref().map(|k| k.sealer()), room_key.as_ref().map(|k| k.cipher()));
    let wire = room_key.as_ref().map(|k| k.wire_room.clone()).unwrap_or_else(|| room.to_string());
    let hello = proto::hello(if echo { proto::FLAG_ECHO } else { 0 }, &wire, name, 0, instrument, room_key.as_ref().map(|k| k.gate));
    let mut opened: Vec<u8> = Vec::new();
    let mut refused = 0u64;

    let start = Instant::now();
    let period = Duration::from_nanos(frame as u64 * 1_000_000_000 / proto::SAMPLE_RATE as u64);
    let mut next_send = start;
    let mut next_ping = start;
    let mut next_hello = start;
    let (mut token, mut phase) = (0u32, 0f32);
    let mut bytes_out = 0u64;
    let mut sources: HashMap<u8, Source> = HashMap::new();
    let mut rtts: Vec<u32> = Vec::new();
    let mut roster: Vec<(u8, u8, String)> = Vec::new();
    let mut sent = 0u64;
    let mut buf = [0u8; 2048];

    while start.elapsed().as_secs_f32() < secs {
        while let Ok((len, from)) = sock.recv_from(&mut buf) {
            if from != addr || len < 2 || buf[0] != proto::MAGIC {
                continue;
            }
            let p = &buf[..len];
            let p: &[u8] = match (&cipher, p[1]) {
                (Some(c), proto::ERELAY) if len > proto::RELAY_PCM => {
                    opened.clear();
                    opened.extend_from_slice(&p[..proto::RELAY_PCM - 1]);
                    if !c.open(tutti_core::crypto::D_AUDIO, proto::u32_at(p, 3).unwrap(), &p[proto::RELAY_PCM..], &mut opened) {
                        refused += 1;
                        continue;
                    }
                    opened[1] = if opened[proto::RELAY_PCM - 1] == proto::OPUS { proto::ORELAY } else { proto::RELAY };
                    opened[proto::RELAY_PCM - 1] = p[proto::RELAY_PCM - 1];
                    &opened
                }
                (_, proto::ERELAY) | (Some(_), proto::RELAY | proto::ORELAY) => {
                    refused += 1;
                    continue;
                }
                _ => p,
            };
            let len = p.len();
            match p[1] {
                proto::WELCOME if len >= 7 => token = proto::u32_at(p, 3).unwrap(),
                proto::PONG => {
                    if let Some(t) = proto::u64_at(p, 2) {
                        rtts.push((start.elapsed().as_micros() as u64 - t) as u32);
                    }
                    worst_seen = worst_seen.max(p.get(10).copied().unwrap_or(0));
                }
                proto::ORELAY if len > proto::ORELAY_BODY + 2 => {
                    rng ^= rng << 13;
                    rng ^= rng >> 17;
                    rng ^= rng << 5;
                    if (rng % 10_000) as f32 / 100.0 < drop_pct {
                        continue;
                    }
                    bytes_in += len as u64;
                    let now = Instant::now();
                    let s = sources.entry(p[2]).or_default();
                    s.packets += 1;
                    s.opus = true;
                    if let Some(last) = s.last_arrival {
                        s.gaps_us.push(now.duration_since(last).as_micros() as u32);
                    }
                    s.last_arrival = Some(now);
                    let Some((prev, cur)) = proto::opus_parts(&p[proto::ORELAY_BODY..]) else { continue };
                    if !decoders.contains_key(&p[2]) {
                        decoders.insert(p[2], tutti_core::codec::Receiver::new().expect("décodeur"));
                    }
                    if let Some((_, lost)) = decoders.get_mut(&p[2]).unwrap().accept(proto::u32_at(p, 3).unwrap(), prev, cur, &mut decoded) {
                        s.lost_samples += lost as u64;
                        s.samples += decoded.len() as u64;
                        s.nonzero |= decoded.iter().any(|v| v.unsigned_abs() > 200);
                    }
                }
                proto::ROSTER => roster = proto::parse_roster(p),
                proto::RELAY if len > proto::RELAY_PCM => {
                    let now = Instant::now();
                    let s = sources.entry(p[2]).or_default();
                    let pts = proto::u32_at(p, 3).unwrap();
                    let n = ((len - proto::RELAY_PCM) / 2) as u32;
                    bytes_in += len as u64;
                    s.packets += 1;
                    s.nonzero |= p[proto::RELAY_PCM..].iter().any(|b| *b != 0);
                    if let Some(last) = s.last_arrival {
                        s.gaps_us.push(now.duration_since(last).as_micros() as u32);
                    }
                    s.last_arrival = Some(now);
                    if let Some(expect) = s.next_ts {
                        let hole = pts.wrapping_sub(expect) as i32;
                        if hole > 0 {
                            s.lost_samples += hole as u64;
                        }
                    }
                    let end = pts.wrapping_add(n);
                    s.samples += n as u64;
                    if s.next_ts.map(|e| end.wrapping_sub(e) as i32 > 0).unwrap_or(true) {
                        s.next_ts = Some(end);
                    }
                }
                _ => {}
            }
        }

        let now = Instant::now();
        if token == 0 {
            if now >= next_hello {
                next_hello = now + Duration::from_millis(300);
                let _ = sock.send_to(&hello, addr);
            }
            next_send = now;
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        if now >= next_ping {
            next_ping = now + Duration::from_millis(100);
            let mut ping = vec![proto::MAGIC, proto::PING];
            ping.extend_from_slice(&token.to_le_bytes());
            ping.extend_from_slice(&(start.elapsed().as_micros() as u64).to_le_bytes());
            let lost: u64 = sources.values().map(|s| s.lost_samples).sum();
            let all: u64 = sources.values().map(|s| s.samples).sum::<u64>().max(1);
            ping.push((report.unwrap_or(lost as f32 * 100.0 / all as f32) * 2.0).min(255.0) as u8);
            let _ = sock.send_to(&ping, addr);
        }
        if now >= next_send {
            next_send += period;
            let cur: Vec<i16> = (0..frame)
                .map(|_| {
                    if let Some(song) = &song {
                        song_pos = (song_pos + 1) % song.len();
                        return (song[song_pos] as f32 * 0.7) as i16;
                    }
                    phase = (phase + 440.0 / proto::SAMPLE_RATE as f32).fract();
                    ((phase * std::f32::consts::TAU).sin() * 8000.0) as i16
                })
                .collect();
            let mut pk = Vec::new();
            let mut built = tx.build(token, &cur, redundancy, opus.then_some(kbps * 1000), &mut pk);
            if let (true, Some(sealer)) = (built, &sealer) {
                let (kind, ts) = (pk[1], proto::u32_at(&pk, proto::AUDIO_TS).unwrap());
                let mut sealed = vec![proto::MAGIC, proto::EAUDIO];
                sealed.extend_from_slice(&pk[2..proto::AUDIO_PCM]);
                pk[proto::AUDIO_PCM - 1] = kind;
                sealer.seal(tutti_core::crypto::D_AUDIO, ts, &pk[proto::AUDIO_PCM - 1..], &mut sealed);
                pk = sealed;
                built = true;
            }
            if built && sock.send_to(&pk, addr).is_ok() {
                sent += 1;
                bytes_out += pk.len() as u64;
            }
        } else {
            std::thread::yield_now();
        }
    }
    let mut bye = vec![proto::MAGIC, proto::BYE];
    bye.extend_from_slice(&token.to_le_bytes());
    let _ = sock.send_to(&bye, addr);

    let pct = |v: &mut Vec<u32>, q: f32| -> f32 {
        if v.is_empty() {
            return f32::NAN;
        }
        v.sort_unstable();
        v[((v.len() - 1) as f32 * q) as usize] as f32 / 1000.0
    };
    println!("[{name}] salon '{room}' sur {addr} : {sent} paquets envoyés ({} éch., {:.2} ms)", frame, frame as f32 / 48.0);
    let secs_run = start.elapsed().as_secs_f32().max(0.1);
    println!(
        "[{name}] {} : envoi {:.0} kbit/s, réception {:.0} kbit/s (hors en-têtes IP/UDP) ; pire perte annoncée par le salon {:.1} %",
        if opus { format!("Opus {kbps} kbit/s") } else { "PCM".to_string() },
        bytes_out as f32 * 8.0 / 1000.0 / secs_run,
        bytes_in as f32 * 8.0 / 1000.0 / secs_run,
        worst_seen as f32 / 2.0
    );
    if room_key.is_some() || refused > 0 {
        println!("[{name}] salon {} ; paquets audio refusés (illisibles ou non chiffrés) : {refused}", if room_key.is_some() { "protégé" } else { "ouvert" });
    }
    println!("[{name}] présents : {:?}", roster);
    println!(
        "[{name}] aller-retour serveur : min {:.2} ms, médiane {:.2} ms, p99 {:.2} ms, max {:.2} ms ({} mesures)",
        pct(&mut rtts, 0.0), pct(&mut rtts, 0.5), pct(&mut rtts, 0.99), pct(&mut rtts, 1.0), rtts.len()
    );
    for (id, s) in sources.iter_mut() {
        println!(
            "[{name}] reçu de #{id} ({}) : {} paquets, son {}, perdu {:.1} ms ; écart entre paquets médiane {:.2} ms, p99 {:.2} ms, max {:.2} ms",
            if s.opus { "Opus" } else { "PCM" },
            s.packets,
            if s.nonzero { "présent" } else { "absent" },
            s.lost_samples as f32 / 48.0,
            pct(&mut s.gaps_us, 0.5), pct(&mut s.gaps_us, 0.99), pct(&mut s.gaps_us, 1.0)
        );
    }
}
