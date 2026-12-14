// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! AE-style GPUI timeline panel: ruler, layer bars, solo/mute/lock,
//! property tree with keyframe diamonds, playhead.
//!
//! The panel displays and edits the **active composition**
//! (layer-network-model Phase 3, REQ-UI-013): every layer edit — add (menu
//! commands), delete, reorder (header drag), move/trim (bar drag),
//! solo/mute/lock, keyframe add/move/delete on the property tree (Phase 4,
//! REQ-LAYER-004) — goes through the app-wide [`ProjectState`] and lands in
//! the Document-level undo history (REQ-LAYER-009). Selecting a layer feeds
//! the Properties panel and makes its network active in the node editor
//! (REQ-LAYER-011).
//!
//! The composition mirror follows the [`super::ActiveComposition`] global and
//! the layer selection lives in [`super::LayerSelection`] — the panel keeps
//! no selection state of its own, so the Timeline and the Outliner cannot
//! drift apart (REQ-UI-013).

mod interaction;
mod paint;
mod rows;
#[cfg(test)]
mod tests;
mod toolbar;

pub use paint::channel_name_label;

use std::collections::{HashMap, HashSet};

use gpui::*;
use gpui_component::slider::{SliderEvent, SliderState};
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::composition::Layer;
use ravel_core::id::{CompId, LayerId};
use ravel_core::runtime::InvalidationHint;
use ravel_core::runtime::playback::LoopRange;
use ravel_core::types::FrameRate;
use ravel_ui::command::CommandId;
use ravel_ui::document::{
    duplicate_layers, remove_layers, split_layers, update_layer, update_layers,
};
use ravel_ui::invalidation;
use ravel_ui::keyframes::{self, RevealFilter};
use ravel_ui::panels::layer_selection::{LayerClickMode, layer_selection_after_click};
use ravel_ui::panels::timeline::{
    PropertyGroup, TimelineChannelRef, TimelinePanel, TimelineViewMode,
};
use ravel_widgets::CurveHit;
use ravel_widgets::InputState;
use ravel_widgets::curve_view::{self, CurveValueRange};

use crate::project_state::ProjectState;
use crate::workspace::{
    EditDelete, EditDuplicate, KeyframeInterpolationBezier, KeyframeInterpolationLinear,
    KeyframeInterpolationStep, TimelineAlignLayerEnd, TimelineAlignLayerStart, TimelineGoToLayerIn,
    TimelineGoToLayerOut, TimelineRevealAnchorPoint, TimelineRevealAnchorPointAdd,
    TimelineRevealAnimated, TimelineRevealAnimatedAdd, TimelineRevealAudioGain,
    TimelineRevealAudioGainAdd, TimelineRevealExpression, TimelineRevealExpressionAdd,
    TimelineRevealModified, TimelineRevealModifiedAdd, TimelineRevealOpacity,
    TimelineRevealOpacityAdd, TimelineRevealPosition, TimelineRevealPositionAdd,
    TimelineRevealRotation, TimelineRevealRotationAdd, TimelineRevealScale, TimelineRevealScaleAdd,
    TimelineSplitLayer,
};
use interaction::{
    BarBaseline, BarZone, ChannelScrub, KeyframeRef, PointerHint, TimelineDrag,
    loop_range_after_gesture,
};
use paint::{TimelineCurveData, curve_value_bounds, selected_timeline_curves};
#[cfg(test)]
#[cfg(test)]
use rows::{LayerBlock, layer_blocks, total_layer_height, visible_blocks};
use rows::{RowHit, row_at_content_y_in};
use toolbar::{BpmField, ppf_to_slider, slider_to_ppf};

/// GPUI key context used by shortcuts local to the timeline.
pub const KEY_CONTEXT: &str = "Timeline";

pub(super) const RULER_HEIGHT: f32 = 24.0;
pub(super) const TRANSPORT_HEIGHT: f32 = 28.0;
pub(super) const HEADER_WIDTH: f32 = 200.0;
pub(super) const LAYER_BAR_CORNER_RADIUS: f32 = 4.0;
pub(super) const LAYER_TEXT_PADDING: f32 = 6.0;
pub(super) const PLAYHEAD_WIDTH: f32 = 2.0;
pub(super) const TOGGLE_BUTTON_SIZE: f32 = 16.0;
pub(super) const DIAMOND_SIZE: f32 = 8.0;
/// Bar-edge grab tolerance in pixels (trim handles).
pub(super) const TRIM_HANDLE_PX: f64 = 6.0;
/// Keyframe diamond click tolerance in pixels.
pub(super) const KEYFRAME_HIT_PX: f64 = 5.0;
pub(super) const CURVE_DEGENERATE_MARGIN: f64 = curve_view::DEGENERATE_MARGIN;
pub(super) const CURVE_HIT_RADIUS: f64 = 7.0;
/// Opacity of the wash over the frames past the composition duration. Strong
/// enough to read as "outside", weak enough to leave layer bars legible.
pub(super) const OUT_OF_RANGE_ALPHA: f32 = 0.55;
/// Opacity of the tint that keeps the out-of-range strip visible where there
/// is no content for the wash to knock back.
pub(super) const OUT_OF_RANGE_TINT_ALPHA: f32 = 0.09;
/// Opacity of a BPM beat line.
pub(super) const BEAT_LINE_ALPHA: f32 = 0.45;
/// Opacity of the loop-range band in the ruler. Light enough that the ticks
/// and labels under it stay readable — it marks a span, it does not mask one.
pub(super) const LOOP_RANGE_ALPHA: f32 = 0.22;
/// Height of the loop-range band's edge markers, as a fraction of the ruler.
pub(super) const LOOP_RANGE_EDGE_RATIO: f32 = 1.0;

/// Height of the frame-cache band along the bottom of the ruler, in pixels
/// (`CACHE-6`).
///
/// A thin strip rather than a full-height band: it reports a fact about the
/// cache, not a transport setting, so it must stay readable next to the loop
/// range without competing with it — the same relationship After Effects'
/// cache bar has with its work area.
pub(super) const CACHE_BAND_HEIGHT: f32 = 3.0;
/// Width of the `BPM` toggle — three glyphs, so wider than `S` / `M` / `L`.
pub(super) const BPM_TOGGLE_WIDTH: f32 = 32.0;
/// Width of one BPM readout / editor in the transport toolbar.
pub(super) const BPM_FIELD_WIDTH: f32 = 52.0;

