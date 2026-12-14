// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pointer, drag, shape-drawing, pen-tool, and guide interactions plus
//! geometry/hit-testing helpers for [`super::ViewerPanel`].

use gpui::*;
use ravel_core::composition::transform::{Affine, world_matrix};
use ravel_core::composition::{Document, Guide, GuideAxis};
use ravel_core::edit::ParamInput;
use ravel_core::edit::param::{edited_param_value, edited_vector_param};
use ravel_core::eval::EvalContext;
use ravel_core::graph::{Graph, Node, Parameter, ParameterValue, PathPoint};
use ravel_core::id::{CompId, InputPortIndex, LayerId, NodeId};
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::{FrameRate, Vec2};
use ravel_ui::document::NetworkPath;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::ViewerPanel;
use super::overlay::{
    self, DragModifiers, OverlayContext, OverlayEdit, OverlayHandle, OverlayHandleId,
    OverlayRegistry, ShellHandle,
};
use super::snap::{SnapGuides, SnapLines};
use super::state::{
    BoxSelectGesture, BoxSelectTarget, CompRect, CreatedShape, DragGeometry, GuideDrag, MoveDrag,
    MoveOrigin, MoveTarget, OverlayHandleDrag, PanDrag, PathHandleKind, PathOverlay, PenSession,
    ShapeDrag, ShapeDrawKind, SnapTarget, ViewerPointerHint, ZOOM_CLICK_TRAVEL, ZoomDrag,
    active_tool, guide_hint, tool_pointer_hint, zoom_factor,
};
use super::{geometry, guides, snap, viewport};
use crate::panels::{
    CanvasSelection, PlaybackPosition, SelectionState, canvas_selection, layer_selection,
    publish_layer_properties_target, set_canvas_selection_and_publish, set_layer_selection,
};
use crate::project_state::ProjectState;

