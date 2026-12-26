//! Receive buffer for one remote player.
//!
//! Samples are placed by their timestamp, so duplicated, redundant and
//! reordered datagrams need no special case. The reader keeps a reserve of
//! `target` samples after each read; in automatic mode the reserve grows on an
//! underrun and shrinks again when the network stays calm.

const CAP: usize = 1 << 14; // 341 ms at 48 kHz
const MASK: u32 = CAP as u32 - 1;
const STEP: u32 = 64;
pub const TARGET_MIN: u32 = 64;
pub const TARGET_MAX: u32 = 4800;
const WINDOW: u32 = 2 * 48_000;

pub struct JitterBuf {
    ring: Box<[i16]>,
    started: bool,
    refill: bool,
    write_head: u32,
    read_pos: u32,
    pub auto: bool,
    /// Samples kept in reserve after a read.
    pub target: u32,
    min_after: i32,
    window: u32,
    calm: u32,
    /// False until the first underrun: the reserve starts high and comes down fast.
    learned: bool,
    played: u32,
    pub underruns: u32,
    /// Samples declared missing when a later datagram arrived.
    pub lost: u64,
    /// Samples the sender's stream has advanced by, lost ones included.
    pub total: u64,
    /// Smoothed fill level seen by the reader, in samples.
    pub fill: f32,
}

impl Default for JitterBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuf {
    pub fn new() -> Self {
        JitterBuf {
            ring: vec![0i16; CAP].into_boxed_slice(),
            started: false,
            refill: true,
            write_head: 0,
            read_pos: 0,
            auto: true,
            target: 480,
            min_after: i32::MAX,
            window: 0,
            calm: 0,
            learned: false,
            played: 0,
            underruns: 0,
            lost: 0,
            total: 0,
            fill: 0.0,
        }
    }

    pub fn write(&mut self, ts: u32, pcm: &[i16]) {
        let mut ahead = ts.wrapping_sub(self.write_head) as i32;
        if !self.started || ahead.unsigned_abs() as usize > CAP / 2 {
            // First datagram, or the sender restarted its stream.
            self.started = true;
            self.refill = true;
            self.write_head = ts;
            self.read_pos = ts;
            ahead = 0;
        }
        if ahead > 0 {
            // A hole: silence unless a late datagram fills it before it is read.
            self.lost += ahead as u64;
            for i in 0..ahead as u32 {
                self.ring[(self.write_head.wrapping_add(i) & MASK) as usize] = 0;
            }
        }
        for (i, s) in pcm.iter().enumerate() {
            let t = ts.wrapping_add(i as u32);
            if t.wrapping_sub(self.read_pos) as i32 >= 0 {
                self.ring[(t & MASK) as usize] = *s;
            }
        }
        let end = ts.wrapping_add(pcm.len() as u32);
        if end.wrapping_sub(self.write_head) as i32 > 0 {
            self.total += end.wrapping_sub(self.write_head) as u64;
            self.write_head = end;
        }
    }

    /// Fills `out` (silence where nothing is available).
    pub fn read(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if !self.started {
            return;
        }
        let n = out.len() as u32;
        let mut avail = self.write_head.wrapping_sub(self.read_pos) as i32;
        if avail as usize > CAP - 1024 {
            // The reader stalled; start again from a clean reserve.
            self.refill = true;
        }
        if self.refill {
            if avail < (self.target + n) as i32 {
                return;
            }
            self.read_pos = self.write_head.wrapping_sub(self.target + n);
            self.refill = false;
            self.min_after = i32::MAX;
            self.window = 0;
            avail = (self.target + n) as i32;
        }
        self.fill += 0.05 * (avail as f32 - self.fill);

        let take = avail.min(n as i32).max(0) as u32;
        for i in 0..take {
            out[i as usize] =
                self.ring[(self.read_pos.wrapping_add(i) & MASK) as usize] as f32 / 32768.0;
        }
        self.read_pos = self.read_pos.wrapping_add(take);
        self.played = self.played.saturating_add(take);

        if take < n {
            self.underruns += 1;
            self.refill = true;
            self.calm = 0;
            // The streams starting up always cost a cut or two: not a lesson.
            if self.auto && self.played > 48_000 {
                self.learned = true;
                self.target = (self.target + STEP).min(TARGET_MAX);
            }
            return;
        }

        self.min_after = self.min_after.min(avail - n as i32);
        self.window += n;
        if self.window >= WINDOW {
            // Whatever stayed above the reserve for the whole window is pure
            // delay: skip it.
            let excess = self.min_after - self.target as i32;
            if excess > 32 {
                self.read_pos = self.read_pos.wrapping_add(excess as u32);
            }
            if self.auto {
                // Before the first underrun, come down one step per window;
                // afterwards only after 30 s of calm, then every 10 s.
                self.calm += 1;
                if (!self.learned || self.calm >= 15) && self.target > TARGET_MIN {
                    self.target = (self.target - STEP / 2).max(TARGET_MIN);
                    self.calm = self.calm.min(10);
                }
            }
            self.min_after = i32::MAX;
            self.window = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_in_order_and_survives_redundancy_and_reordering() {
        let mut jb = JitterBuf::new();
        jb.auto = false;
        jb.target = 64;
        let frame = |k: u32| -> Vec<i16> { (0..64).map(|i| (k * 64 + i + 1) as i16).collect() };
        // Frames 0..8, with frame 3 arriving late and every datagram repeating the previous frame.
        for k in [0u32, 1, 2, 4, 3, 5, 6, 7] {
            let mut pcm = if k > 0 { frame(k - 1) } else { vec![] };
            pcm.extend(frame(k));
            jb.write(if k > 0 { (k - 1) * 64 } else { 0 }, &pcm);
        }
        let mut out = vec![0f32; 448];
        jb.read(&mut out);
        let got: Vec<i16> = out.iter().map(|v| (v * 32768.0).round() as i16).collect();
        let want: Vec<i16> = (1..=448).collect();
        assert_eq!(got, want);
        assert_eq!(jb.underruns, 0);
    }

    #[test]
    fn underrun_raises_the_reserve_in_auto_mode() {
        let mut jb = JitterBuf::new();
        jb.target = 128;
        jb.played = 100_000;
        let before = jb.target;
        jb.write(0, &[1i16; 512]);
        let mut out = vec![0f32; 256];
        jb.read(&mut out);
        jb.read(&mut out);
        jb.read(&mut out);
        assert_eq!(jb.underruns, 1);
        assert!(jb.target > before);
    }
}
