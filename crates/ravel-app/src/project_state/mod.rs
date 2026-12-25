// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The app-wide project coordinator and its responsibility-split sub-entities
//! (`HIGH-38` / `SWEEP-3-12`).
//!
//! [`ProjectState`] coordinates five independent GPUI entities with matching
//! notification granularity:
//!
//! - [`DocumentState`] — live [`Document`], undo history, and [`NodeRegistry`]
//!   (notifies **only** when document contents change);
//! - [`ViewerDisplayState`] — display channel, pixel readout, and preview
//!   resolution;
//! - [`GpuDeviceSession`] — [`GpuContext`], zero-copy surface capability, and
//!   device-loss recovery state machine;
//! - [`EvalSession`] — background [`EvalService`], compiled composition root,
//!   generation fence, and cache-band tracking (publishes via globals);
//! - [`PersistenceState`] — `.ravprj` path, dirty state, async save queue, and
//!   latest-wins loading (notifies title bar / dirty observers).

pub mod document;
pub mod eval_session;
pub mod gpu_device;
pub mod persistence;
pub mod viewer_display;

pub use document::DocumentState;
pub use eval_session::EvalSession;
pub use gpu_device::{GpuDeviceSession, GpuLossScope};
pub use persistence::{AutoSaveSuspensionGuard, PersistenceState, SaveOutcome};
pub use viewer_display::{VIEWER_INPUT_SETTLE, ViewerDisplayState};

use crate::app_settings;
use crate::panels::viewer::overlay::EvalResults;
use eval_session::{ViewerUpdate, spawn_viewer_eval_service, viewer_blank};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, WeakEntity};
use persistence::{SaveOrigin, SaveRequest};
use ravel_core::cache_budget::SharedCacheBudget;
use ravel_core::color::DisplayChannel;
use ravel_core::composition::{AssetPath, Composition, Document, MediaAssetEntry};
use ravel_core::edit::{CompRef, Created, EditContext, EditError, EditOp};
use ravel_core::id::{AssetId, CompId, LayerId, NodeId};
use ravel_core::registry::NodeRegistry;
use ravel_core::runtime::{EvalService, EvalWorkerHooks, InvalidationHint};
use ravel_core::types::FrameRate;
use ravel_gpu::GpuContext;
use ravel_nodes::register_builtins;
use ravel_project::settings::SettingsLayer;
use ravel_project::ui_state::UiState;
use ravel_ui::document::{
    CompositionSettings, default_document, duplicate_composition, neighbour_composition,
    next_composition_name, remove_composition, update_composition,
};
use ravel_ui::layout_doc::LayoutDocument;
use ravel_ui::panels::timeline::BpmGrid;
use ravel_ui::panels::viewer::ViewerResolution;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// When set, [`ProjectState::new`] skips spawning the background evaluation
/// worker. gpui's deterministic test scheduler panics when a foreign OS
/// thread wakes it (even the worker's shutdown does), so test harnesses that
/// build real workspaces/panels must call
/// [`disable_background_eval_for_tests`] first.
static EVAL_DISABLED_FOR_TESTS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Disable the background evaluation worker for gpui tests.
pub fn disable_background_eval_for_tests() {
    EVAL_DISABLED_FOR_TESTS.store(true, Ordering::SeqCst);
}

/// Durable registry of the app's single [`ProjectState`]. Panels resolve it
/// at construction; a stale weak entity simply fails to upgrade.
pub struct ProjectStateHandle(pub WeakEntity<ProjectState>);

impl Global for ProjectStateHandle {}

/// Durable shared state: latest per-node evaluation durations, merged across
/// background evaluations. Read by the node editor's load readout.
///
/// Wrapped in `Arc` so reading or publishing timings does not deep-clone the
/// whole map twice per evaluation update (`LOW-UI-02`).
#[derive(Clone, Default)]
pub struct NodeEvalTimings(pub Arc<HashMap<NodeId, Duration>>);

impl Global for NodeEvalTimings {}

/// One-shot project operation feedback consumed by the owning workspace.
/// Events keep UI delivery out of ProjectState and avoid a queued Global.
#[derive(Clone, Debug)]
pub enum ProjectEvent {
    GpuInitializationFailed {
        error: String,
    },
    /// The live device can no longer produce GPU evaluation frames.
    GpuDeviceLost(GpuLossScope),
    SaveFailed {
        path: PathBuf,
        error: String,
    },
    SaveChangedDuringWrite {
        path: PathBuf,
    },
    OpenFailed {
        path: PathBuf,
        error: String,
        too_new: bool,
    },
    /// A settings layer could not be persisted ([`crate::app_settings`]).
    SettingsSaveFailed {
        path: PathBuf,
        error: String,
    },
    BackupRecovered {
        path: PathBuf,
        backup: PathBuf,
    },
    MediaImportSkipped {
        failures: Vec<crate::media::import::ImportFailure>,
    },
    /// A relink could not read the file the user picked.
    MediaRelinkFailed {
        failure: crate::media::import::ImportFailure,
    },
}

/// The document the session now holds came from somewhere else: a project that
/// was opened, or a new one. Carries the layout that project embedded, if any.
#[derive(Clone, Debug)]
pub struct DocumentReplaced {
    /// The workspace layout the loaded project embedded, if it opted in.
    pub workspace_layout: Option<LayoutDocument>,
}

/// The document a session with nothing to open starts from: the launch
/// document and the one `File ▸ New` builds.
fn fresh_document(cx: &App) -> Document {
    if app_settings::resolved(cx).startup_creates_composition {
        default_document(app_settings::default_frame_rate(cx))
    } else {
        Document::default()
    }
}

/// App-wide coordinator entity holding handles to the five responsibility-split
/// entities ([`DocumentState`], [`ViewerDisplayState`], [`GpuDeviceSession`],
/// [`EvalSession`], [`PersistenceState`]).
pub struct ProjectState {
    document: Entity<DocumentState>,
    viewer_display: Entity<ViewerDisplayState>,
    gpu_device: Entity<GpuDeviceSession>,
    eval_session: Entity<EvalSession>,
    persistence: Entity<PersistenceState>,
}

