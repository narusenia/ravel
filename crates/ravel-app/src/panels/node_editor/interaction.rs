// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pointer, drag, hit-testing, wire-connection, and node placement
//! interactions for [`super::NodeEditorPanel`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::*;
use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
use ravel_core::graph::{Graph, Node, ParameterValue};
use ravel_core::id::NodeId;
use ravel_core::registry::NodeRegistry;
use ravel_ui::node_editor::FlowDirection;

use super::NodeEditorPanel;
use crate::node_editor::EdgeStyle;
use crate::node_editor::painting::{self, PortHit};
use crate::node_editor::viewport::Viewport;

pub(crate) fn first_compatible_port(
    graph: &Graph,
    from: &PortHit,
    candidate: &Node,
) -> Option<u32> {
    let source = graph.node(from.node_id)?;
    if from.is_output {
        let data_type = source.outputs.get(from.port_index as usize)?.data_type;
        candidate
            .inputs
            .iter()
            .position(|port| {
                port.accepted_types.is_empty() || port.accepted_types.contains(&data_type)
            })
            .map(|index| index as u32)
    } else {
        let accepted_types = &source.inputs.get(from.port_index as usize)?.accepted_types;
        candidate
            .outputs
            .iter()
            .position(|port| accepted_types.is_empty() || accepted_types.contains(&port.data_type))
            .map(|index| index as u32)
    }
}