impl ViewerPanel {
    /// What the left button means, decided in one place from the active tool.
    ///
    /// Hand and Zoom own the pointer outright, so a press under them reaches
    /// neither an overlay handle nor a guide, a selection, a shape drag or the
    /// pen. The `match` is exhaustive on purpose: another tool cannot be
    /// added without answering here.
    ///
    /// The Pen's point insertion / removal comes before the overlay handles:
    /// under that tool a press on an existing anchor *removes* it, so the
    /// handle drag the same anchor offers must not answer first.
    pub(super) fn left_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        match active_tool(cx) {
            ravel_ui::ToolKind::Hand => self.pan_mouse_down(event, cx),
            ravel_ui::ToolKind::Zoom => self.zoom_mouse_down(event, cx),
            ravel_ui::ToolKind::Select
            | ravel_ui::ToolKind::Pen
            | ravel_ui::ToolKind::Rect
            | ravel_ui::ToolKind::Ellipse
            | ravel_ui::ToolKind::Polygon
            | ravel_ui::ToolKind::Star => {
                if !self.path_point_edit_mouse_down(event, cx)
                    && !self.overlay_handle_mouse_down(event, cx)
                    && !self.guide_mouse_down(event, cx)
                {
                    self.select_mouse_down(event, cx);
                    self.shape_mouse_down(event, cx);
                    self.pen_mouse_down(event, cx);
                }
            }
        }
    }

    /// Follow the pointer with whichever left-button gesture is live.
    ///
    /// The navigation drags come first: `pan_drag` and `zoom_drag` are only
    /// ever set by the middle button or by Hand / Zoom, so while one of them
    /// owns the pointer nothing else may start.
    pub(super) fn left_dragged(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.pan_dragged(event.position, cx) || self.zoom_dragged(event.position, cx) {
            return;
        }
        if self.guide_drag.is_some() {
            self.guide_dragged(event.position, drag_modifiers(&event.modifiers), cx);
        } else if self.handle_drag.is_some() {
            self.handle_dragged(event.position, drag_modifiers(&event.modifiers), cx);
        } else if self
            .pen_session
            .as_ref()
            .is_some_and(|session| session.active_point.is_some())
        {
            self.pen_dragged(event.position, cx);
        } else if self.shape_drag.is_some() {
            self.shape_dragged(event, cx);
        } else if self.box_select.is_some() {
            self.box_select_dragged(event.position, cx);
        } else {
            self.move_dragged(event.position, drag_modifiers(&event.modifiers), cx);
        }
    }

    /// Begin a pan. The Hand tool's left press and the middle button — which
    /// pans under any tool — are the same gesture, so the temporary hand
    /// (`h` held), the toolbar hand and the middle button share this entry
    /// point and the one [`PanDrag`] state.
    pub(super) fn pan_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.pen_point_ended(cx);
        let Some(resolution) = self.composition_resolution else {
            return;
        };
        let pointer_start = self.local_position(event.position);
        let offset_start = self
            .viewport
            .begin_pan(self.viewport_size.get(), resolution);
        self.pan_drag = Some(PanDrag {
            pointer_start,
            offset_start,
        });
        cx.notify();
    }

    /// Follow the pointer while panning. Reports whether the pan owns the
    /// drag, so the left button's gesture chain stops before the move tool.
    pub(super) fn pan_dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pan_drag else {
            return false;
        };
        let pointer = self.local_position(position);
        self.viewport.set_offset((
            drag.offset_start.0 + pointer.0 - drag.pointer_start.0,
            drag.offset_start.1 + pointer.1 - drag.pointer_start.1,
        ));
        cx.notify();
        true
    }

    pub(super) fn pan_ended(&mut self, cx: &mut Context<Self>) {
        if self.pan_drag.take().is_some() {
            cx.notify();
        }
    }

    /// Zoom tool press: record it. Nothing zooms yet — the release decides
    /// whether this was a click or a rectangle.
    pub(super) fn zoom_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.pen_point_ended(cx);
        let start = self.local_position(event.position);
        self.zoom_drag = Some(ZoomDrag {
            start,
            current: start,
            zoom_out: event.modifiers.alt,
        });
        cx.notify();
    }

    /// Size the zoom rectangle. Reports whether the zoom owns the drag.
    pub(super) fn zoom_dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let current = self.local_position(position);
        let Some(drag) = self.zoom_drag.as_mut() else {
            return false;
        };
        drag.current = current;
        cx.notify();
        true
    }

    /// The release decides which zoom the press was: the dragged rectangle if
    /// there is one, otherwise a click at the press point — `Alt` held on the
    /// press zooms out. Both go through the viewport's anchored zoom on the
    /// wheel's own multiplier ladder ([`zoom_factor`]).
    pub(super) fn zoom_ended(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.zoom_drag.take() else {
            return;
        };
        cx.notify();
        let Some(resolution) = self.composition_resolution else {
            return;
        };
        let panel = self.viewport_size.get();
        if let Some(rect) = drag.rect() {
            self.viewport.zoom_to_rect(rect, panel, resolution);
            self.schedule_field_sample(cx);
            return;
        }
        let travel = if drag.zoom_out {
            ZOOM_CLICK_TRAVEL
        } else {
            -ZOOM_CLICK_TRAVEL
        };
        let requested = self.viewport.zoom(panel, resolution) * zoom_factor(travel);
        self.viewport
            .zoom_toward(requested, drag.start, panel, resolution);
        self.schedule_field_sample(cx);
    }

    pub(super) fn select_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if active_tool(cx) != ravel_ui::ToolKind::Select {
            return;
        }
        let Some(pointer) = self.comp_position(event.position) else {
            return;
        };
        // Several selected layers: no network is open, so there is nothing to
        // pick inside one — the gesture moves the selected layers instead.
        if layer_selection(cx).layers().len() >= 2 {
            self.layer_move_mouse_down(pointer, cx);
            // The press landed outside every selected layer, so there is
            // nothing to move: the drag sweeps a rectangle over the
            // composition's layers instead.
            if self.move_drag.is_none() {
                self.begin_layer_box_select(pointer, event.modifiers.shift, cx);
            }
            return;
        }
        let Some(selection) = cx
            .try_global::<SelectionState>()
            .map(|state| state.canvas().clone())
        else {
            return;
        };
        let Some(network) = selection.path.clone() else {
            // No network is open, so the layers are what a rectangle picks.
            self.begin_layer_box_select(pointer, event.modifiers.shift, cx);
            return;
        };
        let Some(position) = cx.try_global::<PlaybackPosition>().copied() else {
            return;
        };
        let Some(resolution) = self.composition_resolution else {
            return;
        };
        let Some(project) = self.project(cx) else {
            return;
        };
        let document = project.read(cx).document(cx).clone();
        let Some(comp) = document.get_composition(network.comp) else {
            return;
        };
        let Some(layer) = comp.get_layer(network.layer) else {
            return;
        };
        let eval = EvalContext::new(position.frame, position.fps, resolution);
        let shell = world_matrix(comp, layer, &eval);
        // Network parameters live in layer-local time (REQ-LAYER-006): the
        // drag origins below must sample the same frame the keyframe writes
        // target.
        let local_frame = ravel_ui::keyframes::layer_local_frame(layer, position.frame);
        let overlay_ctx = self.overlay_context(cx);
        let hit = hit_test_shape_nodes(&overlay_ctx, &network, pointer);
        let nodes = selection_after_click(&selection.nodes, hit, event.modifiers.shift);
        // Publish both the durable selection and its Properties projection,
        // including a plain click on an already-selected node. This mirrors
        // the Node Editor and restores node Properties if another panel had
        // temporarily published a different target.
        Self::publish_selection(network.clone(), nodes.clone(), cx);

        if hit.is_none() {
            // Empty space inside the open network: sweep a rectangle over its
            // nodes. `selection.nodes` is the set as it stood *before* the
            // publish above, which is what a Shift sweep has to keep — the
            // click it published for a press on nothing is an empty selection.
            self.begin_box_select(
                pointer,
                BoxSelectTarget::Nodes {
                    network,
                    initial: selection.nodes.clone(),
                },
                event.modifiers.shift,
                cx,
            );
            return;
        }
        if event.modifiers.shift || !shell.is_identity() {
            return;
        }
        let Some(graph) = ravel_ui::document::resolve_network(&document, &network) else {
            return;
        };
        let registry = project.read(cx).shared_registry(cx);
        let origins: Vec<_> = nodes
            .iter()
            .filter_map(|id| {
                let node = graph.node(*id)?;
                let bounds = geometry::evaluated_bounds(&overlay_ctx, &network, *id)?;
                Some(move_origin(
                    &registry,
                    node,
                    *id,
                    bounds,
                    local_frame,
                    &eval,
                ))
            })
            .collect();
        if !origins.is_empty() {
            // The nodes being dragged are what moves, so their union is the
            // rectangle snapping aligns — and the layer holding them is left
            // out of the candidates, since its bbox travels with them.
            let snap = SnapTarget {
                lines: SnapLines::collect(&overlay_ctx, Some(network.comp), &[network.layer], None),
                rect: origins
                    .iter()
                    .filter_map(|origin| node_comp_rect(&overlay_ctx, &network, origin.node))
                    .reduce(union_rect),
            };
            // A gesture that has not moved yet has corrected nothing:
            // the previous one's guide must not survive into this frame.
            self.snap_guides = SnapGuides::default();
            let auto_save_guard = Some(Arc::new(project.read(cx).suspend_auto_save(cx)));
            self.move_drag = Some(MoveDrag {
                pointer_start: pointer,
                targets: vec![MoveTarget {
                    network,
                    origins,
                    local_frame,
                }],
                original_document: document,
                snap,
                changed: false,
                _auto_save_guard: auto_save_guard,
            });
        }
    }

    /// Mouse-down with several layers selected: start moving all of them when
    /// the pointer is inside one of their bboxes (REQ-UI-013).
    ///
    /// Only layers whose compositing chain transform is identity take part — the
    /// drag writes comp-space deltas into layer-local `center`
    /// parameters (the REQ-UI-011 reconstruction), which is only the same thing
    /// under an identity shell. A transformed layer keeps its bbox but does not
    /// move, exactly as a transformed layer refuses a node move today.
    pub(super) fn layer_move_mouse_down(&mut self, pointer: (f32, f32), cx: &mut Context<Self>) {
        let selection = layer_selection(cx);
        let Some(comp_id) = selection.comp() else {
            return;
        };
        let Some(position) = cx.try_global::<PlaybackPosition>().copied() else {
            return;
        };
        let Some(resolution) = self.composition_resolution else {
            return;
        };
        let Some(project) = self.project(cx) else {
            return;
        };
        let document = project.read(cx).document(cx).clone();
        let registry = project.read(cx).shared_registry(cx);
        let Some(comp) = document.get_composition(comp_id) else {
            return;
        };
        let eval = EvalContext::new(position.frame, position.fps, resolution);
        let overlay_ctx = self.overlay_context(cx);

        let mut hit = false;
        let mut targets = Vec::new();
        let mut moved_rect: Option<CompRect> = None;
        for layer_id in selection.layers() {
            let Some(layer) = comp.get_layer(*layer_id) else {
                continue;
            };
            let Some(rect) = layer_comp_rect(&overlay_ctx, &document, comp_id, *layer_id) else {
                continue;
            };
            let shell = world_matrix(comp, layer, &eval);
            if !shell.is_identity() {
                // A transformed layer is not movable, so pressing inside its
                // bbox must not drag the rest of the selection either: the
                // press has to land on something this gesture can actually move.
                continue;
            }
            let network = NetworkPath::layer(comp_id, *layer_id);
            let local_frame = ravel_ui::keyframes::layer_local_frame(layer, position.frame);
            let origins: Vec<MoveOrigin> = layer_geometry_nodes(&overlay_ctx, &network)
                .into_iter()
                .filter_map(|id| {
                    let node = layer.network.node(id)?;
                    let bounds = geometry::evaluated_bounds(&overlay_ctx, &network, id)?;
                    Some(move_origin(&registry, node, id, bounds, local_frame, &eval))
                })
                .collect();
            if origins.is_empty() {
                continue;
            }
            hit |= rect_contains(&rect, pointer);
            moved_rect = Some(match moved_rect {
                Some(union) => union_rect(union, rect),
                None => rect,
            });
            targets.push(MoveTarget {
                network,
                origins,
                local_frame,
            });
        }
        // A click outside every selected layer is not a move: it leaves the
        // selection alone (the panels that own it decide deselection).
        if !hit || targets.is_empty() {
            return;
        }
        // Every layer taking part is excluded from the candidates, so the
        // gesture aligns against the layers it is *not* moving.
        let moving: Vec<LayerId> = targets.iter().map(|target| target.network.layer).collect();
        // A gesture that has not moved yet has corrected nothing: the
        // previous one's guide must not survive into this frame.
        self.snap_guides = SnapGuides::default();
        let auto_save_guard = Some(Arc::new(project.read(cx).suspend_auto_save(cx)));
        self.move_drag = Some(MoveDrag {
            pointer_start: pointer,
            targets,
            original_document: document,
            snap: SnapTarget {
                lines: SnapLines::collect(&overlay_ctx, Some(comp_id), &moving, None),
                rect: moved_rect,
            },
            changed: false,
            _auto_save_guard: auto_save_guard,
        });
    }

    pub(super) fn move_dragged(
        &mut self,
        position: Point<Pixels>,
        modifiers: DragModifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.move_drag.clone() else {
            return;
        };
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        // A zero delta still re-applies the origins: dragging away and back
        // to the start must restore the original centers instead of leaving
        // the last nonzero preview in the document.
        let delta = (
            pointer.0 - drag.pointer_start.0,
            pointer.1 - drag.pointer_start.1,
        );
        // Snapping only corrects this delta; the preview and the commit below
        // are untouched, so the gesture stays one undo step.
        let delta = self.snapped_delta(&drag.snap.lines, drag.snap.rect, delta, modifiers);
        let Some(project) = self.project(cx) else {
            return;
        };
        let ids = drag.node_ids();
        let mut applied = false;
        project.update(cx, |project, cx| {
            // Every target's edit lands in ONE document, so a multi-layer move
            // is one preview and — through `move_ended` — one undo step.
            let mut document = project.document(cx).clone();
            for target in &drag.targets {
                let Some(mut graph) =
                    ravel_ui::document::resolve_network(&document, &target.network).cloned()
                else {
                    continue;
                };
                let mut target_applied = false;
                for origin in &target.origins {
                    let Some(node) = graph.node(origin.node) else {
                        continue;
                    };
                    let Some(updated) = moved_shape_node(
                        node,
                        origin.position.as_ref(),
                        origin.center,
                        origin.path_points.as_deref(),
                        delta,
                        target.local_frame,
                    ) else {
                        continue;
                    };
                    graph = graph.replace_node(Arc::new(updated));
                    target_applied = true;
                }
                if !target_applied {
                    continue;
                }
                let Some(next) =
                    ravel_ui::document::replace_network(&document, &target.network, graph)
                else {
                    continue;
                };
                document = next;
                applied = true;
            }
            if !applied {
                return;
            }
            project.apply_document(document, InvalidationHint::Params(ids.clone()), cx);
        });
        if applied {
            // `changed` tracks the LAST applied delta: a gesture released at
            // its start point needs neither a commit (mouse-up) nor a revert
            // (Escape) — the applied document already matches the committed
            // snapshot.
            if let Some(active) = &mut self.move_drag {
                active.changed = delta != (0.0, 0.0);
            }
            cx.notify();
        }
    }

    pub(super) fn move_ended(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.move_drag.take() else {
            return;
        };
        if !drag.changed {
            // A drag that moved away and returned to zero delta still called
            // `apply_document`, leaving `DocumentStore`'s uncommitted flag set.
            // Clear that flag without pushing an undo step so auto-save is not
            // left blocked.
            if let Some(project) = self.project(cx) {
                project.update(cx, |project, cx| {
                    project.clear_uncommitted_preview_if_unchanged(cx);
                });
            }
            cx.notify();
            return;
        }
        let ids = drag.node_ids();
        if let Some(project) = self.project(cx) {
            let target_exists = drag.targets.iter().any(|target| {
                target.origins.iter().any(|origin| {
                    document_has_node(&target.network, origin.node, Some(project.clone()), cx)
                })
            });
            if target_exists {
                project.update(cx, |project, cx| {
                    project.commit_document_if_changed(
                        project.document(cx).clone(),
                        InvalidationHint::Params(ids),
                        cx,
                    );
                });
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_move(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.move_drag.take() else {
            return;
        };
        if !drag.changed {
            cx.notify();
            return;
        }
        if let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.restore_document_snapshot(drag.original_document, cx);
            });
        }
        cx.notify();
    }

    /// Start a layer-scope box selection: no network is open (or none can be
    /// picked inside), so the composition's layers are the candidates.
    pub(super) fn begin_layer_box_select(
        &mut self,
        pointer: (f32, f32),
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(comp) = self.active_comp(cx) else {
            return;
        };
        let selection = layer_selection(cx);
        // A selection stamped with another composition cannot be added to.
        let initial = if selection.comp() == Some(comp) {
            selection.layers().to_vec()
        } else {
            Vec::new()
        };
        // The press is a click on empty space, and a click on empty space
        // deselects — what `selection_after_click` does for the node scope,
        // done here for the layer scope so a zero-distance drag means the same
        // thing in both. The capture above is deliberately *before* this: a
        // Shift sweep publishes the union with what was selected when the press
        // landed, which is the `LOW-APP-03` trap.
        //
        // `set_layer_selection` drops a Properties target left pointing at the
        // cleared layers, so nothing else has to be published here.
        if !selection.is_empty() {
            set_layer_selection(Vec::new(), cx);
        }
        self.begin_box_select(
            pointer,
            BoxSelectTarget::Layers { comp, initial },
            shift,
            cx,
        );
    }

    /// Record the press and ask for the candidate bboxes.
    ///
    /// This gesture posts its own request here and **never again**: the
    /// candidate set is fixed for the whole drag, so
    /// [`OverlayRegistry::eval_targets`] keeps returning the same list and a
    /// request per pointer move would buy nothing but work. That is the
    /// promise — not that the press enqueues exactly one request in total,
    /// which the paragraph below qualifies. The
    /// hint is `None` because the document did not change: every value the
    /// composition already evaluated stays cached and the candidates are the
    /// only work this adds.
    ///
    /// The press also publishes a selection, whose observer posts a request of
    /// its own — but **only when the selection actually changed**
    /// ([`Self::request_overlay_eval`] returns early otherwise), and a press on
    /// empty space with nothing selected changes nothing. That is the box
    /// selection's main case, so this request cannot be left to the observer.
    /// When both do fire, the second is free: the worker is latest-wins, so two
    /// requests carrying the same hint coalesce into one evaluation.
    pub(super) fn begin_box_select(
        &mut self,
        pointer: (f32, f32),
        target: BoxSelectTarget,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        // This panel becomes the owner, taking the declaration over from
        // another instance if one is still holding it: the pointer is one, so a
        // drag standing elsewhere has lost its release and is stale. Refusing
        // to start would strand this Viewer until the stale one is nudged;
        // taking over is self-healing — the stale gesture is dropped by its own
        // panel on its next idle pointer move, and the owner check below stops
        // it withdrawing what this drag declared.
        cx.set_global(overlay::BoxSelectDrag(Some(overlay::LiveBoxSelect {
            panel: self.instance,
            scope: target.scope(),
        })));
        self.box_select = Some(BoxSelectGesture {
            start: pointer,
            current: pointer,
            shift,
            target,
        });
        if let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.request_viewer_eval(InvalidationHint::None, cx);
            });
        }
        cx.notify();
    }

    /// Size the marquee. Nothing is selected yet: the release decides.
    pub(super) fn box_select_dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        let Some(drag) = self.box_select.as_mut() else {
            return;
        };
        drag.current = pointer;
        cx.notify();
    }

    /// The release publishes what the rectangle caught.
    ///
    /// Recomputed here rather than accumulated during the drag: the candidate
    /// bboxes arrive asynchronously, so the frames the moves saw may have had
    /// fewer of them than this frame does.
    pub(super) fn box_select_ended(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.box_select.take() else {
            return;
        };
        self.withdraw_box_select_candidates(cx);
        cx.notify();
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        // A press that never travelled is a click, and the press already
        // published what a click means. Publishing a union here would put the
        // selection the click cleared straight back — but a click that grabbed
        // nothing is the one chance to look in the other layers.
        if pointer == drag.start {
            self.resolve_hit_fallback(pointer, &drag.target, cx);
            return;
        }
        let rect = box_rect(drag.start, pointer);
        let ctx = self.overlay_context(cx);
        match &drag.target {
            BoxSelectTarget::Nodes { network, initial } => {
                let inside = nodes_in_box(&ctx, network, rect);
                Self::publish_selection(
                    network.clone(),
                    nodes_after_box(initial, inside, drag.shift),
                    cx,
                );
            }
            BoxSelectTarget::Layers { comp, initial } => {
                // `set_layer_selection` stamps the *active* composition, so a
                // switch mid-drag would file these ids under a composition
                // they do not belong to.
                if self.active_comp(cx) != Some(*comp) {
                    return;
                }
                let inside = layers_in_box(&ctx, *comp, rect);
                set_layer_selection(layers_after_box(initial, &inside, drag.shift), cx);
                publish_layer_properties_target(cx);
            }
        }
    }

    /// A click that grabbed nothing where it landed: pick the topmost shape
    /// node under it from the composition's **other** layers (REQ-UI-011's
    /// v1.5 fallback).
    ///
    /// Only reached from a zero-distance release of a box selection, which is
    /// the one press that found nothing to grab — so the fallback is scoped to
    /// "the active layer missed" without a condition of its own. The candidate
    /// bboxes were declared by that same press ([`Self::begin_box_select`]),
    /// which is why this can measure layers no selection ever asked for.
    ///
    /// Selecting a node moves the layer selection onto its layer, the way the
    /// Outliner's node rows do: the network the selection names is the one the
    /// next press hit-tests, and leaving several layers selected would send it
    /// straight back into the multi-layer gesture.
    ///
    /// **The results arrive asynchronously**, so a click released before the
    /// evaluation lands falls back to nothing. Same known limitation as the
    /// box selection's first frames.
    pub(super) fn resolve_hit_fallback(
        &mut self,
        pointer: (f32, f32),
        target: &BoxSelectTarget,
        cx: &mut Context<Self>,
    ) {
        let (comp, active) = match target {
            // The open network was already tested by the press. Its layer is
            // skipped rather than tested again: "another layer" is what the
            // requirement asks for, and re-testing a layer whose subnet is
            // open would silently close it.
            BoxSelectTarget::Nodes { network, .. } => (network.comp, Some(network.layer)),
            // No network was open, so no layer was active and every one of
            // them is a candidate.
            BoxSelectTarget::Layers { comp, .. } => (*comp, None),
        };
        // `set_layer_selection` stamps the *active* composition, so a switch
        // mid-gesture would file this layer under one it does not belong to.
        if self.active_comp(cx) != Some(comp) {
            return;
        }
        let ctx = self.overlay_context(cx);
        let Some((network, node)) = hit_test_other_layers(&ctx, comp, active, pointer) else {
            return;
        };
        set_layer_selection(vec![network.layer], cx);
        Self::publish_selection(network, HashSet::from([node]), cx);
        cx.notify();
    }

    /// Drop the gesture without publishing anything (Escape, a deliberate tool
    /// switch, a composition switch, or the pointer turning up under another
    /// button).
    pub(super) fn cancel_box_select(&mut self, cx: &mut Context<Self>) {
        if self.box_select.take().is_some() {
            self.withdraw_box_select_candidates(cx);
            cx.notify();
        }
    }

    /// Stop declaring this panel's box-select candidates — **only if this panel
    /// still owns the declaration**.
    ///
    /// Several Viewers may be open (REQ-UI-005) and they share one Global, so an
    /// unconditional clear would let one instance ending its gesture stop the
    /// evaluation another instance's live drag is waiting for. That happens for
    /// real: a release this window never received leaves a gesture standing
    /// here while the next press starts one, and takes the ownership, in
    /// another Viewer.
    pub(super) fn withdraw_box_select_candidates(&self, cx: &mut App) {
        let owned = cx
            .try_global::<overlay::BoxSelectDrag>()
            .and_then(|drag| drag.0.as_ref())
            .is_some_and(|live| live.panel == self.instance);
        if owned {
            cx.set_global(overlay::BoxSelectDrag(None));
        }
    }

    /// Restore a selection captured before a cancelled shape creation,
    /// including the "no network open" state that [`Self::publish_selection`]
    /// cannot express.
    pub(super) fn restore_selection(selection: CanvasSelection, cx: &mut App) {
        set_canvas_selection_and_publish(selection.path, selection.nodes, cx);
    }

    /// Shape-tool mouse-down: record the pending drag. Nothing is created yet
    /// — a click without a drag must not touch the document.
    pub(super) fn shape_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(kind) = ShapeDrawKind::from_tool(active_tool(cx)) else {
            return;
        };
        let Some(pointer) = self.comp_position(event.position) else {
            return;
        };
        let previous_selection = canvas_selection(cx);
        let Some(project) = self.project(cx) else {
            return;
        };
        let original_document = project.read(cx).document(cx).clone();
        // The drag writes comp-space coordinates into layer-local node
        // parameters, so — like the move tool — drawing is only possible on
        // layers whose shell transform is identity (inverse-transform
        // editing is v2). Layers auto-created for the gesture always have an
        // identity shell.
        if let Some(path) = &previous_selection.path {
            let Some(position) = cx.try_global::<PlaybackPosition>().copied() else {
                return;
            };
            let Some(resolution) = self.composition_resolution else {
                return;
            };
            let Some(project) = self.project(cx) else {
                return;
            };
            let document = project.read(cx).document(cx);
            let Some(comp) = document.get_composition(path.comp) else {
                return;
            };
            let Some(layer) = comp.get_layer(path.layer) else {
                return;
            };
            let eval = EvalContext::new(position.frame, position.fps, resolution);
            let shell = world_matrix(comp, layer, &eval);
            if !shell.is_identity() {
                return;
            }
        }
        // The layer being drawn into is excluded: the node this gesture creates
        // enters that layer's bbox, so leaving it in would let the shape snap
        // to itself from the first move onwards.
        let comp = previous_selection
            .path
            .as_ref()
            .map(|path| path.comp)
            .or_else(|| crate::panels::active_composition(cx));
        let drawn_into: Vec<LayerId> = previous_selection
            .path
            .as_ref()
            .map(|path| vec![path.layer])
            .unwrap_or_default();
        let snap_lines = self.snap_lines(comp, &drawn_into, None, cx);
        // A gesture that has not moved yet has corrected nothing: the
        // previous one's guide must not survive into this frame.
        self.snap_guides = SnapGuides::default();
        self.shape_drag = Some(ShapeDrag {
            kind,
            start: pointer,
            previous_selection,
            original_document,
            snap_lines,
            created: None,
        });
    }

    pub(super) fn shape_dragged(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.shape_drag.clone() else {
            return;
        };
        let Some(pointer) = self.comp_position(event.position) else {
            return;
        };
        let modifiers = drag_modifiers(&event.modifiers);
        // The moving corner of the drawn rectangle is the pointer itself, so
        // that single point is what snapping aligns: the opposite corner is
        // pinned at the press and never moves.
        //
        // Except under Shift: `drag_geometry` then squares the shape off from
        // the larger of the two deltas, which overwrites whichever axis had
        // just been snapped — the guide would name a line the drawn corner
        // misses. A constrained drag snaps nothing.
        //
        // A radial shape snaps nothing for the same reason: its centre is
        // pinned at the press and no edge of it follows the pointer, so a
        // correction there would only lie about the radius the drag asked for.
        let corner = (!modifiers.shift && !drag.kind.is_radial()).then(|| point_rect(pointer));
        let snapped = self.snapped_delta(&drag.snap_lines, corner, (0.0, 0.0), modifiers);
        let pointer = (pointer.0 + snapped.0, pointer.1 + snapped.1);
        let geo = if drag.kind.is_radial() {
            radial_drag_geometry(drag.start, pointer)
        } else {
            drag_geometry(
                drag.start,
                pointer,
                event.modifiers.shift,
                event.modifiers.alt,
            )
        };
        let Some(project) = self.project(cx) else {
            return;
        };
        match &drag.created {
            // Live preview: overwrite the new node's parameters (plain Floats
            // on a freshly created node) without recording history.
            Some(created) => {
                let mut applied = false;
                project.update(cx, |project, cx| {
                    let document = project.document(cx);
                    let Some(mut graph) =
                        ravel_ui::document::resolve_network(document, &created.network).cloned()
                    else {
                        return;
                    };
                    let Some(node) = graph.node(created.node) else {
                        return;
                    };
                    let updated = drawn_shape_node(node.as_ref().clone(), drag.kind, geo);
                    graph = graph.replace_node(Arc::new(updated));
                    let Some(document) = ravel_ui::document::replace_network(
                        project.document(cx),
                        &created.network,
                        graph,
                    ) else {
                        return;
                    };
                    project.apply_document(
                        document,
                        InvalidationHint::Params(vec![created.node]),
                        cx,
                    );
                    applied = true;
                });
                if applied {
                    if let Some(active) = &mut self.shape_drag
                        && let Some(created) = &mut active.created
                    {
                        created.geo = geo;
                    }
                    cx.notify();
                }
            }
            // First actual drag: create the Shape template layer when no
            // network is open, then the node plus its auto-wiring, all as one
            // uncommitted document update so the whole gesture stays a single
            // undo step.
            None => {
                let active_path = canvas_selection(cx).path;
                let mut created = None;
                project.update(cx, |project, cx| {
                    let document = project.document(cx).clone();
                    let created_shape = match active_path {
                        Some(path) => create_drawn_shape(
                            &document,
                            &path,
                            project.registry(cx),
                            drag.kind,
                            geo,
                        )
                        .map(|(doc, node)| (doc, path, node)),
                        None => {
                            // No open network: the new template layer goes
                            // into the composition the UI is editing.
                            let Some(comp) = crate::panels::active_composition(cx) else {
                                return;
                            };
                            create_layer_with_drawn_shape(
                                &document,
                                comp,
                                project.registry(cx),
                                drag.kind,
                                geo,
                            )
                        }
                    };
                    let Some((document, network, node)) = created_shape else {
                        return;
                    };
                    project.apply_document(document, InvalidationHint::Structural, cx);
                    created = Some((network, node));
                });
                if let Some((network, node)) = created {
                    // Select the new node so the bbox/handles and Properties
                    // track it immediately, exactly like a click selection.
                    Self::publish_selection(network.clone(), HashSet::from([node]), cx);
                    if let Some(active) = &mut self.shape_drag {
                        active.created = Some(CreatedShape { network, node, geo });
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Mouse-up: commit the whole creation (template layer + node + wiring)
    /// as one undo step. A drag released at zero extent creates nothing.
    pub(super) fn shape_ended(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.shape_drag.take() else {
            return;
        };
        let Some(created) = &drag.created else {
            cx.notify();
            return;
        };
        if drag_geometry_degenerate(created.geo) {
            self.shape_drag = Some(drag);
            self.cancel_shape(cx);
            return;
        }
        let node = created.node;
        if let Some(project) = self.project(cx)
            && document_has_node(&created.network, node, Some(project.clone()), cx)
        {
            project.update(cx, |project, cx| {
                project.commit_document_if_changed(
                    project.document(cx).clone(),
                    InvalidationHint::Params(vec![node]),
                    cx,
                );
            });
        }
        cx.notify();
    }

    /// Escape / lost-button cancel: revert the uncommitted creation (removing
    /// an auto-created template layer with it) and restore the selection.
    pub(super) fn cancel_shape(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.shape_drag.take() else {
            return;
        };
        if drag.created.is_none() {
            cx.notify();
            return;
        }
        if let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.restore_document_snapshot(drag.original_document, cx);
            });
        }
        Self::restore_selection(drag.previous_selection, cx);
        cx.notify();
    }

    /// Resolve a press against the overlay handles, topmost overlay first.
    /// The only entry point from the pointer to an overlay drag.
    pub(super) fn overlay_handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        // A pen session owns the pointer until it is finalized.
        if self.pen_session.is_some() {
            return false;
        }
        let Some(pointer) = self.comp_position(event.position) else {
            return false;
        };
        let context = self.overlay_context(cx);
        let registry = OverlayRegistry::builtin();
        let Some(handle) = registry.hit_test_draggable(&context, pointer, self.comp_per_pixel())
        else {
            return false;
        };
        let Some(original_document) = context.document.clone() else {
            return false;
        };
        let Some(press_edit) = registry.overlay(handle.overlay).and_then(|overlay| {
            overlay.drag(&handle, (0.0, 0.0), DragModifiers::default(), &context)
        }) else {
            return false;
        };
        // Only the layer shell's grips snap: they move the layer the bboxes are
        // drawn from. A path point, a parameter mark or a motion key is not
        // this unit's subject, and pulling one onto a layer edge would move a
        // value the user is aiming by hand.
        let snap = match handle.id.shell() {
            Some(_) => SnapTarget {
                lines: SnapLines::collect(
                    &context,
                    context.layer_selection.comp(),
                    context.layer_selection.layers(),
                    None,
                ),
                rect: layer_selection_comp_rects(&context).first().copied(),
            },
            None => SnapTarget::default(),
        };
        // A gesture that has not moved yet has corrected nothing: the
        // previous one's guide must not survive into this frame.
        self.snap_guides = SnapGuides::default();
        self.handle_drag = Some(OverlayHandleDrag {
            handle,
            press_context: context,
            press_edit,
            pointer_start: pointer,
            original_document,
            snap,
            invalidation: InvalidationHint::None,
            changed: false,
        });
        true
    }

    /// Composition pixels per screen pixel, the scale a handle's screen-space
    /// hit radius is measured in.
    pub(super) fn comp_per_pixel(&self) -> f32 {
        self.comp_hit_radius(1.0).unwrap_or(1.0)
    }

    /// Whether a document-editing gesture is in flight. Panning is not one:
    /// it moves the view, not the picture.
    pub(super) fn dragging(&self) -> bool {
        self.move_drag.is_some()
            || self.shape_drag.is_some()
            || self.handle_drag.is_some()
            || self.guide_drag.is_some()
    }

    /// Correct a gesture's composition-space delta so an edge or the centre of
    /// `rect` lands on a snap candidate, and record the guides that report it.
    ///
    /// The one place a gesture's delta meets the snapping rules: the three drag
    /// paths differ only in what they pass as the moving rectangle.
    pub(super) fn snapped_delta(
        &mut self,
        lines: &SnapLines,
        rect: Option<CompRect>,
        delta: (f32, f32),
        modifiers: DragModifiers,
    ) -> (f32, f32) {
        let result = self.snap_result(lines, rect, delta, modifiers);
        self.snap_guides = result.guides;
        result.delta
    }

    /// The correction itself, without recording it. The only place the
    /// screen-pixel threshold meets the panel's zoom, so every gesture reaches
    /// the same distance on screen.
    pub(super) fn snap_result(
        &self,
        lines: &SnapLines,
        rect: Option<CompRect>,
        delta: (f32, f32),
        modifiers: DragModifiers,
    ) -> snap::SnapResult {
        let Some(rect) = rect else {
            return snap::SnapResult::unsnapped(delta);
        };
        snap::snap_delta(
            rect,
            delta,
            lines,
            snap::comp_threshold(self.comp_per_pixel()),
            modifiers,
        )
    }

    /// The snap candidates a gesture over `comp` sees, with the layers and the
    /// guide it moves left out.
    pub(super) fn snap_lines(
        &self,
        comp: Option<CompId>,
        moving: &[LayerId],
        moving_guide: Option<usize>,
        cx: &App,
    ) -> SnapLines {
        SnapLines::collect(&self.overlay_context(cx), comp, moving, moving_guide)
    }

    pub(super) fn comp_hit_radius(&self, pixels: f32) -> Option<f32> {
        let resolution = self.composition_resolution?;
        let rect = self.viewport.rect(self.viewport_size.get(), resolution);
        (rect.width > 0.0).then_some(pixels * resolution.0 as f32 / rect.width)
    }

    /// Re-read what the pointer rests on and keep the hover label honest.
    ///
    /// The pointer-move handler is the usual writer; this is for the moments
    /// the world moves instead of the pointer — the end of a gesture, the end
    /// of a pan — where a still hand sends nothing and the stored handle would
    /// otherwise describe a mark that is no longer under it.
    pub(super) fn resolve_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let hovered = self
            .pointer_state_at(position, cx)
            .and_then(|(_, handle)| handle);
        self.set_hovered_handle(hovered, cx);
    }

    /// The one writer of [`Self::hovered_handle`]. Repaints only on a change,
    /// the rule [`viewer_pointer_hint_transition`] follows for the cursor: a
    /// pointer crossing a handle sends dozens of moves that resolve to the
    /// same grip.
    pub(super) fn set_hovered_handle(
        &mut self,
        hovered: Option<OverlayHandleId>,
        cx: &mut Context<Self>,
    ) {
        if self.hovered_handle != hovered {
            self.hovered_handle = hovered;
            cx.notify();
        }
    }

    /// The cursor half of [`Self::pointer_state_at`], which is all the tests
    /// that pin cursor behaviour ask for.
    #[cfg(test)]
    pub(super) fn pointer_hint_at(
        &self,
        position: Point<Pixels>,
        cx: &App,
    ) -> Option<ViewerPointerHint> {
        self.pointer_state_at(position, cx).map(|(hint, _)| hint)
    }

    /// The cursor the pointer earns and the handle it rests on, resolved
    /// together.
    ///
    /// One hit test for both: the handle decides the glyph already, so a
    /// second traversal for the hover label could only disagree with the
    /// first — and would pay for a second [`Self::overlay_context`], which
    /// clones the document on every pointer move.
    pub(super) fn pointer_state_at(
        &self,
        position: Point<Pixels>,
        cx: &App,
    ) -> Option<(ViewerPointerHint, Option<OverlayHandleId>)> {
        let pointer = self.comp_position(position)?;
        let tool = active_tool(cx);
        let radius = self.comp_hit_radius(8.0).unwrap_or(8.0);

        if tool == ravel_ui::ToolKind::Pen
            && let Some(session) = &self.pen_session
            && let Some(points) = self.session_points(session, cx)
            && pen_close_pointer_hint(&points, pointer, radius).is_some()
        {
            return Some((ViewerPointerHint::PenClose, None));
        }

        if let Some(handle) = OverlayRegistry::builtin().hit_test(
            &self.overlay_context(cx),
            pointer,
            self.comp_per_pixel(),
        ) {
            return Some((handle.hint, Some(handle.id)));
        }

        // Only where a press would actually do something: hidden or locked
        // guides promise nothing, and neither does a ruler strip that cannot
        // drag one out.
        if tool == ravel_ui::ToolKind::Select && self.show_guides && !self.guides_locked {
            if self.show_rulers
                && let Some(axis) =
                    guides::ruler_axis(self.local_position(position), self.viewport_size.get())
            {
                return Some((guide_hint(axis), None));
            }
            if let Some(axis) = self.guide_axis_at(pointer, cx) {
                return Some((guide_hint(axis), None));
            }
        }

        if tool == ravel_ui::ToolKind::Select && self.selected_body_contains(pointer, cx) {
            return Some((ViewerPointerHint::MovableBody, None));
        }

        Some((tool_pointer_hint(tool), None))
    }

    /// The composition rectangle in composition units — the very extent
    /// [`OverlayPainter`] is handed, so the length of a drawn guide and the
    /// length of its hit region come from one value.
    pub(super) fn comp_extent(&self) -> Option<(f32, f32)> {
        self.composition_resolution
            .map(|(width, height)| (width as f32, height as f32))
    }

    /// Which way the guide under `pointer` runs, if one is in reach. The same
    /// hit test the press uses, so the cursor promises exactly what a press
    /// would grab.
    pub(super) fn guide_axis_at(&self, pointer: (f32, f32), cx: &App) -> Option<GuideAxis> {
        let comp = self.active_comp(cx)?;
        let project = self.project(cx)?;
        let document = project.read(cx).document(cx);
        let composition = document.get_composition(comp)?;
        let threshold = guides::GUIDE_HIT_PX * self.comp_per_pixel();
        let index = guides::guide_at(&composition.guides, pointer, threshold, self.comp_extent()?)?;
        Some(composition.guides[index].axis)
    }

    pub(super) fn selected_body_contains(&self, pointer: (f32, f32), cx: &App) -> bool {
        let ctx = self.overlay_context(cx);
        let rects = if ctx.layer_selection.layers().len() >= 2 {
            layer_selection_comp_rects(&ctx)
        } else {
            selection_comp_rects(&ctx)
        };
        selected_body_pointer_hint(&rects, pointer).is_some()
    }

    /// Pen-tool press on the selected path: a press on one of its points
    /// removes that point, a press on one of its segments inserts one there.
    /// Reports whether the press was taken.
    ///
    /// The Pen tool alone, so the Select tool's handle drags are untouched —
    /// a click that moved a point by zero must not delete it. This is the
    /// pen's own vocabulary (a press on the path edits the path, a press
    /// beside it starts a new one), and it is why the press is answered here
    /// rather than through an overlay handle: removal has no drag.
    ///
    /// A click, not a gesture: there is nothing to preview, so the edit is
    /// committed at once and is one undo step by construction.
    ///
    /// Priority under the pointer: **a tangent handle, then the removal, then
    /// the insertion.** A tangent's mark is drawn from the anchor, so a short
    /// arm shares the anchor's grab radius and the press has to go to the arm
    /// — a point with an arm shorter than the radius is therefore not
    /// removable until the arm is pulled out, which is the cost of two marks
    /// inside one radius. A point with no arms at all (the pen's plain click)
    /// draws no tangent handle and stays removable.
    pub(super) fn path_point_edit_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        // A live pen session owns the pointer: its clicks extend the path it
        // is drawing rather than edit the points already placed.
        if active_tool(cx) != ravel_ui::ToolKind::Pen || self.pen_session.is_some() {
            return false;
        }
        let (Some(pointer), Some(resolution)) = (
            self.comp_position(event.position),
            self.composition_resolution,
        ) else {
            return false;
        };
        let (Some(position), Some(selection)) = (
            cx.try_global::<PlaybackPosition>().copied(),
            cx.try_global::<SelectionState>()
                .map(|state| state.canvas().clone()),
        ) else {
            return false;
        };
        let Some(network) = selection.path.clone() else {
            return false;
        };
        let selected: Vec<_> = selection.nodes.iter().copied().collect();
        let [node] = selected.as_slice() else {
            return false;
        };
        let node = *node;
        let Some(project) = self.project(cx) else {
            return false;
        };
        let document = project.read(cx).document(cx).clone();
        let Some(path) = selected_path_overlay(
            &selection,
            &document,
            position.frame,
            position.fps,
            resolution,
        ) else {
            return false;
        };
        // The edit writes node-local coordinates, so the comp-space pointer is
        // only the same place under an identity shell — the restriction the
        // path handles already carry (REQ-UI-011 leaves the transformed case
        // to v2).
        if !path.shell_identity {
            return false;
        }
        // A **tangent** handle answers before the removal does. Its mark is
        // drawn from the anchor, so a short arm sits inside the very radius
        // the removal reaches with, and a press meant to bend the curve would
        // delete the point instead — which is what a point the pen placed by
        // clicking (no drag, so no arm at all until one is pulled out) is made
        // of. The anchor's own handle deliberately does *not* win: a press on
        // a point is a removal under the Pen. Asked through the registry's
        // hit test, the same one the press below and the cursor already use,
        // so there is no second notion of what the pointer is over.
        let context = self.overlay_context(cx);
        if matches!(
            OverlayRegistry::builtin()
                .hit_test_draggable(&context, pointer, self.comp_per_pixel())
                .and_then(|handle| handle.id.path_handle_kind()),
            Some(PathHandleKind::InTangent | PathHandleKind::OutTangent)
        ) {
            return false;
        }
        let radius = self
            .comp_hit_radius(overlay::PathEditOverlay::HIT_RADIUS_PX)
            .unwrap_or(overlay::PathEditOverlay::HIT_RADIUS_PX);
        let points = match path_point_at(&path.points, pointer, radius) {
            Some(index) => match path_without_point(&path.points, index) {
                Some(points) => points,
                // The press was on the path, so it is taken either way: a
                // refusal is this gesture's answer, not a pass to the next
                // one. Falling through would hand the press to the anchor's
                // own handle — the same 8px reach found it — and turn "this
                // path cannot lose a point" into a silent move under the Pen.
                None => return true,
            },
            None => match path_with_inserted_point(&path.points, path.closed, pointer, radius) {
                Some(points) => points,
                // Not on the path at all: the pen's own gestures get the press.
                None => return false,
            },
        };
        if self.apply_path_points(&network, node, points, path.closed, cx)
            && let Some(project) = self.project(cx)
        {
            project.update(cx, |project, cx| {
                project.commit_document(
                    project.document(cx).clone(),
                    InvalidationHint::Params(vec![node]),
                    cx,
                );
            });
        }
        true
    }

    pub(super) fn pen_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if active_tool(cx) != ravel_ui::ToolKind::Pen {
            return;
        }
        let Some(pointer) = self.comp_position(event.position) else {
            return;
        };

        if let Some(session) = self.pen_session.clone() {
            if let Some(mut points) = self.session_points(&session, cx) {
                let close_radius = self.comp_hit_radius(8.0).unwrap_or(8.0);
                if pen_should_close(&points, pointer, close_radius) {
                    self.finalize_pen_session(true, cx);
                    return;
                }
                points.push(corner_path_point(pointer));
                let active_point = points.len() - 1;
                if self.apply_path_points(&session.network, session.node, points, false, cx)
                    && let Some(active) = &mut self.pen_session
                {
                    active.active_point = Some(active_point);
                    active.drag_start = pointer;
                }
                return;
            }
            // The selected in-progress node may be deleted through the Node
            // Editor. Drop that stale UI transaction and let this same click
            // start a fresh path instead of targeting the missing node.
            self.pen_session = None;
        }

        let previous_selection = canvas_selection(cx);
        if !self.pen_drawing_allowed(&previous_selection, cx) {
            return;
        }
        let active_path = previous_selection.path.clone();
        let Some(project) = self.project(cx) else {
            return;
        };
        let mut created = None;
        let original_document = project.read(cx).document(cx).clone();
        project.update(cx, |project, cx| {
            let document = project.document(cx).clone();
            let result = match active_path {
                Some(ref path) => create_custom_path(
                    &document,
                    path,
                    project.registry(cx),
                    vec![corner_path_point(pointer)],
                )
                .map(|(doc, node)| (doc, path.clone(), node)),
                None => {
                    let comp = crate::panels::active_composition(cx)?;
                    create_layer_with_custom_path(
                        &document,
                        comp,
                        project.registry(cx),
                        vec![corner_path_point(pointer)],
                    )
                }
            };
            let (document, network, node) = result?;
            project.apply_document(document, InvalidationHint::Structural, cx);
            created = Some((network, node));
            Some(())
        });
        if let Some((network, node)) = created {
            Self::publish_selection(network.clone(), HashSet::from([node]), cx);
            self.pen_session = Some(PenSession {
                network,
                node,
                previous_selection,
                original_document,
                active_point: Some(0),
                drag_start: pointer,
            });
            cx.notify();
        }
    }

    pub(super) fn pen_drawing_allowed(&self, selection: &CanvasSelection, cx: &App) -> bool {
        let Some(path) = &selection.path else {
            return true;
        };
        let Some(project) = self.project(cx) else {
            return false;
        };
        let document = project.read(cx).document(cx);
        let Some(comp) = document.get_composition(path.comp) else {
            return false;
        };
        let Some(layer) = comp.get_layer(path.layer) else {
            return false;
        };
        let Some(position) = cx.try_global::<PlaybackPosition>().copied() else {
            return false;
        };
        let Some(resolution) = self.composition_resolution else {
            return false;
        };
        let eval = EvalContext::new(position.frame, position.fps, resolution);
        world_matrix(comp, layer, &eval).is_identity()
    }

    pub(super) fn session_points(
        &self,
        session: &PenSession,
        cx: &App,
    ) -> Option<Vec<ravel_core::graph::PathPoint>> {
        let project = self.project(cx)?;
        let document = project.read(cx).document(cx);
        let graph = ravel_ui::document::resolve_network(document, &session.network)?;
        Some(path_points(graph.node(session.node)?)?.to_vec())
    }

    pub(super) fn apply_path_points(
        &self,
        network: &NetworkPath,
        node: NodeId,
        points: Vec<ravel_core::graph::PathPoint>,
        closed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(project) = self.project(cx) else {
            return false;
        };
        let mut applied = false;
        project.update(cx, |project, cx| {
            let Some(mut graph) =
                ravel_ui::document::resolve_network(project.document(cx), network).cloned()
            else {
                return;
            };
            let Some(current) = graph.node(node) else {
                return;
            };
            let updated = custom_path_node(current.as_ref().clone(), points.clone(), closed);
            graph = graph.replace_node(Arc::new(updated));
            let Some(document) =
                ravel_ui::document::replace_network(project.document(cx), network, graph)
            else {
                return;
            };
            project.apply_document(document, InvalidationHint::Params(vec![node]), cx);
            applied = true;
        });
        if applied {
            cx.notify();
        }
        applied
    }

    pub(super) fn pen_dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(session) = self.pen_session.clone() else {
            return;
        };
        let Some(index) = session.active_point else {
            return;
        };
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        let Some(mut points) = self.session_points(&session, cx) else {
            return;
        };
        let Some(point) = points.get_mut(index) else {
            return;
        };
        *point = smooth_path_point(session.drag_start, pointer);
        self.apply_path_points(&session.network, session.node, points, false, cx);
    }

    pub(super) fn pen_point_ended(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.pen_session
            && session.active_point.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn finalize_pen_session(&mut self, closed: bool, cx: &mut Context<Self>) {
        let Some(session) = self.pen_session.take() else {
            return;
        };
        let Some(points) = self.session_points(&session, cx) else {
            // External deletion already committed the document. There is no
            // live preview left to commit or revert.
            cx.notify();
            return;
        };
        if points.len() < 2 {
            if let Some(project) = self.project(cx) {
                project.update(cx, |project, cx| {
                    project.restore_document_snapshot(session.original_document, cx);
                });
            }
            Self::restore_selection(session.previous_selection, cx);
        } else {
            self.apply_path_points(&session.network, session.node, points, closed, cx);
            if let Some(project) = self.project(cx) {
                project.update(cx, |project, cx| {
                    project.commit_document(
                        project.document(cx).clone(),
                        InvalidationHint::Params(vec![session.node]),
                        cx,
                    );
                });
            }
            Self::publish_selection(session.network, HashSet::from([session.node]), cx);
        }
        cx.notify();
    }

    pub(super) fn handle_dragged(
        &mut self,
        position: Point<Pixels>,
        modifiers: DragModifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        let registry = OverlayRegistry::builtin();
        // Borrow the press-time state rather than cloning it: this runs on
        // every mouse move, and the snapshot carries a document and a point
        // list.
        //
        // Snapping corrects the delta before the edit is derived from it, so
        // the gesture keeps its single preview / single commit shape.
        let (edit, snapped) = {
            let Some(drag) = self.handle_drag.as_ref() else {
                return;
            };
            let raw = (
                pointer.0 - drag.pointer_start.0,
                pointer.1 - drag.pointer_start.1,
            );
            let snapped = match snap_target_for_handle(&drag.handle, drag.snap.rect, modifiers) {
                Some((rect, axes)) => self
                    .snap_result(&drag.snap.lines, Some(rect), raw, modifiers)
                    .restrict(raw, axes),
                None => snap::SnapResult::unsnapped(raw),
            };
            let edit = registry.overlay(drag.handle.overlay).and_then(|overlay| {
                overlay.drag(&drag.handle, snapped.delta, modifiers, &drag.press_context)
            });
            (edit, snapped)
        };
        self.snap_guides = snapped.guides;
        let delta = snapped.delta;
        let Some(edit) = edit else {
            return;
        };
        if self.apply_overlay_edit(&edit, cx)
            && let Some(active) = &mut self.handle_drag
        {
            active.changed = delta != (0.0, 0.0);
            active.invalidation = edit.invalidation();
        }
    }

    /// Preview an overlay edit. The gesture becomes one undo step only when
    /// [`Self::handle_drag_ended`] commits.
    pub(super) fn apply_overlay_edit(&self, edit: &OverlayEdit, cx: &mut Context<Self>) -> bool {
        let Some(project) = self.project(cx) else {
            return false;
        };
        let mut applied = false;
        project.update(cx, |project, cx| {
            let Some(document) = edit.apply(project.document(cx)) else {
                return;
            };
            project.apply_document(document, edit.invalidation(), cx);
            applied = true;
        });
        if applied {
            cx.notify();
        }
        applied
    }

    pub(super) fn handle_drag_ended(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.handle_drag.take() else {
            return;
        };
        if drag.changed
            && let Some(project) = self.project(cx)
            && drag.press_edit.target_exists(project.read(cx).document(cx))
        {
            project.update(cx, |project, cx| {
                project.commit_document_if_changed(
                    project.document(cx).clone(),
                    drag.invalidation,
                    cx,
                );
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_handle_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.handle_drag.take() else {
            return;
        };
        let changed = drag.changed;
        if changed && let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.restore_document_snapshot(drag.original_document, cx);
            });
        }
        cx.notify();
    }

    /// The composition the Viewer is showing.
    pub(super) fn active_comp(&self, cx: &App) -> Option<CompId> {
        self.project(cx)?
            .read(cx)
            .active_composition(cx)
            .map(|c| c.id)
    }

    /// Press on a ruler strip (drag out a new guide) or on a guide (move it).
    ///
    /// Returns whether the press was taken. Guides are a `Select`-tool gesture:
    /// the ruler strips lie over the canvas area, and a drawing tool's press
    /// there belongs to the drawing tool.
    ///
    /// This is a panel branch rather than an [`OverlayHandle`] because neither
    /// half fits one: a ruler is panel chrome outside the composition rectangle
    /// the overlay painter knows, and a guide is a line, which the registry's
    /// radius-around-a-point hit test cannot express.
    pub(super) fn guide_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.show_guides || self.guides_locked || self.pen_session.is_some() {
            return false;
        }
        if active_tool(cx) != ravel_ui::ToolKind::Select {
            return false;
        }
        let Some(pointer) = self.comp_position(event.position) else {
            return false;
        };
        let Some(comp_id) = self.active_comp(cx) else {
            return false;
        };
        let Some(project) = self.project(cx) else {
            return false;
        };
        let document = project.read(cx).document(cx).clone();
        let Some(composition) = document.get_composition(comp_id) else {
            return false;
        };
        let existing = composition.guides.len();

        // The ruler wins over the guides under it: it is drawn on top, and it
        // is the only way to make a new one.
        let ruler = self.show_rulers.then(|| {
            guides::ruler_axis(
                self.local_position(event.position),
                self.viewport_size.get(),
            )
        });
        let (index, axis, origin, created) = match ruler.flatten() {
            Some(axis) => {
                let origin = match axis {
                    GuideAxis::Vertical => pointer.0,
                    GuideAxis::Horizontal => pointer.1,
                };
                (existing, axis, origin, true)
            }
            None => {
                let threshold = guides::GUIDE_HIT_PX * self.comp_per_pixel();
                let Some(extent) = self.comp_extent() else {
                    return false;
                };
                let Some(index) = guides::guide_at(&composition.guides, pointer, threshold, extent)
                else {
                    return false;
                };
                let guide = composition.guides[index];
                (index, guide.axis, guide.position, false)
            }
        };

        // A gesture that has not moved yet has corrected nothing: the previous
        // one's guide must not survive into this frame.
        self.snap_guides = SnapGuides::default();
        self.guide_drag = Some(GuideDrag {
            comp: comp_id,
            index,
            axis,
            origin,
            pointer_start: pointer,
            lines: self.snap_lines(Some(comp_id), &[], Some(index), cx),
            original_document: document,
            created,
            changed: false,
        });
        if created && let Some(drag) = self.guide_drag.clone() {
            self.write_guide(
                &drag,
                Some(Guide {
                    axis,
                    position: origin,
                }),
                cx,
            );
        }
        true
    }

    pub(super) fn guide_dragged(
        &mut self,
        position: Point<Pixels>,
        modifiers: DragModifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.guide_drag.clone() else {
            return;
        };
        let Some(pointer) = self.comp_position(position) else {
            return;
        };
        let raw = (
            pointer.0 - drag.pointer_start.0,
            pointer.1 - drag.pointer_start.1,
        );
        // A guide moves across itself and nowhere else, so the correction on the
        // other axis is discarded — and with it the guide line that would
        // otherwise name an alignment this gesture cannot make.
        let (rect, axes) = match drag.axis {
            GuideAxis::Vertical => (point_rect((drag.origin, 0.0)), (true, false)),
            GuideAxis::Horizontal => (point_rect((0.0, drag.origin)), (false, true)),
        };
        let snapped = self
            .snap_result(&drag.lines, Some(rect), raw, modifiers)
            .restrict(raw, axes);
        self.snap_guides = snapped.guides;
        let delta = match drag.axis {
            GuideAxis::Vertical => snapped.delta.0,
            GuideAxis::Horizontal => snapped.delta.1,
        };
        let position = drag.origin + delta;
        if !self.write_guide(
            &drag,
            Some(Guide {
                axis: drag.axis,
                position,
            }),
            cx,
        ) {
            return;
        }
        if let Some(active) = &mut self.guide_drag {
            active.changed = position != drag.origin;
        }
    }

    /// Release: a guide dropped back over a ruler is deleted, and one dropped on
    /// the picture stays. Either way the whole gesture is one undo step, and a
    /// gesture that changed nothing commits none.
    pub(super) fn guide_drag_ended(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.guide_drag.take() else {
            return;
        };
        let over_ruler = self.show_rulers
            && guides::ruler_axis(self.local_position(position), self.viewport_size.get())
                .is_some();
        if over_ruler {
            // A guide that never existed outside this gesture leaves nothing
            // behind: restore rather than commit a create-then-delete pair.
            if drag.created {
                self.restore_document(drag.original_document, cx);
                return;
            }
            if !self.write_guide(&drag, None, cx) {
                return;
            }
        } else if !drag.created && !drag.changed {
            // A guide put back where it started is not an undo step. The
            // preview already matches the committed snapshot, but applying it
            // marked the store dirty, so drop that — committing it would push
            // an identical version, and leaving it would cost the next undo on
            // nothing. Reverting keeps whatever another panel committed
            // meanwhile, which rolling back to the press-time snapshot would
            // discard.
            if let Some(project) = self.project(cx) {
                project.update(cx, |project, cx| {
                    project.revert_document(cx);
                });
            }
            cx.notify();
            return;
        }
        if let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.commit_document_if_changed(
                    project.document(cx).clone(),
                    InvalidationHint::None,
                    cx,
                );
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_guide_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.guide_drag.take() else {
            return;
        };
        self.restore_document(drag.original_document, cx);
    }

    /// Write the dragged guide into the preview document, or remove it when
    /// `guide` is `None`. Guides drive no evaluation, so the hint is `None`.
    pub(super) fn write_guide(
        &mut self,
        drag: &GuideDrag,
        guide: Option<Guide>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(project) = self.project(cx) else {
            return false;
        };
        let mut applied = false;
        project.update(cx, |project, cx| {
            let Some(document) = ravel_ui::document::update_composition(
                project.document(cx),
                drag.comp,
                |mut comp| {
                    match guide {
                        Some(guide) if drag.index < comp.guides.len() => {
                            comp.guides[drag.index] = guide;
                        }
                        Some(guide) => comp.guides.push(guide),
                        None if drag.index < comp.guides.len() => {
                            comp.guides.remove(drag.index);
                        }
                        None => {}
                    }
                    comp
                },
            ) else {
                return;
            };
            project.apply_document(document, InvalidationHint::None, cx);
            applied = true;
        });
        if applied {
            cx.notify();
        }
        applied
    }

    pub(super) fn restore_document(&mut self, snapshot: Document, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            project.update(cx, |project, cx| {
                project.restore_document_snapshot(snapshot, cx);
            });
        }
        cx.notify();
    }

    /// Drop every guide of the composition on screen, as one undo step.
    ///
    /// Refused while the guides are locked: clearing is a deletion, and the
    /// lock forbids deletions however they are reached — the menu is not a way
    /// around the pointer's refusal.
    pub(super) fn clear_guides(&mut self, cx: &mut Context<Self>) {
        if self.guides_locked {
            return;
        }
        let Some(comp) = self.active_comp(cx) else {
            return;
        };
        let Some(project) = self.project(cx) else {
            return;
        };
        project.update(cx, |project, cx| {
            // Nothing to clear is not an undo step.
            if project
                .document(cx)
                .get_composition(comp)
                .is_none_or(|composition| composition.guides.is_empty())
            {
                return;
            }
            let Some(document) =
                ravel_ui::document::update_composition(project.document(cx), comp, |mut comp| {
                    comp.guides.clear();
                    comp
                })
            else {
                return;
            };
            project.commit_document(document, InvalidationHint::None, cx);
        });
        cx.notify();
    }
}

