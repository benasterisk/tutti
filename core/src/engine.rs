use crate::audio;
use crate::codec::{self, Codec};
use crate::crypto::{self, RoomKey, Sealer};
use crate::jitter::JitterBuf;
use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};

/// Size of the ring that carries our own inputs to our headphones (a power of two).
const MON_SIZE: usize = 8192;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tutti_proto as proto;

/// One input channel of the sound card, sent as its own musician.
#[derive(Clone, Debug)]
pub struct InputCfg {
    pub channel: usize,
    /// Name in the room; empty = the player's name.
    pub name: String,
    /// Index into `proto::INSTRUMENTS`.
    pub instrument: u8,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// `host` or `host:port`.
    pub server: String,
    pub room: String,
    pub name: String,
    /// Ask the server to send our own audio back (to rehearse alone and hear the real delay).
    pub echo: bool,
    /// Samples per datagram: 64 (1.3 ms), 128 (2.7 ms) or 256 (5.3 ms).
    pub frame: usize,
    /// Repeat the previous frame in each datagram, so one lost datagram costs nothing.
    pub redundancy: bool,
    /// Audio system (WASAPI, ASIO, CoreAudio, ALSA, JACK); `None` for the default.
    pub host: Option<String>,
    pub input: Option<String>,
    pub output: Option<String>,
    /// Which pair of output channels plays the mix: 0 for channels 1-2, 1 for 3-4, and so on.
    pub out_pair: usize,
    /// A bass and a guitar plugged into the same sound card are two entries here.
    pub channels: Vec<InputCfg>,
    /// Requested device buffer in samples; `None` lets the driver decide.
    pub buffer: Option<u32>,
    /// Opus (adaptive or fixed) or plain PCM.
    pub codec: Codec,
    /// The secret of a protected room, as written in its invitation; `None` for an open room.
    pub key: Option<String>,
    /// This device created the room: it is asked to accept those who knock.
    pub owner: bool,
    /// Wished for the room when this device is its master: listed in the public
    /// directory, with a few words about it. `None` leaves the room as it is.
    pub room_wish: Option<(bool, String)>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            server: String::new(),
            room: "local".into(),
            name: "Musicien".into(),
            echo: false,
            frame: 128,
            redundancy: true,
            host: None,
            input: None,
            output: None,
            out_pair: 0,
            channels: vec![InputCfg { channel: 0, name: String::new(), instrument: proto::INSTRUMENT_OTHER }],
            buffer: None,
            codec: Codec::Auto,
            key: None,
            owner: false,
            room_wish: None,
        }
    }
}

/// Someone waiting at the door of our protected room.
#[derive(Clone)]
pub struct Knock {
    pub id: u8,
    pub name: String,
    /// Four digits that the person can read out, to be sure of who it is.
    pub code: String,
    public: [u8; 32],
    seen: Instant,
}

pub struct Peer {
    pub name: String,
    pub instrument: u8,
    pub jb: JitterBuf,
    pub gain: f32,
    /// -1 (left) to 1 (right).
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub peak: f32,
}

/// What a user interface needs to draw one remote player.
#[derive(Clone, Debug)]
pub struct PeerView {
    pub id: u8,
    pub name: String,
    pub instrument: u8,
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub peak: f32,
    pub buffer_ms: f32,
    pub reserve_ms: f32,
    pub underruns: u32,
    pub lost_ms: f32,
    /// One of our own inputs coming back from the server (echo mode).
    pub mine: bool,
    /// Counter of the newest picture received from this musician (0 = no video).
    pub video: u64,
}

/// One sent input channel.
pub struct InputState {
    pub name: String,
    pub channel: usize,
    pub instrument: u8,
    token: AtomicU32,
    pub id: AtomicU8,
    peak: AtomicU32,
    pub mute: AtomicBool,
}

/// The backing track of this client, if one is loaded.
#[derive(Default)]
pub struct TrackState {
    /// 48 kHz mono.
    pub pcm: Arc<Vec<i16>>,
    pub name: String,
    /// Next sample to play.
    pub pos: usize,
    pub playing: bool,
    pub looping: bool,
    /// Level in our own headphones; the others set theirs on their console.
    pub gain: f32,
}

/// One line of the room's chat.
#[derive(Clone, Debug)]
pub struct ChatLine {
    pub seq: u64,
    pub name: String,
    pub text: String,
    pub mine: bool,
}

#[derive(Default)]
struct ChatBox {
    lines: std::collections::VecDeque<ChatLine>,
    seq: u64,
    /// Typed here, not yet handed to the network thread.
    outbox: Vec<String>,
    /// (sender, message number) already shown: each message is sent several times.
    seen: std::collections::VecDeque<(u8, u16)>,
}

pub struct Shared {
    chat: Mutex<ChatBox>,
    /// Last picture received from each musician: (counter, JPEG, when).
    video_in: Mutex<HashMap<u8, (u64, Arc<Vec<u8>>, Instant)>>,
    /// Picture of our camera waiting to be sent (only the newest is kept).
    video_out: Mutex<Option<Vec<u8>>>,
    pub peers: Mutex<HashMap<u8, Peer>>,
    pub inputs: Vec<InputState>,
    pub track: Mutex<TrackState>,
    track_loaded: AtomicBool,
    track_token: AtomicU32,
    track_id: AtomicU8,
    track_peak: AtomicU32,
    running: AtomicBool,
    pub connected: AtomicBool,
    /// Round trip to the server in microseconds (0 = unknown).
    pub rtt_us: AtomicU32,
    master: AtomicU32,
    /// Level of our own inputs in our own headphones, without the network (0 = off).
    monitor: AtomicU32,
    /// Our inputs summed, written by the capture callback and read by the playback one.
    mon_ring: Vec<AtomicU32>,
    mon_w: AtomicUsize,
    out_peak: AtomicU32,
    /// Samples per device callback, as observed.
    pub in_block: AtomicU32,
    pub out_block: AtomicU32,
    pub jitter_auto: AtomicBool,
    /// Reserve in samples when `jitter_auto` is off.
    pub jitter_manual: AtomicU32,
    pub sent: AtomicU64,
    pub received: AtomicU64,
    pub codec: Codec,
    /// Samples per PCM datagram, and per Opus frame at the best level.
    pcm_frame: usize,
    opus_base: usize,
    /// How far the Opus settings have been lowered (0 = best); see `codec::level_params`.
    pub tx_level: AtomicU8,
    /// Highest loss reported by the others in the room, in half percents.
    pub room_loss: AtomicU8,
    /// What we lose on reception ourselves, in half percents.
    pub my_loss: AtomicU8,
    /// Set in a protected room: everything we send is sealed with it.
    room_key: Option<RoomKey>,
    /// The room's name for the relay (not the one the musicians see, in a protected room).
    wire_room: String,
    pub host: bool,
    knocks: Mutex<Vec<Knock>>,
    /// Devices refused during this session.
    denied: Mutex<Vec<[u8; 32]>>,
    /// Messages for one member, waiting for the network thread: (to, data).
    signals: Mutex<Vec<(u8, Vec<u8>)>>,
    /// How the relay says it is reached: (from the Internet, from its own network).
    relay_addrs: Mutex<(String, String)>,
    /// What the relay says of the room: (relay public, room public, master's id, comment).
    room_state: Mutex<(bool, bool, u8, String)>,
    /// What this device wants for the room, sent while it is the master.
    room_wish: Mutex<Option<(bool, String)>>,
}

