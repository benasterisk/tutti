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

/// Runs `f` on the one thread that talks to the audio system, and waits for its result.
///
/// ASIO drivers are COM objects: the thread that first lists them initialises COM, and a
/// driver can only be loaded from a thread where that was done. The page's requests each
/// come on a short-lived thread, so the first listing worked and every later one came back
/// empty. Streams are kept on this thread too (see `Kept`).
fn on_audio<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    type Job = Box<dyn FnOnce() + Send>;
    static TX: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Job>>> = std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("tutti-audio".into())
            .spawn(move || rx.into_iter().for_each(|job| job()))
            .expect("audio thread");
        std::sync::Mutex::new(tx)
    });
    let (back, result) = std::sync::mpsc::channel();
    tx.lock().unwrap().send(Box::new(move || drop(back.send(f())))).expect("audio thread");
    result.recv().expect("audio thread")
}

thread_local! {
    /// One host per audio system for the whole run. With ASIO, a second host would not know
    /// which driver the first has loaded, and listing would unload the driver in use.
    static HOSTS: std::cell::RefCell<Vec<(String, std::rc::Rc<cpal::Host>)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The open streams (they must not leave their thread), by ticket.
    static STREAMS: std::cell::RefCell<Vec<(u64, Box<dyn std::any::Any>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Closes its streams when dropped.
struct Kept(u64);

impl Drop for Kept {
    fn drop(&mut self) {
        let id = self.0;
        on_audio(move || STREAMS.with(|s| s.borrow_mut().retain(|(i, _)| *i != id)));
    }
}

/// Only on the audio thread.
fn host_named(name: Option<&str>) -> std::rc::Rc<cpal::Host> {
    let id = name
        .and_then(|n| cpal::available_hosts().into_iter().find(|id| id.name() == n))
        .unwrap_or_else(|| cpal::default_host().id());
    HOSTS.with(|hosts| {
        let mut hosts = hosts.borrow_mut();
        if let Some((_, h)) = hosts.iter().find(|(n, _)| n == id.name()) {
            return h.clone();
        }
        let h = std::rc::Rc::new(cpal::host_from_id(id).unwrap_or_else(|_| cpal::default_host()));
        hosts.push((id.name().to_string(), h.clone()));
        h
    })
}

/// (inputs, outputs) of an audio system.
pub fn devices(host: Option<&str>) -> (Vec<String>, Vec<String>) {
    let host = host.map(str::to_string);
    on_audio(move || devices_here(host.as_deref()))
}

fn devices_here(host: Option<&str>) -> (Vec<String>, Vec<String>) {
    let h = host_named(host);
    let names = |it: Result<cpal::InputDevices<cpal::Devices>, cpal::DevicesError>| {
        it.map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default()
    };
    let (mut ins, mut outs): (Vec<String>, Vec<String>) = (names(h.input_devices()), names(h.output_devices()));
    // JACK: cpal lists its two clients on both sides; each side keeps its own.
    if h.id().name() == "JACK" {
        ins.retain(|n| !n.ends_with("_out"));
        outs.retain(|n| !n.ends_with("_in"));
    }
    (ins, outs)
}

/// Number of channels the input device offers at 48 kHz (0 if it cannot be opened).
pub fn input_channels(host: Option<&str>, input: Option<&str>) -> usize {
    let (host, input) = (host.map(str::to_string), input.map(str::to_string));
    on_audio(move || input_channels_here(host.as_deref(), input.as_deref()))
}

/// JACK: the physical ports of the server, in its order: (capture, playback). cpal knows
/// nothing of them: it offers "up to 64 channels" whatever the sound card has.
#[cfg(feature = "jack")]
fn jack_ports() -> Option<(Vec<String>, Vec<String>)> {
    let (client, _) = jack::Client::new("tutti-ports", jack::ClientOptions::NO_START_SERVER).ok()?;
    let list = |flags: jack::PortFlags| -> Vec<String> {
        // Audio only (no MIDI), and not the "monitor" ports PipeWire adds to each output.
        client.ports(None, Some("32 bit float mono audio"), jack::PortFlags::IS_PHYSICAL | flags).into_iter().filter(|n| !n.contains(":monitor_")).collect()
    };
    Some((list(jack::PortFlags::IS_OUTPUT), list(jack::PortFlags::IS_INPUT)))
}
#[cfg(not(feature = "jack"))]
fn jack_ports() -> Option<(Vec<String>, Vec<String>)> {
    None
}

/// The smallest number of channels cpal's JACK host accepts that holds `n`.
fn jack_fit(n: usize) -> u16 {
    [1u16, 2, 4, 6, 8, 16, 24, 32, 48, 64].into_iter().find(|c| *c as usize >= n).unwrap_or(64)
}

/// Wires our JACK ports to the physical ones, in order. cpal does it only for a server whose
/// card is called "system" (jackd); with PipeWire the ports carry the name of the card and
/// nothing would be connected. A link that exists already is refused: no harm.
#[cfg(feature = "jack")]
fn jack_wire(in_client: &str, out_client: &str, capture: &[String], playback: &[String]) {
    let Ok((client, _)) = jack::Client::new("tutti-ports", jack::ClientOptions::NO_START_SERVER) else { return };
    for (i, port) in capture.iter().enumerate() {
        let _ = client.connect_ports_by_name(port, &format!("{in_client}:in_{i}"));
    }
    for (i, port) in playback.iter().enumerate() {
        let _ = client.connect_ports_by_name(&format!("{out_client}:out_{i}"), port);
    }
}

fn input_channels_here(host: Option<&str>, input: Option<&str>) -> usize {
    let h = host_named(host);
    if h.id().name() == "JACK" {
        return jack_ports().map(|(capture, _)| capture.len()).unwrap_or(2);
    }
    let dev = input
        .and_then(|w| h.input_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(w)))
        .or_else(|| h.default_input_device());
    dev.and_then(|d| d.supported_input_configs().ok().map(|c| c.collect::<Vec<_>>()))
        .and_then(|c| pick(c, None))
        .map(|c| c.channels() as usize)
        .unwrap_or(0)
}

/// Number of channels the output device offers at 48 kHz (0 if it cannot be opened).
pub fn output_channels(host: Option<&str>, output: Option<&str>) -> usize {
    let (host, output) = (host.map(str::to_string), output.map(str::to_string));
    on_audio(move || {
        let h = host_named(host.as_deref());
        if h.id().name() == "JACK" {
            return jack_ports().map(|(_, playback)| playback.len()).unwrap_or(2);
        }
        let dev = output
            .as_deref()
            .and_then(|w| h.output_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(w)))
            .or_else(|| h.default_output_device());
        dev.and_then(|d| d.supported_output_configs().ok().map(|c| c.collect::<Vec<_>>()))
            .and_then(|c| pick(c, None))
            .map(|c| c.channels() as usize)
            .unwrap_or(0)
    })
}

