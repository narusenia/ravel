// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Session GPU device state, zero-copy surface capability, and device-loss
//! recovery tracking.

use gpui::Context;
use ravel_gpu::GpuContext;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whose GPU device died — the only thing that decides whether Ravel can
/// carry on with GPU evaluation this session.
///
/// **This is not a severity.** Both are real losses; they differ in whether a
/// replacement device is reachable:
///
/// * [`Self::Adopted`] — the device came from the window renderer
///   (Linux / FreeBSD / Windows). GPUI rebuilds its renderer and Ravel
///   re-adopts the replacement, so the pipeline comes back on its own
///   (`GPULOSS-3`). Telling the user to restart here would be a lie.
/// * [`Self::SelfOwned`] — the device is one Ravel created (macOS). There is
///   no route to a replacement, so zero-copy is switched off and the session
///   finishes on the CPU fallback (`GPULOSS-4`). Restarting is the only way
///   back to GPU evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuLossScope {
    /// A device adopted from the window renderer, which can be re-adopted.
    Adopted,
    /// A device Ravel created for itself, which cannot be replaced.
    SelfOwned,
}

/// GPUI entity owning the session's [`GpuContext`], device-loss state, and
/// zero-copy surface flag.
pub struct GpuDeviceSession {
    /// The device the evaluation worker runs on, retained so a **second**
    /// worker can be built on it (the render queue).
    pub(super) gpu: Option<GpuContext>,
    /// The abstract device state of the context the workers run on — the same
    /// `Arc` that context carries, so the loss callback Ravel registered on
    /// its own device is visible here (`GPULOSS-1`).
    pub(super) gpu_state: ravel_gpu::GpuDeviceState,
    /// Whether the session has already announced its GPU device loss.
    pub(super) gpu_loss_notified: bool,
    /// Whether a GPU device epoch swap is between its stop and its restart.
    pub(super) eval_restart_in_progress: bool,
    /// Whether the swap now in flight is meant to hand the zero-copy surface
    /// back when it lands (`GPULOSS-3`).
    pub(super) restore_surface_after_swap: bool,
    /// Host capability shared with the evaluation worker.
    pub(super) viewer_surface_enabled: Arc<AtomicBool>,
    /// GPU initialization failure captured at startup.
    pub(super) startup_gpu_error: Option<String>,
}

impl GpuDeviceSession {
    pub(crate) fn new() -> Self {
        Self {
            gpu: None,
            gpu_state: ravel_gpu::GpuDeviceState::new(),
            gpu_loss_notified: false,
            eval_restart_in_progress: false,
            restore_surface_after_swap: false,
            viewer_surface_enabled: Arc::new(AtomicBool::new(false)),
            startup_gpu_error: None,
        }
    }

    pub fn startup_gpu_error(&self) -> Option<&str> {
        self.startup_gpu_error.as_deref()
    }

    /// The device the evaluation worker runs on, for a second worker that
    /// must share it (the render queue). `None` when there is no adapter, or
    /// in tests.
    pub fn gpu_context(&self) -> Option<&GpuContext> {
        self.gpu.as_ref()
    }

    pub fn viewer_surface_enabled(&self) -> bool {
        self.viewer_surface_enabled.load(Ordering::Acquire)
    }

    pub(super) fn viewer_surface_enabled_cell(&self) -> Arc<AtomicBool> {
        self.viewer_surface_enabled.clone()
    }

    pub(super) fn install_device(&mut self, gpu: Option<GpuContext>) {
        self.gpu_state = gpu
            .as_ref()
            .map_or_else(ravel_gpu::GpuDeviceState::new, GpuContext::device_state);
        self.gpu = gpu;
    }

    pub(super) fn set_startup_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.startup_gpu_error = Some(error);
        cx.notify();
    }

    pub(super) fn configure_viewer_surface(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let enabled = enabled && !self.gpu_state.lost();
        if self.viewer_surface_enabled.swap(enabled, Ordering::Release) == enabled {
            return false;
        }
        tracing::info!(enabled, "viewer GPU surface capability changed");
        cx.notify();
        true
    }

    pub(super) fn report_loss(
        &mut self,
        detected: bool,
        cx: &mut Context<Self>,
    ) -> Option<GpuLossScope> {
        let self_owned_loss = self.gpu_state.lost();
        if (!detected && !self_owned_loss) || self.gpu_loss_notified {
            return None;
        }
        self.gpu_loss_notified = true;
        if self_owned_loss && self.viewer_surface_enabled.swap(false, Ordering::Release) {
            tracing::warn!(
                "GPU device lost; zero-copy viewer surface disabled for the rest of the session \
                 (CPU fallback, not a recovery)"
            );
            cx.notify();
        }
        Some(if self_owned_loss {
            GpuLossScope::SelfOwned
        } else {
            GpuLossScope::Adopted
        })
    }

    pub(super) fn begin_restart(&mut self) -> Option<Option<GpuContext>> {
        if self.eval_restart_in_progress {
            return None;
        }
        self.eval_restart_in_progress = true;
        Some(self.gpu.take())
    }

    pub(super) fn finish_restart(&mut self, cx: &mut Context<Self>) -> bool {
        let restore = std::mem::take(&mut self.restore_surface_after_swap);
        self.eval_restart_in_progress = false;
        cx.notify();
        restore
    }
}