impl Shared {
    /// The room's name on the wire: what an invitation "with approval" points to.
    pub fn wire_room(&self) -> &str {
        &self.wire_room
    }
    /// The relay's addresses for invitations: (public, local), empty when unknown.
    pub fn relay_addrs(&self) -> (String, String) {
        self.relay_addrs.lock().unwrap().clone()
    }
    /// (relay public, room public, this device is the room's master, comment).
    pub fn room_state(&self) -> (bool, bool, bool, String) {
        let s = self.room_state.lock().unwrap();
        let me = self.inputs[0].id.load(Relaxed);
        (s.0, s.1, me != 0 && s.2 == me, s.3.clone())
    }
    /// The master declares the room public or private, with a comment.
    pub fn set_room(&self, public: bool, about: &str) {
        *self.room_wish.lock().unwrap() = Some((public, proto::tidy(about, proto::MAX_COMMENT)));
    }
    pub fn secure(&self) -> bool {
        self.room_key.is_some()
    }
    /// Those knocking right now (they repeat their request every second).
    pub fn knock_list(&self) -> Vec<Knock> {
        self.knocks.lock().unwrap().iter().filter(|k| k.seen.elapsed() < Duration::from_secs(4)).cloned().collect()
    }
    /// The creator's decision: hand the room's secret to that device, or not.
    pub fn answer_knock(&self, id: u8, accept: bool) {
        let Some(key) = &self.room_key else { return };
        let mut knocks = self.knocks.lock().unwrap();
        let Some(at) = knocks.iter().position(|k| k.id == id) else { return };
        let knock = knocks.remove(at);
        drop(knocks);
        let data = if accept {
            crypto::admit(key, &knock.public)
        } else {
            self.denied.lock().unwrap().push(knock.public);
            vec![crypto::SIG_DENY]
        };
        self.signals.lock().unwrap().push((id, data));
    }
    /// What the sent streams use right now: (samples per frame, Opus bit rate or `None` for PCM).
    pub fn tx_params(&self) -> (usize, Option<u32>) {
        match self.codec {
            Codec::Pcm => (self.pcm_frame, None),
            Codec::Opus => {
                let (f, b) = codec::level_params(0, self.opus_base);
                (f, Some(b))
            }
            Codec::Auto => {
                let (f, b) = codec::level_params(self.tx_level.load(Relaxed), self.opus_base);
                (f, Some(b))
            }
        }
    }
    pub fn master(&self) -> f32 {
        f32::from_bits(self.master.load(Relaxed))
    }
    pub fn monitor(&self) -> f32 {
        f32::from_bits(self.monitor.load(Relaxed))
    }
    pub fn set_monitor(&self, v: f32) {
        self.monitor.store(v.to_bits(), Relaxed);
    }
    pub fn set_master(&self, v: f32) {
        self.master.store(v.to_bits(), Relaxed);
    }
    /// Peak of input `i` since the last call.
    pub fn take_in_peak(&self, i: usize) -> f32 {
        self.inputs.get(i).map(|x| f32::from_bits(x.peak.swap(0, Relaxed))).unwrap_or(0.0)
    }
    /// Peak of the mix sent to the headphones since the last call.
    pub fn take_out_peak(&self) -> f32 {
        f32::from_bits(self.out_peak.swap(0, Relaxed))
    }
    /// Is this room id one of our own inputs, or our backing track?
    pub fn is_mine(&self, id: u8) -> bool {
        self.inputs.iter().any(|x| x.token.load(Relaxed) != 0 && x.id.load(Relaxed) == id)
            || (self.track_token.load(Relaxed) != 0 && self.track_id.load(Relaxed) == id)
    }
    /// Hands a camera picture (a JPEG) to the video thread.
    pub fn send_video(&self, jpeg: Vec<u8>) {
        if !jpeg.is_empty() && jpeg.len() <= proto::VIDEO_MAX {
            // Kept under id 0 as well, for the video window to show us to ourselves.
            let mut seen = self.video_in.lock().unwrap();
            let n = seen.get(&0).map(|f| f.0 + 1).unwrap_or(1);
            seen.insert(0, (n, Arc::new(jpeg.clone()), Instant::now()));
            drop(seen);
            *self.video_out.lock().unwrap() = Some(jpeg);
        }
    }
    /// The newest picture of a musician, if one arrived in the last three seconds.
    pub fn video_of(&self, id: u8) -> Option<(u64, Arc<Vec<u8>>)> {
        let v = self.video_in.lock().unwrap();
        v.get(&id).filter(|f| f.2.elapsed() < Duration::from_secs(3)).map(|f| (f.0, f.1.clone()))
    }
    /// Says something to the room.
    pub fn say(&self, text: &str) {
        let mut text = text.trim().to_string();
        while text.len() > proto::MAX_CHAT {
            text.pop();
        }
        if !text.is_empty() {
            self.chat.lock().unwrap().outbox.push(text);
        }
    }
    /// The last lines of the chat, oldest first.
    pub fn chat_lines(&self) -> Vec<ChatLine> {
        self.chat.lock().unwrap().lines.iter().cloned().collect()
    }
    /// Puts a decoded track (48 kHz mono) on the deck, stopped at the start.
    pub fn load_track(&self, name: String, pcm: Vec<i16>) {
        let mut t = self.track.lock().unwrap();
        let gain = if t.gain > 0.0 { t.gain } else { 1.0 };
        *t = TrackState { pcm: Arc::new(pcm), name, pos: 0, playing: false, looping: t.looping, gain };
        // A new name needs a new registration with the server.
        self.track_loaded.store(false, Relaxed);
        drop(t);
        std::thread::sleep(Duration::from_millis(30));
        self.track_loaded.store(true, Relaxed);
    }
    pub fn unload_track(&self) {
        self.track_loaded.store(false, Relaxed);
        let mut t = self.track.lock().unwrap();
        let (looping, gain) = (t.looping, t.gain);
        *t = TrackState { looping, gain, ..Default::default() };
    }
    pub fn track_loaded(&self) -> bool {
        self.track_loaded.load(Relaxed)
    }
    pub fn take_track_peak(&self) -> f32 {
        f32::from_bits(self.track_peak.swap(0, Relaxed))
    }
    pub fn rtt_ms(&self) -> Option<f32> {
        match self.rtt_us.load(Relaxed) {
            0 => None,
            us => Some(us as f32 / 1000.0),
        }
    }
    pub fn with_peer(&self, id: u8, f: impl FnOnce(&mut Peer)) {
        if let Some(p) = self.peers.lock().unwrap().get_mut(&id) {
            f(p);
        }
    }
    /// Snapshot of the remote players; resets their peak meters.
    pub fn peer_views(&self) -> Vec<PeerView> {
        let block = self.out_block.load(Relaxed) as f32;
        let mut v: Vec<PeerView> = self
            .peers
            .lock()
            .unwrap()
            .iter_mut()
            .map(|(id, p)| PeerView {
                id: *id,
                name: p.name.clone(),
                instrument: p.instrument,
                gain: p.gain,
                pan: p.pan,
                mute: p.mute,
                solo: p.solo,
                peak: std::mem::take(&mut p.peak),
                buffer_ms: (p.jb.fill - block / 2.0).max(0.0) / 48.0,
                reserve_ms: p.jb.target as f32 / 48.0,
                underruns: p.jb.underruns,
                lost_ms: p.jb.lost as f32 / 48.0,
                mine: self.is_mine(*id),
                video: 0,
            })
            .collect();
        for p in v.iter_mut() {
            p.video = self.video_of(p.id).map(|f| f.0).unwrap_or(0);
        }
        v.sort_by_key(|p| p.id);
        v
    }
}

