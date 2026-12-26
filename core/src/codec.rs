//! What goes into an audio datagram: plain PCM, or Opus in its low-delay mode
//! (CELT only, 2.5 ms of look-ahead). The same code serves the engine and the
//! command-line bot.

use tutti_proto as proto;
use unsafe_libopus as op;
#[allow(unused_imports)]
use unsafe_libopus::{opus_decoder_ctl, opus_encoder_ctl, varargs};

/// Largest Opus packet we make or accept.
const MAX_PACKET: usize = 600;
/// Longest hole the decoder is asked to conceal, in samples (60 ms).
const MAX_CONCEAL: i32 = 2880;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// Opus, with a bit rate and a frame length that follow the room's losses.
    Auto,
    /// Opus at its best setting, whatever the network does.
    Opus,
    /// Uncompressed: no codec delay, eight times the traffic.
    Pcm,
}

impl Codec {
    pub fn parse(s: &str) -> Codec {
        match s {
            "pcm" => Codec::Pcm,
            "opus" => Codec::Opus,
            _ => Codec::Auto,
        }
    }
}

/// Opus settings for a level of degradation (0 = best): (samples per frame, bits per second).
/// `base` is the frame length the musician asked for.
pub fn level_params(level: u8, base: usize) -> (usize, u32) {
    match level {
        0 => (base, if base <= 120 { 144_000 } else { 112_000 }),
        1 => (base.max(240), 80_000),
        // No further: longer frames would cost everybody more delay than they save.
        _ => (base.max(480), 56_000),
    }
}
pub const MAX_LEVEL: u8 = 2;

/// The Opus frame length that stands for a PCM frame length chosen in the interface.
pub fn opus_frame_for(pcm_frame: usize) -> usize {
    match pcm_frame {
        0..=95 => 120,
        96..=191 => 240,
        _ => 480,
    }
}

pub struct Encoder {
    st: *mut op::OpusEncoder,
    bitrate: u32,
}
// The state is owned by one thread at a time.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new() -> Option<Encoder> {
        unsafe {
            let mut err = 0;
            let st = op::opus_encoder_create(48_000, 1, op::OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut err);
            if st.is_null() || err != op::OPUS_OK {
                return None;
            }
            // Constant bit rate: the traffic is what the level says, never more.
            op::opus_encoder_ctl!(st, op::OPUS_SET_VBR_REQUEST, 0);
            // Phones get a lighter search; the difference is hard to hear at these rates.
            op::opus_encoder_ctl!(st, op::OPUS_SET_COMPLEXITY_REQUEST, if cfg!(target_os = "android") { 5 } else { 9 });
            // Tells CELT to lean less on the previous frame, so a lost one hurts less.
            op::opus_encoder_ctl!(st, op::OPUS_SET_PACKET_LOSS_PERC_REQUEST, 5);
            Some(Encoder { st, bitrate: 0 })
        }
    }

    /// Encodes one frame (120, 240, 480 or 960 samples) and appends it to `out`.
    pub fn encode(&mut self, pcm: &[i16], bitrate: u32, out: &mut Vec<u8>) -> bool {
        unsafe {
            if bitrate != self.bitrate {
                self.bitrate = bitrate;
                op::opus_encoder_ctl!(self.st, op::OPUS_SET_BITRATE_REQUEST, bitrate as i32);
            }
            let at = out.len();
            out.resize(at + MAX_PACKET, 0);
            let n = op::opus_encode(self.st, pcm.as_ptr(), pcm.len() as i32, out.as_mut_ptr().add(at), MAX_PACKET as i32);
            out.truncate(at + n.max(0) as usize);
            n > 0
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { op::opus_encoder_destroy(self.st) }
    }
}

/// Decoder for one remote musician. Packets must come in order: `accept` sorts
/// that out, conceals what is missing and returns PCM placed by timestamp.
pub struct Receiver {
    st: *mut op::OpusDecoder,
    expect: Option<u32>,
    scratch: Vec<i16>,
}
unsafe impl Send for Receiver {}

impl Receiver {
    pub fn new() -> Option<Receiver> {
        unsafe {
            let mut err = 0;
            let st = op::opus_decoder_create(48_000, 1, &mut err);
            (!st.is_null() && err == op::OPUS_OK).then(|| Receiver { st, expect: None, scratch: vec![0; 5760] })
        }
    }

    fn decode(&mut self, data: Option<&[u8]>, samples: i32, out: &mut Vec<i16>) -> bool {
        let (ptr, len) = data.map(|d| (d.as_ptr(), d.len() as i32)).unwrap_or((std::ptr::null(), 0));
        let n = unsafe { op::opus_decode(self.st, ptr, len, self.scratch.as_mut_ptr(), samples.min(5760), 0) };
        if n > 0 {
            out.extend_from_slice(&self.scratch[..n as usize]);
        }
        n > 0
    }

