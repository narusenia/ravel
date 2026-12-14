// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bar/keyframe/curve drag gestures, rubber-band selection, hit-testing helpers,
//! and inline channel scrubs for [`super::TimelineGpuiPanel`].

use std::collections::HashSet;
use std::ops::RangeInclusive;

use gpui::*;
use ravel_core::id::{CompId, LayerId};
use ravel_core::runtime::InvalidationHint;
use ravel_core::runtime::playback::LoopRange;
use ravel_core::types::Vec2;
use ravel_ui::document::{reorder_layer, update_layer};
use ravel_ui::invalidation;
use ravel_ui::keyframes::{self, PropertyRowId};
use ravel_ui::panels::timeline::{PropertyGroup, TimelineChannelRef, TimelinePanel};
use ravel_widgets::{
    CurveDrag as WidgetCurveDrag, CurveDragAxis, CurveEdit, CurveHit, CurvePoint, CurveSource,
    CurveTransform, HitPart, ScrubEvent, ScrubInputState, begin_drag, dominant_drag_axis,
    drag_to_constrained, drag_to_with_tangent_snap, keyframes_in_rect_with_offsets,
};

use super::paint::TimelineCurveData;
use super::rows::{RowHit, iter_timeline_rows, row_at_content_y_in, row_channel_count};
use super::{KEYFRAME_HIT_PX, TRIM_HANDLE_PX, TimelineGpuiPanel};
use crate::panels::media_bin::{DraggedAsset, add_assets_as_layers, dropped_asset_ids};
use crate::panels::{layer_selection, set_layer_selection};

/// Zones of a layer bar a drag can grab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BarZone {
    Body,
    InEdge,
    OutEdge,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PointerHint {
    #[default]
    Arrow,
    Lane,
    BarBody,
    Trim,
    Locked,
    Keyframe,
    GraphAnchor,
    GraphTangent,
}

impl PointerHint {
    pub(super) fn cursor(self) -> CursorStyle {
        match self {
            Self::Arrow => CursorStyle::Arrow,
            Self::Lane => CursorStyle::Crosshair,
            Self::BarBody => CursorStyle::OpenHand,
            Self::Trim => CursorStyle::ResizeLeftRight,
            Self::Locked => CursorStyle::OperationNotAllowed,
            Self::Keyframe | Self::GraphAnchor => CursorStyle::PointingHand,
            Self::GraphTangent => CursorStyle::Crosshair,
        }
    }
}

pub(super) fn bar_pointer_hint(zone: Option<BarZone>, locked: bool) -> PointerHint {
    if locked && zone.is_some() {
        return PointerHint::Locked;
    }
    match zone {
        Some(BarZone::Body) => PointerHint::BarBody,
        Some(BarZone::InEdge | BarZone::OutEdge) => PointerHint::Trim,
        None => PointerHint::Lane,
    }
}

pub(super) fn graph_pointer_hint(hit: Option<CurveHit>) -> PointerHint {
    match hit {
        Some(CurveHit {
            part: HitPart::Keyframe,
            ..
        }) => PointerHint::GraphAnchor,
        Some(CurveHit {
            part: HitPart::TangentIn | HitPart::TangentOut,
            ..
        }) => PointerHint::GraphTangent,
        None => PointerHint::Lane,
    }
}

/// Stable identity of one keyframe diamond in the timeline property tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct KeyframeRef {
    pub(super) layer: LayerId,
    pub(super) row: PropertyRowId,
    pub(super) component: usize,
    pub(super) frame: u64,
}

#[derive(Clone, Debug)]
pub(super) struct KeyframeChannelBaseline {
    pub(super) layer: LayerId,
    pub(super) row: PropertyRowId,
    pub(super) component: usize,
    /// The lane's keys as they were when the gesture started. A step row's
    /// keys travel here too, which is why this is not a bare `KeyframeCurve`:
    /// the frame axis is the one gesture both row kinds share.
    pub(super) keys: keyframes::RowKeys,
    pub(super) origin_frames: Vec<u64>,
}

/// The inline value scrub of one channel row header, and the subscription its
/// `Change` / `Commit` events travel on.
///
/// The panel **owns** both: dropping the binding drops the subscription, and a
/// `Commit` that arrives afterwards reaches nobody — the live value then sits
/// in the document with no undo step in front of it (`HIGH-28`). So bindings
/// are keyed by the channel they write, looked up before they are created, and
/// only pruned while idle (`TimelineGpuiPanel::channel_scrub`).
pub(super) struct ChannelScrub {
    pub(super) state: Entity<ScrubInputState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

/// How one property row's channel value is shown and scrubbed.
///
/// `factor` converts the stored channel value into the displayed number, which
/// is the number the **Properties panel** edits (`properties::layer`): Scale
/// and Opacity are percentages there, so they are percentages here too — the
/// point of scrubbing on the timeline is to replace that round trip, not to
/// show a second, different number for the same channel. The ranges come from
/// the same fields and are therefore already in display units.
pub(super) struct ChannelScrubStyle {
    pub(super) factor: f32,
    pub(super) hard: Option<RangeInclusive<f32>>,
    pub(super) ui: Option<RangeInclusive<f32>>,
}

/// The display units and scrub ranges of a property row (see
/// [`ChannelScrubStyle`]). A network parameter keeps its stored units: its
/// range metadata lives on the node processor, which the timeline row — a bare
/// node id and parameter key — does not resolve.
pub(super) fn channel_scrub_style(row: &PropertyRowId) -> ChannelScrubStyle {
    let (factor, hard, ui) = match row {
        PropertyRowId::Shell(PropertyGroup::Position | PropertyGroup::AnchorPoint) => {
            (1.0, None, Some(-2000.0..=2000.0))
        }
        PropertyRowId::Shell(PropertyGroup::Scale) => {
            (100.0, Some(0.0..=1000.0), Some(0.0..=400.0))
        }
        PropertyRowId::Shell(PropertyGroup::Rotation) => (1.0, None, Some(-360.0..=360.0)),
        PropertyRowId::Shell(PropertyGroup::Opacity) => {
            (100.0, Some(0.0..=100.0), Some(0.0..=100.0))
        }
        PropertyRowId::Shell(PropertyGroup::AudioGain) => {
            (1.0, Some(0.0..=f32::MAX), Some(0.0..=2.0))
        }
        // A frame number: stored units are the displayed ones.
        PropertyRowId::Shell(PropertyGroup::TimeRemap) => (1.0, Some(0.0..=f32::MAX), None),
        PropertyRowId::Network { .. } => (1.0, None, None),
    };
    ChannelScrubStyle { factor, hard, ui }
}

/// One layer's time placement when a bar gesture began.
///
/// A bar gesture carries one of these per target rather than a single layer's
/// numbers, because the same pointer delta lands differently on each layer:
/// a trim clamps against that layer's own interval (`MED-APP-28`). Every move
/// recomputes from the baseline, so clamping one layer can never ratchet the
/// others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BarBaseline {
    pub(super) layer: LayerId,
    pub(super) start: i64,
    pub(super) in_frame: u64,
    pub(super) out_frame: u64,
}