pub struct Engine {
    pub shared: Arc<Shared>,
    pub config: Config,
    pub input_name: String,
    pub output_name: String,
    pub host_name: String,
    socks: Vec<UdpSocket>,
    server: SocketAddr,
    net: Option<JoinHandle<()>>,
    // The audio streams; they stop when this is dropped.
    _audio: Box<dyn std::any::Any>,
}

pub(crate) fn resolve(server: &str) -> Result<SocketAddr, String> {
    if server.is_empty() {
        return Err("Indiquez l'adresse du serveur.".into());
    }
    let has_port = server.contains(':') && server.rsplit(':').next().map(|p| p.parse::<u16>().is_ok()).unwrap_or(false);
    let with_port = if has_port { server.to_string() } else { format!("{server}:{}", proto::DEFAULT_PORT) };
    with_port
        .to_socket_addrs()
        .map_err(|e| format!("Serveur introuvable ({with_port}) : {e}"))?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| format!("Pas d'adresse IPv4 pour {with_port}"))
}

impl Engine {
    pub fn start(mut config: Config) -> Result<Engine, String> {
        let server = resolve(config.server.trim())?;
        if config.channels.is_empty() {
            config.channels = Config::default().channels;
        }
        config.channels.truncate(8);
        config.frame = config.frame.clamp(32, 480);

        // One socket per sent channel: each is its own musician for the server.
        let mut socks = Vec::new();
        // ... plus one for the backing track, used only once a track is loaded.
        for i in 0..config.channels.len() + 1 {
            let s = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Réseau : {e}"))?;
            if i == 0 {
                s.set_read_timeout(Some(Duration::from_millis(100))).ok();
            } else {
                s.set_nonblocking(true).ok();
            }
            socks.push(s);
        }
        let clone_socks = |v: &Vec<UdpSocket>| -> Result<Vec<UdpSocket>, String> {
            v.iter().map(|s| s.try_clone().map_err(|e| format!("Réseau : {e}"))).collect()
        };

        let inputs: Vec<InputState> = config
            .channels
            .iter()
            .enumerate()
            .map(|(i, c)| InputState {
                name: match (c.name.trim(), i) {
                    ("", 0) => config.name.clone(),
                    ("", _) => format!("{} {}", config.name, i + 1),
                    (l, _) => l.to_string(),
                },
                channel: c.channel,
                instrument: c.instrument.min(proto::INSTRUMENT_MAX),
                token: AtomicU32::new(0),
                id: AtomicU8::new(0),
                peak: AtomicU32::new(0),
                mute: AtomicBool::new(false),
            })
            .collect();
        for s in &socks {
            crate::qos::mark_voice(s, server);
        }
        let room_key = match config.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            Some(text) => Some(RoomKey::parse(text).ok_or("Invitation illisible : la clé du salon est incorrecte.")?),
            None => None,
        };
        if room_key.is_none() && config.room.starts_with(proto::PROTECTED) {
            return Err("Ce nom de salon est réservé.".into());
        }
        let shared = Arc::new(Shared {
            chat: Mutex::new(ChatBox::default()),
            video_in: Mutex::new(HashMap::new()),
            video_out: Mutex::new(None),
            peers: Mutex::new(HashMap::new()),
            inputs,
            track: Mutex::new(TrackState { gain: 1.0, ..Default::default() }),
            track_loaded: AtomicBool::new(false),
            track_token: AtomicU32::new(0),
            track_id: AtomicU8::new(0),
            track_peak: AtomicU32::new(0),
            running: AtomicBool::new(true),
            connected: AtomicBool::new(false),
            rtt_us: AtomicU32::new(0),
            master: AtomicU32::new(1.0f32.to_bits()),
            monitor: AtomicU32::new(0),
            mon_ring: (0..MON_SIZE).map(|_| AtomicU32::new(0)).collect(),
            mon_w: AtomicUsize::new(0),
            out_peak: AtomicU32::new(0),
            in_block: AtomicU32::new(0),
            out_block: AtomicU32::new(0),
            jitter_auto: AtomicBool::new(true),
            jitter_manual: AtomicU32::new(256),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            codec: config.codec,
            pcm_frame: config.frame,
            opus_base: codec::opus_frame_for(config.frame),
            tx_level: AtomicU8::new(0),
            room_loss: AtomicU8::new(0),
            my_loss: AtomicU8::new(0),
            wire_room: room_key.as_ref().map(|k| k.wire_room.clone()).unwrap_or_else(|| config.room.clone()),
            host: config.owner && room_key.is_some(),
            room_key,
            knocks: Mutex::new(Vec::new()),
            denied: Mutex::new(Vec::new()),
            signals: Mutex::new(Vec::new()),
            relay_addrs: Mutex::new((String::new(), String::new())),
            room_state: Mutex::new((false, false, 0, String::new())),
            room_wish: Mutex::new(config.room_wish.clone().map(|(public, about)| (public, proto::tidy(&about, proto::MAX_COMMENT)))),
        });
        let sealer = || shared.room_key.as_ref().map(|k| k.sealer());
        let first_frame = shared.tx_params().0;
        let opus = config.codec != Codec::Pcm;