    /// Takes the two packets of a datagram (`prev` may be empty) whose current frame
    /// starts at `ts`. Fills `out` and returns (timestamp of its first sample, samples
    /// that were lost and had to be invented), or `None` when there is nothing new.
    pub fn accept(&mut self, ts: u32, prev: &[u8], cur: &[u8], out: &mut Vec<i16>) -> Option<(u32, u32)> {
        out.clear();
        if cur.is_empty() || cur.len() > MAX_PACKET || prev.len() > MAX_PACKET {
            return None;
        }
        let n_cur = proto::opus_samples(cur[0]) as i32;
        let (mut start, mut lost) = (ts, 0u32);
        if let Some(expect) = self.expect {
            let gap = ts.wrapping_sub(expect) as i32;
            if gap < 0 && gap > -96_000 {
                // Late or repeated: its place has been played or concealed already.
                return None;
            }
            if gap > 0 && gap <= MAX_CONCEAL && gap % 120 == 0 {
                let n_prev = prev.first().map(|t| proto::opus_samples(*t) as i32).unwrap_or(0);
                let repeated = n_prev > 0 && n_prev <= gap;
                let conceal = if repeated { gap - n_prev } else { gap };
                start = expect;
                if conceal > 0 {
                    self.decode(None, conceal, out);
                    out.resize(conceal as usize, 0);
                    lost = conceal as u32;
                }
                if repeated && !self.decode(Some(prev), n_prev, out) {
                    out.resize((conceal + n_prev) as usize, 0);
                }
            } else if gap != 0 {
                // A long silence or a restarted stream: start afresh.
                unsafe { op::opus_decoder_ctl!(self.st, op::OPUS_RESET_STATE) };
            }
        }
        let before = out.len();
        if !self.decode(Some(cur), n_cur, out) {
            out.resize(before + n_cur as usize, 0);
        }
        self.expect = Some(ts.wrapping_add(n_cur as u32));
        Some((start, lost))
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        unsafe { op::opus_decoder_destroy(self.st) }
    }
}

/// Builds the datagrams of one sent stream, PCM or Opus, with the previous
/// frame repeated when redundancy is on.
pub struct Tx {
    enc: Option<Encoder>,
    prev_pcm: Vec<i16>,
    prev_opus: Vec<u8>,
    cur_opus: Vec<u8>,
    /// Index of the next sample to send.
    pub ts: u32,
}

impl Default for Tx {
    fn default() -> Self {
        Self::new()
    }
}

impl Tx {
    pub fn new() -> Tx {
        Tx { enc: None, prev_pcm: Vec::with_capacity(1024), prev_opus: Vec::with_capacity(MAX_PACKET), cur_opus: Vec::with_capacity(MAX_PACKET), ts: 0 }
    }

    /// Creates the encoder now rather than in the middle of the first audio callback.
    pub fn warm_up(&mut self) {
        if self.enc.is_none() {
            self.enc = Encoder::new();
        }
    }

    /// Time passes without anything being sent (not registered with the server yet).
    pub fn skip(&mut self, samples: usize) {
        self.ts = self.ts.wrapping_add(samples as u32);
        self.prev_pcm.clear();
        self.prev_opus.clear();
    }