/// The names the driver gives to its input and output channels ("CH 1", "MAIN L"...).
/// ASIO and JACK have them; both lists are empty elsewhere, and the page then numbers the channels.
pub fn channel_names(host: Option<&str>, input: Option<&str>) -> (Vec<String>, Vec<String>) {
    #[cfg(feature = "jack")]
    {
        let host = host.map(str::to_string);
        let jack = on_audio(move || {
            if host_named(host.as_deref()).id().name() != "JACK" {
                return None;
            }
            // "system:capture_1" says no more than "capture_1"; a card's own name is kept.
            let short = |names: Vec<String>| names.into_iter().map(|n| n.strip_prefix("system:").map(str::to_string).unwrap_or(n)).collect();
            Some(jack_ports().map(|(capture, playback)| (short(capture), short(playback))).unwrap_or_default())
        });
        if let Some(names) = jack {
            return names;
        }
    }
    #[cfg(all(windows, feature = "asio"))]
    {
        let (host, input) = (host.map(str::to_string), input.map(str::to_string));
        return on_audio(move || {
            let h = host_named(host.as_deref());
            if h.id().name() != "ASIO" {
                return (Vec::new(), Vec::new());
            }
            // Holding the device keeps its driver loaded while it is asked.
            let dev = input
                .as_deref()
                .and_then(|w| h.input_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(w)))
                .or_else(|| h.default_input_device());
            let Some(dev) = dev else { return (Vec::new(), Vec::new()) };
            let count = |c: Option<Vec<cpal::SupportedStreamConfigRange>>| c.and_then(|c| pick(c, None)).map(|c| c.channels() as usize).unwrap_or(0);
            let ins = count(dev.supported_input_configs().ok().map(|c| c.collect()));
            let outs = count(dev.supported_output_configs().ok().map(|c| c.collect()));
            let names = |is_input: bool, n: usize| -> Vec<String> {
                use asio_sys::bindings::asio_import as ai;
                (0..n)
                    .map(|c| {
                        let mut info = ai::ASIOChannelInfo { channel: c as _, isInput: is_input as _, isActive: 0, channelGroup: 0, type_: 0, name: [0; 32] };
                        if unsafe { ai::ASIOGetChannelInfo(&mut info) } != 0 {
                            return String::new();
                        }
                        // Drivers write these names in the system's 8-bit code page; Latin-1 is close enough.
                        info.name.iter().take_while(|b| **b != 0).map(|b| *b as u8 as char).collect::<String>().trim().to_string()
                    })
                    .collect()
            };
            (names(true, ins), names(false, outs))
        });
    }
    #[allow(unreachable_code)]
    {
        let _ = (host, input);
        (Vec::new(), Vec::new())
    }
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
    let config = config.clone();
    let (ticket, host, input, output) = on_audio(move || open_here(&config, capture, playback))?;
    Ok(Opened { keep: Box::new(Kept(ticket)), host, input, output })
}

