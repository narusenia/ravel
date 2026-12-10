// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Small persisted UI preference types stored in `settings.toml` and
//! `ui_state.json`.
//!
//! These types live in `ravel-project` rather than `ravel-ui` so headless
//! callers (including `ravel-cli`) can load and save `.ravprj` archives and
//! settings layers without pulling in the UI shell crate. `ravel-ui`
//! re-exports them at their panel/module paths.

use ravel_core::types::FrameRate;
use serde::{Deserialize, Serialize};

// ===========================================================================
// Node editor preferences (settings.toml)
// ===========================================================================

/// How an edge is drawn between two ports.
///
/// The serialized spellings are the `settings.toml` values, so renaming a
/// variant changes a file format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStyle {
    #[default]
    Bezier,
    Straight,
    Step,
}

impl EdgeStyle {
    /// The next style in the order the menu lists them, wrapping around — what
    /// the cycle command steps through.
    pub fn cycled(self) -> Self {
        match self {
            Self::Bezier => Self::Straight,
            Self::Straight => Self::Step,
            Self::Step => Self::Bezier,
        }
    }
}

/// Which way the graph flows across a node: ports on the left and right
/// edges, or inputs on the top edge and outputs on the bottom.
///
/// Persisted like [`EdgeStyle`] (`settings.toml`, `node_editor.flow_direction`),
/// so the spellings are a file format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowDirection {
    #[default]
    Horizontal,
    Vertical,
}

// ===========================================================================
// Timeline beat grid (ui_state.json)
// ===========================================================================

/// Accepted tempo range. The lower bound also keeps the beat spacing finite:
/// a `0` (or negative) tempo read from a hand-edited `ui_state.json` would
/// otherwise make the beat spacing infinite or run the grid backwards.
pub const MIN_BPM: f64 = 1.0;
pub const MAX_BPM: f64 = 999.0;

/// Below this beat spacing the grid is drawn as a solid block rather than as
/// lines, so the host stops drawing it instead.
const MIN_BEAT_SPACING_PX: f64 = 4.0;

/// Upper bound on the beats one call may return, so a dense grid at a far
/// zoom-out cannot allocate without limit. At the point the cap bites, beats
/// are far below one pixel apart and the host has already stopped drawing
/// them ([`BpmGrid::is_legible_at`]).
pub const MAX_BEATS_PER_QUERY: usize = 4096;

/// The musical beat grid the Timeline can overlay on the frame grid
/// (they are independent and can be shown together).
///
/// This is **UI state, not a composition attribute**: it steers nothing in
/// the rendered picture, so it is persisted in `ui_state.json` rather than in
/// the document (`docs/implementation/M5-ux/workflow-ux.md`, unit 8).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BpmGrid {
    /// Whether the beat lines are drawn at all.
    pub enabled: bool,
    /// Tempo in beats per minute.
    pub bpm: f64,
    /// Composition frame that carries beat 1. Recorded music almost never
    /// starts on frame 0, so the grid is useless without it.
    pub offset_frames: f64,
}

impl Default for BpmGrid {
    /// Off, at the tempo most sequencers open on. Not `derive`d: a derived
    /// default would be `bpm: 0.0`, and with `#[serde(default)]` a partial
    /// entry such as `{"enabled": true}` would then load as a degenerate grid.
    fn default() -> Self {
        Self {
            enabled: false,
            bpm: 120.0,
            offset_frames: 0.0,
        }
    }
}

impl BpmGrid {
    /// The same grid with out-of-range or non-finite numbers pulled back into
    /// the accepted range. `ui_state.json` is hand-editable and a `NumberInput`
    /// accepts anything the user types, so every entry point sanitizes.
    pub fn sanitized(self) -> Self {
        let default = Self::default();
        Self {
            enabled: self.enabled,
            bpm: if self.bpm.is_finite() {
                self.bpm.clamp(MIN_BPM, MAX_BPM)
            } else {
                default.bpm
            },
            offset_frames: if self.offset_frames.is_finite() {
                self.offset_frames
            } else {
                0.0
            },
        }
    }

