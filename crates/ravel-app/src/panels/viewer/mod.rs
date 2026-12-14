// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal Viewer panel: displays the frame from the current evaluation
//! result. `ProjectState`'s background evaluation publishes either a CPU
//! [`RenderImage`] fallback or a display-encoded GPU texture via
//! [`super::ViewerFrame`]. The shared-device path uses GPUI's custom surface
//! primitive directly; unsupported hosts keep the existing textured-quad
//! fallback. A failed evaluation drops the stale frame and shows a black
//! frame with a small error overlay, so structural edits (e.g. deleting a
//! Geometry node feeding a Rasterize) are immediately visible instead of
//! leaving stale content.

pub mod field;
pub mod geometry;
pub mod guides;
mod interaction;
pub mod motion_path;
pub mod overlay;
mod overlay_colors;
mod paint;
pub mod snap;
mod state;
#[cfg(test)]
mod tests;
mod viewport;

#[cfg(test)]
use interaction::sample_float_param;
use interaction::{
    edited_path_points, layer_comp_rect, layer_selection_comp_rects, layer_shell, path_points,
    sample_vec2_param, selected_path_overlay, selection_comp_rects, terminal_geometry_nodes_of,
};
use paint::overlay_line_color;
use state::{CompRect, PathOverlay};
pub use state::{ViewerPointerHint, resolution_label};

use gpui::*;
use ravel_core::color::DisplayChannel;
use ravel_core::id::NodeId;
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameBuffer;
use ravel_gpu::GpuFrameBuffer;
use ravel_ui::document::NetworkPath;
use ravel_ui::panels::viewer::ViewerResolution;
use ravel_widgets::ActiveTokens as _;
use std::collections::HashSet;
use std::sync::Arc;

use super::{CanvasSelection, ToolState, ViewerFrame, track_panel_focus};
use crate::project_state::{ProjectState, ProjectStateHandle};
use interaction::{document_has_node, screen_to_comp};
use overlay::{ActiveDrag, EvalResults, OverlayColors, OverlayContext, OverlayHandleId};
use snap::SnapGuides;
use state::{
    BoxSelectGesture, GuideDrag, MoveDrag, OverlayHandleDrag, PanDrag, PathHandleKind, PenSession,
    ShapeDrag, ViewerBackgroundMode, ZoomDrag, tool_pointer_hint, viewer_content,
};
use viewport::ViewerViewport;

pub const KEY_CONTEXT: &str = "Viewer";