        let capture = Capture {
            server,
            shared: shared.clone(),
            redundancy: config.redundancy,
            lanes: clone_socks(&socks)?
                .into_iter()
                .take(shared.inputs.len())
                .enumerate()
                .map(|(i, sock)| Lane::new(sock, shared.inputs[i].channel, first_frame, opus, sealer()))
                .collect(),
        };
        let playback = Playback {
            server,
            redundancy: config.redundancy,
            deck: Lane::new(socks[socks.len() - 1].try_clone().map_err(|e| format!("Réseau : {e}"))?, 0, first_frame, opus, sealer()),
            shared: shared.clone(),
            left: Vec::with_capacity(4096),
            right: Vec::with_capacity(4096),
            tmp: Vec::with_capacity(4096),
            mon_r: 0,
            mon_primed: false,
        };

        let opened = audio::open(&config, capture, playback)?;

        let net = {
            let socks = clone_socks(&socks)?;
            let shared = shared.clone();
            let cfg = config.clone();
            std::thread::Builder::new()
                .name("tutti-net".into())
                .spawn(move || net_loop(socks, server, shared, cfg))
                .map_err(|e| e.to_string())?
        };

        {
            // Video: its own socket and thread, with no priority marking.
            let shared = shared.clone();
            let _ = std::thread::Builder::new().name("tutti-video".into()).spawn(move || video_loop(shared, server));
        }