/// Every After Effects-style reveal chord: the handler name, the action the
/// chord dispatches, the criterion it applies, and whether the chord adds to
/// the current filter (`Shift`) instead of replacing it.
///
/// **One table, two readers** — the handler definitions and the `on_action`
/// wiring — for the same reason `for_each_command!` is one table: a criterion
/// listed here is bound and handled, or it is neither.
macro_rules! for_each_reveal {
    ($m:ident) => {
        $m! {
            on_reveal_animated, TimelineRevealAnimated, RevealFilter::Animated, false;
            on_reveal_animated_add, TimelineRevealAnimatedAdd, RevealFilter::Animated, true;
            on_reveal_anchor_point, TimelineRevealAnchorPoint,
                RevealFilter::Group(PropertyGroup::AnchorPoint), false;
            on_reveal_anchor_point_add, TimelineRevealAnchorPointAdd,
                RevealFilter::Group(PropertyGroup::AnchorPoint), true;
            on_reveal_position, TimelineRevealPosition,
                RevealFilter::Group(PropertyGroup::Position), false;
            on_reveal_position_add, TimelineRevealPositionAdd,
                RevealFilter::Group(PropertyGroup::Position), true;
            on_reveal_scale, TimelineRevealScale,
                RevealFilter::Group(PropertyGroup::Scale), false;
            on_reveal_scale_add, TimelineRevealScaleAdd,
                RevealFilter::Group(PropertyGroup::Scale), true;
            on_reveal_rotation, TimelineRevealRotation,
                RevealFilter::Group(PropertyGroup::Rotation), false;
            on_reveal_rotation_add, TimelineRevealRotationAdd,
                RevealFilter::Group(PropertyGroup::Rotation), true;
            on_reveal_opacity, TimelineRevealOpacity,
                RevealFilter::Group(PropertyGroup::Opacity), false;
            on_reveal_opacity_add, TimelineRevealOpacityAdd,
                RevealFilter::Group(PropertyGroup::Opacity), true;
            on_reveal_audio_gain, TimelineRevealAudioGain,
                RevealFilter::Group(PropertyGroup::AudioGain), false;
            on_reveal_audio_gain_add, TimelineRevealAudioGainAdd,
                RevealFilter::Group(PropertyGroup::AudioGain), true;
            on_reveal_modified, TimelineRevealModified, RevealFilter::Modified, false;
            on_reveal_modified_add, TimelineRevealModifiedAdd, RevealFilter::Modified, true;
            on_reveal_expression, TimelineRevealExpression, RevealFilter::Expression, false;
            on_reveal_expression_add, TimelineRevealExpressionAdd, RevealFilter::Expression, true;
        }
    };
}

macro_rules! reveal_handlers {
    ($($handler:ident, $Action:ident, $filter:expr, $additive:expr;)+) => {
        impl TimelineGpuiPanel {
            $(
                fn $handler(&mut self, _: &$Action, _window: &mut Window, cx: &mut Context<Self>) {
                    self.state.apply_reveal($filter, $additive);
                    // The filter decides which channel rows exist.
                    self.sync_channel_scrubs(cx);
                    cx.notify();
                }
            )+

            /// Attach one action handler per reveal chord to the panel root.
            fn with_reveal_actions<E: InteractiveElement>(
                element: E,
                cx: &mut Context<Self>,
            ) -> E {
                let mut element = element;
                $(element = element.on_action(cx.listener(Self::$handler));)+
                element
            }
        }
    };
}
for_each_reveal!(reveal_handlers);

pub struct TimelineGpuiPanel {
    state: TimelinePanel,
    project: Option<Entity<ProjectState>>,
    audio: Option<Entity<crate::audio::AudioService>>,
    drag: TimelineDrag,
    pointer_hint: PointerHint,
    /// Selected keyframe diamonds. Panel-local state; document sync retains
    /// every live identity and drops only refs whose diamonds disappeared.
    selected_keyframes: HashSet<KeyframeRef>,
    /// Inline value scrubs of the visible channel rows, keyed by the channel
    /// each one writes — composition included, because `LayerId`s recur across
    /// compositions ([`ChannelScrub`]).
    scrubs: HashMap<(CompId, TimelineChannelRef), ChannelScrub>,
    /// The channel an inline scrub gesture is in flight on, and the
    /// layer-local frame it writes at — captured on the gesture's first event
    /// so the whole gesture edits one frame
    /// ([`TimelineGpuiPanel::write_channel_value`]).
    active_scrub: Option<((CompId, TimelineChannelRef), u64)>,
    /// The channel whose scrub text editor is open, and the layer-local frame
    /// that was under the playhead when it opened: a value typed during
    /// playback is keyed there, not wherever the playhead has moved to.
    edit_scrub: Option<((CompId, TimelineChannelRef), u64)>,
    /// Whether the graph view paints time/value grid lines and value labels.
    show_curve_grid: bool,
    /// Visible value range of the graph editor, shared with the Properties
    /// curve editor (`widgets::curve_view`). View state: never in the
    /// Document, so it is outside undo.
    curve_value_range: CurveValueRange,
    /// Last painted width of the ruler/layer area (pixels), captured during
    /// prepaint so follow-playhead scrolling knows the visible range.
    ruler_width: super::shared::CapturedCell<f32>,
    /// Origin x of the ruler area, captured during prepaint so a scrub drag
    /// can map window coordinates to frames from anywhere in the panel.
    ruler_origin_x: super::shared::CapturedCell<f32>,
    /// Origin of the layer bar area, captured during prepaint for
    /// bar hit-testing in panel coordinates.
    area_origin: super::shared::CapturedCell<(f32, f32)>,
    /// Size of the graph editor area, captured during prepaint beside
    /// [`Self::area_origin`]. The wheel handler sits on the panel root, so
    /// this is how a value zoom knows where the pointer is inside the graph.
    graph_area_size: super::shared::CapturedCell<(f32, f32)>,
    /// Vertical scroll of the layer stack. Read during render to build and
    /// paint only the rows on screen ([`TimelineGpuiPanel::visible_content_y`]);
    /// gpui wakes this view whenever the offset moves, so the value is never a
    /// frame behind what the next paint uses.
    layer_scroll: ScrollHandle,
    /// Last context-menu invocation in layer-area coordinates. Header
    /// clicks have a negative x but share the layer area's content y.
    last_right_click: super::shared::CapturedCell<(f32, f32)>,
    /// Transient frame editor shown after an explicit timecode click.
    timecode_input: Option<Entity<InputState>>,
    timecode_input_sub: Option<Subscription>,
    /// Transient editor for one BPM-grid field, opened by clicking its
    /// readout. Same contract as the timecode editor: Enter commits, Esc and
    /// blur cancel.
    bpm_input: Option<(BpmField, Entity<InputState>)>,
    bpm_input_sub: Option<Subscription>,
    /// Normalized logarithmic pixels-per-frame control.
    zoom_slider: Entity<SliderState>,
    #[allow(dead_code)]
    zoom_slider_sub: Subscription,
    focus_handle: FocusHandle,
    #[allow(dead_code)]
    focus_subscriptions: [Subscription; 2],
    /// Follows [`super::PlaybackPosition`] so every open Timeline stays in
    /// sync with the transport without a singleton handle global.
    #[allow(dead_code)]
    playback_sub: Subscription,
    #[allow(dead_code)]
    project_sub: Option<Subscription>,
    #[allow(dead_code)]
    audio_sub: Option<Subscription>,
    /// Records skipped document notifications while hidden behind another tab.
    doc_dirty_while_hidden: bool,
    /// Pays off the syncs skipped while the panel was behind another tab
    /// (see [`super::on_became_visible`]).
    #[allow(dead_code)]
    visibility_sub: Subscription,
    #[allow(dead_code)]
    selection_sub: Subscription,
    /// The beat grid is written by this panel's toolbar, by a project load and
    /// by `File ▸ New`, so a Timeline that did not do the writing still has to
    /// repaint from it.
    #[allow(dead_code)]
    bpm_grid_sub: Subscription,
    /// Same for the loop range: the transport drops it when a seek leaves it,
    /// so the band has to repaint from writes this panel did not make.
    #[allow(dead_code)]
    loop_range_sub: Subscription,
    /// Settles an in-flight inline scrub when this panel is dropped
    /// ([`TimelineGpuiPanel::end_channel_scrubs`]).
    #[allow(dead_code)]
    release_sub: Subscription,
}