#[cfg(test)]
pub(super) fn sample_float_param(
    node: &Node,
    key: &str,
    frame: u64,
    ctx: &EvalContext,
) -> Option<f32> {
    let param = node.parameters.iter().find(|p| p.key == key)?;
    match &param.value {
        ParameterValue::Float(v) => Some(*v),
        ParameterValue::Channel(ch) => Some(ch.evaluate(frame as f64, ctx)),
        _ => None,
    }
}

/// Sample the first two components of a vector parameter (`Channel2` or
/// `Channel3`). Geometric vectors are one parameter, so the canvas gestures
/// read a pair from a single key instead of two `_x` / `_y` Floats.
pub(super) fn sample_vec2_param(
    node: &Node,
    key: &str,
    frame: u64,
    ctx: &EvalContext,
) -> Option<(f32, f32)> {
    let param = node.parameters.iter().find(|p| p.key == key)?;
    sample_vec2_value(&param.value, frame, ctx)
}

/// The XY of a vector parameter **value** at `frame`.
///
/// Split out of [`sample_vec2_param`] so a template default — a value no node
/// carries yet — can be read the same way a stored one is.
pub(super) fn sample_vec2_value(
    value: &ParameterValue,
    frame: u64,
    ctx: &EvalContext,
) -> Option<(f32, f32)> {
    let sample =
        |ch: &ravel_core::animation::channel::AnimationChannel| ch.evaluate(frame as f64, ctx);
    match value {
        ParameterValue::Channel2(chs) => Some((sample(&chs[0]), sample(&chs[1]))),
        ParameterValue::Channel3(chs) => Some((sample(&chs[0]), sample(&chs[1]))),
        _ => None,
    }
}