    /// Distance between two beats, in frames.
    ///
    /// **Deliberately fractional.** At 24 fps and 140 BPM a beat lands every
    /// 10.2857… frames, so rounding to whole frames would bunch the lines
    /// against the frame grid and drift a full beat over a few bars. Nothing
    /// snaps to this grid — it is a visual guide — so the host paints the
    /// lines at fractional frame positions and lets the pixel rounding happen
    /// once, at paint time.
    pub fn frames_per_beat(&self, frame_rate: FrameRate) -> f64 {
        let fps = frame_rate.as_f64();
        if !fps.is_finite() || fps <= 0.0 || !self.bpm.is_finite() || self.bpm < MIN_BPM {
            return f64::NAN;
        }
        fps * 60.0 / self.bpm
    }

    /// Whether beats are far enough apart at `pixels_per_frame` to read as a
    /// grid rather than as a smear.
    pub fn is_legible_at(&self, frame_rate: FrameRate, pixels_per_frame: f64) -> bool {
        let spacing = self.frames_per_beat(frame_rate) * pixels_per_frame;
        spacing.is_finite() && spacing >= MIN_BEAT_SPACING_PX
    }

    /// Frames of the beats inside `[first_frame, last_frame]`, in order.
    ///
    /// Each frame is computed as `offset + index * frames_per_beat` from the
    /// beat index rather than by accumulating the step, so a long timeline
    /// does not collect floating-point drift. Beats before beat 1 are not
    /// emitted: a negative beat index has no musical meaning here.
    pub fn beat_frames(
        &self,
        frame_rate: FrameRate,
        first_frame: f64,
        last_frame: f64,
    ) -> Vec<f64> {
        let step = self.frames_per_beat(frame_rate);
        // `offset_frames` is checked here too, not only in `sanitized`: this
        // is a pure function anyone may call with a hand-built grid, and a
        // non-finite offset would make every beat NaN right up to the cap.
        if !step.is_finite()
            || step <= 0.0
            || !self.offset_frames.is_finite()
            || !first_frame.is_finite()
            || !last_frame.is_finite()
        {
            return Vec::new();
        }
        let first_index = ((first_frame - self.offset_frames) / step).ceil().max(0.0);
        if !first_index.is_finite() {
            return Vec::new();
        }
        let mut beats = Vec::new();
        let mut index = first_index;
        loop {
            let frame = self.offset_frames + index * step;
            if frame > last_frame || beats.len() >= MAX_BEATS_PER_QUERY {
                break;
            }
            beats.push(frame);
            index += 1.0;
        }
        beats
    }
}

// ===========================================================================
// Viewer preview resolution (ui_state.json)
// ===========================================================================

/// Preview resolution factor applied to the composition resolution before the
/// viewer evaluates it.
///
/// [`ViewerResolution::Half`] is the default. On a 1080p composition it
/// evaluates 960x540, which costs about what the hidden 1024 px long-edge cap
/// it replaces did (1024x576).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerResolution {
    /// Evaluate at the composition resolution.
    Full,
    /// Evaluate at half the composition resolution on each axis.
    #[default]
    Half,
    /// Evaluate at a quarter of the composition resolution on each axis.
    Quarter,
}

impl ViewerResolution {
    /// Every factor, in decreasing quality order. The order the UI offers
    /// them in.
    pub const ALL: [ViewerResolution; 3] = [Self::Full, Self::Half, Self::Quarter];

    /// The divisor this factor applies to each axis.
    pub fn divisor(self) -> u32 {
        match self {
            Self::Full => 1,
            Self::Half => 2,
            Self::Quarter => 4,
        }
    }

    /// Locale key for this factor's name.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Full => "viewer.resolution_full",
            Self::Half => "viewer.resolution_half",
            Self::Quarter => "viewer.resolution_quarter",
        }
    }

    /// The next factor in [`ViewerResolution::ALL`], wrapping past the last.
    pub fn cycled(self) -> Self {
        let index = Self::ALL.iter().position(|factor| *factor == self);
        Self::ALL[(index.unwrap_or(0) + 1) % Self::ALL.len()]
    }

    /// One step coarser, saturating at [`ViewerResolution::Quarter`].
    pub fn lowered(self) -> Self {
        match self {
            Self::Full => Self::Half,
            Self::Half | Self::Quarter => Self::Quarter,
        }
    }

    /// The evaluation resolution for a composition sized `(w, h)`.
    ///
    /// Uses `div_ceil` so a non-empty composition never shrinks to zero and
    /// the aspect ratio stays preserved up to sub-pixel rounding.
    pub fn apply(self, (w, h): (u32, u32)) -> (u32, u32) {
        let divisor = self.divisor();
        (w.div_ceil(divisor), h.div_ceil(divisor))
    }
}