pub struct ViewerPanel {
    /// The current frame converted for GPUI rendering. Rebuilt only when
    /// [`ViewerFrame`] changes, never during `render()`.
    image: Option<Arc<RenderImage>>,
    /// The current display-encoded texture for GPUI's native surface path.
    gpu_frame: Option<GpuFrameBuffer>,
    /// The latest evaluation error, shown over the composition's black quad.
    error: Option<SharedString>,
    composition_resolution: Option<(u32, u32)>,
    viewport: ViewerViewport,
    viewport_origin: super::shared::CapturedCell<(f32, f32)>,
    viewport_size: super::shared::CapturedCell<(f32, f32)>,
    pan_drag: Option<PanDrag>,
    zoom_drag: Option<ZoomDrag>,
    move_drag: Option<MoveDrag>,
    box_select: Option<BoxSelectGesture>,
    /// This panel's identity, for the one piece of shared state a gesture of
    /// its own writes: the box-selection scope
    /// ([`Self::withdraw_box_select_candidates`]).
    instance: ravel_ui::layout::PanelInstanceId,
    shape_drag: Option<ShapeDrag>,
    pen_session: Option<PenSession>,
    handle_drag: Option<OverlayHandleDrag>,
    guide_drag: Option<GuideDrag>,
    /// The lines the drag in flight is snapped to. Read back only while a
    /// gesture is live (see [`Self::overlay_context`]), so a guide cannot
    /// outlive the correction it reports.
    snap_guides: SnapGuides,
    pointer_hint: ViewerPointerHint,
    /// The overlay handle the pointer rests on, from the hit test that also
    /// picked [`pointer_hint`](Self::pointer_hint) — one resolution, so the
    /// label a handle shows and the cursor glyph always name the same grip.
    hovered_handle: Option<OverlayHandleId>,
    /// The evaluated frame behind the picture, held only while the pixel
    /// readout is on (`INSP-3`). The readout indexes this; nothing evaluates
    /// or reads back when the pointer moves.
    linear: Option<Arc<FrameBuffer>>,
    /// Composition-space pointer position, tracked only while the readout is
    /// on. Off, the field stays `None` and a pointer move notifies nothing.
    readout_pointer: Option<(f32, f32)>,
    /// Proportional (3x3) grid overlay toggle.
    show_grid: bool,
    /// Action-safe (90%) / title-safe (80%) overlay toggle.
    show_safe_areas: bool,
    /// Ruler strips along the panel's top and left edges. Off by default, like
    /// every other piece of measuring chrome — and the only place a guide is
    /// dragged out of, so turning them on is what makes guides reachable.
    show_rulers: bool,
    /// Whether the composition's guides are drawn and snapped to. Session
    /// state, not document state: it is a view of the guides, the same class as
    /// the grid and safe-area toggles.
    show_guides: bool,
    /// Whether guides refuse to be dragged. Locking says "do not move these",
    /// so a locked guide is still drawn and still snapped to — it just cannot
    /// be created, moved or deleted with the pointer.
    guides_locked: bool,
    /// Selection bounding-box overlay toggle. On by default — the outline is
    /// what tells the user which shape a gesture will act on.
    show_geometry_bounds: bool,
    /// Evaluated geometry point / instance markers.
    show_geometry_points: bool,
    /// Evaluated geometry path outlines.
    show_geometry_paths: bool,
    /// The geometry attribute drawn as arrows, or `None` for none.
    geometry_arrow_attr: Option<SharedString>,
    /// Element index labels over the drawn geometry marks.
    show_geometry_indices: bool,
    /// Colour the geometry marks by group membership.
    show_geometry_groups: bool,
    /// What the field overlay draws, if anything.
    field_display: field::FieldDisplay,
    field_map: field::FieldColorMap,
    field_opacity: f32,
    /// Session-local transparency preview background.
    background_mode: ViewerBackgroundMode,
    /// Pre-rasterized checkerboard tile image (`CHECKER_TILE_PX × CHECKER_TILE_PX`),
    /// allocated lazily when `ViewerBackgroundMode::Checkerboard` is active and
    /// released via `cx.drop_image` on panel teardown.
    checkerboard_tile: Option<Arc<RenderImage>>,
    /// Cached selection bboxes and editable path overlay (`LOW-UI-03`).
    selection_cache: overlay::SelectionOverlayCache,
    /// Cached background-sampled field grid (`HIGH-45`).
    field_cache: field::FieldGridCache,
    /// In-flight background task sampling the active field overlay.
    field_sample_task: Option<Task<()>>,
    /// Last on-screen composition frame size observed during `prepaint` for
    /// field grid resolution tracking.
    last_field_frame_size: super::shared::CapturedCell<(f32, f32)>,
    /// The selection the last overlay evaluation was requested for.
    ///
    /// Overlay targets are collected while the request is assembled, so a
    /// selection change has to post a new one — and `observe_global` fires on
    /// every `set_global`, including the re-publish a click on an already
    /// selected node performs, so the request is posted on a real change only.
    requested_selection: Option<(CanvasSelection, super::LayerSelection)>,
    last_comp_rev: u64,
    last_layers_rev: u64,
    last_canvas_rev: u64,
    focus_handle: FocusHandle,
    #[allow(dead_code)]
    focus_subscriptions: [Subscription; 2],
    #[allow(dead_code)]
    viewer_sub: Subscription,
    #[allow(dead_code)]
    tool_sub: Subscription,
    /// Repaints when the pixel readout's scale changes (`INSP-3`): the
    /// Global is the only thing that moves, so nothing else would. Held for
    /// its lifetime, like the neighbours — dropping it unsubscribes.
    #[allow(dead_code)]
    readout_format_sub: Subscription,
    #[allow(dead_code)]
    selection_sub: Subscription,
}