pub(super) fn document_has_node(
    network: &NetworkPath,
    node: NodeId,
    project: Option<Entity<ProjectState>>,
    cx: &App,
) -> bool {
    project.is_some_and(|project| {
        ravel_ui::document::resolve_network(project.read(cx).document(cx), network)
            .is_some_and(|graph| graph.node(node).is_some())
    })
}

pub(super) fn screen_to_comp(
    local: (f32, f32),
    rect: viewport::Rect,
    comp_resolution: (u32, u32),
) -> Option<(f32, f32)> {
    if rect.width <= 0.0 || comp_resolution.0 == 0 {
        return None;
    }
    let zoom = rect.width / comp_resolution.0 as f32;
    Some(((local.0 - rect.x) / zoom, (local.1 - rect.y) / zoom))
}

/// The panel-local pixel position of a composition point: the inverse of
/// [`screen_to_comp`], and where a composition-anchored overlay label sits.
pub(super) fn comp_to_screen(
    comp: (f32, f32),
    rect: viewport::Rect,
    comp_width: u32,
) -> (f32, f32) {
    let zoom = rect.width / comp_width as f32;
    (rect.x + comp.0 * zoom, rect.y + comp.1 * zoom)
}

/// The drag modifiers of a pointer event.
///
/// Snapping is suppressed by the platform's primary modifier — Cmd on macOS,
/// Ctrl elsewhere — spelled the way the Node Editor and the Timeline already
/// spell it. Shift and Alt keep the meanings the drawing and shell gestures
/// gave them.
pub(super) fn drag_modifiers(modifiers: &Modifiers) -> DragModifiers {
    DragModifiers {
        shift: modifiers.shift,
        alt: modifiers.alt,
        primary: modifiers.platform || modifiers.control,
    }
}

