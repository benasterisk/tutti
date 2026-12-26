//! Desktop audio through cpal: WASAPI or ASIO, CoreAudio, ALSA or JACK.

use crate::engine::{Capture, Config, Playback};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use tutti_proto as proto;

pub(crate) struct Opened {
    pub keep: Box<dyn std::any::Any>,
    pub host: String,
    pub input: String,
    pub output: String,
}

pub fn hosts() -> Vec<String> {
    cpal::available_hosts().iter().map(|h| h.name().to_string()).collect()
}

fn host_named(name: Option<&str>) -> cpal::Host {
    if let Some(n) = name {
        for id in cpal::available_hosts() {
            if id.name() == n {
                if let Ok(h) = cpal::host_from_id(id) {
                    return h;
                }
            }
        }
    }
    cpal::default_host()
}

/// (inputs, outputs) of an audio system.
pub fn devices(host: Option<&str>) -> (Vec<String>, Vec<String>) {
    let h = host_named(host);
    let names = |it: Result<cpal::InputDevices<cpal::Devices>, cpal::DevicesError>| {
        it.map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default()
    };
    (names(h.input_devices()), names(h.output_devices()))
}

/// Number of channels the input device offers at 48 kHz (0 if it cannot be opened).
pub fn input_channels(host: Option<&str>, input: Option<&str>) -> usize {
    let h = host_named(host);
    let dev = input
        .and_then(|w| h.input_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(w)))
        .or_else(|| h.default_input_device());
    dev.and_then(|d| d.supported_input_configs().ok().map(|c| c.collect::<Vec<_>>()))
        .and_then(|c| pick(c, None))
        .map(|c| c.channels() as usize)
        .unwrap_or(0)
}

fn pick(
    ranges: Vec<cpal::SupportedStreamConfigRange>,
    // `Some(n)`: prefer exactly n channels; `None`: as many as possible.
    want_channels: Option<u16>,
) -> Option<cpal::SupportedStreamConfig> {
    let rate = cpal::SampleRate(proto::SAMPLE_RATE);
    ranges
        .into_iter()
        .filter(|r| r.min_sample_rate() <= rate && r.max_sample_rate() >= rate)
        .filter(|r| {
            matches!(
                r.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 | SampleFormat::U16
            )
        })
        .max_by_key(|r| {
            let ch = match want_channels {
                Some(n) => (r.channels() == n) as u32 * 1000,
                None => r.channels() as u32,
            };
            ch * 2 + (r.sample_format() == SampleFormat::F32) as u32
        })
        .map(|r| r.with_sample_rate(rate))
}

pub(crate) fn open(config: &Config, capture: Capture, playback: Playback) -> Result<Opened, String> {
    let host = host_named(config.host.as_deref());
    let find = |want: &Option<String>, input: bool| -> Result<cpal::Device, String> {
        if let Some(w) = want {
            let found = if input {
                host.input_devices().ok().and_then(|mut d| d.find(|x| x.name().ok().as_ref() == Some(w)))
            } else {
                host.output_devices().ok().and_then(|mut d| d.find(|x| x.name().ok().as_ref() == Some(w)))
            };
            if let Some(d) = found {
                return Ok(d);
            }
        }
        if input { host.default_input_device() } else { host.default_output_device() }
            .ok_or_else(|| format!("Aucun périphérique {}", if input { "d'entrée" } else { "de sortie" }))
    };
    let in_dev = find(&config.input, true)?;
    let out_dev = find(&config.output, false)?;

    let in_cfg = pick(in_dev.supported_input_configs().map_err(|e| format!("Entrée : {e}"))?.collect(), None)
        .ok_or("L'entrée ne propose pas 48 kHz : réglez-la sur 48000 Hz dans les paramètres de son.")?;
    let out_cfg = pick(out_dev.supported_output_configs().map_err(|e| format!("Sortie : {e}"))?.collect(), Some(2))
        .ok_or("La sortie ne propose pas 48 kHz : réglez-la sur 48000 Hz dans les paramètres de son.")?;

    let buffer = match config.buffer {
        Some(n) => cpal::BufferSize::Fixed(n),
        None => cpal::BufferSize::Default,
    };
    let mut in_stream_cfg: cpal::StreamConfig = in_cfg.clone().into();
    in_stream_cfg.buffer_size = buffer.clone();
    let mut out_stream_cfg: cpal::StreamConfig = out_cfg.clone().into();
    out_stream_cfg.buffer_size = buffer;

    let in_stream = match in_cfg.sample_format() {
        SampleFormat::F32 => build_in::<f32>(&in_dev, &in_stream_cfg, capture),
        SampleFormat::I16 => build_in::<i16>(&in_dev, &in_stream_cfg, capture),
        SampleFormat::I32 => build_in::<i32>(&in_dev, &in_stream_cfg, capture),
        _ => build_in::<u16>(&in_dev, &in_stream_cfg, capture),
    }
    .map_err(|e| format!("Ouverture de l'entrée : {e}"))?;
    let out_stream = match out_cfg.sample_format() {
        SampleFormat::F32 => build_out::<f32>(&out_dev, &out_stream_cfg, playback),
        SampleFormat::I16 => build_out::<i16>(&out_dev, &out_stream_cfg, playback),
        SampleFormat::I32 => build_out::<i32>(&out_dev, &out_stream_cfg, playback),
        _ => build_out::<u16>(&out_dev, &out_stream_cfg, playback),
    }
    .map_err(|e| format!("Ouverture de la sortie : {e}"))?;

    in_stream.play().map_err(|e| format!("Entrée : {e}"))?;
    out_stream.play().map_err(|e| format!("Sortie : {e}"))?;

    Ok(Opened {
        keep: Box::new((in_stream, out_stream)),
        host: host.id().name().to_string(),
        input: in_dev.name().unwrap_or_default(),
        output: out_dev.name().unwrap_or_default(),
    })
}

fn build_in<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, mut cap: Capture) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    dev.build_input_stream(
        cfg,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            for f in data.chunks_exact(ch) {
                cap.push_frame(ch, |c| f32::from_sample(f[c]));
            }
            cap.end_block(data.len() / ch);
        },
        |e| eprintln!("entrée audio : {e}"),
        None,
    )
}

fn build_out<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, mut pb: Playback) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = cfg.channels as usize;
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let (left, right) = pb.render(data.len() / ch);
            for (i, frame) in data.chunks_exact_mut(ch).enumerate() {
                if ch == 1 {
                    frame[0] = T::from_sample((left[i] + right[i]) * 0.5);
                } else {
                    frame[0] = T::from_sample(left[i]);
                    frame[1] = T::from_sample(right[i]);
                    for s in &mut frame[2..] {
                        *s = T::EQUILIBRIUM;
                    }
                }
            }
        },
        |e| eprintln!("sortie audio : {e}"),
        None,
    )
}