    /// Writes into `packet` the datagram carrying `frame`. With `opus` = Some(bit rate)
    /// the frame must be 120, 240, 480 or 960 samples long.
    pub fn build(&mut self, token: u32, frame: &[i16], redundancy: bool, opus: Option<u32>, packet: &mut Vec<u8>) -> bool {
        packet.clear();
        let mut ok = true;
        match opus {
            Some(bitrate) => {
                self.warm_up();
                self.cur_opus.clear();
                ok = match self.enc.as_mut() {
                    Some(enc) => enc.encode(frame, bitrate, &mut self.cur_opus),
                    None => false,
                };
                if ok {
                    packet.extend_from_slice(&[proto::MAGIC, proto::OPUS]);
                    packet.extend_from_slice(&token.to_le_bytes());
                    packet.extend_from_slice(&self.ts.to_le_bytes());
                    let prev: &[u8] = if redundancy { &self.prev_opus } else { &[] };
                    packet.extend_from_slice(&(prev.len() as u16).to_le_bytes());
                    packet.extend_from_slice(prev);
                    packet.extend_from_slice(&self.cur_opus);
                    std::mem::swap(&mut self.prev_opus, &mut self.cur_opus);
                } else {
                    self.prev_opus.clear();
                }
                self.prev_pcm.clear();
            }
            None => {
                let with_prev = redundancy
                    && !self.prev_pcm.is_empty()
                    && proto::AUDIO_PCM + 2 * (self.prev_pcm.len() + frame.len()) <= proto::MAX_DATAGRAM;
                let ts = if with_prev { self.ts.wrapping_sub(self.prev_pcm.len() as u32) } else { self.ts };
                packet.extend_from_slice(&[proto::MAGIC, proto::AUDIO]);
                packet.extend_from_slice(&token.to_le_bytes());
                packet.extend_from_slice(&ts.to_le_bytes());
                if with_prev {
                    for s in &self.prev_pcm {
                        packet.extend_from_slice(&s.to_le_bytes());
                    }
                }
                for s in frame {
                    packet.extend_from_slice(&s.to_le_bytes());
                }
                self.prev_pcm.clear();
                self.prev_pcm.extend_from_slice(frame);
                self.prev_opus.clear();
            }
        }
        self.ts = self.ts.wrapping_add(frame.len() as u32);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(from: usize, n: usize) -> Vec<i16> {
        (from..from + n).map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 12_000.0) as i16).collect()
    }
    fn energy(v: &[i16]) -> f64 {
        (v.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / v.len().max(1) as f64).sqrt()
    }
    fn parts(packet: &[u8]) -> (u32, &[u8], &[u8]) {
        let ts = proto::u32_at(packet, proto::AUDIO_TS).unwrap();
        let (p, c) = proto::opus_parts(&packet[proto::OPUS_BODY..]).unwrap();
        (ts, p, c)
    }

    #[test]
    fn opus_round_trip_keeps_the_tone_at_every_level() {
        for level in 0..=MAX_LEVEL {
            for base in [120, 240, 480] {
                let (frame, bitrate) = level_params(level, base);
                let (mut tx, mut rx) = (Tx::new(), Receiver::new().unwrap());
                let (mut packet, mut pcm, mut all) = (Vec::new(), Vec::new(), Vec::new());
                for k in 0..40 {
                    assert!(tx.build(7, &tone(k * frame, frame), true, Some(bitrate), &mut packet));
                    assert!(packet.len() <= proto::MAX_DATAGRAM);
                    let (ts, prev, cur) = parts(&packet);
                    assert_eq!(proto::opus_samples(cur[0]) as usize, frame);
                    let (start, lost) = rx.accept(ts, prev, cur, &mut pcm).unwrap();
                    assert_eq!((start, lost), ((k * frame) as u32, 0));
                    all.extend_from_slice(&pcm);
                }
                assert_eq!(all.len(), 40 * frame);
                let e = energy(&all[all.len() / 2..]);
                assert!((7000.0..10000.0).contains(&e), "level {level} frame {frame}: {e}");
            }
        }
    }

    #[test]
    fn a_lost_datagram_is_recovered_from_the_next_and_two_are_concealed() {
        let (mut tx, mut rx) = (Tx::new(), Receiver::new().unwrap());
        let (mut packet, mut pcm) = (Vec::new(), Vec::new());
        let mut got: Vec<(u32, u32, usize)> = Vec::new();
        for k in 0..30usize {
            tx.build(7, &tone(k * 240, 240), true, Some(96_000), &mut packet);
            if [10, 20, 21].contains(&k) {
                continue;
            }
            let (ts, prev, cur) = parts(&packet);
            let (start, lost) = rx.accept(ts, prev, cur, &mut pcm).unwrap();
            got.push((start, lost, pcm.len()));
            // The same datagram again changes nothing.
            assert!(rx.accept(ts, prev, cur, &mut pcm).is_none());
        }
        // After frame 10 was dropped, datagram 11 brings frames 10 and 11.
        assert!(got.contains(&(2400, 0, 480)));
        // After 20 and 21, datagram 22 brings 21 and 22; frame 20 is invented.
        assert!(got.contains(&(4800, 240, 720)));
        assert_eq!(got.iter().map(|g| g.2).sum::<usize>(), 30 * 240);
    }

    #[test]
    fn pcm_datagrams_repeat_the_previous_frame() {
        let mut tx = Tx::new();
        let mut packet = Vec::new();
        tx.build(7, &[1, 2, 3, 4], true, None, &mut packet);
        assert_eq!((proto::u32_at(&packet, proto::AUDIO_TS), packet.len()), (Some(0), proto::AUDIO_PCM + 8));
        tx.build(7, &[5, 6, 7, 8], true, None, &mut packet);
        assert_eq!((proto::u32_at(&packet, proto::AUDIO_TS), packet.len()), (Some(0), proto::AUDIO_PCM + 16));
        tx.build(7, &[9, 10, 11, 12], false, None, &mut packet);
        assert_eq!((proto::u32_at(&packet, proto::AUDIO_TS), packet.len()), (Some(8), proto::AUDIO_PCM + 8));
    }
}