impl ProjectState {
    /// Build the session on a GPU device Ravel chooses for itself.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::new_on_host_gpu(None, cx)
    }

    /// Build the session on `host_gpu` when the window renderer supplied one.
    pub fn new_on_host_gpu(host_gpu: Option<GpuContext>, cx: &mut Context<Self>) -> Self {
        let cache_budget = SharedCacheBudget::new(app_settings::resolved(cx).cache_budget());
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let registry = Arc::new(registry);

        let initial_doc = fresh_document(cx);
        let root_comp = initial_doc.root_comp;
        crate::panels::set_active_composition(root_comp, cx);

        let document = cx.new(|_| DocumentState::new(initial_doc, registry));
        let viewer_display = cx.new(|_| ViewerDisplayState::new());
        let gpu_device = cx.new(|_| GpuDeviceSession::new());
        let eval_session = cx.new(|_| EvalSession::new(cache_budget.clone()));
        let persistence = cx.new(|_| PersistenceState::new());

        let mut this = Self {
            document,
            viewer_display,
            gpu_device,
            eval_session,
            persistence,
        };

        cx.on_release(|this, cx| {
            this.persistence.update(cx, |p, _| {
                p.auto_save_task = None;
            });
            cx.set_global(crate::panels::ViewerFrame::default());
            cx.set_global(EvalResults::default());
        })
        .detach();

        let auto_save_interval =
            app_settings::usable_auto_save_interval(&app_settings::resolved(cx));
        this.reconfigure_auto_save(auto_save_interval, cx);

        if !EVAL_DISABLED_FOR_TESTS.load(Ordering::SeqCst) {
            match host_gpu.map_or_else(GpuContext::new_blocking, Ok) {
                Ok(gpu_ctx) => {
                    gpu_ctx.set_cache_budget(cache_budget);
                    let hooks = this.viewer_gpu_hooks(gpu_ctx.clone(), cx);
                    this.install_eval_worker(Some(gpu_ctx), hooks, 0, cx);
                }
                Err(error) => {
                    tracing::error!(%error, "GPU context initialization failed");
                    this.gpu_device
                        .update(cx, |gpu, cx| gpu.set_startup_error(error.to_string(), cx));
                }
            }
        }
        this
    }

    // ----- sub-entity handles -----------------------------------------------

    pub fn document_entity(&self) -> &Entity<DocumentState> {
        &self.document
    }

    pub fn viewer_display_entity(&self) -> &Entity<ViewerDisplayState> {
        &self.viewer_display
    }

    pub fn gpu_device_entity(&self) -> &Entity<GpuDeviceSession> {
        &self.gpu_device
    }

    pub fn eval_session_entity(&self) -> &Entity<EvalSession> {
        &self.eval_session
    }

    pub fn persistence_entity(&self) -> &Entity<PersistenceState> {
        &self.persistence
    }

    // ----- GPU & eval worker lifecycle --------------------------------------

    fn viewer_gpu_hooks(&self, gpu: GpuContext, cx: &App) -> ravel_nodes::GpuEvalHooks {
        let budget = self.eval_session.read(cx).cache_budget.clone();
        let surface_enabled = self.gpu_device.read(cx).viewer_surface_enabled_cell();
        let (display_channel, pixel_readout) = {
            let vd = self.viewer_display.read(cx);
            (vd.display_channel_cell(), vd.pixel_readout_cell())
        };
        ravel_nodes::GpuEvalHooks::with_budget(gpu, budget)
            .with_display_surface_mode(surface_enabled)
            .with_display_channel(display_channel)
            .with_display_pixel_readout(pixel_readout)
    }

    fn install_eval_worker<H: EvalWorkerHooks>(
        &mut self,
        gpu: Option<GpuContext>,
        hooks: H,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let (update_tx, mut update_rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
        let budget = self.eval_session.read(cx).cache_budget.clone();
        let service = spawn_viewer_eval_service(hooks, budget, generation, update_tx);
        self.eval_session.update(cx, |eval, _| {
            eval.eval = Some(service);
            eval.fence_at(generation);
        });
        self.gpu_device
            .update(cx, |device, _| device.install_device(gpu));
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(update) = update_rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_eval_update(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Rebuild the evaluation pipeline on a replacement GPU device (`GPULOSS-2`).
    pub fn restart_eval_on_gpu(&mut self, gpu: GpuContext, cx: &mut Context<Self>) -> bool {
        self.restart_eval_worker(
            Some(gpu.clone()),
            move |this, cx| this.viewer_gpu_hooks(gpu, cx),
            cx,
        )
    }

    /// Take a replacement device the host renderer recovered onto, with the
    /// zero-copy surface off across the swap (`GPULOSS-3`).
    pub fn recover_on_replacement_gpu(&mut self, gpu: GpuContext, cx: &mut Context<Self>) -> bool {
        self.swap_device_with_surface_off(move |this, cx| this.restart_eval_on_gpu(gpu, cx), cx)
    }

    fn swap_device_with_surface_off<F>(&mut self, swap: F, cx: &mut Context<Self>) -> bool
    where
        F: FnOnce(&mut Self, &mut Context<Self>) -> bool,
    {
        self.configure_viewer_surface(false, cx);
        if !swap(self, cx) {
            return false;
        }
        self.gpu_device.update(cx, |device, _| {
            device.restore_surface_after_swap = true;
        });
        true
    }

    fn restart_eval_worker<H, F>(
        &mut self,
        gpu: Option<GpuContext>,
        make_hooks: F,
        cx: &mut Context<Self>,
    ) -> bool
    where
        H: EvalWorkerHooks,
        F: FnOnce(&Self, &App) -> H + 'static,
    {
        let Some(retiring_gpu) = self
            .gpu_device
            .update(cx, |device, _| device.begin_restart())
        else {
            tracing::debug!("a GPU device epoch swap is already running; request ignored");
            return false;
        };

        let generation = self.eval_session.update(cx, |eval, _| {
            let generation = eval
                .eval
                .as_ref()
                .map_or(eval.published_generation, EvalService::latest_generation);
            eval.fence_at(generation);
            generation
        });

        let blank = self.viewer_blank(cx);
        cx.set_global(blank);
        cx.set_global(EvalResults::default());

        let retiring_render = crate::export::render_service(cx)
            .and_then(|render| render.update(cx, |render, _| render.take_queue_for_new_gpu()));
        let stopping = self.eval_session.update(cx, |eval, _| {
            eval.eval.take().and_then(EvalService::shutdown)
        });

        cx.spawn(async move |this, cx| {
            use gpui::AppContext as _;
            cx.background_spawn(async move {
                if let Some(queue) = retiring_render {
                    queue.shutdown();
                }
                if let Some(handle) = stopping
                    && handle.join().is_err()
                {
                    tracing::error!("evaluation worker thread panicked during device recovery");
                }
                drop(retiring_gpu);
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let hooks = make_hooks(this, cx);
                this.install_eval_worker(gpu, hooks, generation, cx);
                let restore = this
                    .gpu_device
                    .update(cx, |device, cx| device.finish_restart(cx));
                if restore {
                    this.configure_viewer_surface(true, cx);
                }
                this.request_viewer_eval(InvalidationHint::Structural, cx);
            });
        })
        .detach();
        true
    }

    pub fn startup_gpu_error<'a>(&self, cx: &'a App) -> Option<&'a str> {
        self.gpu_device.read(cx).startup_gpu_error()
    }

    /// The device the evaluation worker runs on, for a second worker that
    /// must share it (the render queue).
    pub fn gpu_context<'a>(&self, cx: &'a App) -> Option<&'a GpuContext> {
        self.gpu_device.read(cx).gpu_context()
    }

    /// Report a device-loss observation from an existing update path.
    pub fn report_gpu_device_loss(&mut self, detected: bool, cx: &mut Context<Self>) {
        self.report_gpu_device_loss_inner(detected, true, cx);
    }

    fn report_gpu_device_loss_inner(
        &mut self,
        detected: bool,
        request_replacement: bool,
        cx: &mut Context<Self>,
    ) {
        let scope = self
            .gpu_device
            .update(cx, |device, cx| device.report_loss(detected, cx));
        if let Some(scope) = scope {
            if scope == GpuLossScope::SelfOwned {
                // Release any retired GPU frame lease held in `ViewerFrame` or
                // `FrameCache` immediately, clear the Timeline cache band, and
                // fence in-flight evaluations so a failed CPU fallback or
                // absent worker cannot leave a dead GPU texture pinned
                // (`MED-APP-42` / `SWEEP-5-02`).
                self.eval_session.update(cx, |eval, cx| {
                    eval.clear_frame_cache();
                    eval.clear_cache_band(cx);
                    eval.fence_in_flight_results();
                });
                let blank = self.viewer_blank(cx);
                cx.set_global(blank);
                cx.set_global(EvalResults::default());
                if request_replacement {
                    self.request_viewer_eval(InvalidationHint::None, cx);
                }
            }
            cx.emit(ProjectEvent::GpuDeviceLost(scope));
        }
    }

    /// Configure whether the live GPUI host can sample the worker's output
    /// texture directly.
    pub fn configure_viewer_surface(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let changed = self.gpu_device.update(cx, |device, cx| {
            device.configure_viewer_surface(enabled, cx)
        });
        if changed {
            self.request_viewer_eval(InvalidationHint::None, cx);
        }
    }

    pub fn cache_budget<'a>(&self, cx: &'a App) -> &'a SharedCacheBudget {
        self.eval_session.read(cx).cache_budget()
    }

    // ----- document & registry readers --------------------------------------

    pub fn document<'a>(&self, cx: &'a App) -> &'a Document {
        self.document.read(cx).document()
    }

    pub fn document_revision(&self, cx: &App) -> u64 {
        self.document.read(cx).revision()
    }

    pub fn project_path<'a>(&self, cx: &'a App) -> Option<&'a Path> {
        self.persistence.read(cx).project_path()
    }

    pub fn project_root(&self, cx: &App) -> Option<PathBuf> {
        self.persistence.read(cx).project_root()
    }

    pub(crate) fn generation(&self, cx: &App) -> u64 {
        self.persistence.read(cx).generation()
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.persistence.read(cx).is_dirty()
    }

    pub fn registry<'a>(&self, cx: &'a App) -> &'a NodeRegistry {
        self.document.read(cx).registry()
    }

    /// The same registry as a shared handle, for panels and the overlay snapshot.
    pub fn shared_registry(&self, cx: &App) -> Arc<NodeRegistry> {
        self.document.read(cx).shared_registry()
    }

    /// Replace the shared node registry.
    pub fn set_registry(&mut self, registry: Arc<NodeRegistry>, cx: &mut App) {
        self.document
            .update(cx, |doc, _| doc.set_registry(registry));
    }

    /// The composition the UI is editing, resolved in the live document.
    pub fn active_composition<'a>(&self, cx: &'a App) -> Option<&'a Composition> {
        crate::panels::active_composition_in(self.document(cx), cx)
    }

    /// Switch the composition the UI edits (REQ-UI-013).
    ///
    /// Leaves [`DocumentState`] untouched and un-notified: the document itself
    /// did not change, so `SelectionState`'s `comp_rev` is the sole notification
    /// path to panels.
    pub fn set_active_composition(&mut self, comp: Option<CompId>, cx: &mut Context<Self>) {
        if crate::panels::active_composition(cx) == comp {
            return;
        }
        crate::panels::set_active_composition(comp, cx);
        self.eval_session.update(cx, |eval, _| {
            eval.compiled = None;
            eval.structure_epoch += 1;
            eval.fence_in_flight_results();
        });
        let doc = self.document(cx).clone();
        crate::audio::sync_from_document(&doc, cx);
        self.request_viewer_eval(InvalidationHint::Structural, cx);
    }

    // ----- document edits ---------------------------------------------------

    /// Live (mid-gesture) document update: no undo step is recorded.
    pub fn apply_document(
        &mut self,
        doc: Document,
        hint: InvalidationHint,
        cx: &mut Context<Self>,
    ) {
        self.note_viewer_interaction(cx);
        self.persistence.update(cx, |p, cx| p.bump_revision(cx));
        self.document.update(cx, |d, cx| d.apply(doc, cx));
        self.document_changed(hint, cx);
    }

    /// Committed document update: records one undo step.
    pub fn commit_document(
        &mut self,
        doc: Document,
        hint: InvalidationHint,
        cx: &mut Context<Self>,
    ) {
        self.persistence.update(cx, |p, cx| p.bump_revision(cx));
        self.document.update(cx, |d, cx| d.commit(doc, cx));
        self.document_changed(hint, cx);
    }

    /// Commit `doc` as one undo step only when it differs from the last
    /// committed snapshot. Returns `false` and clears any pending preview flag
    /// when a gesture ended back on the committed baseline (e.g. a clamped
    /// trim or zero-delta roundtrip drag) without recording a no-op undo step.
    /// If the live preview differed from `doc`, observers and the evaluator are
    /// still notified so they repaint back to the baseline.
    pub fn commit_document_if_changed(
        &mut self,
        doc: Document,
        hint: InvalidationHint,
        cx: &mut Context<Self>,
    ) -> bool {
        let (committed, live_changed) = self
            .document
            .update(cx, |d, cx| d.commit_if_changed(doc, cx));
        if committed {
            self.persistence.update(cx, |p, cx| p.bump_revision(cx));
        }
        if committed || live_changed {
            self.document_changed(hint, cx);
        }
        committed
    }

    /// Discard uncommitted live edits (cancelled gestures).
    pub fn revert_document(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.document.update(cx, |d, cx| d.revert(cx));
        if changed {
            self.persistence.update(cx, |p, cx| p.bump_revision(cx));
            self.document_changed(InvalidationHint::Structural, cx);
        }
        changed
    }

    /// Clear a stale uncommitted-gesture flag without recording an undo step or
    /// bumping persistence revision when a completed preview returned to its
    /// starting snapshot (e.g. a zero-delta drag release).
    pub fn clear_uncommitted_preview_if_unchanged(&mut self, cx: &mut Context<Self>) -> bool {
        self.document
            .update(cx, |d, _| d.clear_uncommitted_if_unchanged())
    }

    /// Cancel a gesture against the snapshot it captured at begin time.
    pub fn restore_document_snapshot(
        &mut self,
        snapshot: Document,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self
            .document
            .update(cx, |d, cx| d.restore_snapshot(snapshot, cx));
        if changed {
            self.persistence.update(cx, |p, cx| p.bump_revision(cx));
            self.document_changed(InvalidationHint::Structural, cx);
        }
        changed
    }

    /// Document-level undo (REQ-LAYER-009).
    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.document.update(cx, |d, cx| d.undo(cx));
        if changed {
            self.persistence.update(cx, |p, cx| p.bump_revision(cx));
            self.document_changed(InvalidationHint::Structural, cx);
        }
        changed
    }

    /// Document-level redo.
    pub fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.document.update(cx, |d, cx| d.redo(cx));
        if changed {
            self.persistence.update(cx, |p, cx| p.bump_revision(cx));
            self.document_changed(InvalidationHint::Structural, cx);
        }
        changed
    }

    // ----- project file (`.ravprj`) -----------------------------------------

    /// Replace the document with a fresh default one (File ▸ New).
    pub fn new_document(&mut self, cx: &mut Context<Self>) {
        app_settings::set_project_layer(SettingsLayer::default(), cx);
        let document = fresh_document(cx);
        self.persistence.update(cx, |p, cx| p.bump_revision(cx));
        self.replace_document(
            document,
            None,
            &UiState::default(),
            SettingsLayer::default(),
            cx,
        );
        cx.emit(DocumentReplaced {
            workspace_layout: None,
        });
    }

    /// Configure the periodic auto-save timer from resolved settings.
    ///
    /// `None` disables automatic saving and cancels any running timer. Calling
    /// this with the already-active interval is a no-op so unrelated settings
    /// re-resolutions do not reset the countdown.
    pub fn reconfigure_auto_save(&mut self, interval: Option<Duration>, cx: &mut Context<Self>) {
        let changed = self.persistence.update(cx, |p, _| {
            if p.auto_save_interval == interval {
                return false;
            }
            p.auto_save_interval = interval;
            p.auto_save_task = None;
            true
        });
        if !changed {
            return;
        }
        let Some(interval) = interval else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let still_alive = this
                    .update(cx, |this, cx| {
                        this.maybe_auto_save(cx);
                    })
                    .is_ok();
                if !still_alive {
                    break;
                }
            }
        });
        self.persistence.update(cx, |p, _| {
            p.auto_save_task = Some(task);
        });
    }

    /// Suspend periodic auto-save ticks until the returned guard is dropped.
    pub fn suspend_auto_save(&self, cx: &App) -> AutoSaveSuspensionGuard {
        self.persistence.read(cx).suspend_auto_save()
    }

    /// Trigger one automatic save when every precondition holds:
    ///
    /// - the project already has a `.ravprj` destination on disk (untitled
    ///   documents are never written to a guessed path);
    /// - the document or project settings have unsaved changes;
    /// - no save is already in flight or queued;
    /// - no RAII suspension guard is held (unsaved-changes dialog or active
    ///   interactive drag); and
    /// - no live mid-gesture edit (`apply_document`) is currently uncommitted.
    fn maybe_auto_save(&mut self, cx: &mut Context<Self>) {
        if self.document.read(cx).has_uncommitted_gesture() {
            return;
        }
        let path = {
            let p = self.persistence.read(cx);
            if p.is_auto_save_suspended()
                || !p.is_dirty()
                || p.save_in_flight
                || !p.pending_saves.is_empty()
            {
                return;
            }
            let Some(path) = p.project_path.clone() else {
                return;
            };
            path
        };
        let workspace_layout = crate::workspace::session(cx).and_then(|session| {
            crate::layout_persist::document_for_embedding(session.read(cx).shell.layout(), cx)
        });
        self.enqueue_save(path, workspace_layout, SaveOrigin::Auto, None, cx);
    }

    pub fn save_project_to(
        &mut self,
        path: PathBuf,
        workspace_layout: Option<LayoutDocument>,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_save(path, workspace_layout, SaveOrigin::Manual, None, cx);
    }

    pub fn save_project_to_then(
        &mut self,
        path: PathBuf,
        workspace_layout: Option<LayoutDocument>,
        completion: impl FnOnce(SaveOutcome, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_save(
            path,
            workspace_layout,
            SaveOrigin::Manual,
            Some(Box::new(completion)),
            cx,
        );
    }

    fn enqueue_save(
        &mut self,
        path: PathBuf,
        workspace_layout: Option<LayoutDocument>,
        origin: SaveOrigin,
        completion: Option<persistence::SaveCompletion>,
        cx: &mut Context<Self>,
    ) {
        let document = self.document(cx).clone();
        let viewer_resolution = self.viewer_resolution(cx);
        let (generation, revision) = {
            let p = self.persistence.read(cx);
            (p.generation, p.revision)
        };
        let request = SaveRequest {
            path,
            document,
            ui_state: UiState {
                active_comp: crate::panels::active_composition(cx),
                bpm_grid: Some(crate::panels::bpm_grid(cx))
                    .filter(|grid| *grid != BpmGrid::default()),
                loop_ranges: crate::panels::loop_ranges(cx).into_iter().collect(),
                collapsed_param_groups: crate::panels::collapsed_param_groups(cx)
                    .into_iter()
                    .collect(),
                show_node_param_values: Some(crate::panels::show_node_param_values(cx))
                    .filter(|shown| !shown),
                viewer_resolution: Some(viewer_resolution)
                    .filter(|factor| *factor != ViewerResolution::default()),
            },
            workspace_layout,
            settings: app_settings::layer(app_settings::SettingsScope::Project, cx),
            generation,
            revision,
            origin,
            completion,
        };
        let start_now = self.persistence.update(cx, |p, _| {
            if p.save_in_flight {
                p.pending_saves.push_back(request);
                None
            } else {
                p.save_in_flight = true;
                Some(request)
            }
        });
        if let Some(request) = start_now {
            self.spawn_save(request, cx);
        }
    }

    fn spawn_save(&mut self, request: SaveRequest, cx: &mut Context<Self>) {
        let SaveRequest {
            path,
            document,
            ui_state,
            workspace_layout,
            settings,
            generation,
            revision,
            origin,
            completion,
        } = request;
        let write_path = path.clone();
        let write = cx.background_executor().spawn(async move {
            let created_at = ravel_project::read_created_at(&write_path)
                .unwrap_or_else(ravel_project::timestamp::rfc3339_now);
            let project_name = write_path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string());
            let mut file =
                ravel_project::ProjectFile::from_document(project_name, created_at, document);
            file.manifest.modified_at = ravel_project::timestamp::rfc3339_now();
            file.settings = settings;
            file.ui_state = ui_state;
            file.workspace_layout = workspace_layout.and_then(|layout| {
                layout
                    .to_toml()
                    .inspect_err(|err| {
                        tracing::warn!(%err, "omitting unencodable workspace_layout.toml");
                    })
                    .ok()
            });
            file.save(&write_path)
        });
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                enum SaveEffect {
                    Outcome(SaveOutcome, bool),
                    ChangedDuringWrite(SaveOutcome, bool),
                    Superseded,
                    Failed(String),
                }
                let effect = match result {
                    Ok(()) => this.persistence.update(cx, |p, cx| {
                        if p.generation == generation {
                            let root_moved =
                                ravel_project::project_root_of(&path) != p.project_root();
                            p.project_path = Some(path.clone());
                            p.saved_revision = revision;
                            p.save_in_flight = false;
                            cx.notify();
                            if p.revision == revision {
                                SaveEffect::Outcome(SaveOutcome::Saved, root_moved)
                            } else {
                                SaveEffect::ChangedDuringWrite(
                                    SaveOutcome::SavedButDirty,
                                    root_moved,
                                )
                            }
                        } else {
                            p.save_in_flight = false;
                            cx.notify();
                            SaveEffect::Superseded
                        }
                    }),
                    Err(err) => {
                        this.persistence.update(cx, |p, cx| {
                            p.save_in_flight = false;
                            cx.notify();
                        });
                        SaveEffect::Failed(err.to_string())
                    }
                };
                let outcome = match effect {
                    SaveEffect::Outcome(outcome, root_moved) => {
                        if root_moved {
                            this.rebase_asset_references(cx);
                        }
                        outcome
                    }
                    SaveEffect::ChangedDuringWrite(outcome, root_moved) => {
                        // Editing during a background auto-save is expected:
                        // keep the project dirty so the next interval saves
                        // the newer edits instead of showing a manual-save
                        // "Save again before continuing" warning.
                        if origin == SaveOrigin::Manual {
                            cx.emit(ProjectEvent::SaveChangedDuringWrite { path: path.clone() });
                        }
                        if root_moved {
                            this.rebase_asset_references(cx);
                        }
                        outcome
                    }
                    SaveEffect::Superseded => {
                        tracing::warn!(
                            path = %path.display(),
                            "save finished after the document was replaced; path not adopted"
                        );
                        SaveOutcome::Superseded
                    }
                    SaveEffect::Failed(error) => {
                        tracing::error!(%error, path = %path.display(), "failed to save project");
                        cx.emit(ProjectEvent::SaveFailed {
                            path: path.clone(),
                            error,
                        });
                        SaveOutcome::Failed
                    }
                };
                let next = this.persistence.update(cx, |p, _| {
                    let next = p.pending_saves.pop_front();
                    if next.is_some() {
                        p.save_in_flight = true;
                    }
                    next
                });
                if let Some(next) = next {
                    this.spawn_save(next, cx);
                }
                if let Some(completion) = completion {
                    cx.defer(move |cx| completion(outcome, cx));
                }
            });
        })
        .detach();
    }

    fn rebase_asset_references(&mut self, cx: &mut Context<Self>) {
        let root = self.project_root(cx);
        let changed = self.document.update(cx, |doc, cx| {
            doc.rederive(
                |document| {
                    document
                        .clone()
                        .with_relativized_assets(root.as_deref())
                        .with_resolved_assets(root.as_deref(), &HashMap::new())
                },
                cx,
            )
        });
        if !changed {
            return;
        }
        tracing::info!(
            root = ?root,
            "rebased asset references on the new project root"
        );
        self.document_changed(InvalidationHint::Structural, cx);
    }

    /// Advance changed assets' content revisions and re-request evaluation.
    pub fn advance_changed_assets(
        &mut self,
        changed: &HashSet<PathBuf>,
        cx: &mut Context<Self>,
    ) -> bool {
        let ids = crate::media::watch::changed_assets(self.document(cx), changed);
        if ids.is_empty() {
            return false;
        }
        tracing::info!(assets = ids.len(), "media files changed on disk");
        self.document.update(cx, |doc, cx| {
            doc.rederive(
                |document| crate::media::watch::advance_content_revisions(document, changed),
                cx,
            )
        });
        crate::audio::invalidate_assets(&ids, cx);
        self.eval_session
            .update(cx, |eval, _| eval.fence_in_flight_results());
        self.document_changed(InvalidationHint::Structural, cx);
        true
    }

    /// Load a `.ravprj` from `path`, replacing the current document.
    pub fn load_project_from(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (request, revision) = self.persistence.update(cx, |p, _| {
            p.load_request += 1;
            (p.load_request, p.revision)
        });
        let registry = self.shared_registry(cx);
        let read =
            cx.background_executor().spawn({
                let path = path.clone();
                async move {
                    ravel_project::ProjectFile::load_with_backup_and_registry(&path, &registry)
                }
            });
        cx.spawn(async move |this, cx| match read.await {
            Ok(loaded) => {
                let _ = this.update(cx, |this, cx| {
                    let still_current = {
                        let p = this.persistence.read(cx);
                        p.load_request == request && p.revision == revision
                    };
                    if still_current {
                        let file = loaded.project;
                        let workspace_layout = file.workspace_layout.as_deref().and_then(|text| {
                            LayoutDocument::from_toml(text)
                                .inspect_err(|err| {
                                    tracing::warn!(%err, "ignoring unreadable workspace_layout.toml");
                                })
                                .ok()
                        });
                        this.replace_document(
                            file.document,
                            Some(path),
                            &file.ui_state,
                            file.settings,
                            cx,
                        );
                        cx.emit(DocumentReplaced { workspace_layout });
                        if let Some(backup) = loaded.recovered_from {
                            cx.emit(ProjectEvent::BackupRecovered {
                                path: this
                                    .project_path(cx)
                                    .map(Path::to_path_buf)
                                    .unwrap_or_default(),
                                backup,
                            });
                        }
                    } else {
                        tracing::warn!(
                            path = %path.display(),
                            "discarding loaded project: superseded or edited while reading"
                        );
                    }
                });
            }
            Err(err) => {
                tracing::error!(%err, path = %path.display(), "failed to load project");
                let _ = this.update(cx, |this, cx| {
                    let still_current = {
                        let p = this.persistence.read(cx);
                        p.load_request == request && p.revision == revision
                    };
                    if still_current {
                        cx.emit(ProjectEvent::OpenFailed {
                            path,
                            error: err.to_string(),
                            too_new: err.is_too_new(),
                        });
                    }
                });
            }
        })
        .detach();
    }

    // ----- settings (`SET-1`) -----------------------------------------------

    /// Record that the project settings layer changed, so the project counts
    /// as having unsaved changes. Notifies only [`PersistenceState`].
    pub fn mark_settings_changed(&mut self, cx: &mut Context<Self>) {
        self.persistence.update(cx, |p, cx| p.bump_revision(cx));
    }

    pub fn report_settings_write_failure(
        &mut self,
        path: PathBuf,
        error: String,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ProjectEvent::SettingsSaveFailed { path, error });
    }

    fn replace_document(
        &mut self,
        document: Document,
        path: Option<PathBuf>,
        ui_state: &UiState,
        settings: SettingsLayer,
        cx: &mut Context<Self>,
    ) {
        let active_comp = ui_state.initial_active_comp(&document);
        let bpm_grid = ui_state.bpm_grid();
        let loop_ranges = ui_state.loop_ranges(&document);
        let collapsed_param_groups = ui_state.collapsed_param_groups();
        let show_node_param_values = ui_state.show_node_param_values();
        let viewer_resolution = ui_state.viewer_resolution();

        self.document.update(cx, |d, cx| d.replace(document, cx));
        crate::panels::set_active_composition(active_comp, cx);
        crate::panels::set_bpm_grid(bpm_grid, cx);
        crate::panels::set_loop_ranges(loop_ranges, cx);
        crate::panels::set_collapsed_param_groups(collapsed_param_groups, cx);
        crate::panels::set_show_node_param_values(show_node_param_values, cx);
        self.viewer_display.update(cx, |vd, cx| {
            vd.set_viewer_resolution_on_replace(viewer_resolution, cx)
        });
        app_settings::set_project_layer(settings, cx);
        self.persistence
            .update(cx, |p, cx| p.reset_for_replaced_document(path, cx));
        self.eval_session.update(cx, |eval, _| {
            eval.compiled = None;
            eval.structure_epoch += 1;
            eval.pending_hint = InvalidationHint::None;
            eval.fence_in_flight_results();
        });
        crate::audio::document_replaced(cx);
        if cx.has_global::<NodeEvalTimings>() {
            cx.set_global(NodeEvalTimings::default());
        }
        let doc = self.document(cx).clone();
        crate::audio::sync_from_document(&doc, cx);
        self.request_viewer_eval(InvalidationHint::Structural, cx);
    }

    // ----- high-level document operations -----------------------------------

    pub fn add_layer_from_template(
        &mut self,
        template_key: &str,
        cx: &mut Context<Self>,
    ) -> Option<LayerId> {
        let comp = self.active_composition(cx)?.id;
        let op = EditOp::AddLayer {
            comp: CompRef::Id(comp),
            template: template_key.to_string(),
            alias: None,
        };
        match self.apply_edit_op(&op, cx) {
            Ok(applied) => {
                let layer_id = applied.created.iter().find_map(|c| match c {
                    Created::Layer(id) => Some(*id),
                    _ => None,
                });
                self.commit_document(applied.document, InvalidationHint::Structural, cx);
                layer_id
            }
            Err(err) => {
                tracing::error!(%err, code = err.code(), template_key, "adding a layer failed");
                None
            }
        }
    }

    pub fn commit_edit_ops(
        &mut self,
        ops: &[EditOp],
        cx: &mut Context<Self>,
    ) -> Result<ravel_core::edit::Applied, ravel_core::edit::BatchError> {
        let doc = self.document(cx).clone();
        let registry = self.shared_registry(cx);
        let ctx = EditContext {
            registry: &registry,
            local_frame: None,
            allow_driven_overwrite: false,
        };
        let applied = ravel_core::edit::apply_batch(&doc, ops, &ctx)?;
        if applied.document != doc {
            self.commit_document(applied.document.clone(), InvalidationHint::Structural, cx);
        }
        Ok(applied)
    }

    pub fn edit_ops_skipping_refused(
        &mut self,
        ops: &[EditOp],
        local_frame: Option<u64>,
        hint: InvalidationHint,
        commit: bool,
        cx: &mut Context<Self>,
    ) -> Vec<ravel_core::edit::BatchError> {
        let doc = self.document(cx).clone();
        let registry = self.shared_registry(cx);
        let ctx = EditContext {
            registry: &registry,
            local_frame,
            allow_driven_overwrite: true,
        };
        let mut refused = Vec::new();
        let document = match ravel_core::edit::apply_batch(&doc, ops, &ctx) {
            Ok(applied) => applied.document,
            Err(_) => {
                let mut document = doc;
                for (index, op) in ops.iter().enumerate() {
                    match ravel_core::edit::apply(&document, op, &ctx) {
                        Ok(applied) => document = applied.document,
                        Err(error) => refused.push(ravel_core::edit::BatchError { index, error }),
                    }
                }
                document
            }
        };
        if refused.len() < ops.len() {
            if commit {
                self.commit_document(document, hint, cx);
            } else {
                self.apply_document(document, hint, cx);
            }
        }
        refused
    }

    fn apply_edit_op(&self, op: &EditOp, cx: &App) -> Result<ravel_core::edit::Applied, EditError> {
        let doc = self.document(cx);
        let registry = self.registry(cx);
        let edit_cx = EditContext {
            registry,
            local_frame: None,
            allow_driven_overwrite: false,
        };
        ravel_core::edit::apply(doc, op, &edit_cx)
    }

    // ----- media import (REQ-UI-010) ----------------------------------------

    pub fn import_media(
        &mut self,
        probed: Vec<crate::media::import::ProbedAsset>,
        skipped: Vec<crate::media::import::ImportFailure>,
        cx: &mut Context<Self>,
    ) -> crate::media::import::ImportSummary {
        let mut summary = crate::media::import::ImportSummary {
            skipped,
            ..crate::media::import::ImportSummary::default()
        };
        if !summary.skipped.is_empty() {
            cx.emit(ProjectEvent::MediaImportSkipped {
                failures: summary.skipped.clone(),
            });
        }
        if probed.is_empty() {
            return summary;
        }

        let project_root = self.project_root(cx);
        let mut doc = self.document(cx).clone();
        let mut batch_ids: HashMap<PathBuf, AssetId> = HashMap::new();
        let mut registered = false;
        for asset in probed {
            let id = match batch_ids.get(&asset.path).copied().or_else(|| {
                doc.media_assets.iter().find_map(|(id, entry)| {
                    (entry.resolved.as_deref() == Some(asset.path.as_path())).then_some(*id)
                })
            }) {
                Some(id) => id,
                None => {
                    registered = true;
                    let id = AssetId::next();
                    let name = unique_display_name(&doc, &asset.path);
                    doc = doc.with_media_asset_entry(
                        id,
                        MediaAssetEntry {
                            name,
                            color_space: None,
                            path: AssetPath::for_project_root(&asset.path, project_root.as_deref()),
                            kind: asset.kind.clone(),
                            metadata: asset.metadata.clone(),
                            exposed_owner: None,
                            resolved: Some(asset.path.clone()),
                            content_revision: 0,
                        },
                    );
                    id
                }
            };
            batch_ids.insert(asset.path.clone(), id);
            summary.imported.push((id, asset.path.clone()));
        }

        if registered {
            self.commit_document(doc, InvalidationHint::Structural, cx);
        }
        summary
    }

    pub fn relink_media_asset(
        &mut self,
        id: AssetId,
        probed: crate::media::import::ProbedAsset,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = self.document(cx).get_media_asset(id).cloned() else {
            tracing::warn!(?id, "relink: the asset is no longer in the project");
            return false;
        };
        let relinked = MediaAssetEntry {
            name: entry.name.clone(),
            path: AssetPath::for_project_root(&probed.path, self.project_root(cx).as_deref()),
            kind: probed.kind,
            metadata: probed.metadata,
            color_space: entry.color_space,
            exposed_owner: entry.exposed_owner.clone(),
            resolved: Some(probed.path),
            content_revision: entry.content_revision,
        };
        if relinked == entry {
            return false;
        }
        let doc = self
            .document(cx)
            .clone()
            .with_media_asset_entry(id, relinked);
        self.commit_document(doc, InvalidationHint::Structural, cx);
        true
    }

    pub fn report_relink_failure(
        &mut self,
        failure: crate::media::import::ImportFailure,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ProjectEvent::MediaRelinkFailed { failure });
    }

    pub fn add_asset_layers(
        &mut self,
        asset_ids: &[AssetId],
        start_frame: i64,
        cx: &mut Context<Self>,
    ) -> Vec<LayerId> {
        let Some(comp) = self.active_composition(cx).map(|comp| comp.id) else {
            tracing::warn!("add as layer: no active composition");
            return Vec::new();
        };
        let doc = self.document(cx).clone();
        let registry = self.shared_registry(cx);
        let (doc, layers) =
            ravel_ui::document::add_media_layers(&doc, comp, &registry, asset_ids, start_frame);
        if layers.is_empty() {
            return layers;
        }
        self.commit_document(doc, InvalidationHint::Structural, cx);
        layers
    }

    pub fn playhead_frame(cx: &App) -> i64 {
        cx.try_global::<crate::panels::PlaybackPosition>()
            .map(|position| position.frame as i64)
            .unwrap_or(0)
    }

    // ----- composition management (REQ-UI-013) ------------------------------

    pub fn new_composition_defaults(&self, cx: &App) -> CompositionSettings {
        let name = next_composition_name(self.document(cx));
        match self.active_composition(cx) {
            Some(active) => CompositionSettings {
                name,
                ..CompositionSettings::from_composition(active)
            },
            None => CompositionSettings {
                frame_rate: app_settings::default_frame_rate(cx),
                ..CompositionSettings::fallback(name)
            },
        }
    }

    pub fn create_composition(
        &mut self,
        settings: CompositionSettings,
        cx: &mut Context<Self>,
    ) -> Option<CompId> {
        let op = EditOp::AddComposition {
            settings,
            alias: None,
        };
        match self.apply_edit_op(&op, cx) {
            Ok(applied) => {
                let id = applied.created.iter().find_map(|c| match c {
                    Created::Composition(id) => Some(*id),
                    _ => None,
                })?;
                self.commit_document(applied.document, InvalidationHint::Structural, cx);
                self.set_active_composition(Some(id), cx);
                Some(id)
            }
            Err(err) => {
                tracing::error!(%err, code = err.code(), "creating a composition failed");
                None
            }
        }
    }

    pub fn apply_composition_settings(
        &mut self,
        comp: CompId,
        settings: CompositionSettings,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = update_composition(self.document(cx), comp, |current| {
            settings.apply_to(current)
        }) else {
            return;
        };
        self.commit_document(doc, InvalidationHint::Structural, cx);
    }

    pub fn duplicate_composition(
        &mut self,
        comp: CompId,
        cx: &mut Context<Self>,
    ) -> Option<CompId> {
        let (doc, id) = duplicate_composition(self.document(cx), comp)?;
        self.commit_document(doc, InvalidationHint::Structural, cx);
        self.set_active_composition(Some(id), cx);
        Some(id)
    }

    pub fn delete_composition(&mut self, comp: CompId, cx: &mut Context<Self>) {
        let successor = neighbour_composition(self.document(cx), comp);
        let Some(doc) = remove_composition(self.document(cx), comp) else {
            return;
        };
        self.commit_document(doc, InvalidationHint::Structural, cx);
        crate::panels::drop_composition_properties_target(comp, cx);
        if crate::panels::active_composition(cx) == Some(comp) {
            self.set_active_composition(successor, cx);
        }
    }

    fn document_changed(&mut self, hint: InvalidationHint, cx: &mut Context<Self>) {
        let document = self.document(cx).clone();
        self.eval_session.update(cx, |eval, cx| {
            if matches!(hint, InvalidationHint::Structural) {
                eval.compiled = None;
                eval.structure_epoch += 1;
            }
            eval.clear_cache_band(cx);
            eval.prune_eval_timings(&document, cx);
        });
        crate::panels::prune_layer_selection(&document, cx);
        crate::panels::prune_media_selection(&document, cx);
        crate::audio::sync_from_document(&document, cx);
        self.request_viewer_eval(hint, cx);
    }

    // ----- viewer evaluation ------------------------------------------------

    pub fn viewer_resolution(&self, cx: &App) -> ViewerResolution {
        self.viewer_display.read(cx).viewer_resolution()
    }

    pub fn effective_viewer_resolution(&self, cx: &App) -> ViewerResolution {
        self.viewer_display.read(cx).effective_viewer_resolution()
    }

    pub fn viewer_eval_requests(&self, cx: &App) -> u64 {
        self.eval_session.read(cx).viewer_eval_requests()
    }

    pub fn note_viewer_interaction(&mut self, cx: &mut Context<Self>) {
        let Some(epoch) = self
            .viewer_display
            .update(cx, |vd, cx| vd.begin_interaction(cx))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VIEWER_INPUT_SETTLE).await;
            this.update(cx, |this, cx| {
                let settled = this
                    .viewer_display
                    .update(cx, |vd, cx| vd.settle_interaction(epoch, cx));
                if settled {
                    this.request_viewer_eval(InvalidationHint::None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn set_viewer_resolution(&mut self, resolution: ViewerResolution, cx: &mut Context<Self>) {
        let changed = self
            .viewer_display
            .update(cx, |vd, cx| vd.set_viewer_resolution(resolution, cx));
        if changed {
            self.request_viewer_eval(InvalidationHint::None, cx);
        }
    }

    pub fn display_channel(&self, cx: &App) -> DisplayChannel {
        self.viewer_display.read(cx).display_channel()
    }

    pub fn set_display_channel(&mut self, channel: DisplayChannel, cx: &mut Context<Self>) {
        let changed = self
            .viewer_display
            .update(cx, |vd, cx| vd.set_display_channel(channel, cx));
        if !changed {
            return;
        }
        self.eval_session.update(cx, |eval, _| {
            eval.clear_frame_cache();
            eval.fence_in_flight_results();
        });
        self.request_viewer_eval(InvalidationHint::None, cx);
    }

    pub fn pixel_readout(&self, cx: &App) -> bool {
        self.viewer_display.read(cx).pixel_readout()
    }

    pub fn set_pixel_readout(&mut self, on: bool, cx: &mut Context<Self>) {
        let changed = self
            .viewer_display
            .update(cx, |vd, cx| vd.set_pixel_readout(on, cx));
        if !changed {
            return;
        }
        self.eval_session.update(cx, |eval, _| {
            eval.clear_frame_cache();
            eval.fence_in_flight_results();
        });
        self.request_viewer_eval(InvalidationHint::None, cx);
    }

    pub fn request_viewer_eval(&mut self, hint: InvalidationHint, cx: &mut Context<Self>) {
        self.report_gpu_device_loss_inner(false, false, cx);
        let document = self.document(cx).clone();
        let registry = self.shared_registry(cx);
        let viewer_display = self.viewer_display.read(cx).clone_snapshot_for_eval();
        self.eval_session.update(cx, |eval, cx| {
            eval.request_viewer_eval(&document, &registry, &viewer_display, hint, cx);
        });
    }

    fn on_eval_update(&mut self, update: ViewerUpdate, cx: &mut Context<Self>) {
        let document = self.document(cx).clone();
        let viewer_display = self.viewer_display.read(cx).clone_snapshot_for_eval();
        self.eval_session.update(cx, |eval, cx| {
            eval.on_eval_update(&document, &viewer_display, update, cx);
        });
    }

    #[cfg(all(test, unix))]
    pub(crate) fn reopen_same_document(&mut self, cx: &mut Context<Self>) {
        let document = self.document(cx).clone();
        self.replace_document(
            document,
            None,
            &UiState::default(),
            SettingsLayer::default(),
            cx,
        );
    }

    #[cfg(test)]
    pub(crate) fn take_pending_hint(&mut self, cx: &mut App) -> InvalidationHint {
        self.eval_session.update(cx, |eval, _| {
            std::mem::replace(&mut eval.pending_hint, InvalidationHint::None)
        })
    }

    #[cfg(test)]
    pub(crate) fn fence_at(&mut self, generation: u64, cx: &mut App) {
        self.eval_session
            .update(cx, |eval, _| eval.fence_at(generation));
    }

    #[cfg(test)]
    pub(crate) fn publish_cache_band(&mut self, cx: &mut App) {
        let document = self.document(cx).clone();
        let viewer_display = self.viewer_display.read(cx).clone_snapshot_for_eval();
        self.eval_session.update(cx, |eval, cx| {
            eval.publish_cache_band(&document, &viewer_display, cx);
        });
    }

    #[cfg(test)]
    pub(crate) fn build_viewer_request(
        &mut self,
        frame: u64,
        overlays: &crate::panels::viewer::overlay::OverlayRegistry,
        cx: &mut App,
    ) -> Result<
        Option<ravel_core::runtime::EvalRequest>,
        ravel_core::composition::compile::CompileError,
    > {
        let document = self.document(cx).clone();
        let registry = self.shared_registry(cx);
        let viewer_display = self.viewer_display.read(cx).clone_snapshot_for_eval();
        self.eval_session.update(cx, |eval, cx| {
            eval.build_viewer_request(&document, &registry, &viewer_display, frame, overlays, cx)
        })
    }

    #[cfg(test)]
    pub(crate) fn compiled_root_parts(
        &mut self,
        cx: &mut App,
    ) -> Result<
        Option<(ravel_core::graph::Graph, NodeId)>,
        ravel_core::composition::compile::CompileError,
    > {
        let document = self.document(cx).clone();
        self.eval_session.update(cx, |eval, cx| {
            Ok(eval
                .compiled_root(&document, cx)?
                .map(|c| (c.graph.clone(), c.output)))
        })
    }

    #[cfg(test)]
    pub(crate) fn viewer_eval_context(
        &self,
        comp: &Composition,
        frame: u64,
        cx: &App,
    ) -> ravel_core::eval::EvalContext {
        eval_session::viewer_eval_context(self.viewer_display.read(cx), comp, frame)
    }

    #[cfg(test)]
    pub(crate) fn overlay_context_for_request(
        &self,
        document: &Document,
        comp: &Composition,
        frame: u64,
        cx: &App,
    ) -> crate::panels::viewer::overlay::OverlayContext {
        eval_session::overlay_context_for_request(
            document,
            &self.shared_registry(cx),
            self.viewer_display.read(cx),
            comp,
            frame,
            cx,
        )
    }

    fn viewer_blank(&self, cx: &App) -> crate::panels::ViewerFrame {
        viewer_blank(self.document(cx), cx)
    }

    pub fn playback_params(&self, cx: &App) -> Option<(FrameRate, u64)> {
        self.active_composition(cx)
            .map(|c| (c.frame_rate, c.duration_frames))
    }
}

impl ViewerDisplayState {
    fn clone_snapshot_for_eval(&self) -> Self {
        Self {
            display_channel: self.display_channel.clone(),
            pixel_readout: self.pixel_readout.clone(),
            viewer_resolution: self.viewer_resolution,
            viewer_input_active: self.viewer_input_active,
            viewer_input_epoch: self.viewer_input_epoch,
        }
    }
}

impl EventEmitter<ProjectEvent> for ProjectState {}
impl EventEmitter<DocumentReplaced> for ProjectState {}

fn unique_display_name(doc: &Document, path: &Path) -> String {
    let base = ravel_core::composition::name_from_path(path);
    let taken = |name: &str| doc.media_assets.values().any(|entry| entry.name == name);
    if !taken(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base} {n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}