        Ok(Engine {
            shared,
            input_name: opened.input,
            output_name: opened.output,
            host_name: opened.host,
            config,
            socks,
            server,
            net: Some(net),
            _audio: opened.keep,
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.running.store(false, Relaxed);
        let tokens = self.shared.inputs.iter().map(|i| &i.token).chain(std::iter::once(&self.shared.track_token));
        for (token, sock) in tokens.zip(&self.socks) {
            let token = token.swap(0, Relaxed);
            if token != 0 {
                let mut bye = vec![proto::MAGIC, proto::BYE];
                bye.extend_from_slice(&token.to_le_bytes());
                let _ = sock.send_to(&bye, self.server);
            }
        }
        if let Some(t) = self.net.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------- capture

/// Fed by the audio backend from its input callback.
pub(crate) struct Capture {
    server: SocketAddr,
    shared: Arc<Shared>,
    redundancy: bool,
    lanes: Vec<Lane>,
}

/// One sent channel: its own socket, its own packet stream.
struct Lane {
    sock: UdpSocket,
    channel: usize,
    acc: Vec<i16>,
    /// Samples wanted in `acc` before the next datagram goes out.
    need: usize,
    tx: codec::Tx,
    packet: Vec<u8>,
    /// In a protected room: seals each datagram, built in `sealed`.
    sealer: Option<Sealer>,
    sealed: Vec<u8>,
    peak: f32,
}

impl Capture {
    /// One frame of the device: `get(c)` is the sample of channel `c`, in -1..1.
    #[inline]
    pub(crate) fn push_frame(&mut self, channels: usize, get: impl Fn(usize) -> f32) {
        let mut sum = 0f32;
        for (i, lane) in self.lanes.iter_mut().enumerate() {
            let v = get(lane.channel.min(channels - 1));
            sum += v;
            lane.peak = lane.peak.max(v.abs());
            lane.acc.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
            if lane.acc.len() >= lane.need {
                let input = &self.shared.inputs[i];
                lane.send(input.token.load(Relaxed), input.mute.load(Relaxed), &self.shared, self.server, self.redundancy);
            }
        }
        // For the monitor: what we play, handed to the playback callback.
        let w = self.shared.mon_w.load(Relaxed);
        self.shared.mon_ring[w & (MON_SIZE - 1)].store(sum.to_bits(), Relaxed);
        self.shared.mon_w.store(w.wrapping_add(1), std::sync::atomic::Ordering::Release);
    }

    /// End of a device callback of `frames` frames.
    pub(crate) fn end_block(&mut self, frames: usize) {
        self.shared.in_block.store(frames as u32, Relaxed);
        for (lane, input) in self.lanes.iter_mut().zip(&self.shared.inputs) {
            let old = f32::from_bits(input.peak.load(Relaxed));
            input.peak.store(old.max(lane.peak).to_bits(), Relaxed);
            lane.peak = 0.0;
        }
    }
}

impl Lane {
    fn new(sock: UdpSocket, channel: usize, frame: usize, opus: bool, sealer: Option<Sealer>) -> Lane {
        let mut tx = codec::Tx::new();
        if opus {
            tx.warm_up();
        }
        Lane { sock, channel, acc: Vec::with_capacity(1024), need: frame, tx, packet: Vec::with_capacity(proto::MAX_DATAGRAM), sealer, sealed: Vec::with_capacity(proto::MAX_DATAGRAM), peak: 0.0 }
    }

    fn send(&mut self, token: u32, muted: bool, shared: &Shared, server: SocketAddr, redundancy: bool) {
        if muted {
            self.acc.fill(0);
        }
        let (next, opus) = shared.tx_params();
        if token == 0 {
            self.tx.skip(self.acc.len());
        } else if self.tx.build(token, &self.acc, redundancy, opus, &mut self.packet) {
            let datagram = match &self.sealer {
                Some(sealer) => {
                    // AUDIO or OPUS becomes EAUDIO: same token and timestamp in clear, then
                    // the kind and the body sealed; the timestamp is the nonce's counter.
                    let (kind, ts) = (self.packet[1], proto::u32_at(&self.packet, proto::AUDIO_TS).unwrap_or(0));
                    self.sealed.clear();
                    self.sealed.extend_from_slice(&[proto::MAGIC, proto::EAUDIO]);
                    self.sealed.extend_from_slice(&self.packet[2..proto::AUDIO_PCM]);
                    self.packet[proto::AUDIO_PCM - 1] = kind;
                    sealer.seal(crypto::D_AUDIO, ts, &self.packet[proto::AUDIO_PCM - 1..], &mut self.sealed);
                    &self.sealed
                }
                None => &self.packet,
            };
            if self.sock.send_to(datagram, server).is_ok() {
                shared.sent.fetch_add(1, Relaxed);
            }
        }
        self.acc.clear();
        // A change of level takes effect on a frame boundary.
        self.need = next;
    }
}

// --------------------------------------------------------------- playback

/// Called by the audio backend from its output callback.
pub(crate) struct Playback {
    server: SocketAddr,
    redundancy: bool,
    /// The backing track's packet stream: clocked here, by the sound card.
    deck: Lane,
    shared: Arc<Shared>,
    left: Vec<f32>,
    right: Vec<f32>,
    tmp: Vec<f32>,
    /// Where we are in the monitor ring, and whether enough is waiting there to play.
    mon_r: usize,
    mon_primed: bool,
}

impl Playback {
    /// Mixes `n` frames and returns the left and right channels.
    pub(crate) fn render(&mut self, n: usize) -> (&[f32], &[f32]) {
        self.left.clear();
        self.left.resize(n, 0.0);
        self.right.clear();
        self.right.resize(n, 0.0);
        self.tmp.resize(n, 0.0);
        let auto = self.shared.jitter_auto.load(Relaxed);
        let manual = self.shared.jitter_manual.load(Relaxed);
        {
            let mut peers = self.shared.peers.lock().unwrap();
            let any_solo = peers.values().any(|p| p.solo);
            for p in peers.values_mut() {
                p.jb.auto = auto;
                if !auto {
                    p.jb.target = manual;
                }
                p.jb.read(&mut self.tmp);
                let audible = !p.mute && (!any_solo || p.solo);
                let g = if audible { p.gain } else { 0.0 };
                // Constant-power pan, unity gain in the centre.
                let angle = (p.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
                let (gl, gr) = (g * angle.cos() * std::f32::consts::SQRT_2, g * angle.sin() * std::f32::consts::SQRT_2);
                let mut peak = p.peak;
                for ((l, r), s) in self.left.iter_mut().zip(self.right.iter_mut()).zip(&self.tmp) {
                    peak = peak.max(s.abs());
                    *l += s * gl;
                    *r += s * gr;
                }
                p.peak = peak;
            }
        }
        // The backing track: heard here at once, and sent to the room sample for sample.
        if let Ok(mut t) = self.shared.track.try_lock() {
            if t.playing && !t.pcm.is_empty() {
                let pcm = t.pcm.clone();
                let token = self.shared.track_token.load(Relaxed);
                let mut peak = 0f32;
                for i in 0..n {
                    if t.pos >= pcm.len() {
                        t.pos = 0;
                        if !t.looping {
                            t.playing = false;
                            break;
                        }
                    }
                    let s = pcm[t.pos];
                    t.pos += 1;
                    let v = s as f32 / 32768.0;
                    peak = peak.max(v.abs());
                    self.left[i] += v * t.gain;
                    self.right[i] += v * t.gain;
                    self.deck.acc.push(s);
                    if self.deck.acc.len() >= self.deck.need {
                        self.deck.send(token, false, &self.shared, self.server, self.redundancy);
                    }
                }
                let old = f32::from_bits(self.shared.track_peak.load(Relaxed));
                self.shared.track_peak.store(old.max(peak).to_bits(), Relaxed);
            }
        }

        // The monitor: our own inputs, straight from the card, with as little delay as the
        // two callbacks allow (about one input block).
        let g = self.shared.monitor();
        let w = self.shared.mon_w.load(std::sync::atomic::Ordering::Acquire);
        if g <= 0.0005 {
            self.mon_r = w;
            self.mon_primed = false;
        } else {
            let margin = (self.shared.in_block.load(Relaxed) as usize).clamp(32, 2048);
            let mut avail = w.wrapping_sub(self.mon_r);
            if avail > n + 2 * margin + 96 {
                // Too far behind (start, or a hiccup): jump forward rather than stay late.
                self.mon_r = w.wrapping_sub(n + margin);
                avail = n + margin;
            }
            if !self.mon_primed && avail >= n + margin {
                self.mon_primed = true;
            }
            if self.mon_primed {
                if avail < n {
                    self.mon_primed = false;
                } else {
                    for i in 0..n {
                        let v = f32::from_bits(self.shared.mon_ring[self.mon_r.wrapping_add(i) & (MON_SIZE - 1)].load(Relaxed)) * g;
                        self.left[i] += v;
                        self.right[i] += v;
                    }
                    self.mon_r = self.mon_r.wrapping_add(n);
                }
            }
        }

        let master = self.shared.master();
        let mut peak = 0f32;
        for (l, r) in self.left.iter_mut().zip(self.right.iter_mut()) {
            *l = (*l * master).clamp(-1.0, 1.0);
            *r = (*r * master).clamp(-1.0, 1.0);
            peak = peak.max(l.abs()).max(r.abs());
        }
        let old = f32::from_bits(self.shared.out_peak.load(Relaxed));
        self.shared.out_peak.store(old.max(peak).to_bits(), Relaxed);
        self.shared.out_block.store(n as u32, Relaxed);
        (&self.left, &self.right)
    }
}

// ---------------------------------------------------------------- network

fn net_loop(socks: Vec<UdpSocket>, server: SocketAddr, shared: Arc<Shared>, cfg: Config) {
    let start = Instant::now();
    // Several inputs of one card form a group: the server does not relay them to each other.
    let group = {
        use std::hash::{BuildHasher, Hasher};
        (std::collections::hash_map::RandomState::new().build_hasher().finish() as u32) | 1
    };
    let deck = socks.len() - 1; // the backing track's socket
    let gate = shared.room_key.as_ref().map(|k| k.gate);
    let cipher = shared.room_key.as_ref().map(|k| k.cipher());
    let chat_sealer = shared.room_key.as_ref().map(|k| k.sealer());
    let mut opened: Vec<u8> = Vec::with_capacity(2048);
    // Who is at the door, by room id (told by the roster).
    let mut knockers: HashMap<u8, String> = HashMap::new();
    let hellos: Vec<Vec<u8>> = shared
        .inputs
        .iter()
        .enumerate()
        .map(|(i, input)| {
            let mut flags = if cfg.echo { proto::FLAG_ECHO } else { 0 };
            if i > 0 {
                flags |= proto::FLAG_SEND_ONLY;
            }
            proto::hello(flags, &shared.wire_room, &input.name, group, input.instrument, gate)
        })
        .collect();
    let mut buf = [0u8; 2048];
    let mut pcm: Vec<i16> = Vec::with_capacity(1024);
    let mut last_rx = vec![Instant::now(); socks.len()];
    let mut last_tick = Instant::now() - Duration::from_secs(1);
    // Chat messages being sent: UDP may lose one, so each goes out three times.
    let mut saying: Vec<(Vec<u8>, u8, Instant)> = Vec::new();
    let mut said = 0u16;
    let mut room_said = Instant::now();
    // Opus decoders, one per musician heard, and the reception statistics of the last two seconds.
    let mut decoders: HashMap<u8, codec::Receiver> = HashMap::new();
    let (mut win_lost, mut win_total, mut win_start) = (0u64, 0u64, Instant::now());
    // Adaptation of our own sending to what the others report.
    let (mut bad, mut good, mut patience, mut last_drop) = (0u32, 0u32, 10u32, Instant::now());

    while shared.running.load(Relaxed) {
        if last_tick.elapsed() >= Duration::from_millis(500) {
            last_tick = Instant::now();
            for (i, input) in shared.inputs.iter().enumerate() {
                let token = input.token.load(Relaxed);
                if token != 0 && last_rx[i].elapsed() > Duration::from_secs(3) {
                    input.token.store(0, Relaxed);
                    if i == 0 {
                        shared.connected.store(false, Relaxed);
                        shared.rtt_us.store(0, Relaxed);
                    }
                }
                match input.token.load(Relaxed) {
                    0 => {
                        let _ = socks[i].send_to(&hellos[i], server);
                    }
                    token => {
                        let mut ping = vec![proto::MAGIC, proto::PING];
                        ping.extend_from_slice(&token.to_le_bytes());
                        ping.extend_from_slice(&(start.elapsed().as_micros() as u64).to_le_bytes());
                        if i == 0 {
                            ping.push(shared.my_loss.load(Relaxed));
                        }
                        let _ = socks[i].send_to(&ping, server);
                    }
                }
            }

            if win_start.elapsed() >= Duration::from_secs(2) {
                let loss = if win_total > 4800 { win_lost as f32 / win_total as f32 } else { 0.0 };
                shared.my_loss.store((loss * 200.0).round().min(255.0) as u8, Relaxed);
                (win_lost, win_total, win_start) = (0, 0, Instant::now());

                // Lower our bit rate when a listener loses more than 4 %, for two periods
                // in a row; come back up after a calm spell, which doubles each time coming
                // back up was a mistake.
                if shared.codec == Codec::Auto {
                    let worst = shared.room_loss.load(Relaxed);
                    let level = shared.tx_level.load(Relaxed);
                    if worst >= 8 {
                        (bad, good) = (bad + 1, 0);
                        if bad >= 2 && level < codec::MAX_LEVEL {
                            if last_drop.elapsed() < Duration::from_secs(30) {
                                patience = (patience * 2).min(150);
                            }
                            shared.tx_level.store(level + 1, Relaxed);
                            (bad, last_drop) = (0, Instant::now());
                        }
                    } else if worst <= 2 {
                        (bad, good) = (0, good + 1);
                        if good >= patience && level > 0 {
                            shared.tx_level.store(level - 1, Relaxed);
                            (good, last_drop) = (0, Instant::now());
                        }
                    } else {
                        (bad, good) = (0, 0);
                    }
                }
                decoders.retain(|id, _| shared.peers.lock().unwrap().contains_key(id));
            }

            // The backing track registers as a musician only while a track is loaded.
            let token = shared.track_token.load(Relaxed);
            if !shared.track_loaded.load(Relaxed) {
                if token != 0 {
                    let mut bye = vec![proto::MAGIC, proto::BYE];
                    bye.extend_from_slice(&token.to_le_bytes());
                    let _ = socks[deck].send_to(&bye, server);
                    shared.track_token.store(0, Relaxed);
                }
            } else if token == 0 || last_rx[deck].elapsed() > Duration::from_secs(3) {
                shared.track_token.store(0, Relaxed);
                let title = shared.track.lock().unwrap().name.clone();
                let hello = proto::hello(proto::FLAG_SEND_ONLY, &shared.wire_room, &format!("♪ {title}"), group, proto::INSTRUMENT_TRACK, gate);
                let _ = socks[deck].send_to(&hello, server);
            } else {
                let mut ping = vec![proto::MAGIC, proto::PING];
                ping.extend_from_slice(&token.to_le_bytes());
                ping.extend_from_slice(&(start.elapsed().as_micros() as u64).to_le_bytes());
                let _ = socks[deck].send_to(&ping, server);
            }
        }

        let token = shared.inputs[0].token.load(Relaxed);
        if token != 0 && shared.room_key.is_none() && room_said.elapsed() >= Duration::from_secs(1) {
            // The master's wish for the room, repeated until the relay says the same.
            let (relay_public, public, master, about) = shared.room_state();
            let wish = shared.room_wish.lock().unwrap().clone();
            if let Some((wish, text)) = wish {
                if master && ((wish && relay_public) != public || text != about) {
                    room_said = Instant::now();
                    let mut p = vec![proto::MAGIC, proto::ROOMINFO];
                    p.extend_from_slice(&token.to_le_bytes());
                    p.push(if wish { proto::ROOM_PUBLIC } else { 0 });
                    p.extend_from_slice(text.as_bytes());
                    let _ = socks[0].send_to(&p, server);
                }
            }
        }
        if token != 0 {
            for text in std::mem::take(&mut shared.chat.lock().unwrap().outbox) {
                said = said.wrapping_add(1);
                let mut p = vec![proto::MAGIC, proto::CHAT];
                p.extend_from_slice(&token.to_le_bytes());
                p.extend_from_slice(&said.to_le_bytes());
                match &chat_sealer {
                    Some(sealer) => {
                        let mut end = text.len().min(proto::MAX_CHAT - crypto::OVERHEAD);
                        while !text.is_char_boundary(end) {
                            end -= 1;
                        }
                        sealer.seal(crypto::D_CHAT, said as u32, &text.as_bytes()[..end], &mut p);
                    }
                    None => p.extend_from_slice(text.as_bytes()),
                }
                saying.push((p, 3, Instant::now()));
            }
            // Answers to those who knock, repeated like the chat.
            for (to, data) in std::mem::take(&mut *shared.signals.lock().unwrap()) {
                let mut p = vec![proto::MAGIC, proto::SIGNAL];
                p.extend_from_slice(&token.to_le_bytes());
                p.push(to);
                p.extend_from_slice(&data);
                saying.push((p, 3, Instant::now()));
            }
            for (packet, left, when) in saying.iter_mut() {
                if *left > 0 && *when <= Instant::now() {
                    let _ = socks[0].send_to(packet, server);
                    *left -= 1;
                    *when = Instant::now() + Duration::from_millis(150);
                }
            }
            saying.retain(|s| s.1 > 0);
        }

        while let Ok((len, from)) = socks[deck].recv_from(&mut buf) {
            if from != server || len < 2 || buf[0] != proto::MAGIC {
                continue;
            }
            last_rx[deck] = Instant::now();
            if buf[1] == proto::WELCOME && len >= 7 && shared.track_loaded.load(Relaxed) {
                shared.track_id.store(buf[2], Relaxed);
                shared.track_token.store(proto::u32_at(&buf[..len], 3).unwrap_or(0), Relaxed);
            }
        }

        // The extra sockets only ever get WELCOME and PONG.
        for i in 1..shared.inputs.len() {
            while let Ok((len, from)) = socks[i].recv_from(&mut buf) {
                if from != server || len < 2 || buf[0] != proto::MAGIC {
                    continue;
                }
                last_rx[i] = Instant::now();
                if buf[1] == proto::WELCOME && len >= 7 {
                    shared.inputs[i].id.store(buf[2], Relaxed);
                    shared.inputs[i].token.store(proto::u32_at(&buf[..len], 3).unwrap_or(0), Relaxed);
                }
            }
        }

        let Ok((len, from)) = socks[0].recv_from(&mut buf) else { continue };
        if from != server || len < 2 || buf[0] != proto::MAGIC {
            continue;
        }
        last_rx[0] = Instant::now();
        let p = &buf[..len];
        // In a protected room the sound arrives sealed; what is not is refused.
        let p: &[u8] = match (&cipher, p[1]) {
            (Some(cipher), proto::ERELAY) if len > proto::RELAY_PCM + crypto::OVERHEAD => {
                let Some(ts) = proto::u32_at(p, 3) else { continue };
                // Rebuilt as the plain RELAY or ORELAY it stands for.
                opened.clear();
                opened.extend_from_slice(&p[..proto::RELAY_PCM - 1]);
                if !cipher.open(crypto::D_AUDIO, ts, &p[proto::RELAY_PCM..], &mut opened) || opened.len() < proto::RELAY_PCM + 1 {
                    continue;
                }
                opened[1] = match opened[proto::RELAY_PCM - 1] {
                    proto::AUDIO => proto::RELAY,
                    proto::OPUS => proto::ORELAY,
                    _ => continue,
                };
                opened[proto::RELAY_PCM - 1] = p[proto::RELAY_PCM - 1];
                &opened
            }
            (Some(_), proto::RELAY | proto::ORELAY) | (_, proto::ERELAY) => continue,
            _ => p,
        };
        let len = p.len();
        match p[1] {
            proto::RELAY if len > proto::RELAY_PCM => {
                let (id, Some(ts)) = (p[2], proto::u32_at(p, 3)) else { continue };
                if !cfg.echo && shared.is_mine(id) {
                    continue;
                }
                pcm.clear();
                pcm.extend(p[proto::RELAY_PCM..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                shared.received.fetch_add(1, Relaxed);
                let mut peers = shared.peers.lock().unwrap();
                let jb = &mut peers.entry(id).or_insert_with(|| new_peer(format!("#{id}"))).jb;
                let before = (jb.lost, jb.total);
                jb.write(ts, &pcm);
                win_lost += jb.lost - before.0;
                win_total += jb.total - before.1;
            }
            proto::ORELAY if len > proto::ORELAY_BODY + 2 => {
                let (id, Some(ts)) = (p[2], proto::u32_at(p, 3)) else { continue };
                if !cfg.echo && shared.is_mine(id) {
                    continue;
                }
                let Some((prev, cur)) = proto::opus_parts(&p[proto::ORELAY_BODY..]) else { continue };
                if !decoders.contains_key(&id) {
                    let Some(d) = codec::Receiver::new() else { continue };
                    decoders.insert(id, d);
                }
                shared.received.fetch_add(1, Relaxed);
                // Decoded here, outside the lock the audio callback takes.
                let Some((at, lost)) = decoders.get_mut(&id).unwrap().accept(ts, prev, cur, &mut pcm) else { continue };
                win_lost += lost as u64;
                let mut peers = shared.peers.lock().unwrap();
                let jb = &mut peers.entry(id).or_insert_with(|| new_peer(format!("#{id}"))).jb;
                let before = jb.total;
                jb.write(at, &pcm);
                // Invented samples are a loss, even if the ear forgives them.
                jb.lost += lost as u64;
                win_total += jb.total - before;
            }
            proto::WELCOME if len >= 7 => {
                shared.inputs[0].id.store(p[2], Relaxed);
                shared.inputs[0].token.store(proto::u32_at(p, 3).unwrap_or(0), Relaxed);
                shared.connected.store(true, Relaxed);
            }
            proto::PONG => {
                if let Some(t) = proto::u64_at(p, 2) {
                    let rtt = (start.elapsed().as_micros() as u64).saturating_sub(t) as u32;
                    let old = shared.rtt_us.load(Relaxed);
                    // Follow improvements at once, degradations slowly.
                    let new = if old == 0 || rtt < old { rtt } else { old + (rtt - old) / 4 };
                    shared.rtt_us.store(new.max(1), Relaxed);
                }
                shared.room_loss.store(p.get(10).copied().unwrap_or(0), Relaxed);
            }
            proto::SAID if len >= 5 => {
                let (id, msg) = (p[2], u16::from_le_bytes([p[3], p[4]]));
                let text = match &cipher {
                    Some(cipher) => {
                        let mut plain = Vec::new();
                        if !cipher.open(crypto::D_CHAT, msg as u32, &p[5..], &mut plain) {
                            continue;
                        }
                        String::from_utf8_lossy(&plain).into_owned()
                    }
                    None => String::from_utf8_lossy(&p[5..]).into_owned(),
                };
                let mine = shared.is_mine(id);
                let name = if mine {
                    shared.inputs[0].name.clone()
                } else {
                    shared.peers.lock().unwrap().get(&id).map(|x| x.name.clone()).unwrap_or_else(|| format!("#{id}"))
                };
                let mut chat = shared.chat.lock().unwrap();
                if !chat.seen.contains(&(id, msg)) {
                    chat.seen.push_back((id, msg));
                    if chat.seen.len() > 64 {
                        chat.seen.pop_front();
                    }
                    chat.seq += 1;
                    let seq = chat.seq;
                    chat.lines.push_back(ChatLine { seq, name, text, mine });
                    if chat.lines.len() > 200 {
                        chat.lines.pop_front();
                    }
                }
            }
            proto::ROSTER => {
                let mut roster = proto::parse_roster(p);
                knockers = roster.iter().filter(|r| r.1 & proto::KNOCKING != 0).map(|r| (r.0, r.2.clone())).collect();
                roster.retain(|r| r.1 & proto::KNOCKING == 0);
                let mut peers = shared.peers.lock().unwrap();
                peers.retain(|id, _| {
                    roster.iter().any(|(r, _, _)| r == id) && (cfg.echo || !shared.is_mine(*id))
                });
                for (id, instrument, name) in roster {
                    if shared.is_mine(id) && !cfg.echo {
                        continue;
                    }
                    let peer = peers.entry(id).or_insert_with(|| new_peer(String::new()));
                    peer.name = name;
                    peer.instrument = instrument.min(proto::INSTRUMENT_MAX);
                }
            }
            proto::ROOMSTATE if len >= 4 && len <= 4 + proto::MAX_COMMENT => {
                let about = proto::tidy(&String::from_utf8_lossy(&p[4..]), proto::MAX_COMMENT);
                *shared.room_state.lock().unwrap() = (p[2] & proto::RELAY_PUBLIC != 0, p[2] & proto::ROOM_PUBLIC != 0, p[3], about);
            }
            proto::INFO if len > 2 && len < 200 => {
                let text = String::from_utf8_lossy(&p[2..]).into_owned();
                let mut parts = text.split(' ').map(|a| {
                    // Only what an address may be made of: it ends up in invitation links.
                    let ok = a != "-" && a.len() <= 80 && a.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c));
                    if ok { a.to_string() } else { String::new() }
                });
                let found = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
                *shared.relay_addrs.lock().unwrap() = found;
            }
            proto::SIGNALED if len == 3 + 33 && p[3] == crypto::SIG_KNOCK && shared.host => {
                let from = p[2];
                let public: [u8; 32] = p[4..36].try_into().unwrap();
                if shared.denied.lock().unwrap().contains(&public) {
                    continue;
                }
                let mut knocks = shared.knocks.lock().unwrap();
                knocks.retain(|k| k.seen.elapsed() < Duration::from_secs(10));
                let room_left = knocks.len() < 8;
                match knocks.iter_mut().find(|k| k.public == public) {
                    Some(k) => {
                        k.id = from;
                        k.seen = Instant::now();
                        if let Some(name) = knockers.get(&from) {
                            k.name = name.clone();
                        }
                    }
                    None if room_left => knocks.push(Knock {
                        id: from,
                        name: knockers.get(&from).cloned().unwrap_or_default(),
                        code: crypto::knock_code(&public),
                        public,
                        seen: Instant::now(),
                    }),
                    None => {}
                }
            }
            _ => {}
        }
    }
}

/// Sends our camera pictures and gathers the others', apart from the audio.
fn video_loop(shared: Arc<Shared>, server: SocketAddr) {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return };
    sock.set_read_timeout(Some(Duration::from_millis(20))).ok();
    let dest = SocketAddr::new(server.ip(), server.port().wrapping_add(1));
    let mut last_hello = Instant::now() - Duration::from_secs(5);
    let mut frame_no = 0u16;
    let mut counter = 0u64;
    // Pictures being received: sender -> (frame, chunks, how many arrived).
    let mut partial: HashMap<u8, (u16, Vec<Option<Vec<u8>>>, usize)> = HashMap::new();
    let mut buf = [0u8; 1500];
    let (sealer, cipher) = (shared.room_key.as_ref().map(|k| k.sealer()), shared.room_key.as_ref().map(|k| k.cipher()));
    let mut sealed_no = 0u32;
    while shared.running.load(Relaxed) {
        let token = shared.inputs[0].token.load(Relaxed);
        if token != 0 {
            if last_hello.elapsed() > Duration::from_millis(1500) {
                last_hello = Instant::now();
                let mut p = vec![proto::MAGIC, proto::VHELLO];
                p.extend_from_slice(&token.to_le_bytes());
                let _ = sock.send_to(&p, dest);
            }
            let mut out = shared.video_out.lock().unwrap().take();
            if let (Some(sealer), Some(jpeg)) = (&sealer, out.as_ref()) {
                // A sealed picture: its own counter, then prefix | ciphertext | tag.
                sealed_no = sealed_no.wrapping_add(1);
                let mut blob = sealed_no.to_le_bytes().to_vec();
                sealer.seal(crypto::D_VIDEO, sealed_no, jpeg, &mut blob);
                out = (blob.len() <= proto::VIDEO_MAX).then_some(blob);
            }
            if let Some(jpeg) = out {
                frame_no = frame_no.wrapping_add(1);
                let count = jpeg.len().div_ceil(proto::VIDEO_CHUNK) as u8;
                for (i, chunk) in jpeg.chunks(proto::VIDEO_CHUNK).enumerate() {
                    let mut p = vec![proto::MAGIC, proto::VFRAME];
                    p.extend_from_slice(&token.to_le_bytes());
                    p.extend_from_slice(&frame_no.to_le_bytes());
                    p.push(i as u8);
                    p.push(count);
                    p.extend_from_slice(chunk);
                    let _ = sock.send_to(&p, dest);
                }
            }
        }
        let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
        if from != dest || len <= 7 || buf[0] != proto::MAGIC || buf[1] != proto::VRELAY {
            continue;
        }
        let (id, frame, index, count) = (buf[2], u16::from_le_bytes([buf[3], buf[4]]), buf[5] as usize, buf[6] as usize);
        if count == 0 || index >= count || count * proto::VIDEO_CHUNK > proto::VIDEO_MAX + proto::VIDEO_CHUNK {
            continue;
        }
        let entry = partial.entry(id).or_insert_with(|| (frame, vec![None; count], 0));
        if entry.0 != frame || entry.1.len() != count {
            *entry = (frame, vec![None; count], 0);
        }
        if entry.1[index].is_none() {
            entry.1[index] = Some(buf[7..len].to_vec());
            entry.2 += 1;
        }
        if entry.2 == count {
            let mut jpeg: Vec<u8> = entry.1.iter().flatten().flatten().copied().collect();
            partial.remove(&id);
            if let Some(cipher) = &cipher {
                let mut plain = Vec::with_capacity(jpeg.len());
                let Some(no) = proto::u32_at(&jpeg, 0) else { continue };
                if !cipher.open(crypto::D_VIDEO, no, &jpeg[4..], &mut plain) {
                    continue;
                }
                jpeg = plain;
            }
            counter += 1;
            shared.video_in.lock().unwrap().insert(id, (counter, Arc::new(jpeg), Instant::now()));
        }
    }
}

fn new_peer(name: String) -> Peer {
    Peer {
        name,
        instrument: proto::INSTRUMENT_OTHER,
        jb: JitterBuf::new(),
        gain: 1.0,
        pan: 0.0,
        mute: false,
        solo: false,
        peak: 0.0,
    }
}
