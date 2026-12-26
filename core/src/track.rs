//! Backing tracks: decode an audio file of (almost) any format and bring it
//! to what the room speaks — 48 kHz, mono, 16 bits — before playback.
//!
//! Decoding is done by Symphonia, in pure Rust, so it works the same on a PC
//! and on a phone: MP3, AAC/M4A, FLAC, WAV, AIFF, OGG Vorbis, ALAC and a few
//! more. (Opus files are not supported by it.)

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Longest track kept in memory: 20 minutes.
const MAX_SAMPLES: usize = 48_000 * 60 * 20;

/// Decodes `bytes` (the whole file) into 48 kHz mono PCM.
pub fn decode(bytes: Vec<u8>, file_name: &str) -> Result<Vec<i16>, String> {
    let mut hint = Hint::new();
    if let Some(ext) = file_name.rsplit('.').next() {
        hint.with_extension(&ext.to_lowercase());
    }
    let source = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let probed = symphonia::default::get_probe()
        .format(&hint, source, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|_| "Format de fichier non reconnu.".to_string())?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("Aucune piste audio dans ce fichier.")?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| "Ce type de compression n'est pas pris en charge.".to_string())?;

    let mut mono: Vec<f32> = Vec::new();
    let mut rate = 0u32;
    let mut buffer: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(_) => break, // end of file
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(_)) => continue, // a damaged frame: skip it
            Err(_) => break,
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let needed = decoded.capacity() * channels;
        if buffer.as_ref().map(|b| b.capacity() < needed).unwrap_or(true) {
            buffer = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }
        let buf = buffer.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        for frame in buf.samples().chunks_exact(channels) {
            mono.push(frame.iter().sum::<f32>() / channels as f32);
        }
        if mono.len() as u64 * 48_000 / rate.max(1) as u64 > MAX_SAMPLES as u64 {
            break;
        }
    }
    if mono.is_empty() || rate == 0 {
        return Err("Le fichier ne contient pas de son lisible.".into());
    }
    let mono = if rate == 48_000 { mono } else { resample(&mono, rate, 48_000) };
    Ok(mono.iter().take(MAX_SAMPLES).map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect())
}

/// Cubic (Catmull-Rom) resampling, with a light low-pass first when going down.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    let filtered;
    let src: &[f32] = if from > to {
        // Moving average over the ratio: crude, but keeps the worst aliasing out.
        let width = (from as f32 / to as f32).ceil() as usize;
        let mut acc = 0.0;
        filtered = input
            .iter()
            .enumerate()
            .map(|(i, v)| {
                acc += v;
                if i >= width {
                    acc -= input[i - width];
                }
                acc / width.min(i + 1) as f32
            })
            .collect::<Vec<f32>>();
        &filtered
    } else {
        input
    };
    let step = from as f64 / to as f64;
    let out_len = (src.len() as f64 / step) as usize;
    let at = |i: isize| src[i.clamp(0, src.len() as isize - 1) as usize];
    (0..out_len)
        .map(|n| {
            let pos = n as f64 * step;
            let i = pos.floor() as isize;
            let t = (pos - i as f64) as f32;
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file built by hand: 44.1 kHz stereo, one second of a 1 kHz tone.
    fn wav_44k_stereo() -> Vec<u8> {
        let frames = 44_100u32;
        let data_len = frames * 4;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&2u16.to_le_bytes()); // stereo
        w.extend_from_slice(&44_100u32.to_le_bytes());
        w.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_len.to_le_bytes());
        for n in 0..frames {
            let v = ((n as f32 * 1000.0 * std::f32::consts::TAU / 44_100.0).sin() * 16000.0) as i16;
            w.extend_from_slice(&v.to_le_bytes());
            w.extend_from_slice(&v.to_le_bytes());
        }
        w
    }

    #[test]
    fn a_44k_stereo_file_becomes_one_second_of_48k_mono_at_the_same_pitch() {
        let pcm = decode(wav_44k_stereo(), "essai.wav").unwrap();
        assert!((pcm.len() as i32 - 48_000).abs() < 50, "length {}", pcm.len());
        // 1 kHz at 48 kHz crosses zero upwards 1000 times a second.
        let crossings = pcm.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((crossings as i32 - 1000).abs() <= 2, "crossings {crossings}");
        let peak = pcm.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((15_000..=17_000).contains(&peak), "peak {peak}");
    }

    #[test]
    fn rubbish_is_refused() {
        assert!(decode(vec![1, 2, 3, 4, 5, 6, 7, 8, 9], "x.bin").is_err());
    }
}