/// Active drag gesture over the layer area / headers. Live updates go
/// through `ProjectState::apply_document`; the ending mouse-up records one
/// Document undo step for the whole gesture.
#[derive(Clone, Debug)]
pub(super) enum TimelineDrag {
    None,
    /// Scrub the playhead: after a ruler mousedown the pointer may leave the
    /// ruler and the scrub keeps tracking (same "drag anywhere after
    /// mousedown" contract as `widgets/scrub_input.rs`). No document edits,
    /// so ending or cancelling commits nothing.
    Scrub,
    /// Drag out the loop range on the ruler (`Alt` held on the press). The
    /// pressed frame is one end and the pointer is the other, so dragging
    /// either way works; releasing without leaving that frame clears the
    /// range instead, which is the gesture's own way to say "play through".
    ///
    /// The gesture writes the shared range live, so it carries the range it
    /// replaced: cancelling has to put that back. Every way out of the
    /// gesture goes through [`loop_range_after_gesture`].
    LoopRange {
        anchor: u64,
        before: Option<LoopRange>,
        moved: bool,
    },
    /// Move the bars along the timeline (start_frame), one baseline per
    /// selected layer.
    MoveBar {
        baselines: Vec<BarBaseline>,
        /// The bar under the pointer, for the click-collapses-the-selection
        /// rule below.
        pressed: LayerId,
        /// The press kept a multi-selection intact, so a click that never
        /// became a drag narrows it to `pressed` on mouse-up (the same rule
        /// [`TimelineDrag::MoveKeyframe`] follows).
        collapse_on_click: bool,
        grab_x: f32,
        changed: bool,
    },
    /// Trim the display interval's in edge (start and in move together, the
    /// out edge stays fixed).
    TrimIn {
        baselines: Vec<BarBaseline>,
        pressed: LayerId,
        collapse_on_click: bool,
        grab_x: f32,
        changed: bool,
    },
    /// Trim the display interval's out edge.
    TrimOut {
        baselines: Vec<BarBaseline>,
        pressed: LayerId,
        collapse_on_click: bool,
        grab_x: f32,
        changed: bool,
    },
    /// Reorder the layer in the stack (header vertical drag).
    Reorder {
        layer: LayerId,
        /// Where the layer sat when the press landed. A drag that wanders and
        /// comes back leaves the stack as it found it, so `changed` is the
        /// *current* index against this one rather than "a reorder ran"
        /// (invariant 3, `MED-APP-07`).
        from_index: usize,
        changed: bool,
    },
    /// Move selected keyframes along the timeline (layer-local frames).
    MoveKeyframe {
        baselines: Vec<KeyframeChannelBaseline>,
        origin_selection: HashSet<KeyframeRef>,
        pressed: KeyframeRef,
        collapse_on_click: bool,
        current_delta: i64,
        grab_x: f32,
        changed: bool,
    },
    /// Move the selected graph keyframes in frame/value space.
    GraphKeyframes {
        baselines: Vec<KeyframeChannelBaseline>,
        origin_selection: HashSet<KeyframeRef>,
        drag: WidgetCurveDrag,
        transform: CurveTransform,
        graph_origin: (f32, f32),
        pressed_value: f32,
        current_frame_delta: i64,
        current_value_delta: f32,
        changed: bool,
    },
    /// Edit the same Bezier handle across selected immutable baselines.
    GraphTangent {
        baselines: Vec<KeyframeChannelBaseline>,
        drag: WidgetCurveDrag,
        transform: CurveTransform,
        graph_origin: (f32, f32),
        pressed_tangent: Vec2,
        current_delta: Vec2,
        current_coupling: keyframes::TangentCoupling,
        changed: bool,
    },
    /// Select graph keyframe anchors inside a widget-space rectangle.
    GraphRubberBand {
        curves: Vec<TimelineCurveData>,
        transform: CurveTransform,
        graph_origin: (f32, f32),
        start: CurvePoint,
        current: CurvePoint,
        initial_selection: HashSet<KeyframeRef>,
        additive: bool,
        moved: bool,
    },
    /// Select keyframes whose diamond centers fall inside an area-local
    /// rectangle. The starting selection is retained only for Shift-add.
    RubberBand {
        start: (f32, f32),
        current: (f32, f32),
        initial_selection: HashSet<KeyframeRef>,
        additive: bool,
        moved: bool,
    },
}

pub(super) fn pointer_hint_transition(
    current: PointerHint,
    next: PointerHint,
    dragging: bool,
) -> Option<PointerHint> {
    (!dragging && current != next).then_some(next)
}

/// The loop range to install when a ruler loop gesture ends, or `None` when
/// the gesture leaves it alone.
///
/// One decision for every way out — mouse-up, a cancelled drag, and the panel
/// going away — because the gesture writes the shared range while it runs. A
/// cleanup that only ran on mouse-up would strand a half-dragged range (or the
/// one-frame range an Alt-press writes immediately) in state nothing else
/// touches.
pub(super) fn loop_range_after_gesture(
    drag: &TimelineDrag,
    cancelled: bool,
) -> Option<Option<LoopRange>> {
    let TimelineDrag::LoopRange { before, moved, .. } = drag else {
        return None;
    };
    match (cancelled, moved) {
        // Cancelled: the gesture never happened.
        (true, _) => Some(*before),
        // Released without moving: the Alt-click that asks for no loop.
        (false, false) => Some(None),
        // Released after a drag: the live updates already are the answer.
        (false, true) => None,
    }
}

pub(super) fn drag_cursor(drag: &TimelineDrag) -> Option<CursorStyle> {
    match drag {
        TimelineDrag::None => None,
        TimelineDrag::Scrub
        | TimelineDrag::LoopRange { .. }
        | TimelineDrag::TrimIn { .. }
        | TimelineDrag::TrimOut { .. } => Some(CursorStyle::ResizeLeftRight),
        TimelineDrag::MoveBar { .. }
        | TimelineDrag::MoveKeyframe { .. }
        | TimelineDrag::GraphKeyframes { .. } => Some(CursorStyle::ClosedHand),
        TimelineDrag::Reorder { .. } => Some(CursorStyle::ResizeUpDown),
        TimelineDrag::GraphTangent { .. }
        | TimelineDrag::GraphRubberBand { .. }
        | TimelineDrag::RubberBand { .. } => Some(CursorStyle::Crosshair),
    }
}

impl TimelineGpuiPanel {
    pub(super) fn bar_hit(&self, content_x: f64, content_y: f32) -> Option<(LayerId, BarZone)> {
        Self::bar_hit_in(&self.state, content_x, content_y)
    }

    pub(super) fn bar_hit_in(
        state: &TimelinePanel,
        content_x: f64,
        content_y: f32,
    ) -> Option<(LayerId, BarZone)> {
        let lid = match row_at_content_y_in(state, content_y) {
            Some(RowHit::LayerBar(lid)) => lid,
            _ => return None,
        };
        let layer = state.layer(lid)?;
        let ppf = state.pixels_per_frame();
        let scroll = state.scroll_offset();
        let x0 = (layer.start_frame as f64 - scroll) * ppf;
        let x1 = x0 + layer.duration() as f64 * ppf;
        if (content_x - x0).abs() <= TRIM_HANDLE_PX {
            Some((lid, BarZone::InEdge))
        } else if (content_x - x1).abs() <= TRIM_HANDLE_PX {
            Some((lid, BarZone::OutEdge))
        } else if content_x > x0 && content_x < x1 {
            Some((lid, BarZone::Body))
        } else {
            None
        }
    }

    pub(super) fn pointer_hint_at(&self, content_x: f64, content_y: f32) -> PointerHint {
        match self.row_at_content_y(content_y) {
            Some(RowHit::LayerBar(layer_id)) => {
                let zone = self.bar_hit(content_x, content_y).map(|(_, zone)| zone);
                let locked = self.state.layer(layer_id).is_none_or(|layer| layer.locked);
                bar_pointer_hint(zone, locked)
            }
            Some(RowHit::Channel(layer, row, component)) => {
                if self
                    .keyframe_at_content_x(layer, &row, component, content_x)
                    .is_some()
                {
                    PointerHint::Keyframe
                } else {
                    PointerHint::Lane
                }
            }
            Some(RowHit::PropertyGroup(..)) | None => PointerHint::Arrow,
        }
    }

    pub(super) fn update_pointer_hint(&mut self, next: PointerHint, cx: &mut Context<Self>) {
        if let Some(next) = pointer_hint_transition(
            self.pointer_hint,
            next,
            !matches!(self.drag, TimelineDrag::None),
        ) {
            self.pointer_hint = next;
            cx.notify();
        }
    }

    pub(super) fn frames_delta(&self, from_x: f32, to_x: f32) -> i64 {
        ((to_x - from_x) as f64 / self.state.pixels_per_frame()).round() as i64
    }

    pub(super) fn keyframe_is_live(&self, keyframe: &KeyframeRef) -> bool {
        self.state.layer(keyframe.layer).is_some_and(|layer| {
            keyframes::has_keyframe_at(layer, &keyframe.row, keyframe.component, keyframe.frame)
        })
    }