/// Parameters of `node` currently driven by a connected parameter port,
/// with a display value when the source is statically known (constant /
/// constant.color). Live evaluated values for arbitrary sources are a
/// planned follow-up (param-input-ports-plan Phase 4). Shared with the
/// Properties panel, which re-derives driven state from the document.
pub(crate) fn driven_params(
    graph: &Graph,
    node: &Node,
    registry: &NodeRegistry,
) -> Vec<ravel_ui::properties::DrivenParam> {
    let mut driven = Vec::new();
    for (index, port) in node.inputs.iter().enumerate() {
        if !port.is_param {
            continue;
        }
        let Some(edge) = graph
            .edges()
            .find(|e| e.target == node.id && e.target_port.0 as usize == index)
        else {
            continue;
        };
        let Some(source) = graph.node(edge.source) else {
            continue;
        };
        let label = crate::node_locale::display_label(source, registry);
        let value = match source.type_key.as_str() {
            "value.constant" => source
                .parameters
                .iter()
                .find(|p| p.key == "value")
                .and_then(|p| p.value.as_float())
                .map(|v| format!("{v:.3}")),
            "color.constant" => source
                .parameters
                .iter()
                .find(|p| p.key == "color")
                .and_then(|p| match &p.value {
                    ParameterValue::Channel4(chs) => {
                        let component = |ch: &AnimationChannel| match &ch.source {
                            ChannelSource::Constant(v) => Some(*v),
                            _ => None,
                        };
                        Some(format!(
                            "({:.2}, {:.2}, {:.2}, {:.2})",
                            component(&chs[0])?,
                            component(&chs[1])?,
                            component(&chs[2])?,
                            component(&chs[3])?,
                        ))
                    }
                    _ => None,
                }),
            _ => None,
        };
        driven.push(ravel_ui::properties::DrivenParam {
            key: port.name.clone(),
            source: label,
            value,
        });
    }
    driven
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NodeMoveOrigin {
    pub(super) id: NodeId,
    pub(super) position: (f32, f32),
    pub(super) z: u64,
}

#[derive(Clone)]
pub(super) enum DragMode {
    None,
    Pan {
        start_mouse: (f32, f32),
        start_viewport: (f32, f32),
    },
    MoveNodes {
        origin_mouse: (f32, f32),
        node_origins: Vec<NodeMoveOrigin>,
        /// Whether any position actually changed; a plain click-release on a
        /// node must not record an undo step.
        moved: bool,
    },
    Connect {
        from: PortHit,
        to_point: (f32, f32),
        snap: Option<PortHit>,
    },
    SelectBox {
        start: (f32, f32),
        current: (f32, f32),
        /// Selection captured at press time so Shift-drag box selection extends
        /// rather than replacing existing selected nodes (`LOW-APP-03`).
        initial: HashSet<NodeId>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PointerHint {
    #[default]
    Empty,
    Port,
    Node,
    Edge,
}

impl PointerHint {
    pub(super) fn cursor(self) -> CursorStyle {
        match self {
            Self::Empty | Self::Port => CursorStyle::Crosshair,
            Self::Node => CursorStyle::OpenHand,
            Self::Edge => CursorStyle::PointingHand,
        }
    }
}

pub(super) fn pointer_hint_transition(
    current: PointerHint,
    next: PointerHint,
    dragging: bool,
) -> Option<PointerHint> {
    (!dragging && current != next).then_some(next)
}

pub(super) fn drag_cursor(drag: &DragMode) -> Option<CursorStyle> {
    match drag {
        DragMode::None => None,
        DragMode::Pan { .. } | DragMode::MoveNodes { .. } => Some(CursorStyle::ClosedHand),
        DragMode::Connect { snap: Some(_), .. } => Some(CursorStyle::DragLink),
        DragMode::Connect { snap: None, .. } | DragMode::SelectBox { .. } => {
            Some(CursorStyle::Crosshair)
        }
    }
}

impl NodeEditorPanel {
    pub(super) fn node_at_local_pos(&self, lx: f32, ly: f32) -> Option<NodeId> {
        Self::node_hit_at(
            &self.graph,
            &self.viewport,
            self.flow_direction,
            &self.render_cache.node_sizes,
            lx,
            ly,
        )
    }

    /// The frontmost port at the point, unless a higher-painted node body
    /// occludes it. Ports still win over their own node body.
    pub(super) fn port_at_local_pos(&self, lx: f32, ly: f32) -> Option<PortHit> {
        Self::port_hit_at(
            &self.graph,
            &self.viewport,
            self.flow_direction,
            &self.render_cache.node_sizes,
            lx,
            ly,
        )
    }

    pub(super) fn pointer_hint_at(&self, lx: f32, ly: f32) -> PointerHint {
        Self::pointer_hint_at_in(
            &self.graph,
            &self.viewport,
            self.flow_direction,
            &self.render_cache.node_sizes,
            self.edge_style,
            lx,
            ly,
        )
    }

    pub(super) fn pointer_hint_at_in(
        graph: &Graph,
        viewport: &Viewport,
        flow: FlowDirection,
        node_sizes: &HashMap<NodeId, (f32, f32)>,
        edge_style: EdgeStyle,
        lx: f32,
        ly: f32,
    ) -> PointerHint {
        if Self::port_hit_at(graph, viewport, flow, node_sizes, lx, ly).is_some() {
            PointerHint::Port
        } else if Self::node_hit_at(graph, viewport, flow, node_sizes, lx, ly).is_some() {
            PointerHint::Node
        } else if painting::edge_at_local_pos(graph, viewport, lx, ly, 5.0, edge_style, flow)
            .is_some()
        {
            PointerHint::Edge
        } else {
            PointerHint::Empty
        }
    }

    /// Track the port dot under the idle pointer for its name tag. Only the
    /// top-down flow needs it (horizontal nodes print their port names), and
    /// a repaint is asked for only when the dot changed.
    pub(super) fn update_hovered_port(&mut self, lx: f32, ly: f32, cx: &mut Context<Self>) {
        let next = if self.flow_direction == FlowDirection::Vertical {
            self.port_at_local_pos(lx, ly)
        } else {
            None
        };
        let key =
            |hit: &Option<PortHit>| hit.as_ref().map(|h| (h.node_id, h.is_output, h.port_index));
        if key(&next) != key(&self.hovered_port) {
            self.hovered_port = next;
            cx.notify();
        }
    }

    pub(super) fn update_pointer_hint(&mut self, next: PointerHint, cx: &mut Context<Self>) {
        if let Some(next) = pointer_hint_transition(
            self.pointer_hint,
            next,
            !matches!(self.drag, DragMode::None),
        ) {
            self.pointer_hint = next;
            cx.notify();
        }
    }

    pub(super) fn port_hit_at(
        graph: &Graph,
        viewport: &Viewport,
        flow: FlowDirection,
        node_sizes: &HashMap<NodeId, (f32, f32)>,
        lx: f32,
        ly: f32,
    ) -> Option<PortHit> {
        let port = painting::port_at_local_pos(graph, viewport, flow, lx, ly)?;
        let Some(body) = Self::node_hit_at(graph, viewport, flow, node_sizes, lx, ly) else {
            return Some(port);
        };
        if body == port.node_id {
            return Some(port);
        }

        let order: Vec<_> = painting::z_ordered(graph)
            .into_iter()
            .map(|node| node.id)
            .collect();
        let body_rank = order.iter().position(|id| *id == body)?;
        let port_rank = order.iter().position(|id| *id == port.node_id)?;
        (port_rank > body_rank).then_some(port)
    }

    /// The topmost (highest `z`) non-synthetic node whose body contains the
    /// local point — the same walk order the canvas paints, keeping the
    /// last hit.
    pub(super) fn node_hit_at(
        graph: &Graph,
        viewport: &Viewport,
        flow: FlowDirection,
        node_sizes: &HashMap<NodeId, (f32, f32)>,
        lx: f32,
        ly: f32,
    ) -> Option<NodeId> {
        let mut hit = None;
        for node in painting::z_ordered(graph) {
            let (sx, sy) =
                viewport.flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (w, h) = painting::node_size_or_default(node_sizes, node, viewport.zoom, flow);
            if lx >= sx && lx <= sx + w && ly >= sy && ly <= sy + h {
                hit = Some(node.id);
            }
        }
        hit
    }

    /// The z value that places a new node above everything currently in
    /// the graph.
    pub(super) fn next_z(graph: &Graph) -> u64 {
        graph
            .nodes()
            .filter(|n| !n.metadata.synthetic)
            .map(|n| n.metadata.z)
            .max()
            .map_or(0, |z| z + 1)
    }

    /// The canvas left press: dive into a subnet, open the palette, start a
    /// pan / wire / move / band, or select what is under the pointer.
    ///
    /// A method rather than the closure body it used to be, for the same
    /// reason as [`Self::canvas_mouse_moved`]: the press decides what a click
    /// costs, and that has to be checkable without a window.
    pub(super) fn canvas_left_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (lx, ly) = self.local_from_event(event.position);
        self.hover_popover.cancel();

        // Double-click on a subnet node dives into it
        // (REQ-LAYER-003/011).
        if event.click_count == 2
            && let Some(node_id) = self.node_at_local_pos(lx, ly)
            && self.graph.node(node_id).is_some_and(|n| n.subnet.is_some())
        {
            self.drag = DragMode::None;
            self.enter_subnet(node_id, cx);
            return;
        }

        // Double-click on empty canvas opens the node search
        // palette (DISC-3); the first click of the pair may have
        // started a pan, which is abandoned here.
        if event.click_count == 2
            && self.port_at_local_pos(lx, ly).is_none()
            && self.node_at_local_pos(lx, ly).is_none()
            && painting::edge_at_local_pos(
                &self.graph,
                &self.viewport,
                lx,
                ly,
                5.0,
                self.edge_style,
                self.flow_direction,
            )
            .is_none()
        {
            self.drag = DragMode::None;
            self.open_search_palette(None, (lx, ly), event.position, window, cx);
            return;
        }

        if event.modifiers.alt {
            self.drag = DragMode::Pan {
                start_mouse: (lx, ly),
                start_viewport: (self.viewport.x, self.viewport.y),
            };
            cx.notify();
            return;
        }

        if let Some(port_hit) = self.port_at_local_pos(lx, ly) {
            self.drag = DragMode::Connect {
                from: port_hit.clone(),
                to_point: (lx, ly),
                snap: None,
            };
            cx.notify();
            return;
        }

        if let Some(node_id) = self.node_at_local_pos(lx, ly) {
            let mut sel = Self::selected_nodes(cx);
            if !event.modifiers.shift && !sel.contains(&node_id) {
                sel.clear();
            }
            self.selected_edges = Arc::default();
            sel.insert(node_id);
            self.set_selected_nodes(sel.clone(), cx);
            self.notify_properties_selection(cx);

            // The raise the press used to apply here now rides with the first
            // real move (`LOW-APP-02`): a plain click committed nothing, so
            // the z change either vanished on the next refresh or was baked
            // into the next unrelated `commit_graph` — undoing *that* step
            // then silently restacked the graph (invariant 3).
            let origins: Vec<_> = sel
                .iter()
                .filter_map(|id| {
                    self.graph.node(*id).map(|n| NodeMoveOrigin {
                        id: *id,
                        position: n.metadata.position,
                        z: n.metadata.z,
                    })
                })
                .collect();

            self.drag = DragMode::MoveNodes {
                origin_mouse: (lx, ly),
                node_origins: origins,
                moved: false,
            };
        } else if let Some(edge_id) = painting::edge_at_local_pos(
            &self.graph,
            &self.viewport,
            lx,
            ly,
            5.0,
            self.edge_style,
            self.flow_direction,
        ) {
            if !event.modifiers.shift {
                self.selected_edges = Arc::default();
                self.clear_selected_nodes(cx);
            }
            Arc::make_mut(&mut self.selected_edges).insert(edge_id);
            self.notify_properties_selection(cx);
        } else if event.modifiers.shift {
            self.drag = DragMode::SelectBox {
                start: (lx, ly),
                current: (lx, ly),
                initial: Self::selected_nodes(cx),
            };
        } else {
            self.clear_selected_nodes(cx);
            self.selected_edges = Arc::default();
            self.notify_properties_selection(cx);
            self.drag = DragMode::Pan {
                start_mouse: (lx, ly),
                start_viewport: (self.viewport.x, self.viewport.y),
            };
        }
        cx.notify();
    }

    /// End the live gesture without leaving half of it applied (invariant 4):
    /// a lost button, or Escape.
    ///
    /// A move puts every node back where the press found it — position and
    /// stacking slot, so the raise the gesture applied goes too. The panel
    /// graph then matches the document again, which is also what keeps an
    /// abandoned drag out of the undo history (invariant 3): nothing is
    /// committed here, and the next unrelated `commit_graph` has no leftover
    /// of this gesture to bake in.
    ///
    /// A pan leaves the viewport where the drag reached it (the Viewer's
    /// abandon path does the same — the view is not document state), and a
    /// wire drag writes nothing outside [`DragMode`]. A rubber band has
    /// already published its selection, so only the Properties subject needs
    /// to catch up.
    ///
    /// Returns whether a drag was ended.
    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let was_select_box = matches!(self.drag, DragMode::SelectBox { .. });
        match std::mem::replace(&mut self.drag, DragMode::None) {
            DragMode::None => return false,
            DragMode::MoveNodes { node_origins, .. } => {
                let mut graph = self.graph.clone();
                for origin in &node_origins {
                    let Some(node) = graph.node(origin.id) else {
                        continue;
                    };
                    let mut updated = (**node).clone();
                    updated.metadata.position = origin.position;
                    updated.metadata.z = origin.z;
                    graph = graph.replace_node(Arc::new(updated));
                }
                self.graph = graph;
                self.refresh_z_order();
            }
            DragMode::Pan { .. } | DragMode::Connect { .. } | DragMode::SelectBox { .. } => {}
        }
        if was_select_box {
            self.notify_properties_selection(cx);
        }
        cx.notify();
        true
    }

    /// The canvas pointer path: drive the live gesture, or track hover when
    /// there is none.
    ///
    /// A method rather than the closure body it used to be, so the abandon
    /// rule below can be exercised without a window (the Viewer's
    /// `left_dragged` is the same shape).
    ///
    /// **Invariant 4**: a drag ends when the button that holds it is no longer
    /// down. Without this the gesture stays armed after a release the window
    /// never saw — a mouse-up outside the canvas, an alt-tab, a system dialog
    /// — and re-entering the canvas pans, moves nodes or draws a rubber band
    /// with nothing held (`MED-APP-03`). Viewer and Timeline guard the same
    /// way; the middle button is allowed because it holds a pan of its own.
    pub(super) fn canvas_mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !matches!(self.drag, DragMode::None)
            && !matches!(
                event.pressed_button,
                Some(MouseButton::Left | MouseButton::Middle)
            )
        {
            self.cancel_drag(cx);
            return;
        }
        let (lx, ly) = self.local_from_event(event.position);
        self.last_pointer = Some((lx, ly));

        // Gestures suppress the hover popover (DISC-2); the drag
        // branches below repaint anyway.
        if !matches!(self.drag, DragMode::None) {
            self.hover_popover.cancel();
        }

        match &self.drag {
            DragMode::Pan {
                start_mouse,
                start_viewport,
            } => {
                self.viewport.x = start_viewport.0 + (lx - start_mouse.0);
                self.viewport.y = start_viewport.1 + (ly - start_mouse.1);
                cx.notify();
            }
            DragMode::MoveNodes {
                origin_mouse,
                node_origins,
                moved: was_moved,
            } => {
                let origin_mouse = *origin_mouse;
                let was_moved = *was_moved;
                let node_origins = node_origins.clone();
                let dx = (lx - origin_mouse.0) / self.viewport.zoom;
                let dy = (ly - origin_mouse.1) / self.viewport.zoom;

                let snap_grid = 10.0;
                let mut graph = self.graph.clone();
                let mut net_moved = false;
                for &NodeMoveOrigin {
                    id,
                    position: (ox, oy),
                    ..
                } in &node_origins
                {
                    if let Some(node) = graph.node(id) {
                        let mut updated = node.as_ref().clone();
                        let new_x = ((ox + dx) / snap_grid).round() * snap_grid;
                        let new_y = ((oy + dy) / snap_grid).round() * snap_grid;
                        net_moved |= (new_x, new_y) != (ox, oy);
                        updated.metadata.position = (new_x, new_y);
                        graph = graph.replace_node(Arc::new(updated));
                    }
                }
                let raised = net_moved && !was_moved;
                let restored = !net_moved && was_moved;
                if raised {
                    // The gesture has become a move: raise the dragged nodes
                    // above the rest, so the raise lands in the same undo step
                    // as the positions it belongs to (`LOW-APP-02`). The
                    // abandon path takes it back with them.
                    let ids = node_origins.iter().map(|origin| origin.id).collect();
                    graph = Self::raised_to_front(&graph, &ids);
                } else if restored {
                    // Dragged away and returned to the starting point: put both
                    // position and stacking slot back so releasing does not
                    // leave a z-only undo step (`LOW-APP-30`).
                    for origin in &node_origins {
                        if let Some(node) = graph.node(origin.id) {
                            let mut updated = node.as_ref().clone();
                            updated.metadata.position = origin.position;
                            updated.metadata.z = origin.z;
                            graph = graph.replace_node(Arc::new(updated));
                        }
                    }
                }
                self.graph = graph;
                if raised || restored {
                    self.refresh_z_order();
                }
                if net_moved != was_moved {
                    self.drag = DragMode::MoveNodes {
                        origin_mouse,
                        node_origins,
                        moved: net_moved,
                    };
                }
                cx.notify();
            }
            DragMode::Connect { from, .. } => {
                let snap = painting::find_snap_target(
                    &self.graph,
                    &self.viewport,
                    self.flow_direction,
                    from,
                    lx,
                    ly,
                );
                self.drag = DragMode::Connect {
                    from: from.clone(),
                    to_point: (lx, ly),
                    snap,
                };
                cx.notify();
            }
            DragMode::SelectBox { start, initial, .. } => {
                let start = *start;
                let initial = initial.clone();
                let (sx, ex) = (start.0.min(lx), start.0.max(lx));
                let (sy, ey) = (start.1.min(ly), start.1.max(ly));
                let mut sel = initial.clone();
                for node in self.graph.nodes() {
                    if node.metadata.synthetic {
                        continue;
                    }
                    let (nx, ny) = self
                        .viewport
                        .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
                    let (nw, nh) = painting::node_size_or_default(
                        &self.render_cache.node_sizes,
                        node,
                        self.viewport.zoom,
                        self.flow_direction,
                    );
                    if nx + nw > sx && nx < ex && ny + nh > sy && ny < ey {
                        sel.insert(node.id);
                    }
                }
                self.drag = DragMode::SelectBox {
                    start,
                    current: (lx, ly),
                    initial,
                };
                self.publish_band_selection(sel, cx);
                // The rectangle itself moved even when its contents
                // did not.
                cx.notify();
            }
            DragMode::None => {
                let hint = self.pointer_hint_at(lx, ly);
                self.update_pointer_hint(hint, cx);
                self.update_hovered_port(lx, ly, cx);

                // Idle hover tracking: re-arm the dwell when the
                // hovered node changes; repaint when an open popover
                // just closed, and when a new node is hovered so the
                // popover's anchor is laid out there before it opens.
                let hovered = self.node_at_local_pos(lx, ly);
                let (repaint, arm) = self.hover_popover.pointer_moved(hovered);
                if arm {
                    self.arm_hover_dwell(cx);
                }
                if repaint || arm {
                    cx.notify();
                }
            }
        }
    }

    /// Reassign `ids` the top z slots — above every other node — keeping
    /// their relative stacking order. Returns the graph unchanged when the
    /// targets already occupy the top of the stack, so re-grabbing the
    /// frontmost node does not churn the document.
    pub(super) fn raised_to_front(graph: &Graph, ids: &HashSet<NodeId>) -> Graph {
        let max_other = graph
            .nodes()
            .filter(|n| !n.metadata.synthetic && !ids.contains(&n.id))
            .map(|n| n.metadata.z)
            .max();
        let Some(max_other) = max_other else {
            // Nothing else in the graph to raise above.
            return graph.clone();
        };
        let mut targets: Vec<(NodeId, u64)> = graph
            .nodes()
            .filter(|n| !n.metadata.synthetic && ids.contains(&n.id))
            .map(|n| (n.id, n.metadata.z))
            .collect();
        targets.sort_by_key(|(_, z)| *z);
        if targets.first().is_none_or(|(_, z)| *z > max_other) {
            return graph.clone();
        }
        let mut result = graph.clone();
        for (i, (id, _)) in targets.into_iter().enumerate() {
            let Some(node) = result.node(id) else {
                continue;
            };
            let mut updated = (**node).clone();
            updated.metadata.z = max_other + 1 + i as u64;
            result = result.replace_node(Arc::new(updated));
        }
        result
    }

    /// Where a keyboard-opened overlay belongs: the last pointer position over
    /// the canvas, falling back to the center when there is none or it no
    /// longer lands inside.
    pub(super) fn pointer_or_canvas_center(&self) -> (f32, f32) {
        let (w, h) = self.canvas_size.get();
        self.last_pointer
            .filter(|&(x, y)| (0.0..=w).contains(&x) && (0.0..=h).contains(&y))
            .unwrap_or((w * 0.5, h * 0.5))
    }

    pub(super) fn local_from_event(&self, pos: Point<Pixels>) -> (f32, f32) {
        let origin = self.canvas_origin.get();
        let mx: f32 = pos.x.into();
        let my: f32 = pos.y.into();
        (mx - origin.0, my - origin.1)
    }

    /// Center of the composition owning the edited network, in pixels.
    pub(super) fn comp_center(&self, cx: &Context<Self>) -> Option<(f32, f32)> {
        let context = self.context.as_ref()?;
        let project = self.project.as_ref()?;
        let comp = project
            .read(cx)
            .document(cx)
            .get_composition(context.comp)?;
        let (w, h) = comp.resolution;
        Some((w as f32 * 0.5, h as f32 * 0.5))
    }

    /// New shape generators start at the composition center instead of the
    /// registry default `(0, 0)`. Only freshly created nodes are affected;
    /// registry templates and existing documents keep their values.
    pub(super) fn apply_default_shape_center(&self, node: &mut Node, cx: &Context<Self>) {
        let Some(center) = self.comp_center(cx) else {
            return;
        };
        ravel_ui::document::apply_shape_center_default(node, center);
    }

    /// Add a node from the registry template, placed at `local` —
    /// a canvas-relative screen position (the right-click point of the
    /// add-node menu) converted to flow coordinates.
    pub(super) fn add_node_from_template(
        &mut self,
        type_key: &str,
        local: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.context.is_none() {
            return;
        }
        if let Some(mut node) = self.registry.create_node(type_key, NodeId::next()) {
            self.apply_default_shape_center(&mut node, cx);
            let (fx, fy) = self.viewport.screen_to_flow(local.0, local.1);
            node.metadata.position = (fx, fy);
            node.metadata.z = Self::next_z(&self.graph);
            if let Ok(new_graph) = self.graph.clone().add_node(node) {
                self.commit_graph(new_graph, None, cx);
                self.record_recent_type(type_key);
            }
        }
    }
}