impl ViewerPanel {
    /// **Deliberately outside the panel visibility gate** (`MED-UI-02`,
    /// `docs/implementation/M3-responsiveness/panel-visibility.md`).
    ///
    /// The other document-mirroring panels delay their sync while their tab is
    /// behind another one, because a rebuilt row model nobody can see is pure
    /// cost. This panel is the exception: what it does on a notification is
    /// post evaluation requests, and those are what keep playback fed and the
    /// frame cache warm. Stopping them while the tab is in the background is
    /// not a saving, it is a feature that stops — the playhead would run
    /// against an empty cache and the first frame after a tab switch would
    /// have to be evaluated from scratch.
    ///
    /// The scopes (Waveform / Vectorscope / Histogram) are outside it for the
    /// opposite reason: they do not mirror the document at all yet. When one of
    /// them grows a mirror, it belongs on the gate.
    pub fn new(
        instance: ravel_ui::layout::PanelInstanceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let focus_subscriptions = track_panel_focus(instance, &focus_handle, window, cx);

        // The readout's scale is a Global written by the command
        // (`INSP-3`), and nothing else repaints for it: with the pointer
        // standing still, the chord would change the numbers only at the next
        // frame or the next mouse move.
        let readout_format_sub =
            cx.observe_global::<super::ViewerReadoutFormat>(|_this, cx| cx.notify());

        let tool_sub = cx.observe_global::<ToolState>(|this, cx| {
            let state = cx.try_global::<ToolState>().cloned().unwrap_or_default();
            // A deliberate tool switch ends the multi-click pen transaction
            // before another tool can mutate the same uncommitted document.
            // H-hold is transient navigation and must preserve the session.
            if this.pen_session.is_some()
                && state.active != ravel_ui::ToolKind::Pen
                && !state.hand_hold
            {
                this.finalize_pen_session(false, cx);
            }
            // The box selection follows the same rule: a deliberate switch away
            // from Select ends the sweep — leaving it live would keep declaring
            // candidate evaluation for a gesture no tool can finish — while the
            // `h` hold is transient navigation that gives the tool back.
            if this.box_select.is_some()
                && state.active != ravel_ui::ToolKind::Select
                && !state.hand_hold
            {
                this.cancel_box_select(cx);
            }
            this.pointer_hint = tool_pointer_hint(state.active);
            cx.notify();
        });
        let selection_sub = cx.observe_global::<super::SelectionState>(|this, cx| {
            let revs = super::selection_revisions(cx);
            let canvas_changed = revs.canvas != this.last_canvas_rev;
            let layers_changed = revs.layers != this.last_layers_rev;
            let comp_changed = revs.comp != this.last_comp_rev;
            if !(canvas_changed || layers_changed || comp_changed) {
                return;
            }
            this.last_canvas_rev = revs.canvas;
            this.last_layers_rev = revs.layers;
            this.last_comp_rev = revs.comp;

            if canvas_changed {
                // Node Editor delete/undo can invalidate a gesture target while
                // the Viewer is not receiving pointer events. Release every
                // stale gesture here so subsequent tools route normally.
                if this
                    .pen_session
                    .as_ref()
                    .is_some_and(|session| this.session_points(session, cx).is_none())
                {
                    this.pen_session = None;
                }
                if this.handle_drag.as_ref().is_some_and(|drag| {
                    this.project(cx).is_none_or(|project| {
                        !drag.press_edit.target_exists(project.read(cx).document(cx))
                    })
                }) {
                    this.handle_drag = None;
                }
                // A node parameter is manipulable only while its node is the
                // selected one, so a selection that moved elsewhere has to revert
                // the preview rather than leave it to be committed against a node
                // nobody is looking at — the shell manipulator's rule, applied to
                // the node side of `OverlayEdit`.
                let selection = super::canvas_selection(cx);
                if this.handle_drag.as_ref().is_some_and(|drag| {
                    drag.press_edit
                        .node_target()
                        .is_some_and(|(network, node)| {
                            selection.path.as_ref() != Some(&network)
                                || !selection.nodes.contains(&node)
                        })
                }) {
                    this.cancel_handle_drag(cx);
                }
                if this.move_drag.as_ref().is_some_and(|drag| {
                    drag.targets.iter().any(|target| {
                        target.origins.iter().any(|origin| {
                            !document_has_node(&target.network, origin.node, this.project(cx), cx)
                        })
                    })
                }) {
                    this.move_drag = None;
                }
                if this.shape_drag.as_ref().is_some_and(|drag| {
                    drag.created.as_ref().is_some_and(|created| {
                        !document_has_node(&created.network, created.node, this.project(cx), cx)
                    })
                }) {
                    this.shape_drag = None;
                }
            }

            if layers_changed || comp_changed {
                if this.shape_drag.as_ref().is_some_and(|drag| {
                    drag.created.as_ref().is_some_and(|created| {
                        !document_has_node(&created.network, created.node, this.project(cx), cx)
                    })
                }) {
                    this.shape_drag = None;
                }
                // The layer bboxes are drawn from the shared layer selection, and the
                // multi-layer move gesture belongs to it: a selection that no longer
                // holds a dragged layer ends the drag instead of moving what is no
                // longer selected.
                let selection = super::layer_selection(cx);
                if this.move_drag.as_ref().is_some_and(|drag| {
                    drag.targets.iter().any(|target| {
                        selection.comp() != Some(target.network.comp)
                            || !selection.contains(target.network.layer)
                    })
                }) {
                    // Cancel rather than forget: the gesture has uncommitted
                    // document updates, and no one else would revert them — unlike
                    // the node path above, where the document already changed
                    // (a deleted node) and reverting would undo that change.
                    this.cancel_move(cx);
                }
                // A shell drag belongs to the selection the same way: the
                // manipulator only exists while its layer is the one selected
                // layer, so losing that selection has to revert the preview
                // instead of committing it to a layer nobody is looking at.
                if this.handle_drag.as_ref().is_some_and(|drag| {
                    drag.press_edit.layer_target().is_some_and(|(comp, layer)| {
                        selection.comp() != Some(comp) || !selection.contains(layer)
                    })
                }) {
                    this.cancel_handle_drag(cx);
                }
                // A composition switch resets the layer selection
                // (`set_active_composition`), so this observer is where a Viewer
                // hears about it. A sweep whose candidates belong to a composition
                // that is no longer on screen has to end: the release already
                // refuses to publish into it, but the declaration would keep
                // evaluating a network nobody is looking at.
                if this
                    .box_select
                    .as_ref()
                    .is_some_and(|drag| Some(drag.target.comp()) != this.active_comp(cx))
                {
                    this.cancel_box_select(cx);
                }
            }

            // The handle set belongs to the selection, so an id resolved
            // against the old one names nothing now. Left standing, its label
            // would print a value for a mark the pointer never rested on —
            // the pointer has not moved, so nothing else re-resolves it.
            this.set_hovered_handle(None, cx);
            this.request_overlay_eval(cx);
            this.schedule_field_sample(cx);
            cx.notify();
        });

        let viewer_sub = cx.observe_global::<ViewerFrame>(|this: &mut Self, cx| {
            let vf = cx.try_global::<ViewerFrame>().cloned().unwrap_or_default();
            let content = viewer_content(vf);
            this.error = content.error;
            this.composition_resolution = content.composition_resolution;
            this.linear = content.linear;
            // `ImageSource::Render` bypasses gpui's image cache, so atlas
            // entries are only freed by an explicit drop_image. Without this
            // every published frame would leak VRAM (one texture per scrub
            // tick). Deferred so `drop_image` sees every window, including
            // one that may be checked out for the current update.
            //
            // Since the conversion moved to the worker the image is shared
            // (the global carries it and every Viewer instance takes the same
            // `Arc`), so a drop can free an entry another instance still
            // draws. That costs a re-upload, not a missing frame:
            // `Window::paint_image` inserts on a cache miss. Dropping is
            // still what bounds VRAM, and the atlas remove is idempotent.
            if let Some(old) = std::mem::replace(&mut this.image, content.image) {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
            if let Some(old) = std::mem::replace(&mut this.gpu_frame, content.gpu_frame) {
                // Hold the outgoing lease one turn past the swap so the frame
                // GPUI is still painting is not returned to the pool underneath
                // it.
                //
                // **This is a delay, not a synchronisation.** `defer` runs when
                // the app finishes the current update; Metal may not have
                // finished the command buffer that samples the texture. The
                // window is one turn wide rather than zero, which is enough for
                // the interactive rates this path is for and is why the picture
                // holds in practice — but a stall between the two timelines can
                // still let the pool hand this texture to the next frame while
                // the old one is on screen. Closing it needs the renderer's
                // completion signal (a `MTLSharedEvent` or GPUI's
                // command-buffer callback), which is `ZC-4`'s subject; the
                // lease must not be released on a timer until then.
                cx.defer(move |_cx| drop(old));
            }
            this.schedule_field_sample(cx);
            cx.notify();
        });

        // Release the last frame's atlas entry when the panel goes away.
        cx.on_release(|this: &mut Self, cx| {
            if let Some(old) = this.image.take() {
                cx.drop_image(old, None);
            }
            if let Some(tile) = this.checkerboard_tile.take() {
                cx.drop_image(tile, None);
            }
            this.gpu_frame.take();
            // A panel dropped mid-drag would otherwise leave the candidate
            // scope standing, and every later request would keep evaluating
            // geometry for a gesture nobody is making.
            if this.box_select.take().is_some() {
                this.withdraw_box_select_candidates(cx);
            }
        })
        .detach();

        let initial = cx.try_global::<ViewerFrame>().cloned().unwrap_or_default();
        let content = viewer_content(initial);
        let initial_revs = super::selection_revisions(cx);

        Self {
            image: content.image,
            gpu_frame: content.gpu_frame,
            error: content.error,
            composition_resolution: content.composition_resolution,
            viewport: ViewerViewport::default(),
            viewport_origin: super::shared::CapturedCell::new((0.0, 0.0)),
            viewport_size: super::shared::CapturedCell::new((0.0, 0.0)),
            pan_drag: None,
            zoom_drag: None,
            move_drag: None,
            box_select: None,
            instance,
            shape_drag: None,
            pen_session: None,
            handle_drag: None,
            guide_drag: None,
            snap_guides: SnapGuides::default(),
            pointer_hint: ViewerPointerHint::default(),
            hovered_handle: None,
            linear: content.linear,
            readout_pointer: None,
            show_grid: false,
            show_safe_areas: false,
            show_rulers: false,
            show_guides: true,
            guides_locked: false,
            show_geometry_bounds: true,
            show_geometry_points: false,
            show_geometry_paths: false,
            geometry_arrow_attr: None,
            show_geometry_indices: false,
            show_geometry_groups: false,
            field_display: field::FieldDisplay::default(),
            field_map: field::FieldColorMap::default(),
            field_opacity: field::DEFAULT_FIELD_OPACITY,
            background_mode: ViewerBackgroundMode::default(),
            checkerboard_tile: None,
            selection_cache: overlay::SelectionOverlayCache::default(),
            field_cache: field::FieldGridCache::default(),
            field_sample_task: None,
            last_field_frame_size: super::shared::CapturedCell::new((0.0, 0.0)),
            requested_selection: None,
            last_comp_rev: initial_revs.comp,
            last_layers_rev: initial_revs.layers,
            last_canvas_rev: initial_revs.canvas,
            focus_handle,
            focus_subscriptions,
            viewer_sub,
            tool_sub,
            readout_format_sub,
            selection_sub,
        }
    }

    /// Current zoom relative to composition pixels (100% = 1 comp px per
    /// screen px). In Fit mode this reflects the current panel size.
    pub fn zoom_percent(&self) -> f32 {
        self.composition_resolution
            .map(|resolution| self.viewport.zoom(self.viewport_size.get(), resolution) * 100.0)
            .unwrap_or(100.0)
    }

    /// Restore resize-aware contain fit.
    ///
    /// Drops the hover label with it: these two move the picture without
    /// moving the pointer, and the pointer that asked for them is on a
    /// toolbar button or a menu row rather than on a mark. Clearing beats
    /// re-resolving — there is nothing under the pointer to resolve — and it
    /// happens here rather than at each call site so a new zoom control
    /// cannot forget.
    pub fn zoom_to_fit(&mut self) {
        self.viewport.zoom_to_fit();
        self.hovered_handle = None;
    }

    /// Set an explicit composition-pixel zoom, preserving the panel center.
    pub fn set_zoom_percent(&mut self, percent: f32) {
        let Some(resolution) = self.composition_resolution else {
            return;
        };
        let size = self.viewport_size.get();
        self.viewport.zoom_toward(
            percent / 100.0,
            (size.0 * 0.5, size.1 * 0.5),
            size,
            resolution,
        );
        self.hovered_handle = None;
    }

    pub(super) fn local_position(&self, position: Point<Pixels>) -> (f32, f32) {
        let origin = self.viewport_origin.get();
        (
            <Pixels as Into<f32>>::into(position.x) - origin.0,
            <Pixels as Into<f32>>::into(position.y) - origin.1,
        )
    }

    pub(super) fn comp_position(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let resolution = self.composition_resolution?;
        let rect = self.viewport.rect(self.viewport_size.get(), resolution);
        screen_to_comp(self.local_position(position), rect, resolution)
    }

    pub(super) fn project(&self, cx: &App) -> Option<Entity<ProjectState>> {
        cx.try_global::<ProjectStateHandle>()?.0.upgrade()
    }

    /// Follow the pointer for the pixel readout (`INSP-3`).
    ///
    /// Only while the readout is on: with it off the field stays `None`, so a
    /// pointer move stores nothing and notifies nothing. Nothing here asks for
    /// an evaluation or a readback either — the values come from the frame
    /// this panel already holds, which is the whole reason the linear frame
    /// travels with the picture.
    ///
    /// The position is kept **unclamped** in composition space: a point beside
    /// the composition is a real place the pointer can be, and the readout has
    /// to answer "no value here" for it. A point outside the canvas area is
    /// not — a zoomed-in composition extends under the toolbar, and reporting
    /// pixels the panel is not drawing there would be reporting a place the
    /// user cannot see.
    pub(super) fn track_readout_pointer(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let enabled = self
            .project(cx)
            .is_some_and(|project| project.read(cx).pixel_readout(cx));
        let local = self.local_position(position);
        let (width, height) = self.viewport_size.get();
        let on_canvas = local.0 >= 0.0 && local.1 >= 0.0 && local.0 < width && local.1 < height;
        let next = (enabled && on_canvas)
            .then(|| self.comp_position(position))
            .flatten();
        if self.readout_pointer != next {
            self.readout_pointer = next;
            cx.notify();
        }
    }

    pub(super) fn publish_selection(network: NetworkPath, nodes: HashSet<NodeId>, cx: &mut App) {
        // The Properties subject goes through the shared atomic publisher: a
        // click on empty canvas empties the panel only when what it shows is
        // this selection's own (invariant 1, `MED-APP-05`).
        super::set_canvas_selection_and_publish(Some(network), nodes, cx);
    }

    /// Switch the transparency preview background mode, lazily building the
    /// tiled checkerboard `RenderImage` when checkerboard mode is entered.
    fn set_background_mode(&mut self, mode: ViewerBackgroundMode, cx: &mut Context<Self>) {
        if self.background_mode == mode {
            return;
        }
        self.background_mode = mode;
        if mode == ViewerBackgroundMode::Checkerboard && self.checkerboard_tile.is_none() {
            self.checkerboard_tile = paint::build_checkerboard_tile();
        }
        cx.notify();
    }

    /// Switch the field overlay display mode and schedule or clear background
    /// grid sampling accordingly.
    pub(super) fn set_field_display(&mut self, mode: field::FieldDisplay, cx: &mut Context<Self>) {
        if self.field_display == mode {
            return;
        }
        self.field_display = mode;
        if mode == field::FieldDisplay::Off {
            self.field_sample_task = None;
            self.field_cache.clear();
        } else {
            self.schedule_field_sample(cx);
        }
        cx.notify();
    }

    /// Schedule background sampling of the active field overlay when the
    /// sampling premises (field, frame, resolution, transform, or screen grid
    /// dimensions) differ from both the cached grid and any in-flight job.
    ///
    /// Hovering and panning leave every premise unchanged and return early
    /// without spawning work.
    pub(super) fn schedule_field_sample(&mut self, cx: &mut Context<Self>) {
        if self.field_display == field::FieldDisplay::Off {
            self.field_sample_task = None;
            self.field_cache.clear_inflight();
            return;
        }
        let Some(resolution) = self.composition_resolution else {
            self.field_sample_task = None;
            self.field_cache.clear_inflight();
            return;
        };
        let panel_size = self.viewport_size.get();
        if panel_size.0 <= 0.0 || panel_size.1 <= 0.0 {
            return;
        }
        let rect = self.viewport.rect(panel_size, resolution);
        let ctx = self.build_overlay_context(cx);
        let Some(job) = field::prepare_field_sample(&ctx, (rect.width, rect.height)) else {
            self.field_sample_task = None;
            self.field_cache.clear_inflight();
            return;
        };
        match self.field_cache.request(&job.key) {
            field::FieldSampleAction::Hit => {
                self.field_sample_task = None;
                return;
            }
            field::FieldSampleAction::Inflight => return,
            field::FieldSampleAction::Sample => {}
        }
        let key = job.key.clone();
        self.field_cache.mark_inflight(key.clone());
        self.field_sample_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            let Some(grid) = result else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.field_cache.accept(key, grid) {
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Snapshot the world the overlays are allowed to see. Read-only, and the
    /// same snapshot backs painting, labels and hit-testing.
    pub(super) fn overlay_context(&self, cx: &App) -> OverlayContext {
        let mut ctx = self.build_overlay_context(cx);
        let doc_rev = self
            .project(cx)
            .map(|project| project.read(cx).document_revision(cx))
            .unwrap_or(0);
        let revs = super::selection_revisions(cx);
        ctx.cached_selection = self
            .selection_cache
            .peek(&ctx, doc_rev, revs.canvas, revs.layers);
        ctx
    }

    /// Snapshot the world the overlays see for rendering, refreshing the
    /// selection bbox / path overlay cache when premises changed.
    pub(super) fn overlay_context_cached(&mut self, cx: &App) -> OverlayContext {
        let mut ctx = self.build_overlay_context(cx);
        let doc_rev = self
            .project(cx)
            .map(|project| project.read(cx).document_revision(cx))
            .unwrap_or(0);
        let revs = super::selection_revisions(cx);
        ctx.cached_selection =
            Some(
                self.selection_cache
                    .resolve(&ctx, doc_rev, revs.canvas, revs.layers),
            );
        ctx
    }

    fn build_overlay_context(&self, cx: &App) -> OverlayContext {
        let project = self.project(cx);
        let mut ctx = OverlayContext {
            resolution: self.composition_resolution,
            // The very factor `ProjectState::viewer_eval_context` puts in the
            // request, so a sampled field reads the `res.*` the frame under it
            // was evaluated with.
            eval_resolution: self.composition_resolution.map(|resolution| {
                project
                    .as_ref()
                    .map(|project| {
                        project
                            .read(cx)
                            .effective_viewer_resolution(cx)
                            .apply(resolution)
                    })
                    .unwrap_or(resolution)
            }),
            comp: self.active_comp(cx),
            playback: cx.try_global::<super::PlaybackPosition>().copied(),
            document: self
                .project(cx)
                .map(|project| project.read(cx).document(cx).clone()),
            selection: cx
                .try_global::<super::SelectionState>()
                .map(|state| state.canvas().clone()),
            layer_selection: super::layer_selection(cx),
            tool: cx.try_global::<ToolState>().map(|state| state.active),
            show_grid: self.show_grid,
            show_safe_areas: self.show_safe_areas,
            show_guides: self.show_guides,
            show_geometry_bounds: self.show_geometry_bounds,
            show_geometry_points: self.show_geometry_points,
            show_geometry_paths: self.show_geometry_paths,
            geometry_arrow_attr: self.geometry_arrow_attr.clone(),
            show_geometry_indices: self.show_geometry_indices,
            show_geometry_groups: self.show_geometry_groups,
            field_display: self.field_display,
            field_map: self.field_map,
            field_opacity: self.field_opacity,
            error: self.error.clone(),
            // Only while a gesture is live. The field keeps the last
            // correction, and a guide left on screen after the drag ended
            // would claim an alignment nothing is holding.
            snap_guides: if self.dragging() {
                self.snap_guides
            } else {
                SnapGuides::default()
            },
            // From the panel's own gesture, not from the Global that carries
            // the scope to the request path: with two Viewer instances open,
            // the marquee belongs to the one the pointer is in.
            box_select: self.box_select.as_ref().map(BoxSelectGesture::live),
            active_drag: self.handle_drag.as_ref().map(|drag| ActiveDrag {
                handle: drag.handle.id,
                press_document: drag.original_document.clone(),
            }),
            // Only while the pointer is idle, for the reason `snap_guides`
            // above is only filled while it is not: a gesture writes the very
            // value the hover label would report, and the mark it names moves
            // out from under the pointer as it does. A pan and a zoom marquee
            // count, even though they edit nothing: they move the picture out
            // from under a pointer that is not sending the moves that would
            // re-resolve the handle.
            hovered_handle: if self.dragging()
                || self.pan_drag.is_some()
                || self.zoom_drag.is_some()
            {
                None
            } else {
                self.hovered_handle
            },
            colors: OverlayColors {
                // A bright semantic info color keeps the editable path legible
                // over both dark footage and the black composition background.
                path: cx.tokens().colors.info,
                error: cx.tokens().colors.danger,
            },
            // Written by `ProjectState` in the same update as `ViewerFrame`,
            // which this panel already observes — so reading it here needs no
            // observer of its own.
            results: cx.try_global::<EvalResults>().cloned().unwrap_or_default(),
            registry: self
                .project(cx)
                .map(|project| project.read(cx).shared_registry(cx)),
            // All three or nothing (`INSP-3`): the readout is on, a pointer
            // has been seen, and the frame on screen brought its evaluated
            // source along. A frame published while the readout was off has no
            // `linear`, so the readout stays quiet for the one frame between
            // switching it on and the re-finalized frame arriving.
            // Both written outside this panel and read without an observer of
            // their own (`INSP-4`): the status line only changes on frames the
            // viewer is already repainting for.
            playback_status: super::playback_status(cx),
            // The selection and the factor in force, read from the one place
            // that owns both (`ProjectState`). Their *difference* is what the
            // status line reports, so they travel as a pair.
            preview_factors: project.as_ref().map(|project| {
                let project = project.read(cx);
                (
                    project.viewer_resolution(cx),
                    project.effective_viewer_resolution(cx),
                )
            }),
            cached_frames: super::cache_band(cx),
            pixel_readout: self
                .readout_pointer
                .zip(self.linear.clone())
                .map(|(pointer, frame)| overlay::PixelReadout {
                    pointer,
                    frame,
                    format: cx
                        .try_global::<super::ViewerReadoutFormat>()
                        .copied()
                        .unwrap_or_default()
                        .0,
                }),
            cached_selection: None,
            cached_field_grid: None,
            async_field_sampling: true,
        };
        if ctx.field_display != field::FieldDisplay::Off
            && let Some(resolution) = self.composition_resolution
        {
            let panel_size = self.viewport_size.get();
            if panel_size.0 > 0.0 && panel_size.1 > 0.0 {
                let rect = self.viewport.rect(panel_size, resolution);
                if let Some(job) = field::prepare_field_sample(&ctx, (rect.width, rect.height)) {
                    ctx.cached_field_grid = self.field_cache.cached_grid_for(&job.key);
                }
            }
        }
        ctx
    }

    /// Post a viewer evaluation when the selection changed.
    ///
    /// The overlays declare their evaluation targets while
    /// [`ProjectState::build_viewer_request`] assembles the request, and
    /// nothing else re-assembles one when only the selection moved: with the
    /// playhead stopped and the document untouched, selecting another layer,
    /// another network or another field node would leave the new target
    /// unevaluated and the overlay blank until the next frame step.
    ///
    /// Called from the selection observers, never from `render()`, and it
    /// rides the one existing request path rather than opening a second.
    pub(super) fn request_overlay_eval(&mut self, cx: &mut Context<Self>) {
        let selection = (super::canvas_selection(cx), super::layer_selection(cx));
        if self.requested_selection.as_ref() == Some(&selection) {
            return;
        }
        self.requested_selection = Some(selection);
        let Some(project) = self.project(cx) else {
            return;
        };
        // Nothing about the document changed, so the evaluator keeps every
        // cached value and the new target is the only work this adds.
        project.update(cx, |project, cx| {
            project.request_viewer_eval(InvalidationHint::None, cx);
        });
    }

    /// Point [`ProjectState`] at a preview resolution factor.
    ///
    /// The factor lives there and nowhere else: it is what the evaluation
    /// request is built from, so a panel-local copy would be a second source
    /// of truth for the same setting. The notify is this panel's own — it does
    /// not observe the project entity, and the toolbar label reads the factor.
    pub(super) fn set_preview_resolution(
        &mut self,
        resolution: ViewerResolution,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        project.update(cx, |project, cx| {
            project.set_viewer_resolution(resolution, cx);
        });
        cx.notify();
    }

    /// Show one channel of the composite on its own (`INSP-2`).
    ///
    /// Through `ProjectState` like the preview factor, and for the same
    /// reason: the mode has to reach the display transform on the evaluation
    /// worker, and the project owns the cell that gets it there. The same
    /// call is what `CommandId::ViewerChannel*` reaches.
    pub(super) fn set_display_channel(&mut self, channel: DisplayChannel, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        project.update(cx, |project, cx| {
            project.set_display_channel(channel, cx);
        });
        cx.notify();
    }

    /// Switch the pixel value readout on or off (`INSP-3`).
    ///
    /// Through `ProjectState` like the display channel above, and for the same
    /// reason: the flag has to reach the display transform on the evaluation
    /// worker, and the project owns the cell that gets it there. The same call
    /// is what `CommandId::ViewerPixelReadout` reaches.
    pub(super) fn set_pixel_readout(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        project.update(cx, |project, cx| {
            project.set_pixel_readout(on, cx);
        });
        // Off, the last position would otherwise still be sitting here when
        // the readout is switched on again, before the pointer has moved.
        if !on {
            self.readout_pointer = None;
        }
        cx.notify();
    }
}

impl Focusable for ViewerPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ViewerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_viewer(window, cx)
    }
}
