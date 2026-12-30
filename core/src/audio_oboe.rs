//! Android audio through Oboe (AAudio), asking for the low-latency path:
//! exclusive streams, 48 kHz, small buffers, and the "voice performance"
//! input preset, which is the one Android keeps free of heavy processing.

use crate::engine::{Capture, Config, Playback};
use oboe::{
    AudioInputCallback, AudioInputStreamSafe, AudioOutputCallback, AudioOutputStreamSafe, AudioStream, AudioStreamSafe,
    AudioStreamBuilder, DataCallbackResult, InputPreset, Mono, PerformanceMode, SharingMode, Stereo, Usage,
};

pub(crate) struct Opened {
    pub keep: Box<dyn std::any::Any>,
    pub host: String,
    pub input: String,
    pub output: String,
}

pub fn hosts() -> Vec<String> {
    vec!["Android".into()]
}

pub fn devices(_host: Option<&str>) -> (Vec<String>, Vec<String>) {
    (Vec::new(), Vec::new())
}

pub fn input_channels(_host: Option<&str>, _input: Option<&str>) -> usize {
    1
}

pub fn output_channels(_host: Option<&str>, _output: Option<&str>) -> usize {
    2
}

pub fn channel_names(_host: Option<&str>, _input: Option<&str>) -> (Vec<String>, Vec<String>) {
    (Vec::new(), Vec::new())
}

struct In {
    cap: Capture,
}

impl AudioInputCallback for In {
    type FrameType = (f32, Mono);
    fn on_audio_ready(&mut self, _: &mut dyn AudioInputStreamSafe, frames: &[f32]) -> DataCallbackResult {
        for v in frames {
            let v = *v;
            self.cap.push_frame(1, |_| v);
        }
        self.cap.end_block(frames.len());
        DataCallbackResult::Continue
    }
}

struct Out {
    pb: Playback,
}

impl AudioOutputCallback for Out {
    type FrameType = (f32, Stereo);
    fn on_audio_ready(&mut self, _: &mut dyn AudioOutputStreamSafe, frames: &mut [(f32, f32)]) -> DataCallbackResult {
        let (left, right) = self.pb.render(frames.len());
        for (f, (l, r)) in frames.iter_mut().zip(left.iter().zip(right)) {
            *f = (*l, *r);
        }
        DataCallbackResult::Continue
    }
}

pub(crate) fn open(_config: &Config, capture: Capture, playback: Playback) -> Result<Opened, String> {
    let mut output = AudioStreamBuilder::default()
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sharing_mode(SharingMode::Exclusive)
        .set_sample_rate(48_000)
        .set_usage(Usage::Game)
        .set_format::<f32>()
        .set_channel_count::<Stereo>()
        .set_callback(Out { pb: playback })
        .open_stream()
        .map_err(|e| format!("Sortie audio : {e}"))?;
    // Two bursts: the smallest buffer that does not crackle on most phones.
    let burst = output.get_frames_per_burst();
    if burst > 0 {
        let _ = output.set_buffer_size_in_frames(burst * 2);
    }

    let mut input = AudioStreamBuilder::default()
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sharing_mode(SharingMode::Exclusive)
        .set_sample_rate(48_000)
        .set_input()
        .set_input_preset(InputPreset::VoicePerformance)
        .set_format::<f32>()
        .set_channel_count::<Mono>()
        .set_callback(In { cap: capture })
        .open_stream()
        .map_err(|e| format!("Micro : {e} (autorisation du micro refusée ?)"))?;

    output.start().map_err(|e| format!("Sortie audio : {e}"))?;
    input.start().map_err(|e| format!("Micro : {e}"))?;

    Ok(Opened {
        keep: Box::new((input, output)),
        host: "Android (AAudio)".into(),
        input: "Micro du téléphone ou du casque".into(),
        output: "Casque".into(),
    })
}
