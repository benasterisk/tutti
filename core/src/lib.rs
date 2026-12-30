//! Tutti client engine: audio capture and playback, the network thread and
//! the per-player receive buffers. No user interface here, so the same crate
//! sits under the desktop window, the Android app and the command line.

#[cfg(not(target_os = "android"))]
#[path = "audio_cpal.rs"]
mod audio;
#[cfg(target_os = "android")]
#[path = "audio_oboe.rs"]
mod audio;

pub mod codec;
pub mod crypto;
pub mod engine;
pub mod jitter;
pub mod knock;
mod qos;
pub mod track;

pub use codec::Codec;
pub use audio::{channel_names, devices, hosts, input_channels, output_channels};
pub use engine::{Knock, ChatLine, Config, Engine, InputCfg, InputState, PeerView, Shared, TrackState};
pub use tutti_proto as proto;