impl TimelineGpuiPanel {
    pub fn new(
        instance: ravel_ui::layout::PanelInstanceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx
            .try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade());
        let project_sub = project.as_ref().map(|project| {
            let doc_entity = project.read(cx).document_entity().clone();
            cx.observe(&doc_entity, move |this: &mut Self, _doc, cx| {
                // Behind another tab the mirror has no reader, so the update
                // waits for the panel to come back.
                if !super::is_instance_visible(instance, cx) {
                    this.doc_dirty_while_hidden = true;
                    return;
                }
                this.doc_dirty_while_hidden = false;
                this.sync_from_project(cx);
            })
        });
        let audio = cx
            .try_global::<crate::audio::AudioServiceHandle>()
            .and_then(|handle| handle.0.upgrade());
        let audio_sub = audio.as_ref().map(|audio| {
            cx.observe(audio, |_this: &mut Self, _audio, cx| {
                cx.notify();
            })
        });

        let mut state = TimelinePanel::new(FrameRate::new(30, 1));
        if let Some(project) = &project {
            let comp = super::active_composition_in(project.read(cx).document(cx), cx).cloned();
            // Before the composition: `set_composition` enumerates the rows to
            // drop a stale channel selection, and that enumeration reads the
            // templates (`TimelinePanel::set_registry`).
            state.set_registry(project.read(cx).shared_registry(cx));
            state.set_composition(comp);
            state.sync_offline_layers(project.read(cx).document(cx));
        }
        state.set_playhead(super::playback_frame(cx));

