// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Viewer display settings and adaptive preview-resolution state.

use gpui::Context;
use ravel_core::color::DisplayChannel;
use ravel_ui::panels::viewer::ViewerResolution;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// How long the viewer stays at the adaptive (lowered) factor after the last
/// input signal before it goes back to the selected one
/// ([`super::ProjectState::note_viewer_interaction`]).
///
/// The window has to sit between two numbers. Consecutive mouse moves of one
/// drag arrive a few to some tens of milliseconds apart, and every one of them
/// re-arms this timer, so anything near that interval would let the factor pop
/// back mid-drag — the flicker the mechanism exists to prevent. At the other
/// end, a delay a person notices between releasing the mouse and the picture
/// sharpening starts around 200 ms. 120 ms clears the first by roughly an
/// order of magnitude and stays well inside the second, and it is a constant
/// on purpose: making it a setting asks the user a question about their own
/// mouse they cannot answer (`M5-ux/viewer-preview-resolution.md`, `VRES-4`).
///
/// Public so the integration tests can advance the test clock exactly past it
/// instead of guessing a literal that a retune would silently invalidate.
pub const VIEWER_INPUT_SETTLE: Duration = Duration::from_millis(120);

/// GPUI entity owning the viewer's channel isolation, pixel-readout toggle,
/// and preview resolution factor (including `VRES-4` adaptive downgrade).
pub struct ViewerDisplayState {
    /// Which channel of the composite the viewer shows (`INSP-2`).
    ///
    /// The cell **is** the state, not a copy of it: the display transform on
    /// the evaluation worker reads the same `Arc`, so there is no second value
    /// to drift. Session state like the preview factor, and narrower — not
    /// even `ui_state.json` gets it, because reopening a project with last
    /// week's inspection mode still applied is a bug report waiting to
    /// happen (`viewer-inspection-plan.md`).
    pub(super) display_channel: Arc<AtomicU32>,
    /// Whether the viewer reports the value of the pixel under the pointer
    /// (`INSP-3`).
    ///
    /// The cell **is** the state, for the reason [`Self::display_channel`]'s
    /// is: the worker's display transform reads the same `Arc` and attaches
    /// the linear frame while it is set. Only the on/off lives here — the
    /// scale the values are *printed* on is a UI-side format with no bearing
    /// on what the worker produces, and sits in
    /// [`crate::panels::ViewerReadoutFormat`].
    pub(super) pixel_readout: Arc<AtomicBool>,
    /// Fraction of the composition resolution the viewer evaluates at
    /// (REQ-UI-004). View state, not document content: it is never written to
    /// the `.ravprj`, so opening somebody else's project does not import
    /// their preview setting.
    pub(super) viewer_resolution: ViewerResolution,
    /// Whether the adaptive step is currently in effect, i.e. an input
    /// gesture is in flight and the viewer evaluates one factor below the
    /// selection (`VRES-4`). Set by `note_viewer_interaction` and cleared by
    /// the settle timer it arms.
    pub(super) viewer_input_active: bool,
    /// Generation of the settle timer armed by `note_viewer_interaction`. Every
    /// signal bumps it, so the timers armed by the earlier moves of a drag find
    /// a different generation when they wake and leave the factor alone; only
    /// the last one restores it.
    pub(super) viewer_input_epoch: u64,
}

impl ViewerDisplayState {
    pub(crate) fn new() -> Self {
        Self {
            display_channel: Arc::new(AtomicU32::new(DisplayChannel::default().to_u32())),
            pixel_readout: Arc::new(AtomicBool::new(false)),
            viewer_resolution: ViewerResolution::default(),
            viewer_input_active: false,
            viewer_input_epoch: 0,
        }
    }

    pub(super) fn display_channel_cell(&self) -> Arc<AtomicU32> {
        self.display_channel.clone()
    }

    pub(super) fn pixel_readout_cell(&self) -> Arc<AtomicBool> {
        self.pixel_readout.clone()
    }

    /// Fraction of the composition resolution the viewer evaluates at
    /// (REQ-UI-004).
    pub fn viewer_resolution(&self) -> ViewerResolution {
        self.viewer_resolution
    }

    /// The factor the viewer is **evaluating** at right now, which is what the
    /// pixels on screen were produced with.
    pub fn effective_viewer_resolution(&self) -> ViewerResolution {
        if self.viewer_input_active {
            self.viewer_resolution.lowered()
        } else {
            self.viewer_resolution
        }
    }

    /// Which channel of the composite the viewer shows (`INSP-2`).
    pub fn display_channel(&self) -> DisplayChannel {
        DisplayChannel::from_u32(self.display_channel.load(Ordering::Acquire))
    }

    /// Whether the viewer reports pixel values under the pointer (`INSP-3`).
    pub fn pixel_readout(&self) -> bool {
        self.pixel_readout.load(Ordering::Acquire)
    }

    pub(super) fn set_viewer_resolution(
        &mut self,
        resolution: ViewerResolution,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.viewer_resolution == resolution {
            return false;
        }
        self.viewer_resolution = resolution;
        cx.notify();
        true
    }

    pub(super) fn set_viewer_resolution_on_replace(
        &mut self,
        resolution: ViewerResolution,
        cx: &mut Context<Self>,
    ) {
        if self.viewer_resolution != resolution {
            self.viewer_resolution = resolution;
            cx.notify();
        }
    }

    pub(super) fn set_display_channel(
        &mut self,
        channel: DisplayChannel,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.display_channel() == channel {
            return false;
        }
        self.display_channel
            .store(channel.to_u32(), Ordering::Release);
        cx.notify();
        true
    }

    pub(super) fn set_pixel_readout(&mut self, on: bool, cx: &mut Context<Self>) -> bool {
        if self.pixel_readout() == on {
            return false;
        }
        self.pixel_readout.store(on, Ordering::Release);
        cx.notify();
        true
    }

    pub(super) fn begin_interaction(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        if self.viewer_resolution.lowered() == self.viewer_resolution {
            // The selection is already the coarsest factor, so there is
            // nothing to lower and nothing to restore. Arming a timer anyway
            // would buy one redundant re-evaluation at the *same* resolution
            // at the end of every gesture — the adaptive step is simply a
            // no-op at `Quarter`.
            return None;
        }
        let was_active = self.viewer_input_active;
        self.viewer_input_active = true;
        self.viewer_input_epoch += 1;
        if !was_active {
            cx.notify();
        }
        Some(self.viewer_input_epoch)
    }

    pub(super) fn settle_interaction(&mut self, epoch: u64, cx: &mut Context<Self>) -> bool {
        if self.viewer_input_epoch != epoch {
            return false;
        }
        self.viewer_input_active = false;
        cx.notify();
        true
    }
}