/// A single composition point as a zero-sized rectangle, which is what a
/// gesture that moves one point (a drawing pointer, a shell grip) hands to
/// [`snap::snap_delta`].
pub(super) fn point_rect(point: (f32, f32)) -> CompRect {
    CompRect {
        x: point.0,
        y: point.1,
        w: 0.0,
        h: 0.0,
    }
}

/// What a shell handle drag moves, for snapping: the rectangle to align, and
/// the axes the grip's edit actually writes.
///
/// The move grip carries the whole layer, so its bbox is what aligns; the
/// scale grips and the anchor marker each move one point, so that point is.
/// Rotation is excluded: an angle has no edge to line up, and pulling the
/// grabbed corner onto a guide would silently quantise the sweep. Handles that
/// are not the layer shell's snap nothing.
pub(super) fn snap_target_for_handle(
    handle: &OverlayHandle,
    layer_rect: Option<CompRect>,
    modifiers: DragModifiers,
) -> Option<(CompRect, (bool, bool))> {
    let shell = handle.id.shell()?;
    let rect = match shell {
        ShellHandle::Position => layer_rect?,
        ShellHandle::Rotate(_) => return None,
        // Shift scales uniformly: `scale_edits` takes the larger movement and
        // applies it to both axes, which overwrites whatever a snapped axis
        // had landed on. The guide would name a line the grip then misses, so
        // the constrained gesture snaps nothing at all.
        ShellHandle::Scale(_) if modifiers.shift => return None,
        ShellHandle::Scale(_) | ShellHandle::Anchor => point_rect(handle.position),
    };
    Some((rect, shell.driven_axes()))
}

pub(super) fn rect_contains(rect: &CompRect, point: (f32, f32)) -> bool {
    point.0 >= rect.x
        && point.0 <= rect.x + rect.w
        && point.1 >= rect.y
        && point.1 <= rect.y + rect.h
}

/// The rectangle a drag between two composition points swept, normalized so
/// the extents are never negative — which is what makes a sweep to the left or
/// upwards the same rectangle as one to the right or downwards.
pub(super) fn box_rect(start: (f32, f32), current: (f32, f32)) -> CompRect {
    CompRect {
        x: start.0.min(current.0),
        y: start.1.min(current.1),
        w: (current.0 - start.0).abs(),
        h: (current.1 - start.1).abs(),
    }
}

/// Whether two closed composition rectangles meet.
///
/// **Intersection, not containment**: a box selection catches what it touches,
/// which is what makes a shape larger than the swept rectangle selectable at
/// all. Closed on the boundary, the rule [`rect_contains`] already follows, so
/// a rectangle whose edge lands exactly on a bbox's edge catches it — and a
/// zero-extent bbox (a single placed point) is catchable, which a strict
/// comparison would make impossible.
///
/// **Both rectangles are assumed normalized** (`w`, `h` >= 0), which is what
/// every caller has: the swept rectangle comes from [`box_rect`], and a bbox
/// comes from `geometry_bounds` / [`transform_rect`], both of which build their
/// extents from a min/max pass. Normalizing here would write the opposite
/// premise into the code — that a rectangle with negative extents can arrive —
/// and no such rectangle exists.
pub(super) fn rects_overlap(a: &CompRect, b: &CompRect) -> bool {
    a.x <= b.x + b.w && b.x <= a.x + a.w && a.y <= b.y + b.h && b.y <= a.y + a.h
}

/// Every node of `network` whose evaluated bbox meets `rect`.
///
/// The same bounds the outline is drawn from and the click test picks by
/// ([`node_comp_rect`]), so a sweep catches what the user can see. A node
/// whose result has not arrived has no bbox and is not caught — the mechanism's
/// "no result, no guessing" rule, which is why the release recomputes.
pub(super) fn nodes_in_box(
    ctx: &OverlayContext,
    network: &NetworkPath,
    rect: CompRect,
) -> HashSet<NodeId> {
    let Some(document) = ctx.document.as_ref() else {
        return HashSet::new();
    };
    let Some(graph) = ravel_ui::document::resolve_network(document, network) else {
        return HashSet::new();
    };
    graph
        .nodes()
        .filter(|node| {
            node_comp_rect(ctx, network, node.id).is_some_and(|bbox| rects_overlap(&bbox, &rect))
        })
        .map(|node| node.id)
        .collect()
}

/// Every layer of `comp` whose evaluated bbox meets `rect`, in layer order.
pub(super) fn layers_in_box(ctx: &OverlayContext, comp: CompId, rect: CompRect) -> Vec<LayerId> {
    let Some(document) = ctx.document.as_ref() else {
        return Vec::new();
    };
    let Some(composition) = document.get_composition(comp) else {
        return Vec::new();
    };
    composition
        .layers
        .iter()
        .filter(|layer| {
            layer_comp_rect(ctx, document, comp, layer.id)
                .is_some_and(|bbox| rects_overlap(&bbox, &rect))
        })
        .map(|layer| layer.id)
        .collect()
}