    pub(super) fn move_keyframe_baselines(&self) -> Vec<KeyframeChannelBaseline> {
        let mut baselines: Vec<KeyframeChannelBaseline> = Vec::new();
        for keyframe in &self.selected_keyframes {
            let Some(layer) = self.state.layer(keyframe.layer) else {
                continue;
            };
            if layer.locked || !self.keyframe_is_live(keyframe) {
                continue;
            }
            if let Some(existing) = baselines.iter_mut().find(|baseline| {
                baseline.layer == keyframe.layer
                    && baseline.row == keyframe.row
                    && baseline.component == keyframe.component
            }) {
                existing.origin_frames.push(keyframe.frame);
                continue;
            }
            let Some(keys) = keyframes::row_keys(layer, &keyframe.row, keyframe.component) else {
                continue;
            };
            baselines.push(KeyframeChannelBaseline {
                layer: keyframe.layer,
                row: keyframe.row.clone(),
                component: keyframe.component,
                keys,
                origin_frames: vec![keyframe.frame],
            });
        }
        for baseline in &mut baselines {
            baseline.origin_frames.sort_unstable();
        }
        baselines
    }

    pub(super) fn apply_keyframe_move_preview(
        &mut self,
        baselines: &[KeyframeChannelBaseline],
        delta: i64,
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
            // A baseline is one row of one layer, and a gesture may hold
            // several of both — the merge names every one it moved.
            let mut hint = InvalidationHint::None;
            for baseline in baselines {
                let Some(updated) = update_layer(&doc, comp_id, baseline.layer, |layer| {
                    keyframes::preview_row_key_moves(
                        layer,
                        &baseline.row,
                        baseline.component,
                        &baseline.keys,
                        &baseline.origin_frames,
                        delta,
                    );
                }) else {
                    continue;
                };
                doc = updated;
                hint = hint.merge(invalidation::property_row_hint(
                    &baseline.row,
                    comp_id,
                    baseline.layer,
                ));
            }
            project.apply_document(doc, hint, cx);
        });
    }

    pub(super) fn apply_graph_keyframe_preview(
        &mut self,
        baselines: &[KeyframeChannelBaseline],
        frame_delta: i64,
        value_delta: f32,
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
            // A baseline is one row of one layer, and a gesture may hold
            // several of both — the merge names every one it moved.
            let mut hint = InvalidationHint::None;
            for baseline in baselines {
                // The value axis needs a float curve; a step row never reaches
                // the graph view (it has no curve to plot), so there is nothing
                // to move here.
                let Some(curve) = baseline.keys.curve() else {
                    continue;
                };
                let Some(updated) = update_layer(&doc, comp_id, baseline.layer, |layer| {
                    keyframes::preview_keyframe_moves_with_value_delta(
                        layer,
                        &baseline.row,
                        baseline.component,
                        curve,
                        &baseline.origin_frames,
                        frame_delta,
                        value_delta,
                    );
                }) else {
                    continue;
                };
                doc = updated;
                hint = hint.merge(invalidation::property_row_hint(
                    &baseline.row,
                    comp_id,
                    baseline.layer,
                ));
            }
            project.apply_document(doc, hint, cx);
        });
    }

    pub(super) fn apply_graph_tangent_preview(
        &mut self,
        baselines: &[KeyframeChannelBaseline],
        handle: keyframes::TangentHandle,
        delta: Vec2,
        coupling: keyframes::TangentCoupling,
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
            // A baseline is one row of one layer, and a gesture may hold
            // several of both — the merge names every one it moved.
            let mut hint = InvalidationHint::None;
            for baseline in baselines {
                // Only a float row has tangents to edit.
                let Some(curve) = baseline.keys.curve() else {
                    continue;
                };
                let Some(updated) = update_layer(&doc, comp_id, baseline.layer, |layer| {
                    keyframes::preview_keyframe_tangents_with_delta(
                        layer,
                        &baseline.row,
                        baseline.component,
                        curve,
                        keyframes::KeyframeTangentDeltaEdit {
                            frames: &baseline.origin_frames,
                            handle,
                            delta,
                            coupling,
                        },
                    );
                }) else {
                    continue;
                };
                doc = updated;
                hint = hint.merge(invalidation::property_row_hint(
                    &baseline.row,
                    comp_id,
                    baseline.layer,
                ));
            }
            project.apply_document(doc, hint, cx);
        });
    }

    pub(super) fn begin_graph_drag(
        &mut self,
        curves: &[TimelineCurveData],
        hit: CurveHit,
        pointer: CurvePoint,
        transform: CurveTransform,
        graph_origin: (f32, f32),
    ) {
        let Some(curve) = curves.get(hit.curve) else {
            return;
        };
        let Some(layer) = self.state.layer(curve.channel.layer) else {
            return;
        };
        if layer.locked {
            return;
        }
        let Some(drag) = begin_drag(&curve.curve, hit, pointer) else {
            return;
        };
        match hit.part {
            HitPart::Keyframe => {
                let baselines = self.move_keyframe_baselines();
                if !baselines.iter().any(|baseline| {
                    baseline.layer == curve.channel.layer
                        && baseline.row == curve.channel.row
                        && baseline.component == curve.channel.component
                        && baseline.origin_frames.contains(&hit.frame)
                }) {
                    return;
                }
                let Some(pressed_value) = curve
                    .curve
                    .keyframes()
                    .iter()
                    .find(|keyframe| keyframe.frame == hit.frame)
                    .map(|keyframe| keyframe.value)
                else {
                    return;
                };
                self.drag = TimelineDrag::GraphKeyframes {
                    baselines,
                    origin_selection: self.selected_keyframes.clone(),
                    drag,
                    transform,
                    graph_origin,
                    pressed_value,
                    current_frame_delta: 0,
                    current_value_delta: 0.0,
                    changed: false,
                };
            }
            HitPart::TangentIn | HitPart::TangentOut => {
                let baselines = self.move_keyframe_baselines();
                if !baselines.iter().any(|baseline| {
                    baseline.layer == curve.channel.layer
                        && baseline.row == curve.channel.row
                        && baseline.component == curve.channel.component
                        && baseline.origin_frames.contains(&hit.frame)
                }) {
                    return;
                }
                let Some(keyframe) = curve
                    .curve
                    .keyframes()
                    .iter()
                    .find(|keyframe| keyframe.frame == hit.frame)
                else {
                    return;
                };
                let pressed_tangent = if hit.part == HitPart::TangentIn {
                    keyframe.tangent_in
                } else {
                    keyframe.tangent_out
                };
                self.drag = TimelineDrag::GraphTangent {
                    baselines,
                    drag,
                    transform,
                    graph_origin,
                    pressed_tangent,
                    current_delta: Vec2(0.0, 0.0),
                    current_coupling: keyframes::TangentCoupling::Symmetric,
                    changed: false,
                };
            }
        }
    }

    pub(super) fn graph_keyframes_in_rect(
        curves: &[TimelineCurveData],
        transform: CurveTransform,
        start: CurvePoint,
        current: CurvePoint,
    ) -> HashSet<KeyframeRef> {
        let sources: Vec<_> = curves
            .iter()
            .map(|curve| CurveSource {
                curve: &curve.curve,
                frame_offset: curve.frame_offset,
            })
            .collect();
        keyframes_in_rect_with_offsets(&sources, transform, start, current)
            .into_iter()
            .filter_map(|hit| {
                let curve = curves.get(hit.curve)?;
                Some(KeyframeRef {
                    layer: curve.channel.layer,
                    row: curve.channel.row.clone(),
                    component: curve.channel.component,
                    frame: hit.frame,
                })
            })
            .collect()
    }

    pub(super) fn selection_after_move(
        origin_selection: &HashSet<KeyframeRef>,
        baselines: &[KeyframeChannelBaseline],
        delta: i64,
    ) -> HashSet<KeyframeRef> {
        let mut selection = origin_selection.clone();
        for baseline in baselines {
            for frame in &baseline.origin_frames {
                selection.remove(&KeyframeRef {
                    layer: baseline.layer,
                    row: baseline.row.clone(),
                    component: baseline.component,
                    frame: *frame,
                });
            }
        }
        for baseline in baselines {
            for frame in &baseline.origin_frames {
                selection.insert(KeyframeRef {
                    layer: baseline.layer,
                    row: baseline.row.clone(),
                    component: baseline.component,
                    frame: (*frame as i64 + delta) as u64,
                });
            }
        }
        selection
    }

    /// The frame a playhead gesture at window x `x` lands on.
    ///
    /// Holding `Shift` snaps to the nearest keyframe the panel is showing
    /// (`TimelinePanel::snap_playhead_x`); without it the pointer decides.
    /// Candidates are recomputed per event because the reveal filter and the
    /// expansion tree can change between gestures — they cannot change during
    /// one, and the list is short enough that caching would only add state to
    /// keep in sync.
    pub(super) fn scrub_target_frame(&self, x: f32, shift: bool) -> u64 {
        let local_x = (x - self.ruler_origin_x.get()).max(0.0) as f64;
        if !shift {
            return self.state.x_to_frame(local_x);
        }
        let candidates = self.state.visible_keyframe_frames();
        self.state.snap_playhead_x(local_x, &candidates)
    }

    /// Zooms the time axis by `factor`, keeping the frame under window x `x`
    /// in place.
    ///
    /// The anchor is measured from the painted ruler origin, the same as
    /// [`Self::scrub_target_frame`]. The panel rarely starts at window x 0
    /// (the Edit preset docks it right of the node graph), so measuring from
    /// the header width alone shifts the content sideways on every zoom.
    pub(super) fn zoom_time_at(&mut self, x: f32, factor: f64) {
        let local_x = (x - self.ruler_origin_x.get()) as f64;
        self.state.zoom_at(local_x, factor);
    }

    pub(super) fn drag_moved(
        &mut self,
        x: f32,
        y: f32,
        shift: bool,
        alt: bool,
        cx: &mut Context<Self>,
    ) {
        match self.drag.clone() {
            TimelineDrag::Scrub => {
                let frame = self.scrub_target_frame(x, shift);
                self.scrub_playhead(frame, cx);
            }
            TimelineDrag::LoopRange {
                anchor,
                before,
                moved,
            } => {
                let frame = self.scrub_target_frame(x, shift);
                self.apply_loop_range(Some(LoopRange::new(anchor, frame)), cx);
                self.drag = TimelineDrag::LoopRange {
                    anchor,
                    before,
                    // Sticky: dragging back onto the anchor still leaves a
                    // one-frame loop, it does not turn into a bare click.
                    moved: moved || frame != anchor,
                };
            }
            TimelineDrag::MoveBar {
                baselines,
                pressed,
                collapse_on_click,
                grab_x,
                changed,
            } => {
                let delta = self.frames_delta(grab_x, x);
                // A gesture that changed nothing records nothing (invariant 3,
                // `MED-APP-07`). The frame delta decides, not the fact that a
                // move arrived: a click with a 1px wobble never leaves
                // `delta == 0`, and a bar dragged out and dropped back on its
                // start is a no-op again rather than staying `changed`.
                if delta == 0 {
                    if changed {
                        self.revert_drag_preview(cx);
                        self.drag = TimelineDrag::MoveBar {
                            baselines,
                            pressed,
                            // The gesture is a no-op for undo, but it is not
                            // a *click*: the pointer travelled and came back,
                            // which is how a user takes a move back. Letting
                            // `collapse_on_click` survive would spend the
                            // mouse-up narrowing a multi-selection the press
                            // deliberately kept, so a change of mind would
                            // cost the selection.
                            collapse_on_click: false,
                            grab_x,
                            changed: false,
                        };
                    }
                    return;
                }
                self.edit_bar_targets(
                    &baselines,
                    |baseline, layer| layer.start_frame = baseline.start + delta,
                    cx,
                );
                self.drag = TimelineDrag::MoveBar {
                    baselines,
                    pressed,
                    collapse_on_click,
                    grab_x,
                    changed: true,
                };
            }
            TimelineDrag::TrimIn {
                baselines,
                pressed,
                collapse_on_click,
                grab_x,
                changed,
            } => {
                let delta = self.frames_delta(grab_x, x);
                // Same rule as `MoveBar` above.
                if delta == 0 {
                    if changed {
                        self.revert_drag_preview(cx);
                        self.drag = TimelineDrag::TrimIn {
                            baselines,
                            pressed,
                            collapse_on_click,
                            grab_x,
                            changed: false,
                        };
                    }
                    return;
                }
                self.edit_bar_targets(
                    &baselines,
                    |baseline, layer| {
                        // The out edge stays fixed: start and in move
                        // together, clamped into [0, out) against *this*
                        // layer's interval (REQ-LAYER-006 display interval).
                        // Using `max(0).min(...)` avoids panicking if an
                        // archive or caller supplied `out_frame == 0` (`LOW-APP-16`).
                        let max_in = baseline.out_frame.saturating_sub(1) as i64;
                        let new_in = (baseline.in_frame as i64 + delta).max(0).min(max_in) as u64;
                        layer.in_frame = new_in;
                        layer.start_frame =
                            baseline.start + (new_in as i64 - baseline.in_frame as i64);
                    },
                    cx,
                );
                self.drag = TimelineDrag::TrimIn {
                    baselines,
                    pressed,
                    collapse_on_click,
                    grab_x,
                    changed: true,
                };
            }
            TimelineDrag::TrimOut {
                baselines,
                pressed,
                collapse_on_click,
                grab_x,
                changed,
            } => {
                let delta = self.frames_delta(grab_x, x);
                // Same rule as `MoveBar` above.
                if delta == 0 {
                    if changed {
                        self.revert_drag_preview(cx);
                        self.drag = TimelineDrag::TrimOut {
                            baselines,
                            pressed,
                            collapse_on_click,
                            grab_x,
                            changed: false,
                        };
                    }
                    return;
                }
                self.edit_bar_targets(
                    &baselines,
                    |baseline, layer| {
                        layer.out_frame = (baseline.out_frame as i64 + delta)
                            .max(baseline.in_frame as i64 + 1)
                            as u64;
                    },
                    cx,
                );
                self.drag = TimelineDrag::TrimOut {
                    baselines,
                    pressed,
                    collapse_on_click,
                    grab_x,
                    changed: true,
                };
            }
            TimelineDrag::Reorder {
                layer, from_index, ..
            } => {
                let origin_y = self.area_origin.get().1;
                let Some(target) = self.layer_at_content_y(y - origin_y) else {
                    return;
                };
                if target == layer {
                    return;
                }
                let Some(project) = self.project.clone() else {
                    return;
                };
                let Some(comp_id) = self.state.comp_id() else {
                    return;
                };
                let Some(to_index) = self.state.layers().position(|l| l.id == target) else {
                    return;
                };
                if to_index == from_index {
                    // The layer is back in the slot the press found it in:
                    // drop the preview instead of reordering into the same
                    // place, so the gesture has nothing to commit (invariant
                    // 3, `MED-APP-07`).
                    self.revert_drag_preview(cx);
                    self.drag = TimelineDrag::Reorder {
                        layer,
                        from_index,
                        changed: false,
                    };
                    return;
                }
                project.update(cx, |project, cx| {
                    if let Some(doc) = reorder_layer(project.document(cx), comp_id, layer, to_index)
                    {
                        project.apply_document(doc, InvalidationHint::Structural, cx);
                    }
                });
                self.drag = TimelineDrag::Reorder {
                    layer,
                    from_index,
                    changed: true,
                };
            }
            TimelineDrag::MoveKeyframe {
                baselines,
                origin_selection,
                pressed,
                collapse_on_click,
                current_delta,
                grab_x,
                ..
            } => {
                let min_origin = baselines
                    .iter()
                    .flat_map(|baseline| baseline.origin_frames.iter())
                    .copied()
                    .min()
                    .unwrap_or(0);
                let delta = self.frames_delta(grab_x, x).max(-(min_origin as i64));
                if delta == current_delta {
                    return;
                }
                if delta == 0 {
                    // Back on the baseline: drop the preview rather than
                    // re-applying one, so the gesture is a no-op again and the
                    // mouse-up has nothing to commit. The bar arms above got
                    // this from `MED-APP-07`; the rule is invariant 3 and it
                    // applies to every arm that previews from a baseline.
                    self.revert_drag_preview(cx);
                    self.selected_keyframes = origin_selection.clone();
                    self.drag = TimelineDrag::MoveKeyframe {
                        baselines,
                        origin_selection,
                        pressed,
                        // Not a click any more — see the bar arm above.
                        collapse_on_click: false,
                        current_delta: 0,
                        grab_x,
                        changed: false,
                    };
                    return;
                }
                self.apply_keyframe_move_preview(&baselines, delta, cx);
                self.selected_keyframes =
                    Self::selection_after_move(&origin_selection, &baselines, delta);
                self.drag = TimelineDrag::MoveKeyframe {
                    baselines,
                    origin_selection,
                    pressed,
                    collapse_on_click,
                    current_delta: delta,
                    grab_x,
                    changed: true,
                };
            }
            TimelineDrag::GraphKeyframes {
                baselines,
                origin_selection,
                drag,
                transform,
                graph_origin,
                pressed_value,
                current_frame_delta,
                current_value_delta,
                changed,
            } => {
                let pointer =
                    CurvePoint::new(f64::from(x - graph_origin.0), f64::from(y - graph_origin.1));
                let axis = if shift {
                    dominant_drag_axis(drag, pointer)
                } else {
                    CurveDragAxis::Free
                };
                let CurveEdit::MoveKeyframe {
                    from_frame,
                    to_frame,
                    value,
                    ..
                } = drag_to_constrained(drag, pointer, transform, axis)
                else {
                    return;
                };
                let min_origin = baselines
                    .iter()
                    .flat_map(|baseline| baseline.origin_frames.iter())
                    .copied()
                    .min()
                    .unwrap_or(0);
                let requested_delta = to_frame as i128 - from_frame as i128;
                let frame_delta =
                    requested_delta.clamp(-(min_origin as i128), i64::MAX as i128) as i64;
                let value_delta = value - pressed_value;
                if frame_delta == current_frame_delta
                    && value_delta.to_bits() == current_value_delta.to_bits()
                {
                    return;
                }
                if frame_delta == 0 && value_delta == 0.0 {
                    // Same rule as `MoveKeyframe` above: a curve edit dragged
                    // back onto the key it started on changed nothing.
                    self.revert_drag_preview(cx);
                    self.selected_keyframes = origin_selection.clone();
                    self.drag = TimelineDrag::GraphKeyframes {
                        baselines,
                        origin_selection,
                        drag,
                        transform,
                        graph_origin,
                        pressed_value,
                        current_frame_delta: 0,
                        current_value_delta: 0.0,
                        changed: false,
                    };
                    return;
                }
                self.apply_graph_keyframe_preview(&baselines, frame_delta, value_delta, cx);
                self.selected_keyframes =
                    Self::selection_after_move(&origin_selection, &baselines, frame_delta);
                self.drag = TimelineDrag::GraphKeyframes {
                    baselines,
                    origin_selection,
                    drag,
                    transform,
                    graph_origin,
                    pressed_value,
                    current_frame_delta: frame_delta,
                    current_value_delta: value_delta,
                    changed: changed || frame_delta != 0 || value_delta != 0.0,
                };
            }
            TimelineDrag::GraphTangent {
                baselines,
                drag,
                transform,
                graph_origin,
                pressed_tangent,
                current_delta,
                current_coupling,
                changed,
            } => {
                let pointer =
                    CurvePoint::new(f64::from(x - graph_origin.0), f64::from(y - graph_origin.1));
                let CurveEdit::SetTangent { part, tangent, .. } =
                    drag_to_with_tangent_snap(drag, pointer, transform, shift)
                else {
                    return;
                };
                let delta = Vec2(tangent.0 - pressed_tangent.0, tangent.1 - pressed_tangent.1);
                let coupling = if alt {
                    keyframes::TangentCoupling::Separated
                } else {
                    keyframes::TangentCoupling::Symmetric
                };
                if delta == current_delta && coupling == current_coupling {
                    return;
                }
                let handle = match part {
                    HitPart::TangentIn => keyframes::TangentHandle::In,
                    HitPart::TangentOut => keyframes::TangentHandle::Out,
                    HitPart::Keyframe => return,
                };
                self.apply_graph_tangent_preview(&baselines, handle, delta, coupling, cx);
                self.drag = TimelineDrag::GraphTangent {
                    baselines,
                    drag,
                    transform,
                    graph_origin,
                    pressed_tangent,
                    current_delta: delta,
                    current_coupling: coupling,
                    changed: changed || delta != Vec2(0.0, 0.0),
                };
            }
            TimelineDrag::GraphRubberBand {
                curves,
                transform,
                graph_origin,
                start,
                initial_selection,
                additive,
                ..
            } => {
                let current =
                    CurvePoint::new(f64::from(x - graph_origin.0), f64::from(y - graph_origin.1));
                let moved = current != start;
                let mut selection = if additive {
                    initial_selection.clone()
                } else {
                    HashSet::new()
                };
                if moved {
                    selection.extend(Self::graph_keyframes_in_rect(
                        &curves, transform, start, current,
                    ));
                }
                self.selected_keyframes = selection;
                self.drag = TimelineDrag::GraphRubberBand {
                    curves,
                    transform,
                    graph_origin,
                    start,
                    current,
                    initial_selection,
                    additive,
                    moved,
                };
                cx.notify();
            }
            TimelineDrag::RubberBand {
                start,
                initial_selection,
                additive,
                ..
            } => {
                let (origin_x, origin_y) = self.area_origin.get();
                let current = (x - origin_x, y - origin_y);
                let moved = current != start;
                let mut selection = if additive {
                    initial_selection.clone()
                } else {
                    HashSet::new()
                };
                if moved {
                    selection.extend(self.keyframes_in_rect(start, current));
                }
                self.selected_keyframes = selection;
                self.drag = TimelineDrag::RubberBand {
                    start,
                    current,
                    initial_selection,
                    additive,
                    moved,
                };
                cx.notify();
            }
            TimelineDrag::None => {}
        }
    }

    /// Drop the uncommitted preview a gesture has applied, putting the last
    /// committed document back.
    ///
    /// Both ways out of an edit that turned out to be nothing use it: a
    /// cancelled drag, and a live gesture that came back to where it started.
    /// The second one matters because a preview left standing is *also* an
    /// invariant-3 break — [`ravel_ui::document::DocumentStore::undo`] spends
    /// the first Ctrl+Z discarding it, so the press does nothing visible even
    /// though no undo step was pushed (`MED-APP-07`).
    pub(super) fn revert_drag_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = self.project.clone() {
            project.update(cx, |project, cx| {
                project.revert_document(cx);
            });
        }
    }

    /// Abort the active drag (button state lost mid-gesture): its live
    /// document updates are uncommitted and must not leak into an unrelated
    /// undo step.
    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        let had_drag = !matches!(self.drag, TimelineDrag::None);
        self.end_loop_range_gesture(true, cx);
        let changed = match &self.drag {
            TimelineDrag::MoveBar { changed, .. }
            | TimelineDrag::TrimIn { changed, .. }
            | TimelineDrag::TrimOut { changed, .. }
            | TimelineDrag::Reorder { changed, .. }
            | TimelineDrag::MoveKeyframe { changed, .. }
            | TimelineDrag::GraphKeyframes { changed, .. }
            | TimelineDrag::GraphTangent { changed, .. } => *changed,
            // The loop range is UI state, not a document edit: nothing to
            // commit and nothing to roll back.
            TimelineDrag::None
            | TimelineDrag::Scrub
            | TimelineDrag::LoopRange { .. }
            | TimelineDrag::RubberBand { .. }
            | TimelineDrag::GraphRubberBand { .. } => false,
        };
        self.drag = TimelineDrag::None;
        if had_drag {
            cx.notify();
        }
        if !changed {
            return;
        }
        self.revert_drag_preview(cx);
    }

    pub(super) fn drag_ended(&mut self, cx: &mut Context<Self>) {
        self.end_loop_range_gesture(false, cx);
        let collapse_to = match &self.drag {
            TimelineDrag::MoveKeyframe {
                pressed,
                collapse_on_click: true,
                changed: false,
                ..
            } => Some(pressed.clone()),
            _ => None,
        };
        // The bar equivalent: the press kept a multi-selection so the gesture
        // could move it, so a press that never moved anything still means
        // "select just this one".
        let collapse_layer_to = match &self.drag {
            TimelineDrag::MoveBar {
                pressed,
                collapse_on_click: true,
                changed: false,
                ..
            }
            | TimelineDrag::TrimIn {
                pressed,
                collapse_on_click: true,
                changed: false,
                ..
            }
            | TimelineDrag::TrimOut {
                pressed,
                collapse_on_click: true,
                changed: false,
                ..
            } => Some(*pressed),
            _ => None,
        };
        let changed = match &self.drag {
            TimelineDrag::MoveBar { changed, .. }
            | TimelineDrag::TrimIn { changed, .. }
            | TimelineDrag::TrimOut { changed, .. }
            | TimelineDrag::Reorder { changed, .. }
            | TimelineDrag::MoveKeyframe { changed, .. }
            | TimelineDrag::GraphKeyframes { changed, .. }
            | TimelineDrag::GraphTangent { changed, .. } => *changed,
            // The loop range is UI state, not a document edit: nothing to
            // commit and nothing to roll back.
            TimelineDrag::None
            | TimelineDrag::Scrub
            | TimelineDrag::LoopRange { .. }
            | TimelineDrag::RubberBand { .. }
            | TimelineDrag::GraphRubberBand { .. } => false,
        };
        let structural = matches!(self.drag, TimelineDrag::Reorder { .. });
        self.drag = TimelineDrag::None;
        cx.notify();
        if let Some(pressed) = collapse_to {
            self.selected_keyframes = HashSet::from([pressed]);
        }
        if let Some(pressed) = collapse_layer_to
            && layer_selection(cx).layers() != [pressed]
        {
            set_layer_selection(vec![pressed], cx);
            self.publish_selected_layer_target(cx);
        }
        if !changed {
            if let Some(project) = self.project.clone() {
                project.update(cx, |project, cx| {
                    project.clear_uncommitted_preview_if_unchanged(cx);
                });
            }
            return;
        }
        // The gesture's live edits become one Document undo step, unless the
        // live document matches the committed baseline (e.g. a clamped trim or
        // tangent drag with unchanged coupling — `LOW-APP-29` / `SWEEP-5-12`).
        if let Some(project) = self.project.clone() {
            project.update(cx, |project, cx| {
                let doc = project.document(cx).clone();
                let hint = if structural {
                    InvalidationHint::Structural
                } else {
                    InvalidationHint::None
                };
                project.commit_document_if_changed(doc, hint, cx);
            });
        }
        self.publish_selected_layer_target(cx);
    }

    // ----- keyframe editing ----------------------------------------------------

    /// The layer-local frame of the keyframe diamond nearest to a
    /// content-space x on a channel row, within [`KEYFRAME_HIT_PX`].
    pub(super) fn keyframe_at_content_x(
        &self,
        lid: LayerId,
        row: &PropertyRowId,
        component: usize,
        content_x: f64,
    ) -> Option<u64> {
        Self::keyframe_at_content_x_in(&self.state, lid, row, component, content_x)
    }

    pub(super) fn keyframe_at_content_x_in(
        state: &TimelinePanel,
        lid: LayerId,
        row: &PropertyRowId,
        component: usize,
        content_x: f64,
    ) -> Option<u64> {
        let layer = state.layer(lid)?;
        let ppf = state.pixels_per_frame();
        let scroll = state.scroll_offset();
        keyframes::row_key_frames(layer, row, component)
            .into_iter()
            .map(|frame| {
                let x = (keyframes::comp_frame_for_key(layer, frame) as f64 - scroll) * ppf;
                (frame, (x - content_x).abs())
            })
            .filter(|(_, distance)| *distance <= KEYFRAME_HIT_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(frame, _)| frame)
    }

    /// Keyframes whose diamond centers lie inside an area-local rectangle.
    pub(super) fn keyframes_in_rect(
        &self,
        start: (f32, f32),
        end: (f32, f32),
    ) -> HashSet<KeyframeRef> {
        let min_x = start.0.min(end.0) as f64;
        let max_x = start.0.max(end.0) as f64;
        let min_y = start.1.min(end.1);
        let max_y = start.1.max(end.1);
        let ppf = self.state.pixels_per_frame();
        let scroll = self.state.scroll_offset();
        let mut hits = HashSet::new();

        for (hit, range) in iter_timeline_rows(&self.state) {
            let RowHit::Channel(layer_id, row_id, component) = hit else {
                continue;
            };
            let center_y = (range.start + range.end) * 0.5;
            if center_y < min_y || center_y > max_y {
                continue;
            }
            let Some(layer) = self.state.layer(layer_id) else {
                continue;
            };
            for frame in keyframes::row_key_frames(layer, &row_id, component) {
                let comp_frame = keyframes::comp_frame_for_key(layer, frame);
                // Keyframes at negative composition frames are culled by the
                // painter and invisible to the user, so the rubber band must
                // not select them (`LOW-APP-04`).
                if comp_frame < 0 {
                    continue;
                }
                let center_x = (comp_frame as f64 - scroll) * ppf;
                if center_x >= min_x && center_x <= max_x {
                    hits.insert(KeyframeRef {
                        layer: layer_id,
                        row: row_id.clone(),
                        component,
                        frame,
                    });
                }
            }
        }
        hits
    }

    /// Mouse down on a channel sub-row: click an existing diamond to select
    /// it and start a [`TimelineDrag::MoveKeyframe`], double-click empty
    /// space to add a keyframe, plain-click empty space to clear selection.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn channel_row_mouse_down(
        &mut self,
        lid: LayerId,
        row: PropertyRowId,
        component: usize,
        content_x: f64,
        click_count: usize,
        grab_x: f32,
        grab_y: f32,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let hit_frame = self.keyframe_at_content_x(lid, &row, component, content_x);
        if click_count == 2 {
            // Double-click on an existing diamond only selects (done by the
            // first click); on empty space it adds a keyframe.
            if hit_frame.is_none() {
                let comp_frame = self.state.x_to_frame(content_x);
                self.add_keyframe_at(lid, row, component, comp_frame, cx);
            }
            return;
        }
        match hit_frame {
            Some(frame) => {
                let hit = KeyframeRef {
                    layer: lid,
                    row: row.clone(),
                    component,
                    frame,
                };
                let composition = self.state.composition().cloned();
                self.selected_keyframes.retain(|keyframe| {
                    composition
                        .as_ref()
                        .and_then(|comp| comp.get_layer(keyframe.layer))
                        .is_some_and(|layer| {
                            keyframes::has_keyframe_at(
                                layer,
                                &keyframe.row,
                                keyframe.component,
                                keyframe.frame,
                            )
                        })
                });
                let was_selected = self.selected_keyframes.contains(&hit);
                if shift {
                    if !self.selected_keyframes.insert(hit.clone()) {
                        self.selected_keyframes.remove(&hit);
                    }
                } else if !was_selected {
                    self.selected_keyframes.clear();
                    self.selected_keyframes.insert(hit.clone());
                }
                let layer = self.state.layer(lid);
                let locked = layer.is_none_or(|l| l.locked);
                if !locked && self.selected_keyframes.contains(&hit) {
                    let baselines = self.move_keyframe_baselines();
                    let origin_selection = self.selected_keyframes.clone();
                    self.drag = TimelineDrag::MoveKeyframe {
                        baselines,
                        origin_selection,
                        pressed: hit,
                        collapse_on_click: !shift,
                        current_delta: 0,
                        grab_x,
                        changed: false,
                    };
                } else {
                    self.drag = TimelineDrag::None;
                }
            }
            None => {
                let initial_selection = self.selected_keyframes.clone();
                if !shift {
                    self.selected_keyframes.clear();
                }
                let (origin_x, origin_y) = self.area_origin.get();
                let start = (grab_x - origin_x, grab_y - origin_y);
                self.drag = TimelineDrag::RubberBand {
                    start,
                    current: start,
                    initial_selection,
                    additive: shift,
                    moved: false,
                };
            }
        }
        cx.notify();
    }

    /// Insert a keyframe at a comp frame on a channel row and commit it as
    /// one Document undo step. The inserted key holds the channel's current
    /// value. No-op for locked layers or rows that do not resolve.
    pub fn add_keyframe_at(
        &mut self,
        lid: LayerId,
        row: PropertyRowId,
        component: usize,
        comp_frame: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        project.update(cx, |project, cx| {
            let locked = project
                .document(cx)
                .get_composition(comp_id)
                .and_then(|c| c.get_layer(lid))
                .is_none_or(|l| l.locked);
            if locked {
                return;
            }
            let mut inserted = false;
            let Some(doc) = update_layer(project.document(cx), comp_id, lid, |l| {
                let local = keyframes::layer_local_frame(l, comp_frame);
                inserted = keyframes::insert_keyframe(l, &row, component, local);
            }) else {
                return;
            };
            // Only a real insertion earns an undo step (a non-key-editable
            // channel rejects the edit).
            if inserted {
                let hint = invalidation::property_row_hint(&row, comp_id, lid);
                project.commit_document(doc, hint, cx);
            }
        });
        cx.notify();
    }

    // ----- keyframe navigator ---------------------------------------------------

    /// Deduplicated, sorted comp frames of every keyframe across the row's
    /// channels (the navigator treats the property row as one lane). Comp
    /// frames are signed: a negative `start_frame` can push keys before 0.
    pub(super) fn row_keyframe_comp_frames(&self, lid: LayerId, row: &PropertyRowId) -> Vec<i64> {
        let Some(layer) = self.state.layer(lid) else {
            return Vec::new();
        };
        let mut frames: Vec<i64> = (0..keyframes::row_component_count(layer, row))
            .flat_map(|component| keyframes::row_key_frames(layer, row, component))
            .map(|frame| keyframes::comp_frame_for_key(layer, frame))
            .collect();
        frames.sort_unstable();
        frames.dedup();
        frames
    }

    /// Navigator ◀: jump to the nearest keyframe strictly before the
    /// playhead. Keys pushed before comp frame 0 are unreachable. No-op
    /// when none exists.
    pub(super) fn jump_to_prev_keyframe(
        &mut self,
        lid: LayerId,
        row: &PropertyRowId,
        cx: &mut Context<Self>,
    ) {
        let playhead = self.state.playhead() as i64;
        let frame = self
            .row_keyframe_comp_frames(lid, row)
            .into_iter()
            .take_while(|frame| *frame < playhead)
            .filter(|frame| *frame >= 0)
            .last();
        if let Some(frame) = frame {
            self.scrub_playhead(frame as u64, cx);
        }
    }

    /// Navigator ▶: jump to the nearest keyframe strictly after the
    /// playhead. No-op when none exists.
    pub(super) fn jump_to_next_keyframe(
        &mut self,
        lid: LayerId,
        row: &PropertyRowId,
        cx: &mut Context<Self>,
    ) {
        let playhead = self.state.playhead() as i64;
        let frame = self
            .row_keyframe_comp_frames(lid, row)
            .into_iter()
            .find(|frame| *frame > playhead);
        if let Some(frame) = frame {
            self.scrub_playhead(frame as u64, cx);
        }
    }

    /// Whether every channel of the row holds a key at the playhead — the
    /// navigator diamond's fill state (same all-channels rule as the
    /// Properties panel's ◆ toggle).
    pub(super) fn row_keyed_at_playhead(&self, lid: LayerId, row: &PropertyRowId) -> bool {
        let Some(layer) = self.state.layer(lid) else {
            return false;
        };
        let components = keyframes::row_component_count(layer, row);
        if components == 0 {
            return false;
        }
        let local = keyframes::layer_local_frame(layer, self.state.playhead());
        (0..components).all(|component| keyframes::has_keyframe_at(layer, row, component, local))
    }

    /// Navigator ◆: toggle keys at the playhead across the row's channels
    /// as one Document undo step. Fully keyed rows lose their keys at the
    /// frame; otherwise the missing keys are inserted. Locked layers are
    /// protected (checked against the document).
    pub(super) fn toggle_row_keyframe(
        &mut self,
        lid: LayerId,
        row: &PropertyRowId,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(comp_id) = self.state.comp_id() else {
            return;
        };
        let comp_frame = self.state.playhead();
        project.update(cx, |project, cx| {
            let Some(layer) = project
                .document(cx)
                .get_composition(comp_id)
                .and_then(|c| c.get_layer(lid))
            else {
                return;
            };
            if layer.locked {
                return;
            }
            let components = keyframes::row_component_count(layer, row);
            if components == 0 {
                return;
            }
            let local = keyframes::layer_local_frame(layer, comp_frame);
            let fully_keyed = (0..components)
                .all(|component| keyframes::has_keyframe_at(layer, row, component, local));
            let mut changed = false;
            let Some(doc) = update_layer(project.document(cx), comp_id, lid, |l| {
                for component in 0..components {
                    if fully_keyed {
                        changed |= keyframes::remove_keyframe(l, row, component, local);
                    } else if !keyframes::has_keyframe_at(l, row, component, local) {
                        changed |= keyframes::insert_keyframe(l, row, component, local);
                    }
                }
            }) else {
                return;
            };
            if changed {
                let hint = invalidation::property_row_hint(row, comp_id, lid);
                project.commit_document(doc, hint, cx);
            }
        });
        cx.notify();
    }

    // ----- inline value scrub ---------------------------------------------------

    /// The scrub widget of one channel row, created the first time the row is
    /// drawn and reused from then on. `value` is the stored channel value;
    /// the widget shows and emits display units ([`ChannelScrubStyle`]).
    ///
    /// **Looked up before it is created.** Replacing a live binding would drop
    /// the subscription its pending `Commit` travels on, which is `HIGH-28`
    /// through a second door — and the Timeline rebuilds its header tree on
    /// every document change, including the ones the drag itself makes.
    pub(super) fn channel_scrub(
        &mut self,
        comp_id: CompId,
        channel: &TimelineChannelRef,
        value: f32,
        cx: &mut Context<Self>,
    ) -> Entity<ScrubInputState> {
        let style = channel_scrub_style(&channel.row);
        let display = value * style.factor;
        if let Some(scrub) = self.scrubs.get(&(comp_id, channel.clone())) {
            let state = scrub.state.clone();
            state.update(cx, |state, cx| {
                // A drag owns its value until it ends: refreshing from the
                // document mid-gesture would fight the pointer.
                if !state.is_dragging() && (state.value() - display).abs() > f32::EPSILON {
                    state.set_value(display);
                    cx.notify();
                }
            });
            return state;
        }

        let state = cx.new(|_| {
            ScrubInputState::new(display)
                .hard_range(style.hard)
                .ui_range(style.ui)
        });
        // The write address is captured here rather than read from the panel
        // when the event arrives: a composition switch mid-drag must not land
        // the gesture's `Commit` on a same-numbered layer of the composition
        // being switched to (the regression `HIGH-28`'s fix uncovered). The
        // composition is part of the key for the same reason — `LayerId`s
        // recur across compositions, so a binding of the composition being
        // left must never be reused by the one being entered.
        let target = channel.clone();
        let sub = cx.subscribe(&state, move |this, state, event: &ScrubEvent, cx| {
            let key = (comp_id, target.clone());
            let (value, commit) = match event {
                ScrubEvent::Change(value) => (*value, false),
                ScrubEvent::Commit(value) => (*value, true),
                ScrubEvent::EditStarted => {
                    let frame = this.channel_local_frame(comp_id, &target, cx);
                    this.edit_scrub = frame.map(|frame| (key, frame));
                    return;
                }
            };
            let typed_at = if commit && state.read(cx).last_commit_was_edit() {
                this.edit_scrub
                    .take()
                    .filter(|(open, _)| *open == key)
                    .map(|(_, frame)| frame)
            } else {
                None
            };
            this.write_channel_value(comp_id, &target, value, commit, typed_at, cx);
        });
        self.scrubs.insert(
            (comp_id, channel.clone()),
            ChannelScrub {
                state: state.clone(),
                sub,
            },
        );
        state
    }

    /// Bring the inline scrub widgets in line with the tree: one per visible,
    /// value-editable channel row, holding the value under the playhead.
    ///
    /// Called from the paths that change what the tree shows — document sync
    /// (edits, undo, composition switch), playhead moves, expansion toggles
    /// and reveal filters — never from `render`, which creates no entities and
    /// no subscriptions and only reads what this leaves behind. Row
    /// enumeration goes through `TimelinePanel::visible_property_rows` like
    /// every other derivation (`MED-APP-13`); no y layout is derived here.
    pub(super) fn sync_channel_scrubs(&mut self, cx: &mut Context<Self>) {
        // A gesture that ended where it started emits no `Commit` (there is no
        // net change to record), so the captured frame has no other clear
        // site: drop it once the widget it belongs to has stopped dragging, or
        // the next gesture on that row would inherit a frame the user has
        // since scrubbed away from. This runs **before** the prune below,
        // whose widgets are still dragging when it ends them — their captured
        // frame has to survive until the `Commit` it queues is delivered.
        if let Some((key, _)) = &self.active_scrub
            && !self
                .scrubs
                .get(key)
                .is_some_and(|scrub| scrub.state.read(cx).is_dragging())
        {
            self.active_scrub = None;
        }

        let playhead = self.state.playhead();
        let comp_id = self.state.comp_id();
        let mut wanted: Vec<(TimelineChannelRef, f32)> = Vec::new();
        for layer in self.state.layers() {
            if !self.state.is_layer_expanded(layer.id) {
                continue;
            }
            let local = keyframes::layer_local_frame(layer, playhead);
            for row in self.state.visible_property_rows(layer) {
                if !self.state.is_property_expanded(layer.id, &row.id) {
                    continue;
                }
                for component in 0..row_channel_count(&row) {
                    // A channel with no editable value (an expression, a blend,
                    // a node-output binding) gets no widget: the write path
                    // refuses it, so a control there would do nothing.
                    let Some(value) = keyframes::channel_value_at(layer, &row.id, component, local)
                    else {
                        continue;
                    };
                    wanted.push((
                        TimelineChannelRef {
                            layer: layer.id,
                            row: row.id.clone(),
                            component,
                        },
                        value,
                    ));
                }
            }
        }

        // No active composition (`comp_id` is `None`) leaves `wanted` empty,
        // so every idle binding goes.
        let visible: HashSet<(CompId, TimelineChannelRef)> = comp_id
            .iter()
            .flat_map(|comp_id| {
                wanted
                    .iter()
                    .map(|(channel, _)| (*comp_id, channel.clone()))
            })
            .collect();
        if let Some(comp_id) = comp_id {
            for (channel, value) in wanted {
                self.channel_scrub(comp_id, &channel, value, cx);
            }
        }
        self.prune_channel_scrubs(&visible, cx);
    }

    /// End the in-flight value scrubs the caller selects, and settle
    /// everything the gesture leaves behind.
    ///
    /// **This is where a scrub gesture's lifetime ends**, other than the
    /// pointer release that reaches the widget's own element. Three shapes
    /// arrive here — the row left the tree, this panel is about to commit
    /// something else, this panel is going away — and none of them may lean on
    /// the widget's `Commit` reaching the panel:
    ///
    /// - a gesture whose value never changed emits **nothing at all**
    ///   (`ScrubInputState::end_drag`), so cleanup that rides on the event
    ///   would never run for it;
    /// - the binding carrying the subscription is dropped right here, and
    ///   GPUI delivers an emitted event only after this returns, so an event
    ///   emitted now reaches nobody by construction. That is deliberate: a
    ///   `Commit` arriving *after* the caller's own commit would land in the
    ///   wrong undo step.
    ///
    /// So the commit-or-nothing decision is made here instead. A gesture that
    /// moved the value commits the live document — `commit` differs from
    /// `apply` only in recording the step, so the snapshot is the one the
    /// routed `Commit` would have produced. A gesture that did not move it has
    /// nothing to record: its own `Change` events already put the value back
    /// where the last commit left it.
    ///
    /// Takes `&mut App` rather than `&mut Context<Self>` so the release
    /// listener, which has no panel context left, runs the same code.
    pub(super) fn end_channel_scrubs(
        &mut self,
        mut ends: impl FnMut(&(CompId, TimelineChannelRef)) -> bool,
        cx: &mut App,
    ) {
        let mut ended = false;
        let mut moved = false;
        self.scrubs.retain(|key, scrub| {
            if !ends(key) {
                return true;
            }
            match scrub.state.update(cx, |state, cx| state.end_drag(cx)) {
                // A drag was in flight: it ends, and its binding goes with it.
                Some(scrubbed) => {
                    ended = true;
                    moved |= scrubbed;
                    false
                }
                // Idle: not this function's business, the caller prunes.
                None => true,
            }
        });
        if !ended {
            return;
        }
        // The captured frame belongs to the gesture, and the gesture is over.
        self.active_scrub = None;
        if !moved {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        project.update(cx, |project, cx| {
            // The document already holds the gesture's values; only the undo
            // step is new, so nothing needs re-evaluating.
            let live = project.document(cx).clone();
            project.commit_document(live, InvalidationHint::None, cx);
        });
    }

    /// Drop the scrub widgets of channel rows the header tree no longer shows.
    ///
    /// A row that left the tree takes its gesture with it: the widget has no
    /// element left to move or release on, so the pointer could never end the
    /// drag and the binding would sit dragging forever — invisible to this
    /// prune and to everything else. Ending it first is what keeps the pending
    /// commit from dying with its carrier (`HIGH-28`).
    pub(super) fn prune_channel_scrubs(
        &mut self,
        visible: &HashSet<(CompId, TimelineChannelRef)>,
        cx: &mut Context<Self>,
    ) {
        self.end_channel_scrubs(|key| !visible.contains(key), cx);
        self.scrubs.retain(|key, _| visible.contains(key));
    }

    /// Write one scrubbed channel value into the document at the playhead's
    /// layer-local frame (REQ-LAYER-006).
    ///
    /// `display` is in the row's display units; the stored value is derived
    /// here, so the conversion sits on this one write path. Live `Change`
    /// events apply without undo and the gesture-ending `Commit` records one
    /// step — the scrub contract of `widgets/scrub_input.rs`. A keyed channel
    /// gets its key at that frame updated and a constant one its constant
    /// replaced: [`keyframes::set_channel_value`] decides, the same function
    /// the Properties panel writes through.
    ///
    /// **One gesture writes one frame.** The layer-local frame is captured on
    /// the gesture's first event ([`Self::active_scrub`]) — the playhead moves
    /// under a drag during playback, and a gesture that followed it would
    /// strew keys across frames instead of editing the one the user grabbed.
    ///
    /// **The lock is checked when the gesture starts.** A layer locked
    /// mid-gesture keeps the gesture already accepted: its values are in the
    /// live document, so refusing the rest would strand them there with no
    /// undo step of their own.
    /// The layer-local frame under the playhead for `channel`'s layer.
    pub(super) fn channel_local_frame(
        &self,
        comp_id: CompId,
        channel: &TimelineChannelRef,
        cx: &App,
    ) -> Option<u64> {
        let project = self.project.as_ref()?;
        let document = project.read(cx).document(cx);
        let layer = document
            .get_composition(comp_id)?
            .get_layer(channel.layer)?;
        Some(keyframes::layer_local_frame(layer, self.state.playhead()))
    }

    pub(super) fn write_channel_value(
        &mut self,
        comp_id: CompId,
        channel: &TimelineChannelRef,
        display: f32,
        commit: bool,
        typed_at: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let key = (comp_id, channel.clone());
        let started = self
            .active_scrub
            .as_ref()
            .filter(|(active, _)| *active == key)
            .map(|(_, frame)| *frame);
        let playhead = self.state.playhead();
        let Some((locked, frame_now)) = project
            .read(cx)
            .document(cx)
            .get_composition(comp_id)
            .and_then(|comp| comp.get_layer(channel.layer))
            .map(|layer| (layer.locked, keyframes::layer_local_frame(layer, playhead)))
        else {
            return;
        };
        if locked && started.is_none() {
            return;
        }
        let local = started.or(typed_at).unwrap_or(frame_now);
        self.active_scrub = (!commit).then_some((key, local));

        let stored = display / channel_scrub_style(&channel.row).factor;
        let hint = invalidation::property_row_hint(&channel.row, comp_id, channel.layer);
        let channel = channel.clone();
        project.update(cx, |project, cx| {
            let mut applied = false;
            let Some(doc) = update_layer(project.document(cx), comp_id, channel.layer, |layer| {
                applied = keyframes::set_channel_value(
                    layer,
                    &channel.row,
                    channel.component,
                    local,
                    stored,
                );
            }) else {
                return;
            };
            if !applied {
                return;
            }
            if commit {
                project.commit_document(doc, hint, cx);
            } else {
                project.apply_document(doc, hint, cx);
            }
        });
        cx.notify();
    }

    /// Place the dragged MediaBin assets on the active composition, starting
    /// at the frame under `pointer` (unit 10).
    ///
    /// Only the horizontal position is read: the drop frame is what the
    /// pointer names, while the stack position is the top of the stack like
    /// every other layer-creating path. A drop left of the lane area (over
    /// the layer headers) lands on the first visible frame rather than
    /// nowhere.
    ///
    /// The whole drop is one `commit_document`, so dropping a multi-selection
    /// is one undo step.
    pub(super) fn drop_media_assets(
        &mut self,
        drag: &DraggedAsset,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let assets = dropped_asset_ids(drag, cx);
        if assets.is_empty() {
            return;
        }
        let pointer_x: f32 = pointer.x.into();
        let lane_x = (pointer_x - self.area_origin.get().0).max(0.0);
        let frame = self.state.x_to_frame(lane_x as f64) as i64;
        add_assets_as_layers(&assets, frame, cx);
        cx.notify();
    }
}
