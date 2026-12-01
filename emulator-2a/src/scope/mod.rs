//! The oscilloscope of the interactive emulator, the `show scope` part.
//!
//! - [`probe`], the signals it can show,
//! - [`screen`], the recording, the settings and the picture,
//! - [`signal`], what it makes of the samples: trigger, period, time base.
pub mod probe;
pub mod screen;
mod signal;

/// Samples per second of emulated time the oscilloscope records.
pub const SAMPLE_RATE: f64 = 48_000.0;