/// The node selection a released box publishes: the sweep, or its union with
/// the press-time selection when Shift started the drag.
///
/// The union is the whole point of the Shift form. The Node Editor requires
/// Shift to start its band and then publishes the band's contents alone
/// (`LOW-APP-03`), which silently drops everything the user had selected; this
/// is the same feature without that.
pub(super) fn nodes_after_box(
    initial: &HashSet<NodeId>,
    inside: HashSet<NodeId>,
    shift: bool,
) -> HashSet<NodeId> {
    if shift {
        initial.union(&inside).copied().collect()
    } else {
        inside
    }
}

/// [`nodes_after_box`] for layers, which keep click order: the press-time
/// selection first, then whatever the sweep added.
pub(super) fn layers_after_box(
    initial: &[LayerId],
    inside: &[LayerId],
    shift: bool,
) -> Vec<LayerId> {
    if !shift {
        return inside.to_vec();
    }
    let mut layers = initial.to_vec();
    for id in inside {
        if !layers.contains(id) {
            layers.push(*id);
        }
    }
    layers
}

pub(super) fn selected_body_pointer_hint(
    selected_rects: &[CompRect],
    pointer: (f32, f32),
) -> Option<ViewerPointerHint> {
    selected_rects
        .iter()
        .any(|rect| rect_contains(rect, pointer))
        .then_some(ViewerPointerHint::MovableBody)
}

/// The topmost node of `network` whose evaluated geometry contains `point`.
///
/// Driven by the same evaluated bounds the bbox is drawn from, so what the
/// pointer picks is what the outline promised — a shape node this crate has
/// never heard of is selectable, and a transformed one is picked where it
/// appears rather than where its parameters say.
pub(super) fn hit_test_shape_nodes(
    ctx: &OverlayContext,
    network: &NetworkPath,
    point: (f32, f32),
) -> Option<NodeId> {
    let document = ctx.document.as_ref()?;
    let graph = ravel_ui::document::resolve_network(document, network)?;
    let shell = layer_shell(ctx, document, network.comp, network.layer)?;
    let mut candidates: Vec<_> = graph.nodes().collect();
    candidates.sort_by_key(|node| std::cmp::Reverse(node.metadata.z));
    candidates.into_iter().find_map(|node| {
        let bounds = geometry::evaluated_bounds(ctx, network, node.id)?;
        rect_contains(&to_comp_space(&shell, bounds), point).then_some(node.id)
    })
}

/// The topmost shape node under `point` in any layer of `comp` other than
/// `active` (REQ-UI-011's v1.5 fallback).
///
/// Searched top-down, because that is the order the layers are composited in
/// (`Composition::layers` runs bottom-to-top) — so the node this picks is the
/// one drawn over the others, the rule [`hit_test_shape_nodes`] already
/// follows inside a network with `metadata.z`.
///
/// Each layer is tested through its own shell, so a rotated or scaled layer is
/// picked where it appears. What happens *after* the pick is still restricted:
/// the move and draw gestures refuse a non-identity shell (REQ-UI-011 v2), so
/// such a layer becomes selectable here without becoming editable.
///
/// A layer whose geometry has not been evaluated has no bbox and is skipped —
/// the mechanism's "no result, no guessing" rule. A layer that does not
/// composite is skipped too: [`Composition::composites`] is the compositor's
/// own rule (muted out, and non-soloed out while anything is soloed), asked
/// rather than restated, so this can never pick a shape that is not on screen.
pub(super) fn hit_test_other_layers(
    ctx: &OverlayContext,
    comp: CompId,
    active: Option<LayerId>,
    point: (f32, f32),
) -> Option<(NetworkPath, NodeId)> {
    let document = ctx.document.as_ref()?;
    let composition = document.get_composition(comp)?;
    composition
        .layers
        .iter()
        .rev()
        .filter(|layer| Some(layer.id) != active && composition.composites(layer))
        .find_map(|layer| {
            let network = NetworkPath::layer(comp, layer.id);
            let node = hit_test_shape_nodes(ctx, &network, point)?;
            Some((network, node))
        })
}

pub(super) fn selection_after_click(
    current: &HashSet<NodeId>,
    hit: Option<NodeId>,
    shift: bool,
) -> HashSet<NodeId> {
    let Some(hit) = hit else {
        return HashSet::new();
    };
    if shift {
        let mut updated = current.clone();
        if !updated.insert(hit) {
            updated.remove(&hit);
        }
        updated
    } else if current.contains(&hit) {
        current.clone()
    } else {
        HashSet::from([hit])
    }
}

/// One [`MoveOrigin`], with the node's position parameter resolved from the
/// role it declares rather than from a spelling this file knows.
pub(super) fn move_origin(
    registry: &ravel_core::registry::NodeRegistry,
    node: &Node,
    id: NodeId,
    bounds: CompRect,
    local_frame: u64,
    eval: &EvalContext,
) -> MoveOrigin {
    let declared = ravel_core::registry::position_param(registry, node);
    MoveOrigin {
        node: id,
        position: declared.cloned(),
        center: declared
            .and_then(|declared| {
                // The node's own value first. A node saved before the
                // parameter existed has none, and the evaluator placed its
                // geometry at the **template default** — so that is the
                // origin the delta is measured from. Measuring from the bbox
                // centre instead would teleport the geometry on the first
                // drag, by exactly the distance between the two.
                sample_vec2_param(node, &declared.key, local_frame, eval)
                    .or_else(|| sample_vec2_value(&declared.value, local_frame, eval))
            })
            // Only for a node that declares no position at all: nothing is
            // written for one, so this is the bbox the `points` branch or a
            // refused move reads.
            .unwrap_or((bounds.x + bounds.w * 0.5, bounds.y + bounds.h * 0.5)),
        path_points: path_points(node).map(<[ravel_core::graph::PathPoint]>::to_vec),
    }
}

/// `node` with the drag's `delta` applied: a `points` offset when it carries a
/// path, otherwise a write to `position` — the parameter its template declares
/// as its position. A node with neither does not move.
///
/// `position` is the **template's** declaration, so a node saved before that
/// parameter existed is moved too: the parameter is inserted rather than
/// looked up and missed, which is what `bind_media_asset_id` already does on
/// the production edit path (`ravel-ui/src/document.rs`). An undo restores
/// the document snapshot, so the inserted parameter goes away with it.
pub(super) fn moved_shape_node(
    node: &Node,
    position: Option<&Parameter>,
    origin: (f32, f32),
    original_path: Option<&[PathPoint]>,
    delta: (f32, f32),
    local_frame: u64,
) -> Option<Node> {
    let mut updated = node.clone();
    if let Some(parameter) = updated
        .parameters
        .iter_mut()
        .find(|param| param.key == ravel_nodes::keys::PARAM_POINTS)
        && let ParameterValue::PathPoints(points) = &mut parameter.value
    {
        let original = original_path?;
        if points.len() != original.len() {
            return None;
        }
        points.clone_from_slice(original);
        for point in points {
            offset_vec2(&mut point.p, delta);
        }
        return Some(updated);
    }
    let declared = position?;
    // Edited against the node's own value when it has one, so keyframes and
    // expressions survive, and against the template default when it does
    // not, which is where the geometry already sat.
    let existing = updated
        .parameters
        .iter()
        .find(|param| param.key == declared.key)
        .map_or(&declared.value, |param| &param.value);
    let value = edited_vector_param(
        existing,
        &[origin.0 + delta.0, origin.1 + delta.1],
        Some(local_frame),
    )?;
    match updated
        .parameters
        .iter_mut()
        .find(|param| param.key == declared.key)
    {
        Some(parameter) => parameter.value = value,
        None => updated.parameters.push(Parameter {
            key: declared.key.clone(),
            value,
        }),
    }
    Some(updated)
}

pub(super) fn offset_vec2(value: &mut Vec2, delta: (f32, f32)) {
    value.0 += delta.0;
    value.1 += delta.1;
}

pub(super) fn path_points(node: &Node) -> Option<&[PathPoint]> {
    node.parameters
        .iter()
        .find(|param| param.key == ravel_nodes::keys::PARAM_POINTS)
        .and_then(|param| match &param.value {
            ParameterValue::PathPoints(points) => Some(points.as_slice()),
            _ => None,
        })
}

pub(super) fn path_closed(node: &Node) -> bool {
    node.parameters
        .iter()
        .find(|param| param.key == ravel_nodes::keys::PARAM_CLOSED)
        .is_some_and(|param| matches!(&param.value, ParameterValue::Bool(true)))
}

pub(super) fn corner_path_point(position: (f32, f32)) -> PathPoint {
    PathPoint {
        p: Vec2(position.0, position.1),
        in_tan: Vec2(0.0, 0.0),
        out_tan: Vec2(0.0, 0.0),
    }
}

pub(super) fn smooth_path_point(anchor: (f32, f32), handle: (f32, f32)) -> PathPoint {
    let tangent = (handle.0 - anchor.0, handle.1 - anchor.1);
    PathPoint {
        p: Vec2(anchor.0, anchor.1),
        in_tan: Vec2(-tangent.0, -tangent.1),
        out_tan: Vec2(tangent.0, tangent.1),
    }
}

pub(super) fn distance_squared(a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    dx * dx + dy * dy
}

pub(super) fn pen_should_close(points: &[PathPoint], pointer: (f32, f32), radius: f32) -> bool {
    points.len() >= 2
        && points.first().is_some_and(|point| {
            distance_squared((point.p.0, point.p.1), pointer) <= radius * radius
        })
}

pub(super) fn pen_close_pointer_hint(
    points: &[PathPoint],
    pointer: (f32, f32),
    radius: f32,
) -> Option<ViewerPointerHint> {
    pen_should_close(points, pointer, radius).then_some(ViewerPointerHint::PenClose)
}

/// How far a point's two tangents may miss being reflections of each other
/// and still count as one smooth handle, as a fraction of the longer arm.
///
/// Relative rather than absolute because these are f32 composition units: at
/// the ~10^4 magnitudes a 4K composition reaches, one ulp is already ~10^-3,
/// so a fixed epsilon would call a large symmetric handle asymmetric. A
/// thousandth of a percent of the arm is far below the width of the line the
/// handle is drawn as, and far above the rounding a save / load round trip can
/// introduce.
pub(super) const TANGENT_SYMMETRY_TOLERANCE: f32 = 1e-4;

/// Whether a point's tangents form one smooth handle: two arms pointing
/// opposite ways.
///
/// Read off the values, with no flag stored anywhere — a point that *is*
/// symmetric behaves as smooth and a point that is not behaves as split, so
/// there is nothing to persist, migrate, or keep in sync with the geometry
/// (the decision `M5-ux/viewer-tool-extensions.md` records).
///
/// A point with no tangents at all (a corner the pen placed) is not smooth: it
/// has no arms to mirror, and the overlay draws neither handle for it.
pub(super) fn tangents_are_symmetric(point: &PathPoint) -> bool {
    let origin = (0.0, 0.0);
    let sum = (
        point.in_tan.0 + point.out_tan.0,
        point.in_tan.1 + point.out_tan.1,
    );
    let reach = distance_squared((point.in_tan.0, point.in_tan.1), origin)
        .max(distance_squared((point.out_tan.0, point.out_tan.1), origin))
        .sqrt();
    reach > 0.0 && distance_squared(sum, origin).sqrt() <= reach * TANGENT_SYMMETRY_TOLERANCE
}

/// The path with one handle of `index` moved by `delta`.
///
/// A tangent of a smooth point carries its opposite arm with it, mirrored, so
/// the curve stays smooth through the anchor; `separate` (the `Alt` modifier)
/// moves the grabbed arm alone. A point whose arms are already not
/// reflections is *already* split, so it moves one arm whatever `separate`
/// says — which is what makes `Alt` a one-way operation rather than a mode:
/// the first `Alt` drag breaks the symmetry, and every later drag of that
/// point is independent because the values say so.
///
/// The **delta** is mirrored, not the value: a point that was only nearly
/// symmetric keeps its own arms rather than being silently squared up, and a
/// drag back to the press point restores exactly what was there — which is
/// what lets a zero-delta release skip both the commit and the revert.
pub(super) fn edited_path_points(
    original: &[PathPoint],
    index: usize,
    handle: PathHandleKind,
    delta: (f32, f32),
    separate: bool,
) -> Vec<PathPoint> {
    let mut points = original.to_vec();
    let Some(point) = points.get_mut(index) else {
        return points;
    };
    // Judged on the press-time values (`original`), which is also the frame
    // the delta is measured from: a drag cannot argue itself out of the
    // symmetry it started with, half way through.
    let mirror = !separate && tangents_are_symmetric(point);
    let opposite = (-delta.0, -delta.1);
    match handle {
        PathHandleKind::Point => {
            offset_vec2(&mut point.p, delta);
        }
        PathHandleKind::InTangent => {
            offset_vec2(&mut point.in_tan, delta);
            if mirror {
                offset_vec2(&mut point.out_tan, opposite);
            }
        }
        PathHandleKind::OutTangent => {
            offset_vec2(&mut point.out_tan, delta);
            if mirror {
                offset_vec2(&mut point.in_tan, opposite);
            }
        }
    }
    points
}

// ---------------------------------------------------------------------------
// Path point insertion and removal (REQ-UI-011 v1.5)
// ---------------------------------------------------------------------------

/// Samples per segment the segment hit test walks.
///
/// The closest point on a cubic is a fifth-degree root problem, and solving it
/// would buy nothing here: the insertion **splits** the curve at the parameter
/// this returns, so the shape is preserved exactly whatever `t` comes out —
/// `t` only decides where along the curve the new point lands. 32 steps put
/// that within a fraction of the handle drawn on it.
pub(super) const PATH_SEGMENT_SAMPLES: usize = 32;