        // Single observer on the unified `SelectionState`: sync on an active
        // composition switch (when visible) and repaint on layer selection
        // changes.
        let mut last_revs = super::selection_revisions(cx);
        let selection_sub = cx.observe_global::<super::SelectionState>(move |this, cx| {
            let revs = super::selection_revisions(cx);
            let comp_changed = revs.comp != last_revs.comp;
            let layers_changed = revs.layers != last_revs.layers;
            last_revs = revs;

            if comp_changed
                && super::is_instance_visible(instance, cx)
                && super::active_composition(cx) != this.state.comp_id()
            {
                this.doc_dirty_while_hidden = false;
                this.sync_from_project(cx);
                return;
            }
            if layers_changed {
                cx.notify();
            }
        });
        let playback_sub = cx.observe_global::<super::PlaybackPosition>(|this, cx| {
            let frame = super::playback_frame(cx);
            if this.state.playhead() != frame {
                this.set_playhead(frame, cx);
                cx.notify();
            }
        });
        let bpm_grid_sub = cx.observe_global::<super::BpmGridState>(|_this, cx| {
            cx.notify();
        });
        let loop_range_sub = cx.observe_global::<super::LoopRangeState>(|_this, cx| {
            cx.notify();
        });
        // A scrub in flight when this panel goes away (its pane closed, the
        // workspace replaced) has already written live values through
        // `apply_document`, and the widget that owed the commit dies with the
        // panel — `HIGH-28` again, with the panel itself as the carrier.
        //
        // Those values are **committed**, not reverted: the user dragged a
        // value and watched it change, and a pane closing is not a cancel
        // gesture. Committing leaves one undo step they can press; reverting
        // would silently discard a deliberate edit — and, because the live
        // document is shared, any other panel's uncommitted work with it.
        //
        // That the commit takes the whole live document — another panel's
        // uncommitted work included — is the model, not a hole this opened:
        // `PropertiesGpuiPanel::end_gestures` ends its own gestures the same
        // way. Narrowing it would need per-gesture transactions on the
        // project, which is a change to the undo model rather than to this
        // panel.
        let release_sub = cx.on_release(|this: &mut Self, cx| {
            this.end_loop_range_gesture(true, cx);
            this.end_channel_scrubs(|_| true, cx);
        });
        // Coming back into view pays off both observers above at once:
        // `sync_from_project` reads the active composition itself, so one call
        // covers a document edit and a composition switch alike.
        let visibility_sub = super::on_became_visible(instance, cx, |this, cx| {
            if this.doc_dirty_while_hidden || super::active_composition(cx) != this.state.comp_id()
            {
                this.doc_dirty_while_hidden = false;
                this.sync_from_project(cx);
            }
        });
        let focus_handle = cx.focus_handle();
        let focus_subscriptions = super::track_panel_focus(instance, &focus_handle, window, cx);
        let zoom_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(1.0)
                .step(0.001)
                .default_value(ppf_to_slider(state.pixels_per_frame()))
        });
        let zoom_slider_sub = cx.subscribe(
            &zoom_slider,
            |this: &mut Self, _slider, event: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = event {
                    this.state
                        .set_pixels_per_frame(slider_to_ppf(value.start()));
                    cx.notify();
                }
            },
        );
        Self {
            state,
            project,
            audio,
            drag: TimelineDrag::None,
            pointer_hint: PointerHint::default(),
            selected_keyframes: HashSet::new(),
            scrubs: HashMap::new(),
            active_scrub: None,
            edit_scrub: None,
            show_curve_grid: true,
            curve_value_range: CurveValueRange::auto(),
            ruler_width: super::shared::CapturedCell::new(0.0),
            ruler_origin_x: super::shared::CapturedCell::new(0.0),
            area_origin: super::shared::CapturedCell::new((0.0, 0.0)),
            graph_area_size: super::shared::CapturedCell::new((0.0, 0.0)),
            layer_scroll: ScrollHandle::new(),
            last_right_click: super::shared::CapturedCell::new((0.0, 0.0)),
            timecode_input: None,
            timecode_input_sub: None,
            bpm_input: None,
            bpm_input_sub: None,
            zoom_slider,
            zoom_slider_sub,
            focus_handle,
            focus_subscriptions,
            playback_sub,
            project_sub,
            audio_sub,
            doc_dirty_while_hidden: false,
            visibility_sub,
            selection_sub,
            bpm_grid_sub,
            loop_range_sub,
            release_sub,
        }
    }

    // ----- document sync -----------------------------------------------------

    pub(super) fn sync_from_project(&mut self, cx: &mut Context<Self>) {
        super::sync_probe::record(super::sync_probe::PanelSync::TimelineSync);
        let Some(project) = self.project.clone() else {
            return;
        };
        // The mirror follows the active composition, not the document root:
        // `None` (composition 0, or an active id this document does not
        // have) empties the panel instead of leaving a stale composition on
        // screen.
        let comp = super::active_composition_in(project.read(cx).document(cx), cx).cloned();
        let old_comp_id = self.state.comp_id();
        let new_comp_id = comp.as_ref().map(|comp| comp.id);
        self.state
            .set_registry(project.read(cx).shared_registry(cx));
        self.state.set_composition(comp);
        // Which layers reference an offline asset is a document question (the
        // asset table plus a walk of each layer network), so it is answered
        // here, on the sync, and never in `render()`.
        self.state
            .sync_offline_layers(project.read(cx).document(cx));
        // Drop a keyframe selection whose diamond disappeared (undo or
        // an external edit) — a stale selection would hijack Delete.
        self.selected_keyframes.retain(|keyframe| {
            self.state.layer(keyframe.layer).is_some_and(|layer| {
                keyframes::has_keyframe_at(layer, &keyframe.row, keyframe.component, keyframe.frame)
            })
        });
        // Deselect a deleted layer. A changed composition id also
        // clears: a same-numbered LayerId in the new composition is an
        // unrelated layer. Clearing the selection drops a Properties
        // target that pointed at it (`set_layer_selection`); a node
        // target is never stolen. Value freshness itself needs no
        // republish — the Properties panel resolves from the document.
        //
        // The node editor needs no push here: it observes
        // `LayerSelection`, and both a composition switch and the clear
        // below write it (a switch closes the network even with nothing
        // selected, so the Viewer tools and `CanvasSelection` cannot stay
        // pointed at a composition the UI no longer shows).
        // Layers that vanished from the document leave the selection in
        // `ProjectState::document_changed` (it owns that for every
        // workspace); what is left here is the composition switch, where a
        // same-numbered `LayerId` in the new composition is an unrelated
        // layer.
        if !super::layer_selection(cx).is_empty() && new_comp_id != old_comp_id {
            super::clear_layer_selection(cx);
        }
        // Every document change reaches here (edit, undo, redo, composition
        // switch), so this is where the inline value scrubs follow the values
        // they show and the rows that still exist.
        self.sync_channel_scrubs(cx);
        cx.notify();
    }

    /// The selected layer this single-selection panel follows
    /// (`LayerSelection` is the shared source of truth, REQ-UI-013).
    pub(super) fn selected_layer(&self, cx: &App) -> Option<LayerId> {
        super::selected_layer(cx)
    }

    /// Publish the layer selection to the Properties panel. Only identities are
    /// published; the panel resolves current values from the document itself.
    pub(super) fn publish_selected_layer_target(&mut self, cx: &mut Context<Self>) {
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        if self.state.layer(lid).is_none() {
            return;
        }
        super::publish_layer_properties_target(cx);
    }

    /// Select a layer (plain click). The node editor opens its network by
    /// observing `LayerSelection` — this panel is one of two writers of that
    /// selection (REQ-UI-013) and pushes at no one.
    pub(crate) fn select_layer(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        self.select_layer_with_mode(lid, LayerClickMode::Replace, cx);
    }

    /// Select a layer, extending the current selection when a modifier asks for
    /// it: Shift ranges over the stack, the platform modifier toggles
    /// (REQ-UI-013). The arithmetic is headless and shared with the Outliner,
    /// so both panels agree on what a modified click means.
    pub(crate) fn select_layer_with_mode(
        &mut self,
        lid: LayerId,
        mode: LayerClickMode,
        cx: &mut Context<Self>,
    ) {
        // A keyframe selection is scoped to the row it was made in, so
        // picking layers ends it (invariant 2, `MED-APP-04`). The bar row
        // clears for the same reason; without it here, Delete after a header
        // click removes a keyframe — possibly one in a collapsed row nobody
        // can see — instead of the layer the click just selected.
        self.selected_keyframes.clear();
        let order: Vec<LayerId> = self.state.layers().map(|layer| layer.id).collect();
        let selection = super::layer_selection(cx);
        let layers = layer_selection_after_click(selection.layers(), &order, lid, mode);
        super::select_layers_and_publish(layers, cx);
        cx.notify();
    }

    /// Select a layer for an operation aimed at the row under the cursor (right
    /// click): an existing selection that already holds the layer is kept, so a
    /// context menu opened on one of several selected layers does not silently
    /// throw the rest of the selection away.
    pub(super) fn select_layer_for_menu(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        if super::layer_selection(cx).contains(lid) {
            // The selection stands, but the right click still points Properties
            // at it (a right click has always done that).
            self.publish_selected_layer_target(cx);
            cx.notify();
            return;
        }
        self.select_layer(lid, cx);
    }

    /// Clear the layer (and keyframe) selection — empty-area click. A
    /// Properties target showing the deselected layer goes with it; a
    /// node-properties view is never stolen.
    pub(super) fn deselect_layer(&mut self, cx: &mut Context<Self>) {
        self.selected_keyframes.clear();
        if self.selected_layer(cx).is_none() {
            cx.notify();
            return;
        }
        super::clear_layer_selection(cx);
        cx.notify();
    }

    /// Apply `f` to every baseline's layer as **one** document change.
    ///
    /// A bar gesture emits one of these per mouse move, so folding the targets
    /// into a single `apply_document` keeps the cost of dragging ten layers
    /// the cost of dragging one — and keeps the panel from seeing a document
    /// where half the selection has moved.
    fn edit_bar_targets(
        &mut self,
        baselines: &[BarBaseline],
        f: impl Fn(&BarBaseline, &mut Layer),
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        project.update(cx, |project, cx| {
            let mut doc = project.document(cx).clone();
            let mut edited = Vec::new();
            for baseline in baselines {
                if let Some(next) =
                    update_layer(&doc, comp_id, baseline.layer, |layer| f(baseline, layer))
                {
                    doc = next;
                    edited.push(baseline.layer);
                }
            }
            // Every caller of this moves time placement — `start_frame`,
            // `in_frame`, `out_frame` — which is a shell edit like any other.
            if !edited.is_empty() {
                let hint = invalidation::shell_hint_for_layers(comp_id, edited);
                project.apply_document(doc, hint, cx);
            }
        });
    }

    /// Handle a press on the layer bar row `lid`: select, and start a gesture
    /// when there is one to start.
    ///
    /// The order is the whole point. A gesture's targets come from the
    /// selection, so the drag has to be built **before** anything narrows it
    /// (`MED-APP-28`). A press that feeds no gesture — a modified click, a
    /// locked layer, a press that missed the bar — is an ordinary click and
    /// narrows the selection right away, the way one always did.
    pub(super) fn press_layer_bar(
        &mut self,
        lid: LayerId,
        mode: LayerClickMode,
        content_x: f64,
        content_y: f32,
        grab_x: f32,
        cx: &mut Context<Self>,
    ) {
        // A modified click builds a selection; it must not also move or trim
        // the bar it landed on.
        if mode.is_additive() {
            self.select_layer_with_mode(lid, mode, cx);
            return;
        }
        let kept = super::layer_selection(cx).contains(lid);
        if self.begin_bar_drag(lid, kept, content_x, content_y, grab_x, cx) && kept {
            // The selection stands for the length of the gesture; the mouse-up
            // narrows it if nothing moved.
            self.publish_selected_layer_target(cx);
            cx.notify();
        } else {
            self.select_layer_with_mode(lid, mode, cx);
        }
    }

    /// Start a bar gesture on the row `lid`, reporting whether one began.
    ///
    /// Nothing starts when the layer is locked, when the press missed the bar
    /// itself, or when every target is locked. The caller narrows the
    /// selection in exactly those cases, because a press that feeds no gesture
    /// is an ordinary click and has to select the way one always did.
    pub(super) fn begin_bar_drag(
        &mut self,
        lid: LayerId,
        collapse_on_click: bool,
        content_x: f64,
        content_y: f32,
        grab_x: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.layer(lid).is_none_or(|layer| layer.locked) {
            return false;
        }
        let Some((lid, zone)) = self.bar_hit(content_x, content_y) else {
            return false;
        };
        let baselines = self.bar_baselines(lid, cx);
        if baselines.is_empty() {
            return false;
        }
        self.drag = match zone {
            BarZone::Body => TimelineDrag::MoveBar {
                baselines,
                pressed: lid,
                collapse_on_click,
                grab_x,
                changed: false,
            },
            BarZone::InEdge => TimelineDrag::TrimIn {
                baselines,
                pressed: lid,
                collapse_on_click,
                grab_x,
                changed: false,
            },
            BarZone::OutEdge => TimelineDrag::TrimOut {
                baselines,
                pressed: lid,
                collapse_on_click,
                grab_x,
                changed: false,
            },
        };
        true
    }

    /// The baselines a bar gesture starting on `lid` moves: the operation
    /// targets minus the locked ones, which a gesture must not move any more
    /// than a delete may remove them.
    fn bar_baselines(&self, lid: LayerId, cx: &App) -> Vec<BarBaseline> {
        self.operation_targets(lid, cx)
            .into_iter()
            .filter_map(|id| self.state.layer(id))
            .filter(|layer| !layer.locked)
            .map(|layer| BarBaseline {
                layer: layer.id,
                start: layer.start_frame,
                in_frame: layer.in_frame,
                out_frame: layer.out_frame,
            })
            .collect()
    }

    /// The layers an operation on the row `lid` applies to: the whole selection
    /// when the row is part of it, otherwise just that row (REQ-UI-013 bulk
    /// editing). This is the same rule the Outliner uses, so a toggle or a
    /// delete aimed at one row of a multi-selection is one gesture over the
    /// selection instead of a silent single-row edit.
    pub(super) fn operation_targets(&self, lid: LayerId, cx: &App) -> Vec<LayerId> {
        let selection = super::layer_selection(cx);
        if selection.contains(lid) {
            selection.layers().to_vec()
        } else {
            vec![lid]
        }
    }

    /// Flip a boolean shell flag on every operation target as one undo step.
    /// The clicked row decides the new value, so a mixed selection ends up
    /// uniform instead of each layer flipping its own way.
    ///
    /// `key` is the flag's field key, and the invalidation is looked up from
    /// it rather than passed in: `solo` and `muted` rebuild the compiled
    /// chain while `locked` does not, and that classification belongs in the
    /// one place both panels read it from
    /// ([`ravel_ui::invalidation`]), not in three call sites here.
    pub(super) fn toggle_layer_flag(
        &mut self,
        lid: LayerId,
        key: &'static str,
        read: impl Fn(&Layer) -> bool,
        write: impl Fn(&mut Layer, bool),
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        // A lock landing on a layer being scrubbed would swallow the live
        // gesture into its own undo step — and the write path stops accepting
        // the rest of the gesture once the flag is set.
        self.end_channel_scrubs(|_| true, cx);
        let targets = self.operation_targets(lid, cx);
        project.update(cx, |project, cx| {
            let Some(clicked) = project
                .document(cx)
                .get_composition(comp_id)
                .and_then(|comp| comp.get_layer(lid))
            else {
                return;
            };
            let value = !read(clicked);
            let hint = invalidation::layer_field_hint(key, comp_id, clicked);
            let Some(doc) = update_layers(project.document(cx), comp_id, &targets, |layer| {
                write(layer, value)
            }) else {
                return;
            };
            project.commit_document(doc, hint, cx);
        });
    }

    pub(super) fn toggle_solo(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        self.toggle_layer_flag(lid, "solo", |l| l.solo, |l, value| l.solo = value, cx);
    }

    pub(super) fn toggle_mute(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        self.toggle_layer_flag(lid, "muted", |l| l.muted, |l, value| l.muted = value, cx);
    }

    pub(super) fn toggle_lock(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        self.toggle_layer_flag(lid, "locked", |l| l.locked, |l, value| l.locked = value, cx);
    }

    /// Duplicate a layer directly above its source and select the copy.
    /// The graph and shell bindings receive fresh globally unique ids in
    /// the headless document helper.
    pub(super) fn duplicate_layer(
        &mut self,
        lid: LayerId,
        cx: &mut Context<Self>,
    ) -> Option<LayerId> {
        let project = self.project.clone()?;
        let comp_id = self.state.comp_id()?;
        let duplicated = project.update(cx, |project, cx| {
            let (doc, copies) = duplicate_layers(project.document(cx), comp_id, &[lid])?;
            project.commit_document(doc, InvalidationHint::Structural, cx);
            copies.into_iter().next()
        });
        if let Some(new_layer) = duplicated {
            self.selected_keyframes.clear();
            self.select_layer(new_layer, cx);
        }
        duplicated
    }

    /// Duplicate the operation targets of the row `lid` — the whole selection
    /// when the row is part of it — as one undo step, and select the copies.
    pub(super) fn duplicate_layers_from_row(&mut self, lid: LayerId, cx: &mut Context<Self>) {
        // Same reason as the flag toggle above: a structural commit landing
        // on a layer being scrubbed would swallow the live gesture into its
        // own undo step. Both of these are keyboard-reachable, so they can
        // arrive while a pointer drag is still running.
        self.end_channel_scrubs(|_| true, cx);
        let targets = self.operation_targets(lid, cx);
        if targets.len() < 2 {
            self.duplicate_layer(lid, cx);
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let copies = project.update(cx, |project, cx| {
            let (doc, copies) = duplicate_layers(project.document(cx), comp_id, &targets)?;
            project.commit_document(doc, InvalidationHint::Structural, cx);
            Some(copies)
        });
        if let Some(copies) = copies
            && !copies.is_empty()
        {
            self.selected_keyframes.clear();
            super::set_layer_selection(copies, cx);
            self.publish_selected_layer_target(cx);
            cx.notify();
        }
    }

    /// Delete the operation targets of the row `lid` — the whole selection when
    /// the row is part of it — as one undo step (REQ-LAYER-009). Locked layers
    /// are protected and stay selected; the lock is checked against the document
    /// (the panel mirror may lag one observer flush). Returns whether anything
    /// was deleted.
    pub(super) fn delete_layer(&mut self, lid: LayerId, cx: &mut Context<Self>) -> bool {
        // Same reason as the flag toggle above: a structural commit landing
        // on a layer being scrubbed would swallow the live gesture into its
        // own undo step. Both of these are keyboard-reachable, so they can
        // arrive while a pointer drag is still running.
        self.end_channel_scrubs(|_| true, cx);
        let Some(project) = self.project.clone() else {
            return false;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return false;
        };
        let targets = self.operation_targets(lid, cx);
        let deleted = project.update(cx, |project, cx| {
            match remove_layers(project.document(cx), comp_id, &targets) {
                ravel_ui::document::RemoveLayersOutcome::Removed { document, .. } => {
                    project.commit_document(document, InvalidationHint::Structural, cx);
                    true
                }
                ravel_ui::document::RemoveLayersOutcome::LayerLocked(_)
                | ravel_ui::document::RemoveLayersOutcome::NotFound => false,
            }
        });
        if !deleted {
            return false;
        }
        // The deleted layers leave the selection; a locked layer that survived
        // the delete stays selected, so the user can see what was kept.
        let remaining: Vec<LayerId> = super::layer_selection(cx)
            .layers()
            .iter()
            .copied()
            .filter(|id| self.layer_exists(comp_id, *id, cx))
            .collect();
        if remaining.is_empty() {
            self.deselect_layer(cx);
        } else if remaining.len() != super::layer_selection(cx).layers().len() {
            super::set_layer_selection(remaining, cx);
            self.publish_selected_layer_target(cx);
            cx.notify();
        }
        true
    }

    /// Whether the document still holds `lid` in `comp_id`.
    pub(super) fn layer_exists(&self, comp_id: CompId, lid: LayerId, cx: &App) -> bool {
        self.project.as_ref().is_some_and(|project| {
            project
                .read(cx)
                .document(cx)
                .get_composition(comp_id)
                .is_some_and(|comp| comp.get_layer(lid).is_some())
        })
    }

    /// Delete the whole layer selection (each owned network goes with its
    /// layer, REQ-LAYER-009) as one undo step. Locked layers are protected.
    pub(super) fn delete_selected_layers(&mut self, cx: &mut Context<Self>) {
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        self.delete_layer(lid, cx);
    }

    /// Duplicate the selected layers as one undo step, the same way the row's
    /// context menu does — `duplicate_layers_from_row` expands the row it is
    /// given to the whole selection when the row is part of it.
    pub(super) fn duplicate_selected_layers(&mut self, cx: &mut Context<Self>) {
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        self.duplicate_layers_from_row(lid, cx);
    }

    // ----- playhead-relative layer timing --------------------------------------
    //
    // After Effects' `Cmd+Shift+D`, `[`, `]`, `I` and `O`. All five expand the
    // clicked-row rule the rest of the panel uses (`operation_targets`): a
    // shortcut aimed at the selection acts on the whole selection.

    /// Cut every selected layer in two at the playhead as one undo step, and
    /// select the halves after the cut. Locked layers and layers the playhead
    /// is not strictly inside are skipped (`split_layers`).
    pub(super) fn split_selected_layers(&mut self, cx: &mut Context<Self>) {
        // A structural commit landing on a layer being scrubbed would swallow
        // the live gesture into its own undo step, and this arrives from the
        // keyboard, so it can reach us mid-drag.
        self.end_channel_scrubs(|_| true, cx);
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let targets = self.operation_targets(lid, cx);
        let frame = self.state.playhead() as i64;
        let tails = project.update(cx, |project, cx| {
            let (doc, tails) = split_layers(project.document(cx), comp_id, &targets, frame)?;
            project.commit_document(doc, InvalidationHint::Structural, cx);
            Some(tails)
        });
        if let Some(tails) = tails
            && !tails.is_empty()
        {
            self.selected_keyframes.clear();
            super::set_layer_selection(tails, cx);
            self.publish_selected_layer_target(cx);
            cx.notify();
        }
    }

    /// Slide every selected layer so its start (`to_start`) or its end sits on
    /// the playhead, as one undo step. The duration is preserved — this is AE's
    /// `[` / `]`, which move the layer, not its trim handles — and locked
    /// layers are left alone, as they are for a bar drag.
    ///
    /// The end is the half-open `end_frame`, so `]` puts the last visible frame
    /// just *before* the playhead. That is what makes `]` on one layer and `[`
    /// on the next butt them together with no gap and no overlap.
    pub(super) fn align_selected_layers(&mut self, to_start: bool, cx: &mut Context<Self>) {
        // Same reason as the split above.
        self.end_channel_scrubs(|_| true, cx);
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let selected = self.operation_targets(lid, cx);
        let playhead = self.state.playhead() as i64;
        project.update(cx, |project, cx| {
            // The lock is read from the document, not from the panel mirror:
            // the mirror lags a commit by one observer flush, so a layer
            // locked a moment ago would still look movable here.
            let Some(composition) = project.document(cx).get_composition(comp_id) else {
                return;
            };
            let targets: Vec<LayerId> = selected
                .into_iter()
                .filter(|id| {
                    composition
                        .get_layer(*id)
                        .is_some_and(|layer| !layer.locked)
                })
                .collect();
            let Some(doc) = update_layers(project.document(cx), comp_id, &targets, |layer| {
                layer.start_frame = if to_start {
                    playhead
                } else {
                    playhead - layer.duration() as i64
                };
            }) else {
                return;
            };
            // Aligning what is already aligned changes nothing, and an undo
            // step that undoes to an identical document is one the user has to
            // press twice to get anywhere — the same rule the declarations
            // list follows for a no-op rename.
            if doc == *project.document(cx) {
                return;
            }
            project.commit_document(doc, InvalidationHint::Structural, cx);
        });
        cx.notify();
    }

    /// Jump the playhead to the selected layers' first frame (`to_start`) or
    /// to their end. A multi-selection spans them all: the earliest start and
    /// the latest end, so the playhead lands on an edge of the selection
    /// rather than of whichever layer happens to be first in the stack.
    ///
    /// Only the playhead moves, so a live channel scrub is left running — it
    /// captured its frame when the gesture started.
    pub(super) fn go_to_selected_layer_edge(&mut self, to_start: bool, cx: &mut Context<Self>) {
        let Some(lid) = self.selected_layer(cx) else {
            return;
        };
        let edges = self
            .operation_targets(lid, cx)
            .into_iter()
            .filter_map(|id| self.state.layer(id))
            .map(|layer| {
                if to_start {
                    layer.start_frame
                } else {
                    layer.end_frame()
                }
            });
        let frame = if to_start { edges.min() } else { edges.max() };
        // A layer starting before frame 0 has no reachable start: the playhead
        // is unsigned, so it stops at the composition's first frame.
        if let Some(frame) = frame {
            self.scrub_playhead(frame.max(0) as u64, cx);
        }
    }

    /// Remove all selected keyframes as one Document undo step. Locked-layer
    /// refs stay selected; deleted and stale refs are dropped.
    pub(super) fn delete_selected_keyframes(&mut self, cx: &mut Context<Self>) {
        if self.selected_keyframes.is_empty() {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let selection = self.selected_keyframes.clone();
        let mut retained = HashSet::new();
        project.update(cx, |project, cx| {
            let mut doc = project.document(cx).clone();
            let mut removed_any = false;
            // The selection spans rows and layers, so the hint is the merge
            // of what each removed key invalidates: a shell row scrubs the
            // shell, a network row names its node.
            let mut hint = InvalidationHint::None;
            for keyframe in selection {
                let Some(layer) = doc
                    .get_composition(comp_id)
                    .and_then(|composition| composition.get_layer(keyframe.layer))
                else {
                    continue;
                };
                if !keyframes::has_keyframe_at(
                    layer,
                    &keyframe.row,
                    keyframe.component,
                    keyframe.frame,
                ) {
                    continue;
                }
                if layer.locked {
                    retained.insert(keyframe);
                    continue;
                }
                let mut removed = false;
                if let Some(updated) = update_layer(&doc, comp_id, keyframe.layer, |layer| {
                    removed = keyframes::remove_keyframe(
                        layer,
                        &keyframe.row,
                        keyframe.component,
                        keyframe.frame,
                    );
                }) {
                    doc = updated;
                    if removed {
                        hint = hint.merge(invalidation::property_row_hint(
                            &keyframe.row,
                            comp_id,
                            keyframe.layer,
                        ));
                    }
                    removed_any |= removed;
                }
            }
            if removed_any {
                project.commit_document(doc, hint, cx);
            }
        });
        self.selected_keyframes = retained;
        cx.notify();
    }

    fn delete_keyframe_from_menu(&mut self, clicked: KeyframeRef, cx: &mut Context<Self>) {
        if !self.selected_keyframes.contains(&clicked) {
            self.selected_keyframes.clear();
            self.selected_keyframes.insert(clicked);
        }
        self.delete_selected_keyframes(cx);
    }

    /// Whether the interpolation controls apply to the current selection.
    ///
    /// A step row has no interpolation to choose — the value it holds has no
    /// midpoint — so one selected step key closes the controls for the whole
    /// selection rather than letting a mode be applied to the keys that do
    /// have one.
    pub(super) fn can_edit_selected_interpolation(&self) -> bool {
        !self.selected_keyframes.is_empty()
            && self.selected_keyframes.iter().all(|keyframe| {
                self.state.layer(keyframe.layer).is_some_and(|layer| {
                    !keyframes::row_value_kind(layer, &keyframe.row).is_stepped()
                })
            })
    }

    pub(super) fn selected_interpolation(&self) -> Option<Interpolation> {
        let mut selected = self.selected_keyframes.iter();
        let first = selected.next()?;
        let interpolation = self.keyframe_interpolation(first)?;
        selected
            .all(|keyframe| self.keyframe_interpolation(keyframe) == Some(interpolation))
            .then_some(interpolation)
    }

    fn keyframe_interpolation(&self, keyframe: &KeyframeRef) -> Option<Interpolation> {
        let layer = self.state.layer(keyframe.layer)?;
        keyframes::keyframe_interpolation_at(
            layer,
            &keyframe.row,
            keyframe.component,
            keyframe.frame,
        )
    }

    /// Apply one interpolation mode to the graph/diamond selection as one
    /// Document undo step. Locked and stale references are ignored.
    pub(super) fn set_selected_keyframe_interpolation(
        &mut self,
        interpolation: Interpolation,
        cx: &mut Context<Self>,
    ) {
        if self.selected_keyframes.is_empty() {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let selection = self.selected_keyframes.clone();
        project.update(cx, |project, cx| {
            let mut doc = project.document(cx).clone();
            let mut changed = false;
            // As in the deletion above: one hint merged over a selection that
            // may span both kinds of row and several layers.
            let mut hint = InvalidationHint::None;
            for keyframe in selection {
                let Some(layer) = doc
                    .get_composition(comp_id)
                    .and_then(|composition| composition.get_layer(keyframe.layer))
                else {
                    continue;
                };
                if layer.locked {
                    continue;
                }
                let current = keyframes::keyframe_interpolation_at(
                    layer,
                    &keyframe.row,
                    keyframe.component,
                    keyframe.frame,
                );
                if current.is_none() || current == Some(interpolation) {
                    continue;
                }
                let mut updated_key = false;
                if let Some(updated) = update_layer(&doc, comp_id, keyframe.layer, |layer| {
                    updated_key = keyframes::set_keyframe_interpolation(
                        layer,
                        &keyframe.row,
                        keyframe.component,
                        keyframe.frame,
                        interpolation,
                    );
                }) && updated_key
                {
                    doc = updated;
                    changed = true;
                    hint = hint.merge(invalidation::property_row_hint(
                        &keyframe.row,
                        comp_id,
                        keyframe.layer,
                    ));
                }
            }
            if changed {
                project.commit_document(doc, hint, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn on_keyframe_bezier(
        &mut self,
        _: &KeyframeInterpolationBezier,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_selected_keyframe_interpolation(Interpolation::Bezier, cx);
    }

    pub(super) fn on_keyframe_linear(
        &mut self,
        _: &KeyframeInterpolationLinear,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_selected_keyframe_interpolation(Interpolation::Linear, cx);
    }

    pub(super) fn on_keyframe_step(
        &mut self,
        _: &KeyframeInterpolationStep,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_selected_keyframe_interpolation(Interpolation::Step, cx);
    }

    fn select_graph_hit(
        &mut self,
        curves: &[TimelineCurveData],
        hit: CurveHit,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(curve) = curves.get(hit.curve) else {
            return;
        };
        let selected = KeyframeRef {
            layer: curve.channel.layer,
            row: curve.channel.row.clone(),
            component: curve.channel.component,
            frame: hit.frame,
        };
        if additive {
            if !self.selected_keyframes.insert(selected.clone()) {
                self.selected_keyframes.remove(&selected);
            }
        } else if !self.selected_keyframes.contains(&selected) {
            self.selected_keyframes.clear();
            self.selected_keyframes.insert(selected);
        }
        cx.notify();
    }

    pub(super) fn select_all_displayed_keyframes(&mut self, cx: &mut Context<Self>) {
        let mut selected = HashSet::new();
        for channel in self.state.selected_channels() {
            let Some(layer) = self.state.layer(channel.layer) else {
                continue;
            };
            selected.extend(
                keyframes::row_key_frames(layer, &channel.row, channel.component)
                    .into_iter()
                    .map(|frame| KeyframeRef {
                        layer: channel.layer,
                        row: channel.row.clone(),
                        component: channel.component,
                        frame,
                    }),
            );
        }
        self.selected_keyframes = selected;
        cx.notify();
    }

    /// Zoom the value axis about `pointer_y` (a window coordinate), scaling
    /// the visible span by `factor`.
    ///
    /// Only the graph editor has a value axis, so in bar view the gesture does
    /// nothing rather than pinning a range nobody can see. Pinning is what
    /// gives [`Self::fit_curve_values`] something to undo: before this
    /// existed, Fit assigned the automatic range to the automatic range and
    /// the button was inert (`MED-APP-17`).
    pub(super) fn zoom_curve_values(
        &mut self,
        factor: f64,
        pointer_y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.state.view_mode() != TimelineViewMode::Graph {
            return;
        }
        let auto = curve_value_bounds(&selected_timeline_curves(&self.state))
            .unwrap_or((-CURVE_DEGENERATE_MARGIN, CURVE_DEGENERATE_MARGIN));
        // 0 at the top edge (the `max` end), the convention
        // `CurveValueRange::zoom` and the Properties curve editor share.
        let height = self.graph_area_size.get().1;
        let focus = if height > 0.0 {
            ((pointer_y - self.area_origin.get().1) / height).clamp(0.0, 1.0) as f64
        } else {
            0.5
        };
        if self.curve_value_range.zoom(auto, factor, focus) {
            cx.notify();
        }
    }

    /// Fit the value axis back onto the data. Unpinning the shared range is
    /// the whole operation: the automatic bounds are derived from every
    /// keyframe, so nothing can stay out of view.
    pub(super) fn fit_curve_values(&mut self, cx: &mut Context<Self>) {
        self.curve_value_range.fit();
        cx.notify();
    }

    pub(super) fn toggle_curve_grid(&mut self, cx: &mut Context<Self>) {
        self.show_curve_grid = !self.show_curve_grid;
        cx.notify();
    }

    pub(super) fn add_layer_from_template(&mut self, template_key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project.clone() {
            let layer = project.update(cx, |project, cx| {
                project.add_layer_from_template(template_key, cx)
            });
            if let Some(layer) = layer {
                self.selected_keyframes.clear();
                self.select_layer(layer, cx);
            }
        }
    }

    /// Cmd+D with the Timeline focused: duplicate the selected layers.
    ///
    /// Unlike Delete this does not branch on the keyframe selection — there is
    /// no "duplicate a keyframe in place" that means anything, so a selected
    /// keyframe leaves the layer as the target rather than doing nothing.
    pub(super) fn on_duplicate(
        &mut self,
        _: &EditDuplicate,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.duplicate_selected_layers(cx);
        let focused_instance = crate::trace::focused_instance(cx);
        crate::trace::record(
            cx,
            crate::trace::TraceEntry {
                source: crate::trace::TraceSource::PanelKeyDown,
                command: Some(CommandId::EditDuplicate),
                focused_instance,
                handler: "TimelineGpuiPanel::on_duplicate",
                outcome: Some("duplicate_selected_layers".to_string()),
            },
        );
        cx.notify();
    }

    pub(super) fn on_delete(
        &mut self,
        _: &EditDelete,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A selected keyframe scopes Delete to that keyframe; otherwise the
        // selected layer is deleted as before.
        let outcome = if !self.selected_keyframes.is_empty() {
            self.delete_selected_keyframes(cx);
            "delete_selected_keyframes"
        } else {
            self.delete_selected_layers(cx);
            "delete_selected_layers"
        };
        let focused_instance = crate::trace::focused_instance(cx);
        crate::trace::record(
            cx,
            crate::trace::TraceEntry {
                source: crate::trace::TraceSource::PanelKeyDown,
                command: Some(CommandId::EditDelete),
                focused_instance,
                handler: "TimelineGpuiPanel::on_delete",
                outcome: Some(outcome.to_string()),
            },
        );
        cx.notify();
    }

    pub(super) fn on_split_layer(
        &mut self,
        _: &TimelineSplitLayer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_selected_layers(cx);
        cx.notify();
    }

    pub(super) fn on_align_layer_start(
        &mut self,
        _: &TimelineAlignLayerStart,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.align_selected_layers(true, cx);
    }

    pub(super) fn on_align_layer_end(
        &mut self,
        _: &TimelineAlignLayerEnd,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.align_selected_layers(false, cx);
    }

    pub(super) fn on_go_to_layer_in(
        &mut self,
        _: &TimelineGoToLayerIn,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_selected_layer_edge(true, cx);
    }

    pub(super) fn on_go_to_layer_out(
        &mut self,
        _: &TimelineGoToLayerOut,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_selected_layer_edge(false, cx);
    }

    /// Moves the playhead (playback controller entry point). When
    /// follow-playhead is enabled, pages the visible range along with it.
    /// The controller records the shared `PlaybackPosition` on the same
    /// path, which the Properties panel observes — no republish needed here.
    pub fn set_playhead(&mut self, frame: u64, cx: &mut Context<Self>) {
        self.state.set_playhead(frame);
        self.state
            .scroll_to_follow_playhead(self.ruler_width.get() as f64);
        // The channel rows read their value at the playhead.
        self.sync_channel_scrubs(cx);
    }

    /// Ruler scrub: moves the local playhead and seeks the playback clock so
    /// playback and frame steps resume from the scrubbed position.
    pub(super) fn scrub_playhead(&mut self, frame: u64, cx: &mut Context<Self>) {
        let Some((fps, duration_frames)) = self.composition_params() else {
            return;
        };
        let frame = frame.min(duration_frames.saturating_sub(1));
        self.state.set_playhead(frame);
        self.sync_channel_scrubs(cx);
        let controller = cx
            .try_global::<crate::playback::PlaybackControllerHandle>()
            .and_then(|handle| handle.0.upgrade());
        if let Some(controller) = controller {
            // This panel is on the entity update stack, so the controller
            // gets the composition parameters as arguments; it must not
            // read the timeline entity back.
            controller.update(cx, |controller, cx| {
                controller.seek_from_timeline(frame, fps, duration_frames, cx);
            });
        }
        cx.notify();
    }

    /// Ruler loop-range gesture: routes the range through the playback
    /// controller, which owns it (it clamps to the composition, re-anchors
    /// the clock, and tells the audio engine where to fold).
    /// Takes `&mut App` rather than `&mut Context<Self>` so the release
    /// listener, which has no panel context left, runs the same code
    /// (`end_channel_scrubs` is here for the same reason).
    pub(super) fn apply_loop_range(&mut self, range: Option<LoopRange>, cx: &mut App) {
        let Some((fps, duration_frames)) = self.composition_params() else {
            return;
        };
        let controller = cx
            .try_global::<crate::playback::PlaybackControllerHandle>()
            .and_then(|handle| handle.0.upgrade());
        if let Some(controller) = controller {
            // On the entity update stack, same contract as `scrub_playhead`.
            controller.update(cx, |controller, cx| {
                controller.set_loop_range_from_timeline(range, fps, duration_frames, cx);
            });
        }
    }

    /// Settle the ruler loop gesture, whichever way it is ending. Every exit
    /// — mouse-up, cancel, panel drop — calls this, and it is the only place
    /// the gesture's shared writes are undone.
    pub(super) fn end_loop_range_gesture(&mut self, cancelled: bool, cx: &mut App) {
        if let Some(range) = loop_range_after_gesture(&self.drag, cancelled) {
            self.apply_loop_range(range, cx);
        }
    }

    /// The frame currently under the playhead.
    pub fn playhead(&self) -> u64 {
        self.state.playhead()
    }

    /// Frame rate and duration of the displayed composition, for the
    /// playback clock. `None` while no composition is active — the
    /// transport then has nothing to run over.
    /// The composition id the mirror currently shows (tests and the debug
    /// inspector). This is the panel's own mirror, not `ActiveComposition`:
    /// the two differ exactly while a sync is outstanding.
    pub fn mirrored_comp(&self) -> Option<CompId> {
        self.state.comp_id()
    }

    /// Whether the mirror currently holds `layer` (tests and the debug
    /// inspector).
    pub fn mirrors_layer(&self, layer: LayerId) -> bool {
        self.state.layer(layer).is_some()
    }

    pub fn composition_params(&self) -> Option<(FrameRate, u64)> {
        self.state
            .composition()
            .map(|comp| (comp.frame_rate, comp.duration_frames))
    }

    /// The layer-area row under a content-space y: layer bar, property
    /// group, or channel sub-row, following the same layout as the painter
    /// (top layer first, property rows only while expanded).
    fn row_at_content_y(&self, content_y: f32) -> Option<RowHit> {
        row_at_content_y_in(&self.state, content_y)
    }

    fn layer_at_content_y(&self, content_y: f32) -> Option<ravel_core::id::LayerId> {
        match self.row_at_content_y(content_y) {
            Some(RowHit::LayerBar(lid)) => Some(lid),
            _ => None,
        }
    }

    fn visible_content_y(&self) -> Option<(f32, f32)> {
        let viewport: f32 = self.layer_scroll.bounds().size.height.into();
        if viewport <= 0.0 {
            return None;
        }
        let top = (-f32::from(self.layer_scroll.offset().y)).max(0.0);
        Some((top, top + viewport))
    }

    #[cfg(test)]
    fn total_layer_height(&self) -> f32 {
        total_layer_height(&self.state)
    }

    #[cfg(test)]
    fn layer_blocks(state: &TimelinePanel) -> Vec<LayerBlock> {
        layer_blocks(state)
    }

    #[cfg(test)]
    fn visible_blocks(blocks: &[LayerBlock], window: Option<(f32, f32)>) -> &[LayerBlock] {
        visible_blocks(blocks, window)
    }

    #[cfg(test)]
    fn row_at_content_y_in(state: &TimelinePanel, content_y: f32) -> Option<RowHit> {
        row_at_content_y_in(state, content_y)
    }
}

impl Focusable for TimelineGpuiPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TimelineGpuiPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_timeline(window, cx)
    }
}