/// Opens the streams, keeps them on this thread, and returns their ticket and the names in use.
fn open_here(config: &Config, capture: Capture, playback: Playback) -> Result<(u64, String, String, String), String> {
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
    // ASIO: one driver serves both directions, and its buffers are created together. Two
    // device objects for the same driver do not know about each other: opening the output
    // on the second one frees the input buffers the first one still reads (a crash, at the
    // first or at a later entry). So the output is opened on the very same object.
    let out_dev = if host.id().name() == "ASIO" { in_dev.clone() } else { find(&config.output, false)? };

    // JACK: as many ports as the server has physical ones, not the 64 that cpal offers.
    let jack = if host.id().name() == "JACK" { Some(jack_ports().unwrap_or_default()) } else { None };
    let in_want = jack.as_ref().map(|(capture, _)| jack_fit(capture.len().max(1)));
    let out_want = match &jack {
        Some(_) => Some(jack_fit(config.out_pair * 2 + 2)),
        // The first pair needs two channels; another pair needs all of them open.
        None if config.out_pair == 0 => Some(2),
        None => None,
    };
    let in_cfg = pick(in_dev.supported_input_configs().map_err(|e| format!("Entrée : {e}"))?.collect(), in_want)
        .ok_or("L'entrée ne propose pas 48 kHz : réglez-la sur 48000 Hz dans les paramètres de son.")?;
    let out_cfg = pick(out_dev.supported_output_configs().map_err(|e| format!("Sortie : {e}"))?.collect(), out_want)
        .ok_or("La sortie ne propose pas 48 kHz : réglez-la sur 48000 Hz dans les paramètres de son.")?;
    // A pair the device does not have (another card was chosen since) falls back to the first.
    let first = if config.out_pair * 2 + 1 < out_cfg.channels() as usize { config.out_pair * 2 } else { 0 };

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
        SampleFormat::F32 => build_out::<f32>(&out_dev, &out_stream_cfg, playback, first),
        SampleFormat::I16 => build_out::<i16>(&out_dev, &out_stream_cfg, playback, first),
        SampleFormat::I32 => build_out::<i32>(&out_dev, &out_stream_cfg, playback, first),
        _ => build_out::<u16>(&out_dev, &out_stream_cfg, playback, first),
    }
    .map_err(|e| format!("Ouverture de la sortie : {e}"))?;

    in_stream.play().map_err(|e| format!("Entrée : {e}"))?;
    out_stream.play().map_err(|e| format!("Sortie : {e}"))?;
    #[cfg(feature = "jack")]
    if let Some((capture, playback)) = &jack {
        jack_wire(&in_dev.name().unwrap_or_default(), &out_dev.name().unwrap_or_default(), capture, playback);
    }

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let ticket = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    STREAMS.with(|s| s.borrow_mut().push((ticket, Box::new((in_stream, out_stream)))));
    Ok((ticket, host.id().name().to_string(), in_dev.name().unwrap_or_default(), out_dev.name().unwrap_or_default()))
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

fn build_out<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, mut pb: Playback, first: usize) -> Result<cpal::Stream, cpal::BuildStreamError>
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
                    frame.fill(T::EQUILIBRIUM);
                    frame[first] = T::from_sample(left[i]);
                    frame[first + 1] = T::from_sample(right[i]);
                }
            }
        },
        |e| eprintln!("sortie audio : {e}"),
        None,
    )
}