/// Which point of a path a press within `radius` grabs: the nearest one, so
/// two points closer together than the radius still resolve to the one under
/// the pointer.
pub(super) fn path_point_at(
    points: &[PathPoint],
    pointer: (f32, f32),
    radius: f32,
) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .map(|(index, point)| (index, distance_squared((point.p.0, point.p.1), pointer)))
        .filter(|(_, distance)| *distance <= radius * radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Anchor index pairs of every segment of a path, in drawing order. A closed
/// path has one more: the one back to the start.
pub(super) fn path_segment_indices(len: usize, closed: bool) -> Vec<(usize, usize)> {
    if len < 2 {
        return Vec::new();
    }
    let mut segments: Vec<_> = (0..len - 1).map(|index| (index, index + 1)).collect();
    if closed {
        segments.push((len - 1, 0));
    }
    segments
}

/// One cubic segment of a path: the two anchors and, between them, the two
/// control points their tangents place.
type PathSegment = [(f32, f32); 4];

/// The cubic between two anchors of a path.
pub(super) fn path_segment(points: &[PathPoint], from: usize, to: usize) -> PathSegment {
    let (a, b) = (&points[from], &points[to]);
    [
        (a.p.0, a.p.1),
        (a.p.0 + a.out_tan.0, a.p.1 + a.out_tan.1),
        (b.p.0 + b.in_tan.0, b.p.1 + b.in_tan.1),
        (b.p.0, b.p.1),
    ]
}

pub(super) fn lerp_point(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// de Casteljau's construction at `t`: the two cubics the segment splits into.
///
/// A split, not a re-fit. The two halves trace exactly the curve the original
/// traced — which is what makes inserting a point leave the shape alone.
/// Deriving the new tangents from the neighbouring anchors instead (the
/// obvious shortcut) moves the curve.
///
/// The construction's last point is also the curve's value at `t`, which is
/// how the hit test below evaluates it: one formula, so the point a press
/// lands on and the point it inserts cannot disagree.
pub(super) fn split_cubic(segment: &PathSegment, t: f32) -> (PathSegment, PathSegment) {
    let a = lerp_point(segment[0], segment[1], t);
    let b = lerp_point(segment[1], segment[2], t);
    let c = lerp_point(segment[2], segment[3], t);
    let d = lerp_point(a, b, t);
    let e = lerp_point(b, c, t);
    let f = lerp_point(d, e, t);
    ([segment[0], a, d, f], [f, e, c, segment[3]])
}

/// The point on a path segment at `t`.
pub(super) fn cubic_at(segment: &PathSegment, t: f32) -> (f32, f32) {
    split_cubic(segment, t).0[3]
}

/// The segment a press within `radius` landed on, and how far along it.
pub(super) fn path_segment_at(
    points: &[PathPoint],
    closed: bool,
    pointer: (f32, f32),
    radius: f32,
) -> Option<(usize, usize, f32)> {
    let mut best: Option<((usize, usize, f32), f32)> = None;
    for (from, to) in path_segment_indices(points.len(), closed) {
        let segment = path_segment(points, from, to);
        for step in 0..=PATH_SEGMENT_SAMPLES {
            let t = step as f32 / PATH_SEGMENT_SAMPLES as f32;
            let distance = distance_squared(cubic_at(&segment, t), pointer);
            if distance <= radius * radius && best.is_none_or(|(_, closest)| distance < closest) {
                best = Some(((from, to, t), distance));
            }
        }
    }
    best.map(|(hit, _)| hit)
}

/// The path with a point inserted where a press within `radius` landed on it,
/// or `None` when the press was not on the path.
///
/// The curve is unchanged: both neighbours' facing tangents are rewritten to
/// the halves [`split_cubic`] produced, so the two segments together trace
/// what the one segment traced.
pub(super) fn path_with_inserted_point(
    points: &[PathPoint],
    closed: bool,
    pointer: (f32, f32),
    radius: f32,
) -> Option<Vec<PathPoint>> {
    let (from, to, t) = path_segment_at(points, closed, pointer, radius)?;
    let (left, right) = split_cubic(&path_segment(points, from, to), t);
    let anchor = left[3];
    let mut points = points.to_vec();
    points[from].out_tan = Vec2(left[1].0 - left[0].0, left[1].1 - left[0].1);
    points[to].in_tan = Vec2(right[2].0 - right[3].0, right[2].1 - right[3].1);
    // `from + 1` is the end of the list for the closing segment, which is
    // exactly where a point between the last anchor and the first belongs.
    points.insert(
        from + 1,
        PathPoint {
            p: Vec2(anchor.0, anchor.1),
            in_tan: Vec2(left[2].0 - anchor.0, left[2].1 - anchor.1),
            out_tan: Vec2(right[1].0 - anchor.0, right[1].1 - anchor.1),
        },
    );
    Some(points)
}

/// The path with the point at `index` removed, or `None` when the path cannot
/// spare it.
///
/// The neighbours keep their own tangents untouched. The curve across the gap
/// changes — it has to, one of its ends is gone — but nothing else about the
/// shape does, so re-inserting a point restores the neighbourhood instead of
/// leaving the user to re-sculpt it.
///
/// Two points are the least a path can be (the pen discards a one-point
/// session for the same reason), so a path down to two refuses.
pub(super) fn path_without_point(points: &[PathPoint], index: usize) -> Option<Vec<PathPoint>> {
    if points.len() <= 2 || index >= points.len() {
        return None;
    }
    let mut points = points.to_vec();
    points.remove(index);
    Some(points)
}

pub(super) fn custom_path_node(mut node: Node, points: Vec<PathPoint>, closed: bool) -> Node {
    for parameter in &mut node.parameters {
        match parameter.key.as_str() {
            ravel_nodes::keys::PARAM_POINTS => {
                parameter.value = ParameterValue::PathPoints(points.clone())
            }
            ravel_nodes::keys::PARAM_CLOSED => parameter.value = ParameterValue::Bool(closed),
            _ => {}
        }
    }
    node
}

// ---------------------------------------------------------------------------
// Shape drawing tools (REQ-UI-011 unit 5)
// ---------------------------------------------------------------------------

/// Map a comp-space drag to shape extents. Plain drag stretches corner to
/// corner, Shift constrains to a square/circle, Alt draws from the center
/// outward (the drag start becomes the center).
pub(super) fn drag_geometry(
    start: (f32, f32),
    current: (f32, f32),
    shift: bool,
    alt: bool,
) -> DragGeometry {
    let dx = current.0 - start.0;
    let dy = current.1 - start.1;
    if alt {
        let half = if shift {
            let m = dx.abs().max(dy.abs());
            (m, m)
        } else {
            (dx.abs(), dy.abs())
        };
        DragGeometry {
            center: start,
            half,
        }
    } else {
        let end = if shift {
            let m = dx.abs().max(dy.abs());
            // A zero-delta axis still needs a stable nonzero direction, or an
            // axis-aligned Shift drag would collapse that axis to zero.
            let (sx, sy) = (
                if dx < 0.0 { -1.0 } else { 1.0 },
                if dy < 0.0 { -1.0 } else { 1.0 },
            );
            (start.0 + m * sx, start.1 + m * sy)
        } else {
            current
        };
        DragGeometry {
            center: ((start.0 + end.0) * 0.5, (start.1 + end.1) * 0.5),
            half: (
                ((end.0 - start.0) * 0.5).abs(),
                ((end.1 - start.1) * 0.5).abs(),
            ),
        }
    }
}

/// Map a comp-space drag to the extents of a radially symmetric shape: the
/// press point is the centre and the drag distance is the outer radius
/// (`TOOLX-4`).
///
/// Not [`drag_geometry`]: a polygon or a star drawn corner to corner would move
/// its own centre on every pointer move, so the shape would jump around under
/// the cursor instead of growing out of the press. Both components carry the
/// same radius, which is what makes the degenerate check below apply unchanged.
///
/// Shift and Alt carry no meaning here — the shape is already centred on the
/// press, and constraining the *angle* means dragging a rotation parameter,
/// which this unit does not do.
pub(super) fn radial_drag_geometry(start: (f32, f32), current: (f32, f32)) -> DragGeometry {
    let radius = (current.0 - start.0).hypot(current.1 - start.1);
    DragGeometry {
        center: start,
        half: (radius, radius),
    }
}

/// A drag with a zero extent on either axis creates nothing: the resulting
/// shape would be invisible.
///
/// The finiteness check is not defensive noise. Pointer positions reach this
/// through `screen_to_comp`, which divides by the viewport rectangle's width;
/// a panel whose width has collapsed, or an explicit zoom that has degenerated,
/// can hand a drag `Inf` or `NaN` coordinates, and `radial_drag_geometry`'s
/// `hypot` propagates both. A committed shape with a `NaN` extent then feeds a
/// `NaN` bbox into the hit test and the overlays, which is the class of bug
/// `TOOLX-2` explicitly deferred — so it is stopped here instead.
///
/// This is the one funnel every drawing tool passes through (rect, ellipse and
/// both radial tools), which is why the check lives here and not in the
/// callers.
///
/// `<= 0.0` rather than `== 0.0`: neither producer emits a negative extent
/// today (`abs` and `hypot`), but a guard must not narrow its own precondition.
pub(super) fn drag_geometry_degenerate(geo: DragGeometry) -> bool {
    !geo.center.0.is_finite()
        || !geo.center.1.is_finite()
        || !geo.half.0.is_finite()
        || !geo.half.1.is_finite()
        || geo.half.0 <= 0.0
        || geo.half.1 <= 0.0
}

/// The parameter writes that turn a freshly created shape node into the drag
/// geometry (rect takes full extents, ellipse takes radii).
pub(super) fn drawn_shape_params(
    kind: ShapeDrawKind,
    geo: DragGeometry,
) -> BTreeMap<String, ParamInput> {
    use ravel_nodes::keys;
    let mut values = vec![(
        keys::PARAM_CENTER,
        ParamInput::Vector(vec![geo.center.0, geo.center.1]),
    )];
    match kind {
        ShapeDrawKind::Rect => {
            values.push((keys::PARAM_WIDTH, ParamInput::Float(geo.half.0 * 2.0)));
            values.push((keys::PARAM_HEIGHT, ParamInput::Float(geo.half.1 * 2.0)));
        }
        ShapeDrawKind::Ellipse => {
            values.push((
                keys::PARAM_RADIUS,
                ParamInput::Vector(vec![geo.half.0, geo.half.1]),
            ));
        }
        // Only the outer radius: the side / point count and the star's inner
        // radius keep the registry defaults and are adjusted in Properties
        // after the shape is committed (`TOOLX-4`).
        ShapeDrawKind::Polygon => {
            values.push((keys::PARAM_RADIUS, ParamInput::Float(geo.half.0)));
        }
        ShapeDrawKind::Star => {
            values.push((keys::PARAM_OUTER_RADIUS, ParamInput::Float(geo.half.0)));
        }
    }
    values
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

/// Overwrite a node's parameters with the drag geometry, with the write rules
/// of the edit layer (a constant channel stays a channel). A key the node does
/// not have is skipped.
pub(super) fn drawn_shape_node(mut node: Node, kind: ShapeDrawKind, geo: DragGeometry) -> Node {
    for (key, value) in drawn_shape_params(kind, geo) {
        if let Some(param) = node.parameters.iter_mut().find(|p| p.key == key)
            && let Some(written) = edited_param_value(&param.value, &value, None, None)
        {
            param.value = written;
        }
    }
    node
}

/// Wiring target for a freshly drawn shape: the `geometry` input of a
/// rasterize node with no incoming edge. `Graph::nodes` iterates a hash map,
/// so candidates are ordered by node id for a deterministic pick. When every
/// rasterize input is occupied the shape is left unwired (REQ-UI-011: no
/// implicit merge insertion, no edge replacement).
pub(super) fn free_rasterize_geometry_input(graph: &Graph) -> Option<(NodeId, InputPortIndex)> {
    let mut candidates: Vec<_> = graph
        .nodes()
        .filter(|node| node.type_key == ravel_nodes::keys::TYPE_IMAGE_RASTERIZE)
        .collect();
    candidates.sort_by_key(|node| node.id.raw());
    candidates.into_iter().find_map(|node| {
        let index = node
            .inputs
            .iter()
            .position(|port| port.name == ravel_nodes::keys::PORT_GEOMETRY)?;
        let port = InputPortIndex(index as u32);
        let occupied = graph
            .edges()
            .any(|edge| edge.target == node.id && edge.target_port == port);
        (!occupied).then_some((node.id, port))
    })
}

/// Where a node drawn into `graph` goes: the conventional offset from the
/// rasterize it wires into (matching the Shape layer template layout), else the
/// origin.
pub(super) fn drawn_node_position(
    graph: &Graph,
    target: Option<(NodeId, InputPortIndex)>,
) -> (f32, f32) {
    target
        .and_then(|(id, _)| graph.node(id))
        .map(|rasterize| {
            (
                rasterize.metadata.position.0 - 240.0,
                rasterize.metadata.position.1 + 180.0,
            )
        })
        .unwrap_or((0.0, 0.0))
}

/// Add a node of `type_key` with `params` to the network at `path` and wire
/// its `output` into `target`, as one edit-layer batch (on top of the z stack).
pub(super) fn add_wired_node(
    doc: &Document,
    path: &NetworkPath,
    registry: &ravel_core::registry::NodeRegistry,
    type_key: &str,
    params: BTreeMap<String, ParamInput>,
    target: Option<(NodeId, InputPortIndex)>,
) -> Option<(Document, NodeId)> {
    use ravel_core::edit::{Created, EditContext, EditOp, Endpoint, NodeRef, PortRef};
    let graph = ravel_ui::document::resolve_network(doc, path)?;
    let alias = "drawn".to_string();
    let mut ops = vec![EditOp::AddNode {
        path: path.clone().into(),
        type_key: type_key.to_string(),
        position: Some(drawn_node_position(graph, target)),
        params,
        alias: Some(alias.clone()),
    }];
    if let Some((target, target_port)) = target {
        ops.push(EditOp::Connect {
            path: path.clone().into(),
            from: Endpoint {
                node: NodeRef::Alias(alias),
                port: PortRef::Name(ravel_nodes::keys::PORT_OUTPUT.to_string()),
            },
            to: Endpoint {
                node: NodeRef::Id(target),
                port: PortRef::Index(target_port.0),
            },
        });
    }
    let cx = EditContext {
        registry,
        local_frame: None,
        allow_driven_overwrite: false,
    };
    let applied = ravel_core::edit::apply_batch(doc, &ops, &cx).ok()?;
    let node = applied.created.iter().find_map(|c| match c {
        Created::Node(id) => Some(*id),
        _ => None,
    })?;
    Some((applied.document, node))
}

/// Add a drawn shape or path node to the network at `path`, wiring its
/// output to a free rasterize geometry input when available.
pub(super) fn add_drawn_wired_node(
    doc: &Document,
    path: &NetworkPath,
    registry: &ravel_core::registry::NodeRegistry,
    type_key: &str,
    params: BTreeMap<String, ParamInput>,
) -> Option<(Document, NodeId)> {
    let target = free_rasterize_geometry_input(ravel_ui::document::resolve_network(doc, path)?);
    add_wired_node(doc, path, registry, type_key, params, target)
}

/// Add a drawn shape node to the network at `path` and auto-wire its
/// geometry output to a free rasterize geometry input, if one exists.
pub(super) fn create_drawn_shape(
    doc: &Document,
    path: &NetworkPath,
    registry: &ravel_core::registry::NodeRegistry,
    kind: ShapeDrawKind,
    geo: DragGeometry,
) -> Option<(Document, NodeId)> {
    add_drawn_wired_node(
        doc,
        path,
        registry,
        kind.type_key(),
        drawn_shape_params(kind, geo),
    )
}

/// Stack a Shape template layer on `comp` through the edit layer.
pub(super) fn add_shape_layer(
    doc: &Document,
    comp: ravel_core::id::CompId,
    registry: &ravel_core::registry::NodeRegistry,
) -> Option<(Document, ravel_core::id::LayerId)> {
    use ravel_core::edit::{CompRef, Created, EditContext, EditOp};
    let op = EditOp::AddLayer {
        comp: CompRef::Id(comp),
        template: "shape".to_string(),
        alias: None,
    };
    let cx = EditContext {
        registry,
        local_frame: None,
        allow_driven_overwrite: false,
    };
    match ravel_core::edit::apply(doc, &op, &cx) {
        Ok(applied) => {
            let layer = applied.created.iter().find_map(|c| match c {
                Created::Layer(id) => Some(*id),
                _ => None,
            })?;
            Some((applied.document, layer))
        }
        Err(err) => {
            tracing::error!(%err, code = err.code(), "adding the shape layer failed");
            None
        }
    }
}

/// Shared helper for auto-creating a Shape template layer and installing a
/// drawn shape or custom-path node in place of its placeholder generator.
pub(super) fn create_shape_layer_with(
    doc: &Document,
    comp: ravel_core::id::CompId,
    registry: &ravel_core::registry::NodeRegistry,
    replace_placeholder: impl FnOnce(
        &Document,
        &NetworkPath,
        &Graph,
        NodeId,
    ) -> Option<(Document, NodeId)>,
) -> Option<(Document, NetworkPath, NodeId)> {
    let (doc, layer) = add_shape_layer(doc, comp, registry)?;
    let path = NetworkPath::layer(comp, layer);
    let graph = ravel_ui::document::resolve_network(&doc, &path)?.clone();
    let placeholder = graph
        .nodes()
        .find(|node| {
            node.type_key
                .starts_with(ravel_nodes::keys::SHAPE_TYPE_PREFIX)
        })?
        .id;
    let (doc, node) = replace_placeholder(&doc, &path, &graph, placeholder)?;
    Some((doc, path, node))
}

/// Auto-create a Shape template layer for a drawing gesture and make the
/// drawn shape its wired content: the template's placeholder generator is
/// repurposed when it matches the drawn type, otherwise removed (its edges
/// with it) so the drawn node takes the freed rasterize geometry input.
pub(super) fn create_layer_with_drawn_shape(
    doc: &Document,
    comp: ravel_core::id::CompId,
    registry: &ravel_core::registry::NodeRegistry,
    kind: ShapeDrawKind,
    geo: DragGeometry,
) -> Option<(Document, NetworkPath, NodeId)> {
    create_shape_layer_with(doc, comp, registry, |doc, path, graph, placeholder| {
        if graph.node(placeholder)?.type_key == kind.type_key() {
            let node = graph.node(placeholder)?;
            let updated = drawn_shape_node(node.as_ref().clone(), kind, geo);
            let graph = graph.clone().replace_node(Arc::new(updated));
            let doc = ravel_ui::document::replace_network(doc, path, graph)?;
            Some((doc, placeholder))
        } else {
            let graph = graph.clone().remove_node(placeholder).ok()?;
            let doc = ravel_ui::document::replace_network(doc, path, graph)?;
            create_drawn_shape(&doc, path, registry, kind, geo)
        }
    })
}

pub(super) fn create_custom_path(
    doc: &Document,
    path: &NetworkPath,
    registry: &ravel_core::registry::NodeRegistry,
    points: Vec<PathPoint>,
) -> Option<(Document, NodeId)> {
    let (doc, node_id) = add_drawn_wired_node(
        doc,
        path,
        registry,
        ravel_nodes::keys::TYPE_SHAPE_CUSTOM_PATH,
        BTreeMap::new(),
    )?;
    // `ParamInput` carries no path points, so they are written onto the node
    // the edit layer just made.
    let graph = ravel_ui::document::resolve_network(&doc, path)?;
    let node = custom_path_node(graph.node(node_id)?.as_ref().clone(), points, false);
    let graph = graph.clone().replace_node(Arc::new(node));
    let doc = ravel_ui::document::replace_network(&doc, path, graph)?;
    Some((doc, node_id))
}

pub(super) fn create_layer_with_custom_path(
    doc: &Document,
    comp: ravel_core::id::CompId,
    registry: &ravel_core::registry::NodeRegistry,
    points: Vec<PathPoint>,
) -> Option<(Document, NetworkPath, NodeId)> {
    create_shape_layer_with(doc, comp, registry, |doc, path, graph, placeholder| {
        let graph = graph.clone().remove_node(placeholder).ok()?;
        let doc = ravel_ui::document::replace_network(doc, path, graph)?;
        create_custom_path(&doc, path, registry, points)
    })
}

/// The compositing chain transform of `layer`, at the context's frame.
pub(super) fn layer_shell(
    ctx: &OverlayContext,
    document: &Document,
    comp: CompId,
    layer: LayerId,
) -> Option<Affine> {
    let (resolution, playback) = (ctx.resolution?, ctx.playback?);
    let composition = document.get_composition(comp)?;
    let layer = composition.get_layer(layer)?;
    let eval = EvalContext::new(playback.frame, playback.fps, resolution);
    Some(world_matrix(composition, layer, &eval))
}

pub(super) fn to_comp_space(shell: &Affine, rect: CompRect) -> CompRect {
    if shell.is_identity() {
        rect
    } else {
        transform_rect(&rect, shell)
    }
}

/// Comp-space bounds of one node's **evaluated** geometry: the extent the
/// evaluator produced, put through the owning layer's compositing chain.
///
/// `None` while the result has not arrived, when the node produced something
/// that is not a geometry, and when the geometry places nothing. Deliberately
/// not backed by a parameter reading: mixing the two would make a bbox jump
/// from an estimate to the truth on the frame the evaluation lands.
pub(super) fn node_comp_rect(
    ctx: &OverlayContext,
    network: &NetworkPath,
    node: NodeId,
) -> Option<CompRect> {
    let bounds = geometry::evaluated_bounds(ctx, network, node)?;
    let document = ctx.document.as_ref()?;
    Some(to_comp_space(
        &layer_shell(ctx, document, network.comp, network.layer)?,
        bounds,
    ))
}

pub(super) fn transform_rect(r: &CompRect, m: &Affine) -> CompRect {
    let corners = [
        (r.x, r.y),
        (r.x + r.w, r.y),
        (r.x, r.y + r.h),
        (r.x + r.w, r.y + r.h),
    ];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in corners {
        let (tx, ty) = m.apply(x, y);
        min_x = min_x.min(tx);
        min_y = min_y.min(ty);
        max_x = max_x.max(tx);
        max_y = max_y.max(ty);
    }
    CompRect {
        x: min_x,
        y: min_y,
        w: max_x - min_x,
        h: max_y - min_y,
    }
}

pub(super) fn union_rect(a: CompRect, b: CompRect) -> CompRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    CompRect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

/// The geometry nodes of a network whose result nothing else in that network
/// consumes as geometry — what the layer actually draws.
///
/// The last node of a chain, not every node in it: `shape.rect →
/// geometry.transform → rasterize` places one shape, and unioning both the
/// pre- and post-transform extents would outline a rectangle the layer never
/// shows. `rasterize` consumes the geometry but produces a frame, so the
/// transform stays terminal; `geometry.transform` produces geometry, so the
/// rect it consumes drops out.
pub(super) fn terminal_geometry_nodes(graph: &Graph) -> Vec<NodeId> {
    let geometry = ravel_core::id::DataTypeId::GEOMETRY;
    let produces_geometry = |id: NodeId| {
        graph
            .node(id)
            .is_some_and(|node| node.outputs.iter().any(|port| port.data_type == geometry))
    };
    // Which port an edge leaves by, not merely which node. A multi-output node
    // whose *other* port feeds a geometry operator — a scalar driving a
    // `geometry.transform` parameter, say — still places its own geometry, and
    // ignoring the port index dropped it from the layer's bbox entirely.
    //
    // A port index the node does not declare reads as no port at all, the same
    // boundary `PortRecord::extract` draws: an edge left over from an earlier
    // interface must not resolve to a neighbouring port's type.
    let leaves_a_geometry_port = |edge: &ravel_core::graph::Edge| {
        graph
            .node(edge.source)
            .and_then(|node| node.outputs.get(edge.source_port.0 as usize))
            .is_some_and(|port| port.data_type == geometry)
    };
    graph
        .nodes()
        .filter(|node| produces_geometry(node.id))
        .filter(|node| {
            !graph.edges().any(|edge| {
                edge.source == node.id
                    && leaves_a_geometry_port(edge)
                    && produces_geometry(edge.target)
            })
        })
        .map(|node| node.id)
        .collect()
}

/// [`terminal_geometry_nodes`] of a network named by path.
pub(super) fn terminal_geometry_nodes_of(
    ctx: &OverlayContext,
    network: &NetworkPath,
) -> Vec<NodeId> {
    ctx.document
        .as_ref()
        .and_then(|document| ravel_ui::document::resolve_network(document, network))
        .map(terminal_geometry_nodes)
        .unwrap_or_default()
}

/// The nodes of a layer's own network that a layer-level move drags: those
/// with an evaluated geometry. Nested subnets are not descended into — their
/// parameters are not addressable from the layer network, so a drag could not
/// write them.
pub(super) fn layer_geometry_nodes(ctx: &OverlayContext, network: &NetworkPath) -> Vec<NodeId> {
    let Some(document) = ctx.document.as_ref() else {
        return Vec::new();
    };
    let Some(graph) = ravel_ui::document::resolve_network(document, network) else {
        return Vec::new();
    };
    graph
        .nodes()
        .map(|node| node.id)
        .filter(|id| geometry::evaluated_bounds(ctx, network, *id).is_some())
        .collect()
}

/// Comp-space bounds of a whole layer: the union of the extents its terminal
/// geometry nodes evaluated to, put through the layer's compositing chain
/// transform (REQ-UI-013 multi-selection).
///
/// `None` until the evaluation lands, and `None` for a layer that places no
/// geometry at all — a media or effects-only network has nothing to measure,
/// so it gets no bbox rather than a guessed one.
pub(super) fn layer_comp_rect(
    ctx: &OverlayContext,
    document: &Document,
    comp: CompId,
    layer: LayerId,
) -> Option<CompRect> {
    let network = NetworkPath::layer(comp, layer);
    let graph = ravel_ui::document::resolve_network(document, &network)?;
    let bounds = terminal_geometry_nodes(graph)
        .into_iter()
        .filter_map(|node| geometry::evaluated_bounds(ctx, &network, node))
        .reduce(union_rect)?;
    Some(to_comp_space(
        &layer_shell(ctx, document, comp, layer)?,
        bounds,
    ))
}

/// One bbox per selected layer that has measurable geometry, in selection order.
pub(super) fn layer_selection_comp_rects(ctx: &OverlayContext) -> Vec<CompRect> {
    let (Some(comp), Some(document)) = (ctx.layer_selection.comp(), ctx.document.as_ref()) else {
        return Vec::new();
    };
    ctx.layer_selection
        .layers()
        .iter()
        .filter_map(|layer| layer_comp_rect(ctx, document, comp, *layer))
        .collect()
}

pub(super) fn selection_comp_rects(ctx: &OverlayContext) -> Vec<CompRect> {
    let Some(selection) = ctx.selection.as_ref() else {
        return Vec::new();
    };
    let Some(network) = selection.path.as_ref() else {
        return Vec::new();
    };
    let mut ids: Vec<_> = selection.nodes.iter().copied().collect();
    // The set has no order of its own and the rects are compared positionally
    // in tests and unioned in production; sorting keeps both deterministic.
    ids.sort_by_key(|id| id.raw());
    ids.into_iter()
        .filter_map(|id| node_comp_rect(ctx, network, id))
        .collect()
}

pub(super) fn selected_path_overlay(
    selection: &CanvasSelection,
    document: &Document,
    frame: u64,
    fps: FrameRate,
    comp_resolution: (u32, u32),
) -> Option<PathOverlay> {
    let path = selection.path.as_ref()?;
    let selected: Vec<_> = selection.nodes.iter().copied().collect();
    let [node_id] = selected.as_slice() else {
        return None;
    };
    let node_id = *node_id;
    let comp = document.get_composition(path.comp)?;
    let layer = comp.get_layer(path.layer)?;
    let graph = ravel_ui::document::resolve_network(document, path)?;
    let node = graph.node(node_id)?;
    let points = path_points(node)?;
    let ctx = EvalContext::new(frame, fps, comp_resolution);
    let shell = world_matrix(comp, layer, &ctx);
    Some(PathOverlay {
        points: points
            .iter()
            .map(|point| transform_path_point(*point, &shell))
            .collect(),
        closed: path_closed(node),
        shell_identity: shell.is_identity(),
    })
}

pub(super) fn transform_point(point: (f32, f32), transform: &Affine) -> (f32, f32) {
    transform.apply(point.0, point.1)
}

pub(super) fn transform_path_point(point: PathPoint, transform: &Affine) -> PathPoint {
    let anchor = transform_point((point.p.0, point.p.1), transform);
    let incoming = transform_point(
        (point.p.0 + point.in_tan.0, point.p.1 + point.in_tan.1),
        transform,
    );
    let outgoing = transform_point(
        (point.p.0 + point.out_tan.0, point.p.1 + point.out_tan.1),
        transform,
    );
    PathPoint {
        p: Vec2(anchor.0, anchor.1),
        in_tan: Vec2(incoming.0 - anchor.0, incoming.1 - anchor.1),
        out_tan: Vec2(outgoing.0 - anchor.0, outgoing.1 - anchor.1),
    }
}
