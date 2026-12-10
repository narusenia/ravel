// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Audio engine for Ravel.
//!
//! Provides CPAL-based cross-platform audio output, a multi-track mixer
//! (using dasp sample primitives), rubato-based sample rate conversion,
//! basic effects (gain, fade), video-audio synchronisation, and waveform
//! data generation for the timeline UI.
//!
//! # Architecture
//!
//! Audio processing runs on a dedicated prep thread; the CPAL callback runs
//! on a high-priority OS thread and only copies pre-mixed audio from a
//! lock-free channel.  Neither thread allocates on the heap in the hot path.
//!
//! ```text
//! UI Thread ── AudioCommand ──► Prep Thread ── epoch chunks ──► CPAL Callback
//!                                    ▲                            │
//!                              Resample Worker               SyncClock::advance()
//!                                    └────── SyncClock ◄──────────┘
//! ```
//!
//! The [`SyncClock`] is the single source of truth for playback position —
//! the video renderer reads it to determine which frame to display.
//!
//! # The `playback` feature
//!
//! CPAL — and with it the platform's audio device stack (CoreAudio, ALSA) —
//! is reached from [`device`] and [`engine`] and from nowhere else. Both sit
//! behind the default-on `playback` feature so that a caller who mixes
//! without playing, such as `ravel-cli` writing a render's soundtrack, can
//! depend on this crate with `default-features = false` and link no audio
//! device library at all. Everything else — the [`mixer`], the [`mixdown`]
//! mapping, [`resampler`], [`effects`], [`sync`] and [`waveform`] — is
//! device-free and always compiled.

#[cfg(feature = "playback")]
pub mod device;
pub mod effects;
#[cfg(feature = "playback")]
pub mod engine;
pub mod error;
pub mod export;
pub mod mixdown;
pub mod mixer;
pub mod offline;
pub mod resampler;
pub mod sync;
pub mod waveform;

// Re-export key types at crate root for convenience.
#[cfg(feature = "playback")]
pub use device::OutputConfig;
#[cfg(feature = "playback")]
pub use engine::{AudioCommand, AudioEngine, AudioEngineConfig};
pub use error::AudioError;
pub use mixer::{Mixer, MixerConfig, Track, TrackGain, TrackId};
pub use sync::SyncClock;
pub use waveform::WaveformData;
