// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Node editor panel: edits exactly one network of the document at a time
//! (REQ-LAYER-011).
//!
//! The edited network is identified by an ownership path
//! ([`NetworkPath`]: `CompId / LayerId / [SubnetNodeId ...]`). The timeline
//! opens a layer's network via [`NodeEditorPanel::open_network`]
//! by selecting a Timeline layer; double-clicking a subnet node dives one
//! level deeper, and the breadcrumb bar returns to any ancestor. Clearing the
//! Timeline selection closes the network.
//!
//! Edits are committed to the app-wide [`ProjectState`]: the new network is
//! spliced into the document (structural sharing) and recorded as one
//! Document-level undo step (REQ-LAYER-009). Undo/redo are *not* handled
//! here — the edit actions bubble to the workspace, which routes them to the
//! document store, and this panel resyncs through its project observer.

mod interaction;
mod overlays;
mod render_cache;
#[cfg(test)]
mod tests;

pub(crate) use interaction::{driven_params, first_compatible_port};
pub use overlays::node_category_label;
pub(crate) use overlays::{AddNodeMenuGroup, add_node_menu_model, node_category_order};

use gpui::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
use ravel_core::animation::curve::KeyframeCurve;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::animation::step::StepCurve;
use ravel_core::edit::{EditOp, Endpoint, NodeRef, PortRef};
use ravel_core::eval::EvalContext;
use ravel_core::exposed::KeyRename;
use ravel_core::graph::{Edge, Graph, Node, ParameterValue};
use ravel_core::id::{EdgeId, InputPortIndex, NodeId, OutputPortIndex};
use ravel_core::network::{CustomPortType, NetworkContext, NetworkError, PinRename, PortEdit};
use ravel_core::registry::NodeRegistry;
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameRate;
use ravel_i18n::t;
use ravel_nodes::builtin::register_builtins;
use ravel_ui::command::CommandId;
use ravel_ui::document::{NetworkPath, replace_network_renaming_pin, resolve_network};
use ravel_ui::node_editor::FlowDirection;
use ravel_ui::properties::expression;
use ravel_widgets::ActiveTokens as _;
use ravel_widgets::{Button, Enter, Escape, Icon, Input};
use std::collections::HashSet;
use std::sync::Arc;

use crate::assets::RavelIcon;
use crate::node_editor::EdgeStyle;
use crate::node_editor::hover_popover::{HoverPopover, hover_info, hover_popover_element};
use crate::node_editor::layout::{LayoutAxis, auto_layout};
use crate::node_editor::painting::{self, PortHit};
use crate::node_editor::viewport::Viewport;
use crate::project_state::ProjectState;
use crate::workspace::{
    EditCopy, EditDelete, EditDuplicate, EditPaste, NodeAutoLayout, NodeCollapseToSubnet,
    NodeExtractSubnet, ViewFit,
};

use interaction::{DragMode, PointerHint, drag_cursor};
use overlays::{
    PaletteOpen, PortRename, bypass_menu_model, expose_param_menu_model, port_menu_model,
    subnet_menu_model,
};
use render_cache::GraphRenderCache;

/// GPUI key context used by shortcuts local to the node editor.
pub const KEY_CONTEXT: &str = "NodeEditor";

/// Names the node a drop adds, so the wire of the same batch can reach it.
const NEW_NODE_ALIAS: &str = "new";
/// Gap between a node and the hover popover opened beside it, in pixels.
const POPOVER_GAP: f32 = 8.0;
const CUSTOM_PATH_TYPE_KEY: &str = ravel_nodes::keys::TYPE_SHAPE_CUSTOM_PATH;

#[derive(Clone)]
struct ClipboardContent {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

// ----- keyframe editing (REQ-LAYER-004) -------------------------------------

/// Whether the channel has a keyframe exactly at `frame`.
fn channel_has_key(channel: &AnimationChannel, frame: u64) -> bool {
    match &channel.source {
        ChannelSource::Keyframes(curve) => curve.keyframes().iter().any(|k| k.frame == frame),
        _ => false,
    }
}

/// Insert (or overwrite) a keyframe at `frame` holding the channel's current
/// value there; a constant channel converts to keyframes, keeping its value
/// as the curve default. An existing key keeps its interpolation mode and
/// tangents. Returns `false` for non-key-editable sources.
fn insert_channel_key(channel: &mut AnimationChannel, frame: u64) -> bool {
    match &mut channel.source {
        ChannelSource::Constant(v) => {
            let mut curve = KeyframeCurve::with_default(*v);
            curve.insert(frame, *v, Interpolation::Linear);
            channel.source = ChannelSource::Keyframes(curve);
            true
        }
        ChannelSource::Keyframes(curve) => {
            let value = curve.sample(frame as f64);
            ravel_ui::keyframes::set_curve_value(curve, frame, value);
            true
        }
        _ => false,
    }
}

/// Remove the keyframe at `frame`; the last key reverts the channel to a
/// constant holding the removed key's value (mirroring
/// `ravel_ui::keyframes::remove_keyframe`).
fn remove_channel_key(channel: &mut AnimationChannel, frame: u64) -> bool {
    let ChannelSource::Keyframes(curve) = &mut channel.source else {
        return false;
    };
    let Some(removed) = curve.remove(frame) else {
        return false;
    };
    if curve.is_empty() {
        channel.source = ChannelSource::Constant(removed.value);
    }
    true
}

/// Toggle a keyframe at `frame` on every component channel: removes the key
/// from all when all components are keyed there, otherwise inserts the
/// current value into the components that lack one (existing keys keep
/// their interpolation and tangents). Returns `false` when nothing changed.
fn toggle_components_key(channels: &mut [AnimationChannel], frame: u64) -> bool {
    let all_keyed = channels.iter().all(|ch| channel_has_key(ch, frame));
    let mut changed = false;
    for channel in channels {
        changed |= if all_keyed {
            remove_channel_key(channel, frame)
        } else if channel_has_key(channel, frame) {
            false
        } else {
            insert_channel_key(channel, frame)
        };
    }
    changed
}

pub struct NodeEditorPanel {
    /// Instance id in the dock layout, used by visibility gates (`LOW-UI-02`).
    instance: ravel_ui::layout::PanelInstanceId,
    /// The app-wide document state; `None` only when the panel outlives it.
    project: Option<Entity<ProjectState>>,
    /// Ownership path of the network being edited; `None` until a network
    /// is opened from the timeline (REQ-LAYER-011).
    context: Option<NetworkPath>,
    /// Display copy of the network at `context` (empty without a context).
    /// Mutated locally during drags; committed to the document on gesture
    /// end.
    graph: Graph,
    registry: std::sync::Arc<NodeRegistry>,
    add_node_menu: Vec<AddNodeMenuGroup>,
    /// Consolidated layout, label, timing, and text-width caches for `graph`.
    render_cache: GraphRenderCache,
    viewport: Viewport,
    selected_edges: Arc<HashSet<EdgeId>>,
    /// Whether the node bodies draw their parameter rows (PGRP-5), mirrored
    /// from [`super::ShowNodeParamValuesState`].
    show_param_values: bool,
    edge_style: EdgeStyle,
    /// Which way the graph flows, mirrored from the settings global.
    flow_direction: FlowDirection,
    /// Snapshot generation of `ravel-i18n` when `add_node_menu` and
    /// `render_cache.node_labels` were last built (`MED-APP-51`).
    locale_generation: u64,
    /// The port dot under the pointer while idle, drawn with its name in
    /// top-down flow (which has no port-name rows). `None` in horizontal flow.
    hovered_port: Option<PortHit>,
    clipboard: Option<ClipboardContent>,
    drag: DragMode,
    pointer_hint: PointerHint,
    /// Hover-dwell tracking for the node info popover (DISC-2); suppressed
    /// while a gesture is active.
    hover_popover: HoverPopover,
    palette: Option<PaletteOpen>,
    /// In-flight custom-port rename, `None` when no port is being renamed.
    port_rename: Option<PortRename>,
    /// The last refused custom-port edit, shown in the canvas corner until
    /// the next port edit or context menu.
    port_error: Option<SharedString>,
    /// Recently added node types, most recent first. Session memory only
    /// (not persisted); the search palette ranks these first.
    recent_types: Vec<String>,
    canvas_origin: super::shared::CapturedCell<(f32, f32)>,
    canvas_size: super::shared::CapturedCell<(f32, f32)>,
    last_right_click: super::shared::CapturedCell<(f32, f32)>,
    /// Last pointer position **over the canvas**, in canvas-local pixels.
    last_pointer: Option<(f32, f32)>,
    focus_handle: FocusHandle,
    #[allow(dead_code)]
    focus_subscriptions: [Subscription; 2],
    #[allow(dead_code)]
    selection_sub: Subscription,
    #[allow(dead_code)]
    project_sub: Option<Subscription>,
    /// Records skipped document notifications while hidden behind another tab.
    doc_dirty_while_hidden: bool,
    /// Records skipped layer-selection changes while hidden behind another tab.
    layers_dirty_while_hidden: bool,
    /// Records skipped `NodeEvalTimings` updates while hidden behind another tab (`LOW-UI-02`).
    timings_dirty_while_hidden: bool,
    #[allow(dead_code)]
    timings_sub: Subscription,
    #[allow(dead_code)]
    visibility_sub: Subscription,
    #[allow(dead_code)]
    param_values_sub: Subscription,
    #[allow(dead_code)]
    settings_sub: Subscription,
}

/// The toolbar glyph and tooltip for the flow direction in force — the glyph
/// shows the current direction, the tooltip names it.
fn toolbar_flow_face(flow: FlowDirection) -> (RavelIcon, String) {
    match flow {
        FlowDirection::Horizontal => (
            RavelIcon::FlowHorizontal,
            t!("panel.node_graph_menu.flow_direction_horizontal"),
        ),
        FlowDirection::Vertical => (
            RavelIcon::FlowVertical,
            t!("panel.node_graph_menu.flow_direction_vertical"),
        ),
    }
}

/// The same for the edge style.
fn toolbar_edge_face(style: EdgeStyle) -> (RavelIcon, String) {
    match style {
        EdgeStyle::Bezier => (
            RavelIcon::InterpolationBezier,
            t!("panel.node_graph_menu.edge_style_bezier"),
        ),
        EdgeStyle::Straight => (
            RavelIcon::InterpolationLinear,
            t!("panel.node_graph_menu.edge_style_straight"),
        ),
        EdgeStyle::Step => (
            RavelIcon::InterpolationStep,
            t!("panel.node_graph_menu.edge_style_step"),
        ),
    }
}

impl NodeEditorPanel {
    pub fn new(
        instance: ravel_ui::layout::PanelInstanceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx
            .try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade());
        let registry = project
            .as_ref()
            .map(|project| project.read(cx).shared_registry(cx))
            .unwrap_or_else(|| {
                let mut registry = NodeRegistry::new();
                register_builtins(&mut registry);
                std::sync::Arc::new(registry)
            });
        let project_sub = project.as_ref().map(|project| {
            let doc_entity = project.read(cx).document_entity().clone();
            let project = project.clone();
            cx.observe(&doc_entity, move |this: &mut Self, _doc, cx| {
                // Behind another tab nobody sees the graph, so the resolve
                // waits for the panel to come back.
                if !super::is_instance_visible(instance, cx) {
                    this.doc_dirty_while_hidden = true;
                    return;
                }
                this.doc_dirty_while_hidden = false;
                this.sync_from_project(&project, cx);
            })
        });

        // Single observer on the unified `SelectionState`: follow layer
        // selection changes and repaint when the canvas node selection moves.
        let mut last_revs = super::selection_revisions(cx);
        let selection_sub =
            cx.observe_global::<super::SelectionState>(move |this: &mut Self, cx| {
                let revs = super::selection_revisions(cx);
                let layers_changed = revs.layers != last_revs.layers;
                let canvas_changed = revs.canvas != last_revs.canvas;
                last_revs = revs;

                if layers_changed {
                    if super::is_instance_visible(instance, cx) {
                        this.layers_dirty_while_hidden = false;
                        Self::follow_layer_selection(this, cx);
                        return;
                    }
                    this.layers_dirty_while_hidden = true;
                    // Hidden: drop stale node selection if it points into a
                    // network the user has left so the Viewer never draws a
                    // stale gizmo.
                    if !this.selection_names_open_network(cx)
                        && !Self::selected_nodes(cx).is_empty()
                    {
                        this.clear_selected_nodes(cx);
                    }
                }
                if canvas_changed {
                    cx.notify();
                }
            });
        // The per-node load readout is the one thing this panel draws from
        // evaluation output rather than from the document, so it follows the
        // timings global directly. `ProjectState` deliberately does not notify
        // on evaluation results (see `ProjectState::on_eval_update`), and this
        // repaints without rebuilding the graph model.
        let timings_sub =
            cx.observe_global::<crate::project_state::NodeEvalTimings>(|this: &mut Self, cx| {
                if this.context.is_none() {
                    return;
                }
                if !super::is_instance_visible(this.instance, cx) {
                    this.timings_dirty_while_hidden = true;
                    return;
                }
                this.timings_dirty_while_hidden = false;
                let timings = Self::collect_readouts(&this.graph, cx);
                if timings != *this.render_cache.displayed_timings {
                    this.render_cache.displayed_timings = Arc::new(timings);
                    cx.notify();
                }
            });
        // Coming back into view pays off both observers above, and does it
        // with exactly one document resolve.
        //
        // `LayerSelection` is durable shared state, so the selection made
        // while this panel was hidden is simply the value it holds now — there
        // is no pending-selection queue to keep. `open_network` re-resolves
        // the graph itself, so the extra `refresh_from_document` is for the
        // other case only: the selection did not move and the document did.
        let visibility_sub = super::on_became_visible(instance, cx, |this, cx| {
            let sync_pending = this.doc_dirty_while_hidden || this.layers_dirty_while_hidden;
            let timings_pending = this.timings_dirty_while_hidden;
            if !sync_pending && !timings_pending {
                return;
            }
            this.doc_dirty_while_hidden = false;
            this.layers_dirty_while_hidden = false;
            this.timings_dirty_while_hidden = false;
            if sync_pending {
                let already_open = this.selection_names_open_network(cx);
                this.follow_layer_selection(cx);
                if already_open {
                    this.refresh_from_document(cx);
                    cx.notify();
                }
            }
            if timings_pending && this.context.is_some() {
                let timings = Self::collect_readouts(&this.graph, cx);
                if timings != *this.render_cache.displayed_timings {
                    this.render_cache.displayed_timings = Arc::new(timings);
                    cx.notify();
                }
            }
        });

        // The node bodies' parameter rows (PGRP-5). Written by the View menu,
        // by a project load and by File ▸ New, so this instance follows the
        // state rather than being pushed at. Re-measuring here is what keeps
        // the hit targets honest — `node_sizes` is what every hit test reads.
        let param_values_sub =
            cx.observe_global::<super::ShowNodeParamValuesState>(|this: &mut Self, cx| {
                let shown = super::show_node_param_values(cx);
                if shown == this.show_param_values {
                    return;
                }
                this.show_param_values = shown;
                this.refresh_node_sizes();
                cx.notify();
            });

        // The edge style, flow direction, and active locale are settings:
        // whichever route wrote them (settings dialog, project layer, menu
        // command, context menu, toolbar, another editor), this instance
        // follows the settings global (`MED-APP-51`).
        let settings_sub =
            cx.observe_global::<crate::app_settings::AppSettings>(|this: &mut Self, cx| {
                let resolved = crate::app_settings::resolved(cx);
                let mut changed = false;
                let mut remeasure = false;
                if resolved.node_editor_edge_style != this.edge_style {
                    this.edge_style = resolved.node_editor_edge_style;
                    changed = true;
                }
                if resolved.node_editor_flow_direction != this.flow_direction {
                    this.flow_direction = resolved.node_editor_flow_direction;
                    this.hovered_port = None;
                    remeasure = true;
                    changed = true;
                }
                let locale_gen = ravel_i18n::generation();
                if locale_gen != this.locale_generation {
                    this.locale_generation = locale_gen;
                    this.add_node_menu = add_node_menu_model(&this.registry);
                    this.palette = None;
                    this.hover_popover = HoverPopover::default();
                    if this.context.is_some() {
                        this.refresh_node_labels_only();
                        remeasure = true;
                    }
                    changed = true;
                }
                if remeasure {
                    this.measure_label_columns(cx);
                    this.refresh_node_sizes();
                }
                if changed {
                    cx.notify();
                }
            });

        let focus_handle = cx.focus_handle();
        let focus_subscriptions = super::track_panel_focus(instance, &focus_handle, window, cx);
        super::register_node_editor(instance, cx.entity().downgrade(), cx);

        Self {
            instance,
            project,
            context: None,
            graph: Graph::new(),
            add_node_menu: add_node_menu_model(&registry),
            registry,
            viewport: Viewport {
                x: 50.0,
                y: 50.0,
                zoom: 1.0,
            },
            selected_edges: Arc::default(),
            show_param_values: super::show_node_param_values(cx),
            render_cache: GraphRenderCache::default(),
            edge_style: crate::app_settings::resolved(cx).node_editor_edge_style,
            flow_direction: super::node_flow_direction(cx),
            locale_generation: ravel_i18n::generation(),
            hovered_port: None,
            clipboard: None,
            drag: DragMode::None,
            pointer_hint: PointerHint::default(),
            hover_popover: HoverPopover::default(),
            palette: None,
            port_rename: None,
            port_error: None,
            recent_types: Vec::new(),
            canvas_origin: super::shared::CapturedCell::new((0.0, 0.0)),
            last_pointer: None,
            canvas_size: super::shared::CapturedCell::new((800.0, 600.0)),
            last_right_click: super::shared::CapturedCell::new((0.0, 0.0)),
            focus_handle,
            focus_subscriptions,
            selection_sub,
            project_sub,
            doc_dirty_while_hidden: false,
            layers_dirty_while_hidden: false,
            timings_dirty_while_hidden: false,
            timings_sub,
            visibility_sub,
            param_values_sub,
            settings_sub,
        }
    }

    // ----- layer selection follow (REQ-UI-013) ------------------------------

    /// Open the network of the selected layer, or close the current one when
    /// the selection does not name exactly one layer.
    ///
    /// A single-layer editor has no meaningful view of a multi-layer selection,
    /// so nothing selected and several layers selected map to the same closed
    /// state (the message differs, hence the unconditional notify): closing also
    /// clears `CanvasSelection`, so no node — or Viewer bbox reading it — is
    /// left pointing into a network the user is no longer editing.
    ///
    /// A re-selection of the layer already open is left alone, subnet depth
    /// included: diving into a subnet must survive the Outliner and the
    /// Timeline re-publishing the same selection.
    pub(super) fn follow_layer_selection(&mut self, cx: &mut Context<Self>) {
        let selection = super::layer_selection(cx);
        let single = match selection.layers() {
            [layer] => Some(*layer),
            _ => None,
        };
        let Some((comp, layer)) = selection.comp().zip(single) else {
            self.close_network(cx);
            cx.notify();
            return;
        };
        if self.selection_names_open_network(cx) {
            return;
        }
        self.open_network(NetworkPath::layer(comp, layer), cx);
    }

    /// Whether the shared layer selection names exactly the network this panel
    /// already has open.
    ///
    /// Both the "nothing to do" guard above and the visibility gate ask this,
    /// and they have to agree: the gate uses it to decide whether the pending
    /// selection is a real switch, and the catch-up uses it to avoid resolving
    /// the document twice (once through `open_network`, once on its own).
    pub(super) fn selection_names_open_network(&self, cx: &App) -> bool {
        let selection = super::layer_selection(cx);
        let [layer] = selection.layers() else {
            return false;
        };
        selection.comp().is_some_and(|comp| {
            self.context
                .as_ref()
                .is_some_and(|open| open.comp == comp && open.layer == *layer)
        })
    }

    // ----- canvas selection (CanvasSelection Global) -------------------------

    pub(super) fn selected_nodes(cx: &App) -> HashSet<NodeId> {
        super::canvas_selection(cx).nodes
    }

    /// Whether the published [`CanvasSelection`](super::CanvasSelection)
    /// already names exactly `nodes` in the network this panel has open.
    pub(super) fn selection_matches(&self, nodes: &HashSet<NodeId>, cx: &App) -> bool {
        let current = super::canvas_selection(cx);
        current.path == self.context && &current.nodes == nodes
    }

    /// Publish `nodes` as the canvas selection.
    pub(super) fn set_selected_nodes(&self, nodes: HashSet<NodeId>, cx: &mut App) {
        super::set_canvas_selection(self.context.clone(), nodes, cx);
    }

    pub(super) fn clear_selected_nodes(&self, cx: &mut App) {
        self.set_selected_nodes(HashSet::new(), cx);
    }

    /// Publish the set a rubber band currently encloses, and report whether
    /// anything was published. Updates both canvas selection and Properties
    /// target in a single atomic `SelectionState` transition.
    pub(super) fn publish_band_selection(&self, nodes: HashSet<NodeId>, cx: &mut App) -> bool {
        if self.selection_matches(&nodes, cx) {
            return false;
        }
        super::set_canvas_selection_and_publish(self.context.clone(), nodes, cx);
        true
    }

    // ----- network context (REQ-LAYER-011) ----------------------------------

    /// The ownership path of the network currently being edited.
    pub fn context(&self) -> Option<&NetworkPath> {
        self.context.as_ref()
    }

    /// The graph this panel currently displays (tests and the debug
    /// inspector). Resolved from the document by
    /// [`Self::refresh_from_document`], so it is what the canvas draws — not
    /// the live document.
    pub fn displayed_graph(&self) -> &Graph {
        &self.graph
    }

    /// Open the network at `path` (layer selection, subnet dive, breadcrumb
    /// jump, Outliner row).
    ///
    /// A node selection that already names `path` is kept: `CanvasSelection`
    /// carries the network it belongs to, so a writer that selects nodes of a
    /// not-yet-open network (the Outliner selecting a node row) stays valid
    /// through the switch. Any other selection belongs to the network being
    /// left and is dropped.
    pub fn open_network(&mut self, path: NetworkPath, cx: &mut Context<Self>) {
        if self.context.as_ref() == Some(&path) {
            return;
        }
        // The hover popover belongs to the network being left: another
        // network may reuse the same node ids, and a stale popover would
        // anchor to the wrong node (or resurrect without a dwell).
        self.hover_popover.cancel();
        let keep_selection = super::canvas_selection(cx).path.as_ref() == Some(&path);
        self.context = Some(path);
        // The palette's placement context (local point, wire source) belongs
        // to the network being left, and so do an open port rename and the
        // last refused port edit.
        self.dismiss_palette(cx);
        self.cancel_port_rename(cx);
        self.port_error = None;
        if !keep_selection {
            self.clear_selected_nodes(cx);
        }
        self.selected_edges = Arc::default();
        self.refresh_from_document(cx);
        // `refresh_from_document` above only rebuilds the caches when the
        // graph actually moved; opening a network whose graph happens to
        // equal the previous one still has to re-resolve the readouts.
        self.render_cache.displayed_timings = Arc::new(Self::collect_readouts(&self.graph, cx));
        self.fit_view();
        self.notify_properties_selection(cx);
        cx.notify();
    }

    /// Open `path` if needed and pan the view onto `node`, keeping the current
    /// zoom (Outliner double-click, REQ-UI-013).
    pub fn center_on_node(&mut self, path: NetworkPath, node: NodeId, cx: &mut Context<Self>) {
        self.open_network(path, cx);
        let Some(target) = self.graph.node(node) else {
            return;
        };
        // Measured sizes are zoomed; the fallback matches `fit_view`'s.
        let (w, h) = painting::node_size_or_default(
            &self.render_cache.node_sizes,
            target,
            self.viewport.zoom,
            self.flow_direction,
        );
        let (canvas_w, canvas_h) = self.canvas_size.get();
        let rect = (
            target.metadata.position.0,
            target.metadata.position.1,
            w / self.viewport.zoom,
            h / self.viewport.zoom,
        );
        self.viewport.center_on(rect, canvas_w, canvas_h);
        cx.notify();
    }

    /// Open `path` and fit its whole network into view (Outliner layer-row
    /// double-click).
    pub fn open_and_fit(&mut self, path: NetworkPath, cx: &mut Context<Self>) {
        self.open_network(path, cx);
        self.fit_view();
        cx.notify();
    }

    /// Dive into the subnet owned by `node` of the network at `path`
    /// (Outliner subnet-row double-click, REQ-LAYER-003).
    pub fn enter_subnet_at(&mut self, path: NetworkPath, node: NodeId, cx: &mut Context<Self>) {
        self.open_network(path.entered(node), cx);
    }

    /// Close the current network and return to the empty state.
    pub fn close_network(&mut self, cx: &mut Context<Self>) {
        if self.context.is_none() {
            return;
        }
        self.context = None;
        self.graph = Graph::default();
        self.dismiss_palette(cx);
        self.cancel_port_rename(cx);
        self.port_error = None;
        self.render_cache.clear();
        // Reopening the same network yields the same node ids: without this,
        // an open popover would resurrect over the reopened node with no
        // dwell.
        self.hover_popover.cancel();
        self.clear_selected_nodes(cx);
        self.selected_edges = Arc::default();
        self.notify_properties_selection(cx);
        cx.notify();
    }

    pub(super) fn enter_subnet(&mut self, subnet: NodeId, cx: &mut Context<Self>) {
        if let Some(context) = &self.context {
            self.open_network(context.entered(subnet), cx);
        }
    }

    /// Re-resolve the display graph from the document. A context whose
    /// network vanished (deleted layer / subnet, undo) pops to the nearest
    /// surviving ancestor, or to no context at all.
    pub(super) fn refresh_from_document(&mut self, cx: &mut Context<Self>) {
        super::sync_probe::record(super::sync_probe::PanelSync::NodeEditorRefresh);
        let Some(project) = self.project.clone() else {
            return;
        };
        let document = project.read(cx).document(cx).clone();

        let resolved = loop {
            let Some(context) = &self.context else {
                break None;
            };
            if let Some(graph) = resolve_network(&document, context) {
                break Some(graph.clone());
            }
            if context.subnets.is_empty() {
                self.context = None;
                break None;
            }
            let depth = context.subnets.len() - 1;
            self.context = Some(context.truncated(depth));
        };

        let graph = resolved.unwrap_or_default();
        if self.graph != graph {
            self.graph = graph;
            // The graph the palette's placement context (the wire-drop
            // source port, the drop point) refers to is gone: an accept
            // would connect to a stale node or place at stale coordinates.
            self.dismiss_palette(cx);
            // The document moved under the panel (undo/redo, an edit from
            // another panel or window), so a port may have been added,
            // removed or reordered: the wire drag's port indices and the
            // rename editor's anchor can both be stale. Neither is worth
            // repairing against a graph the user did not edit here.
            self.invalidate_port_interactions(cx);
            // And the refusal notice described a graph state that is gone.
            self.port_error = None;
            self.refresh_graph_caches(cx);
            // The hovered node may be gone (delete, undo, context switch):
            // close the popover instead of anchoring it to a stale id.
            if self
                .hover_popover
                .target()
                .is_some_and(|id| self.graph.node(id).is_none())
            {
                self.hover_popover.cancel();
            }
            let mut sel = Self::selected_nodes(cx);
            let before = sel.len() + self.selected_edges.len();
            sel.retain(|id| self.graph.node(*id).is_some());
            // Only publish when the pruning (or a truncated context) actually
            // moved the selection. A parameter drag changes the graph on every
            // mouse move while the selection stays put, and re-publishing the
            // identical `CanvasSelection` would wake its own wave of global
            // observers — the Viewer walking the document for its gesture
            // targets, the Outliner repainting — for no change at all.
            if !self.selection_matches(&sel, cx) {
                self.set_selected_nodes(sel, cx);
            }
            let edge_ids: HashSet<EdgeId> = self.graph.edges().map(|e| e.id).collect();
            if self.selected_edges.iter().any(|id| !edge_ids.contains(id)) {
                Arc::make_mut(&mut self.selected_edges).retain(|id| edge_ids.contains(id));
            }
            if before > 0 {
                // Any graph change can alter the selected nodes' values,
                // exposure, or driven state (undo/redo, external edits):
                // republish so the Properties panel never shows stale
                // driven info. Same-identity targets refresh in place, so
                // this cannot steal an unrelated selection.
                self.notify_properties_selection(cx);
            }
        }
    }

    pub(super) fn sync_from_project(
        &mut self,
        _project: &Entity<ProjectState>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_from_document(cx);
        cx.notify();
    }

    /// Breadcrumb segments: `(label, Some(depth))` for clickable segments
    /// (depth = number of subnet segments to keep), `(label, None)` for the
    /// composition prefix.
    pub(super) fn breadcrumbs(&self, cx: &App) -> Vec<(String, Option<usize>)> {
        let Some(context) = &self.context else {
            return Vec::new();
        };
        let Some(project) = &self.project else {
            return Vec::new();
        };
        let document = project.read(cx).document(cx);
        let Some(comp) = document.get_composition(context.comp) else {
            return Vec::new();
        };
        let Some(layer) = comp.get_layer(context.layer) else {
            return Vec::new();
        };

        let mut crumbs = vec![(comp.name.clone(), None), (layer.name.clone(), Some(0))];
        let mut graph = &layer.network;
        for (i, subnet) in context.subnets.iter().enumerate() {
            let label = graph
                .node(*subnet)
                .map(|n| crate::node_locale::display_label(n, &self.registry))
                .unwrap_or_else(|| "?".to_string());
            crumbs.push((label, Some(i + 1)));
            graph = match graph.node(*subnet).and_then(|n| n.subnet.as_deref()) {
                Some(inner) => inner,
                None => break,
            };
        }
        crumbs
    }

    // ----- document commits (REQ-LAYER-009) ----------------------------------

    /// Splice `graph` into the document at the current context and record
    /// one undo step.
    ///
    /// `key_rename` is the parameter key the edit moved, if it moved one: it
    /// travels into the same commit so the declarations bound to that key
    /// follow it (see [`Self::edit_custom_ports`]). Every other edit passes
    /// `None` — nothing else in this panel can rename a parameter key.
    pub(super) fn commit_graph(
        &mut self,
        graph: Graph,
        key_rename: Option<KeyRename>,
        cx: &mut Context<Self>,
    ) {
        self.commit_port_edit(graph, key_rename, None, cx);
    }

    /// [`Self::commit_graph`] for the one edit that also moves a pin of the
    /// subnet node enclosing the open network ([`PinRename`]).
    pub(super) fn commit_port_edit(
        &mut self,
        graph: Graph,
        key_rename: Option<KeyRename>,
        pin_rename: Option<PinRename>,
        cx: &mut Context<Self>,
    ) {
        self.commit_to_document(
            graph,
            key_rename,
            pin_rename,
            InvalidationHint::Structural,
            true,
            cx,
        );
        self.notify_properties_selection(cx);
    }

    /// Apply `build`'s operations to the open network through the edit layer
    /// as one Document undo step, then show the result. A refused edit leaves
    /// the document and the panel as they were. Without a project and an open
    /// network there is nothing to edit.
    pub(super) fn network_edit(
        &mut self,
        build: impl FnOnce(&NetworkPath) -> Vec<EditOp>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(project), Some(context)) = (self.project.clone(), self.context.clone()) else {
            return false;
        };
        let ops = build(&context);
        if let Err(err) = project.update(cx, |project, cx| project.commit_edit_ops(&ops, cx)) {
            tracing::debug!(%err, code = err.error.code(), "node editor edit refused");
            return false;
        }
        let Some(graph) = resolve_network(project.read(cx).document(cx), &context).cloned() else {
            return false;
        };
        self.graph = graph;
        self.refresh_graph_caches(cx);
        self.notify_properties_selection(cx);
        true
    }

    /// Connect ports and normalize the target variadic group as one Document
    /// undo step.
    pub(super) fn connect_ports(
        &mut self,
        source: NodeId,
        source_port: OutputPortIndex,
        target: NodeId,
        target_port: InputPortIndex,
        cx: &mut Context<Self>,
    ) {
        let end = |node: NodeId, port: u32| Endpoint {
            node: NodeRef::Id(node),
            port: PortRef::Index(port),
        };
        self.network_edit(
            |path| {
                vec![EditOp::Connect {
                    path: path.clone().into(),
                    from: end(source, source_port.0),
                    to: end(target, target_port.0),
                }]
            },
            cx,
        );
    }

    /// Remove an edge and normalize its target variadic group as one Document
    /// undo step.
    pub(super) fn remove_edge(&mut self, edge_id: EdgeId, cx: &mut Context<Self>) {
        self.network_edit(
            |path| {
                vec![EditOp::Disconnect {
                    path: path.clone().into(),
                    edge: edge_id,
                }]
            },
            cx,
        );
    }

    /// Delete `edges`, then `nodes`, as one undo step and clear the selection.
    /// Ids the open network no longer has are skipped rather than failing the
    /// whole delete.
    pub(super) fn delete_items(
        &mut self,
        edges: Vec<EdgeId>,
        nodes: Vec<NodeId>,
        cx: &mut Context<Self>,
    ) {
        let edges: Vec<_> = edges
            .into_iter()
            .filter(|id| self.graph.edge(*id).is_some())
            .collect();
        let nodes: Vec<_> = nodes
            .into_iter()
            .filter(|id| self.graph.node(*id).is_some())
            .collect();
        if !(edges.is_empty() && nodes.is_empty()) {
            self.network_edit(
                |path| {
                    let disconnect = edges.iter().map(|edge| EditOp::Disconnect {
                        path: path.clone().into(),
                        edge: *edge,
                    });
                    let remove = nodes.iter().map(|node| EditOp::RemoveNode {
                        path: path.clone().into(),
                        node: NodeRef::Id(*node),
                    });
                    disconnect.chain(remove).collect()
                },
                cx,
            );
        }
        self.clear_selected_nodes(cx);
        self.selected_edges = Arc::default();
    }

    /// Toggle one parameter input port as one structural Document undo step.
    /// Removing a port also removes its connected edges atomically in
    /// [`Graph::remove_param_port`].
    pub fn toggle_param_port(&mut self, node_id: NodeId, key: &str, cx: &mut Context<Self>) {
        let Some(node) = self.graph.node(node_id) else {
            return;
        };
        let exposed = node.param_port_index(key).is_some();
        // An identifier parameter must not be *driven* either: a Scalar wire
        // into `layer.ref`'s `layer` makes the referenced id a function of the
        // frame (`param_port_overlay` converts it), which is the same hole the
        // keyframe toggle refuses — the id scan reads stored values, so a
        // wire-driven reference is invisible to it.
        //
        // Only the **exposing** half is refused, and only here, on the UI path.
        // Removing an existing port stays possible so a document that already
        // holds one is not stuck with it, and `Graph::expose_param_port` /
        // `Document::validate` are deliberately left alone: rejecting the port
        // down there would make an existing document fail to open, which trades
        // this bug for data loss (`HIGH-26`, "what saved must open"). Closing
        // the API path is tracked as a separate issue.
        if !exposed
            && ravel_core::composition::validate::is_identifier_parameter(&node.type_key, key)
        {
            return;
        }
        let result = if exposed {
            self.graph.clone().remove_param_port(node_id, key)
        } else {
            self.graph.clone().expose_param_port(node_id, key)
        };
        if let Ok(graph) = result {
            self.commit_graph(graph, None, cx);
        }
    }

    // ----- network interface ports (REQ-LAYER-002, REQ-LAYER-003) -----------

    /// Run one custom-port edit against the open network and commit it as a
    /// single structural Document undo step.
    ///
    /// Every operation here goes through [`Self::commit_graph`], so the whole
    /// edit — the port, the parameter that pairs with it, the edges the
    /// change costs, and the exposed parameter declarations that name the
    /// parameter key it moved ([`PortEdit::key_rename`]) — lands in one
    /// Document snapshot. The `Err` is handed back rather than logged: a
    /// rejected name or type is something the user typed, and the Properties
    /// panel that called in is the place to say so. Without an open network
    /// there is nothing to edit and nothing went wrong, so that is a silent
    /// no-op.
    pub(super) fn edit_custom_ports(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(Graph, NetworkContext) -> Result<PortEdit, NetworkError>,
    ) -> Result<(), NetworkError> {
        let Some(context) = self.context.as_ref().map(NetworkPath::context) else {
            return Ok(());
        };
        let (graph, key_rename, pin_rename) = edit(self.graph.clone(), context)?.into_parts();
        // A port edit that changed nothing — the group already selected, a
        // move that ran into a fixed neighbour — hands back the graph it was
        // given. Committing it anyway would push an undo step with no
        // difference in it and mark the project dirty, which is the rule the
        // declaration list already follows (`Graph::ptr_eq` is O(1) and only
        // returns true for the shared root, so a real edit never trips it).
        if graph.ptr_eq(&self.graph) && key_rename.is_none() && pin_rename.is_none() {
            return Ok(());
        }
        self.commit_port_edit(graph, key_rename, pin_rename, cx);
        // The edit went straight into `self.graph`, so the document observer
        // will find nothing to re-sync and the teardown in
        // `refresh_from_document` never runs. Every caller of this funnel —
        // this panel's context menu and the Properties Ports section through
        // `NodeEditorHandle` — reaches it here instead.
        self.invalidate_port_interactions(cx);
        cx.notify();
        Ok(())
    }

    /// Append a custom port named `name` to the interface node `node_id`
    /// (an In node's output plus its parameter, an Out node's input).
    pub fn add_custom_port(
        &mut self,
        node_id: NodeId,
        name: &str,
        port_type: CustomPortType,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, context| {
            ravel_core::network::add_custom_port(graph, node_id, name, port_type, context)
                .map(PortEdit::from)
        })
    }

    /// Remove the custom port `name`, its parameter, and its edges.
    pub fn remove_custom_port(
        &mut self,
        node_id: NodeId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, context| {
            ravel_core::network::remove_custom_port(graph, node_id, name, context)
                .map(PortEdit::from)
        })
    }

    /// Rename the custom port `old_name`, carrying its parameter with it.
    pub fn rename_custom_port(
        &mut self,
        node_id: NodeId,
        old_name: &str,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, context| {
            ravel_core::network::rename_custom_port(graph, node_id, old_name, new_name, context)
        })
    }

    /// Give the custom port `name` a new type, dropping the edges the new
    /// type cannot carry.
    pub fn set_custom_port_type(
        &mut self,
        node_id: NodeId,
        name: &str,
        port_type: CustomPortType,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, context| {
            ravel_core::network::set_custom_port_type(graph, node_id, name, port_type, context)
                .map(PortEdit::from)
        })
    }

    /// Put the custom parameter `name` of the In node `node_id` into the
    /// display group `group` (empty takes it out of every group).
    pub fn set_custom_port_group(
        &mut self,
        node_id: NodeId,
        name: &str,
        group: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, _context| {
            ravel_core::network::set_custom_port_group(graph, node_id, name, group)
                .map(PortEdit::from)
        })
    }

    /// Add or remove the output port `name` on a node whose outputs are
    /// picked from its type's candidate set (`layer.info`, `comp.info`).
    ///
    /// The candidates are resolved here, from the registry this panel already
    /// holds, so the core call cannot be handed a set that belongs to another
    /// type. A node the open network does not hold offers nothing, which the
    /// core then refuses by name — the same answer as a stale row.
    pub fn set_output_option(
        &mut self,
        node_id: NodeId,
        name: &str,
        present: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        let options = self
            .graph
            .node(node_id)
            .map(|node| self.registry.output_options(&node.type_key).to_vec())
            .unwrap_or_default();
        let name = name.to_string();
        self.edit_custom_ports(cx, move |graph, _context| {
            ravel_core::network::set_output_option(graph, node_id, &name, present, &options)
                .map(PortEdit::from)
        })
    }

    /// Move the custom port `name` one slot earlier (`offset < 0`) or later
    /// (`offset > 0`), never past a built-in port.
    pub fn move_custom_port(
        &mut self,
        node_id: NodeId,
        name: &str,
        offset: i32,
        cx: &mut Context<Self>,
    ) -> Result<(), NetworkError> {
        self.edit_custom_ports(cx, |graph, _context| {
            ravel_core::network::move_custom_port(graph, node_id, name, offset).map(PortEdit::from)
        })
    }

    // ----- collapse / extract (REQ-LAYER-003) -------------------------------

    /// Move `targets` into a new subnet node as one Document undo step, and
    /// leave the selection on the node that now owns them.
    ///
    /// The selection moves because the nodes the user was working on are no
    /// longer in this network: keeping their ids selected would name nodes a
    /// level down that nothing here can show, and clearing it outright would
    /// throw away the one thing the operation produced. The refused cases are
    /// the ones [`subnet_menu_model`] disables, so reaching one here means the
    /// graph moved under an open menu — logged, not shown, because nothing was
    /// destroyed and nothing is half-applied.
    pub(super) fn collapse_to_subnet(&mut self, targets: &[NodeId], cx: &mut Context<Self>) {
        if self.context.is_none() {
            return;
        }
        match ravel_core::network::collapse_to_subnet(self.graph.clone(), targets.iter().copied()) {
            Ok((graph, subnet)) => {
                self.selected_edges = Arc::default();
                self.set_selected_nodes(std::iter::once(subnet).collect(), cx);
                self.commit_graph(graph, None, cx);
                // The commit writes `self.graph` directly, so the document
                // observer finds nothing to re-sync; the port lists this edit
                // moved are stale in exactly the interactions that hold port
                // indices (see [`Self::invalidate_port_interactions`]).
                self.invalidate_port_interactions(cx);
            }
            Err(error) => tracing::warn!(%error, "collapse to subnet refused"),
        }
        cx.notify();
    }

    /// Move the contents of the subnet node `node_id` back into the open
    /// network as one Document undo step, selecting what came out.
    ///
    /// The new selection is read from the graph rather than from the inner
    /// node ids: a node whose id the parent already used is renumbered on the
    /// way out ([`ravel_core::network::extract_subnet`]), so "what is here now
    /// that was not before" is the only description that stays true.
    pub(super) fn extract_subnet(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        if self.context.is_none() {
            return;
        }
        let before: HashSet<NodeId> = self.graph.node_ids().collect();
        match ravel_core::network::extract_subnet(self.graph.clone(), node_id) {
            Ok(graph) => {
                let extracted: HashSet<NodeId> =
                    graph.node_ids().filter(|id| !before.contains(id)).collect();
                self.selected_edges = Arc::default();
                self.set_selected_nodes(extracted, cx);
                self.commit_graph(graph, None, cx);
                self.invalidate_port_interactions(cx);
            }
            Err(error) => tracing::warn!(%error, "subnet extraction refused"),
        }
        cx.notify();
    }

    pub(super) fn commit_to_document(
        &mut self,
        graph: Graph,
        key_rename: Option<KeyRename>,
        pin_rename: Option<PinRename>,
        hint: InvalidationHint,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        self.graph = graph.clone();
        self.refresh_graph_caches(cx);
        let (Some(project), Some(context)) = (self.project.clone(), self.context.clone()) else {
            return;
        };
        project.update(cx, |project, cx| {
            // `pin_rename` is what the enclosing subnet node's pin sync needs
            // to read the edit as a rename instead of a delete plus an add.
            let Some(doc) = replace_network_renaming_pin(
                project.document(cx),
                &context,
                graph,
                pin_rename.as_ref(),
            ) else {
                return;
            };
            // The declarations move with the parameter key in the same
            // snapshot as the graph that moved it: an undo step that carried
            // one without the other would leave the project's external
            // contract naming a parameter nothing has (REQ-PROJ-006).
            let doc = match &key_rename {
                Some(rename) => ravel_core::exposed::apply::follow_key_rename(doc, rename),
                None => doc,
            };
            if commit {
                project.commit_document(doc, hint, cx);
            } else {
                project.apply_document(doc, hint, cx);
            }
        });
    }

    /// The layer-local frame at the playhead for the network being edited,
    /// resolved from the context's owning layer and the shared
    /// [`PlaybackPosition`](super::PlaybackPosition) (REQ-LAYER-006).
    /// `None` without a context or when the owning layer is gone.
    pub fn current_local_frame(&self, cx: &App) -> Option<u64> {
        self.local_frame_at(None, cx)
    }

    /// [`Self::current_local_frame`] for an explicit playback `frame` (`None`
    /// = the one under the playhead now).
    pub(super) fn local_frame_at(&self, frame: Option<u64>, cx: &App) -> Option<u64> {
        let context = self.context.as_ref()?;
        let project = self.project.as_ref()?;
        let document = project.read(cx).document(cx);
        let layer = document
            .get_composition(context.comp)?
            .get_layer(context.layer)?;
        let frame = frame.unwrap_or_else(|| {
            cx.try_global::<super::PlaybackPosition>()
                .map(|position| position.frame)
                .unwrap_or_default()
        });
        Some(ravel_ui::keyframes::layer_local_frame(layer, frame))
    }

    /// The context an expression-driven channel is *displayed* through.
    ///
    /// Only the frame rate and the resolutions are read from it, by the
    /// parameter-expression vocabulary (`fps`, `res.*`, `comp.*`). Nothing
    /// here asks the evaluator for anything, so building it is as cheap as
    /// reading the composition's settings.
    ///
    /// Falls back to a 30 fps, 1×1 context when the panel is not attached to a
    /// composition — which is also when there is no document value to show, so
    /// the fallback is never what a user reads.
    pub fn display_eval_context(&self, cx: &App) -> EvalContext {
        let resolved = (|| {
            let context = self.context.as_ref()?;
            let project = self.project.as_ref()?;
            let document = project.read(cx).document(cx);
            let comp = document.get_composition(context.comp)?;
            let frame = self.current_local_frame(cx).unwrap_or(0);
            Some(EvalContext::new(frame, comp.frame_rate, comp.resolution))
        })();
        resolved.unwrap_or_else(|| EvalContext::new(0, FrameRate::new(30, 1), (1, 1)))
    }

    /// Toggle a keyframe at the current layer-local frame on the parameter
    /// `param_key` of `node_id` (REQ-LAYER-004): a constant `Float`
    /// parameter converts to a keyframed channel; keyed channels drop their
    /// key at the frame (the last key reverts to a constant). Multi-
    /// component channels key all components together. `Int` / `Bool` /
    /// `String` parameters are constant-only in v1. One Document undo step
    /// per call; a no-op without a network context.
    pub fn toggle_param_keyframe(
        &mut self,
        node_id: NodeId,
        param_key: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(local_frame) = self.current_local_frame(cx) else {
            return;
        };
        let Some(node) = self.graph.node(node_id) else {
            return;
        };
        let Some(param) = node.parameters.iter().find(|p| p.key == param_key) else {
            return;
        };
        // An identifier parameter is not animatable, and the Properties row
        // hides its toggle for that reason. Refusing here as well is what
        // makes the rule hold for every caller of this method, not just the one
        // that draws the button (`is_identifier_parameter` is the single place
        // that says which parameters those are).
        if ravel_core::composition::validate::is_identifier_parameter(&node.type_key, param_key) {
            return;
        }
        let value = match &param.value {
            ParameterValue::Float(v) => {
                let mut channel = AnimationChannel::constant(*v);
                insert_channel_key(&mut channel, local_frame);
                ParameterValue::Channel(channel)
            }
            ParameterValue::Channel(channel) => {
                let mut channel = channel.clone();
                let toggled = if channel_has_key(&channel, local_frame) {
                    remove_channel_key(&mut channel, local_frame)
                } else {
                    insert_channel_key(&mut channel, local_frame)
                };
                if !toggled {
                    return;
                }
                ParameterValue::Channel(channel)
            }
            ParameterValue::Channel2(channels) => {
                let mut channels = channels.clone();
                if !toggle_components_key(&mut channels, local_frame) {
                    return;
                }
                ParameterValue::Channel2(channels)
            }
            ParameterValue::Channel3(channels) => {
                let mut channels = channels.clone();
                if !toggle_components_key(&mut channels, local_frame) {
                    return;
                }
                ParameterValue::Channel3(channels)
            }
            ParameterValue::Channel4(channels) => {
                let mut channels = channels.clone();
                if !toggle_components_key(&mut channels, local_frame) {
                    return;
                }
                ParameterValue::Channel4(channels)
            }
            ParameterValue::Int(v) => {
                use ravel_core::animation::int_channel::{IntChannel, IntKeyframeCurve};
                use ravel_core::animation::interpolation::Interpolation;
                let mut curve = IntKeyframeCurve::with_default(*v);
                curve.insert(local_frame, *v, Interpolation::Linear);
                ParameterValue::IntChannel(IntChannel::keyframes(curve))
            }
            ParameterValue::IntChannel(channel) => {
                use ravel_core::animation::int_channel::{
                    IntChannelSource, IntKeyframeCurve, set_int_curve_value,
                };
                use ravel_core::animation::interpolation::Interpolation;
                let mut channel = channel.clone();
                let toggled = match &mut channel.source {
                    IntChannelSource::Constant(v) => {
                        let value = *v;
                        let mut curve = IntKeyframeCurve::with_default(value);
                        curve.insert(local_frame, value, Interpolation::Linear);
                        channel.source = IntChannelSource::Keyframes(curve);
                        true
                    }
                    IntChannelSource::Keyframes(curve) => {
                        if curve.keyframes().iter().any(|k| k.frame == local_frame) {
                            if let Some(removed) = curve.remove(local_frame) {
                                if curve.is_empty() {
                                    channel.source = IntChannelSource::Constant(removed.value);
                                }
                                true
                            } else {
                                false
                            }
                        } else {
                            let sample = curve.sample(local_frame as f64);
                            set_int_curve_value(curve, local_frame, sample);
                            true
                        }
                    }
                    _ => false,
                };
                if !toggled {
                    return;
                }
                ParameterValue::IntChannel(channel)
            }
            // A string has no channel to hold a constant, so the round trip is
            // one variant wider: keying re-types to `StringSteps` and removing
            // the last key returns to a plain `String`. `StepCurve::keyed`
            // seeds the curve's **default** with the constant the parameter
            // had, and that default is what the return reads — not the key
            // that happened to be removed last. Reading the removed key
            // instead loses the original the moment a second key is edited to
            // something else: key A then key B, remove both, and the parameter
            // would come back holding B.
            ParameterValue::String(v) => {
                ParameterValue::StringSteps(StepCurve::keyed(local_frame, v.clone()))
            }
            ParameterValue::StringSteps(steps) => {
                let mut steps = steps.clone();
                if steps.contains_key(local_frame) {
                    steps.remove(local_frame).expect("key checked above");
                    if steps.is_empty() {
                        ParameterValue::String(steps.default_value().clone())
                    } else {
                        ParameterValue::StringSteps(steps)
                    }
                } else {
                    let held = steps.sample(local_frame as f64).clone();
                    steps.insert(local_frame, held);
                    ParameterValue::StringSteps(steps)
                }
            }
            // Bool stays constant-only in v1 (REQ-LAYER-004), and so do
            // PathPoints / Curve / Ramp.
            _ => return,
        };
        let mut updated = (**node).clone();
        updated
            .parameters
            .iter_mut()
            .find(|p| p.key == param_key)
            .expect("parameter checked above")
            .value = value;
        let graph = self.graph.clone().replace_node(Arc::new(updated));
        self.commit_to_document(
            graph,
            None,
            None,
            InvalidationHint::Params(vec![node_id]),
            true,
            cx,
        );
        // Refresh the properties snapshot so the key-toggle state re-renders.
        self.notify_properties_selection(cx);
        cx.notify();
    }

    /// Attach or detach an expression on every channel of `param_key`
    /// (REQ-CORE-014).
    ///
    /// Attaching seeds each component with the value it already shows, so
    /// reaching for an expression does not move the picture; detaching freezes
    /// the value that is on screen. One `commit_to_document`, so one undo step
    /// per click — the same contract as the keyframe stopwatch beside it.
    pub fn toggle_param_expression(
        &mut self,
        node_id: NodeId,
        param_key: &str,
        cx: &mut Context<Self>,
    ) {
        let frame = self.current_local_frame(cx).unwrap_or(0) as f64;
        let eval = self.display_eval_context(cx);
        let edited = {
            let Some(node) = self.graph.node(node_id) else {
                return;
            };
            let Some(param) = node.parameters.iter().find(|p| p.key == param_key) else {
                return;
            };
            if expression::has_expression(&param.value) {
                expression::detach(&param.value, frame, &eval)
            } else {
                // `None` when no component can take an expression without
                // destroying what drives it; the panel greys the badge for
                // exactly that case, so there is nothing to commit here.
                expression::attach(&param.value)
            }
        };
        let Some(edited) = edited else {
            return;
        };
        self.replace_param_value(node_id, param_key, edited, cx);
    }

    /// Store `source` on one component of `param_key`.
    ///
    /// **Written whether or not it compiles.** `ParameterExpression` keeps the
    /// text of a source it could not compile and persists only that text, so a
    /// half-typed expression survives the edit, a save and a reload; the error
    /// is what the row displays. Refusing the commit here would delete the
    /// author's work at the one moment they are most likely to be mid-word.
    pub fn set_param_expression(
        &mut self,
        node_id: NodeId,
        param_key: &str,
        component: usize,
        source: &str,
        cx: &mut Context<Self>,
    ) {
        let edited = {
            let Some(node) = self.graph.node(node_id) else {
                return;
            };
            let Some(param) = node.parameters.iter().find(|p| p.key == param_key) else {
                return;
            };
            if expression::component_expression(&param.value, component)
                .is_some_and(|existing| existing.source() == source)
            {
                return;
            }
            expression::set_source(&param.value, component, source)
        };
        let Some(edited) = edited else {
            return;
        };
        self.replace_param_value(node_id, param_key, edited, cx);
    }

    /// Write one parameter back into the graph and commit it as a single undo
    /// step.
    pub(super) fn replace_param_value(
        &mut self,
        node_id: NodeId,
        param_key: &str,
        value: ParameterValue,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.graph.node(node_id) else {
            return;
        };
        let mut updated = (**node).clone();
        let Some(parameter) = updated.parameters.iter_mut().find(|p| p.key == param_key) else {
            return;
        };
        parameter.value = value;
        let graph = self.graph.clone().replace_node(Arc::new(updated));
        self.commit_to_document(
            graph,
            None,
            None,
            InvalidationHint::Params(vec![node_id]),
            true,
            cx,
        );
        self.notify_properties_selection(cx);
        cx.notify();
    }

    /// Applies a property edit called directly by the Properties panel.
    ///
    /// Numeric values are clamped to the parameter's hard range (registry
    /// metadata). A value that decides part of the node's shape brings that
    /// with it in the same commit: `attribute.set`'s `value` follows its
    /// `type`, and `layer.ref`'s output port takes the type of the port it
    /// references. Channel-backed parameters keep their channel: a constant
    /// channel updates its constant, a keyframed channel gets a key at the
    /// current layer-local frame (REQ-LAYER-004). Live edits
    /// (`commit == false`, e.g. mid-scrub) update the document without
    /// recording undo; the gesture-ending `commit == true` call records one
    /// Document undo step for the whole edit.
    #[cfg(test)]
    pub(crate) fn apply_property_change(
        &mut self,
        node_ids: &[NodeId],
        key: &str,
        value: &ravel_ui::properties::PropertyValue,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        self.apply_property_change_at(node_ids, key, value, commit, None, cx);
    }

    /// [`Self::apply_property_change`] keyed at playback `frame` instead of the
    /// playhead (`None` = now): a value typed during playback belongs to the
    /// frame that was showing when the user started typing.
    #[cfg(test)]
    pub(crate) fn apply_property_change_at(
        &mut self,
        node_ids: &[NodeId],
        key: &str,
        value: &ravel_ui::properties::PropertyValue,
        commit: bool,
        frame: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let (Some(project), Some(path)) = (self.project.clone(), self.context.clone()) else {
            return;
        };
        super::node_ops::apply_property_change_at(
            &project, &path, node_ids, key, value, commit, frame, cx,
        );
        if let Some(graph) = resolve_network(project.read(cx).document(cx), &path).cloned() {
            self.graph = graph;
            self.refresh_graph_caches(cx);
            cx.notify();
        }
    }

    // ----- clipboard / editing ------------------------------------------------

    /// `targets` minus the network boundary nodes. `net.in` / `net.out` are
    /// the fixed interface of a layer network (REQ-LAYER-002) — exactly one
    /// of each must exist — so copy / duplicate / delete / bypass never
    /// target them.
    pub(super) fn editable_targets(
        graph: &Graph,
        targets: impl IntoIterator<Item = NodeId>,
    ) -> Vec<NodeId> {
        targets
            .into_iter()
            .filter(|id| {
                graph.node(*id).is_some_and(|node| {
                    !ravel_core::network::is_in_node(node)
                        && !ravel_core::network::is_out_node(node)
                })
            })
            .collect()
    }

    pub(super) fn copy_selected(&mut self, cx: &App) {
        let sel = Self::selected_nodes(cx);
        let Some(content) = self.content_for_nodes(sel.iter().copied()) else {
            return;
        };
        self.clipboard = Some(content);
    }

    fn content_for_nodes(
        &self,
        nodes: impl IntoIterator<Item = NodeId>,
    ) -> Option<ClipboardContent> {
        let ids = Self::editable_targets(&self.graph, nodes);
        if ids.is_empty() {
            return None;
        }
        let nodes: Vec<Node> = ids
            .iter()
            .filter_map(|id| self.graph.node(*id).map(|n| (**n).clone()))
            .collect();
        let node_ids: HashSet<NodeId> = ids.into_iter().collect();
        let edges: Vec<Edge> = self
            .graph
            .edges()
            .filter(|e| node_ids.contains(&e.source) && node_ids.contains(&e.target))
            .cloned()
            .collect();
        Some(ClipboardContent { nodes, edges })
    }

    pub(super) fn paste(&mut self, offset: (f32, f32), cx: &mut Context<Self>) {
        if self.context.is_none() {
            return;
        }
        let content = match &self.clipboard {
            Some(c) => c.clone(),
            None => return,
        };
        self.paste_content(content, offset, cx);
    }

    fn paste_content(
        &mut self,
        content: ClipboardContent,
        offset: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.context.is_none() {
            return;
        }

        // Fresh ids for the whole hierarchy, not just the pasted nodes: a
        // subnet node clones its inner `Arc<Graph>`, and an inner node that
        // kept its id would share the evaluator's one processor entry (and its
        // cache path) with the node it was copied from.
        let (copies, id_map) = Graph::duplicate_nodes_with_fresh_ids(&content.nodes);
        let mut graph = self.graph.clone();

        for (z, mut new_node) in (Self::next_z(&graph)..).zip(copies) {
            new_node.metadata.position.0 += offset.0;
            new_node.metadata.position.1 += offset.1;
            new_node.metadata.z = z;
            if let Ok(g) = graph.clone().add_node(new_node) {
                graph = g;
            }
        }

        for edge in &content.edges {
            let Some(&new_src) = id_map.get(&edge.source) else {
                continue;
            };
            let Some(&new_tgt) = id_map.get(&edge.target) else {
                continue;
            };
            if let Ok(g) = graph.clone().add_edge(
                EdgeId::next(),
                new_src,
                edge.source_port,
                new_tgt,
                edge.target_port,
            ) {
                graph = g;
            }
        }

        // Only the pasted nodes themselves: `id_map` also carries the inner
        // nodes of every pasted subnet, which live in another graph and are
        // not selectable here.
        let new_sel: HashSet<NodeId> = content
            .nodes
            .iter()
            .filter_map(|node| id_map.get(&node.id).copied())
            .collect();
        self.set_selected_nodes(new_sel, cx);
        self.commit_graph(graph, None, cx);
    }

    pub(super) fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let sel = Self::selected_nodes(cx);
        let Some(content) = self.content_for_nodes(sel.iter().copied()) else {
            return;
        };
        self.paste_content(content, (20.0, 20.0), cx);
    }

    pub(super) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let sel = Self::selected_nodes(cx);
        let nodes = Self::editable_targets(&self.graph, sel.iter().copied());
        if nodes.is_empty() && self.selected_edges.is_empty() {
            return;
        }

        let edges: Vec<_> = self.selected_edges.iter().copied().collect();
        self.delete_items(edges, nodes, cx);
    }

    pub(super) fn trace_action(cx: &mut App, command: CommandId, outcome: &str) {
        crate::trace::record(
            cx,
            crate::trace::TraceEntry {
                source: crate::trace::TraceSource::PanelKeyDown,
                command: Some(command),
                focused_instance: crate::trace::focused_instance(cx),
                handler: "NodeEditorPanel::on_action",
                outcome: Some(outcome.to_string()),
            },
        );
    }

    pub(super) fn on_copy(&mut self, _: &EditCopy, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selected(cx);
        Self::trace_action(cx, CommandId::EditCopy, "copy_selected");
    }

    pub(super) fn on_paste(&mut self, _: &EditPaste, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste((20.0, 20.0), cx);
        Self::trace_action(cx, CommandId::EditPaste, "paste");
        cx.notify();
    }

    pub(super) fn on_duplicate(
        &mut self,
        _: &EditDuplicate,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.duplicate_selected(cx);
        Self::trace_action(cx, CommandId::EditDuplicate, "duplicate_selected");
        cx.notify();
    }

    pub(super) fn on_delete(
        &mut self,
        _: &EditDelete,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_selected(cx);
        Self::trace_action(cx, CommandId::EditDelete, "delete_selected");
        cx.notify();
    }

    pub(super) fn on_collapse_to_subnet(
        &mut self,
        _: &NodeCollapseToSubnet,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<NodeId> = Self::selected_nodes(cx).into_iter().collect();
        self.collapse_to_subnet(&targets, cx);
        Self::trace_action(cx, CommandId::NodeCollapseToSubnet, "collapse_to_subnet");
    }

    pub(super) fn on_extract_subnet(
        &mut self,
        _: &NodeExtractSubnet,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<NodeId> = Self::selected_nodes(cx).into_iter().collect();
        let Some(node_id) = subnet_menu_model(&self.graph, &targets).extract else {
            return;
        };
        self.extract_subnet(node_id, cx);
        Self::trace_action(cx, CommandId::NodeExtractSubnet, "extract_subnet");
    }

    pub(super) fn on_auto_layout(
        &mut self,
        _: &NodeAutoLayout,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.auto_layout_nodes(cx);
        Self::trace_action(cx, CommandId::NodeAutoLayout, "auto_layout_nodes");
        cx.notify();
    }

    /// Lay the selected nodes out in layers — the whole network when nothing
    /// is selected — as one structural Document undo step.
    ///
    /// Nothing calls this but the command: `NodeMetadata::position` is saved
    /// data, and a collapse, an extract or a node insertion must not silently
    /// rewrite where the user put things (`M5-ux/node-graph-readability.md`).
    /// A layout that moves nothing records no undo step, for the same reason
    /// [`Self::set_bypass`] does not.
    pub(super) fn auto_layout_nodes(&mut self, cx: &mut Context<Self>) {
        // `node_sizes` is measured in screen pixels; positions live in network
        // coordinates, which is what `fit_view` un-zooms for the same reason.
        let zoom = self.viewport.zoom;
        let sizes = self
            .render_cache
            .node_sizes
            .iter()
            .map(|(&id, &(w, h))| (id, (w / zoom, h / zoom)))
            .collect();
        let positions = auto_layout(
            &self.graph,
            &Self::selected_nodes(cx),
            &sizes,
            match self.flow_direction {
                FlowDirection::Horizontal => LayoutAxis::Horizontal,
                FlowDirection::Vertical => LayoutAxis::Vertical,
            },
        );

        let mut changed = false;
        let graph = positions
            .into_iter()
            .fold(self.graph.clone(), |graph, (id, position)| {
                let Some(node) = graph.node(id) else {
                    return graph;
                };
                if node.metadata.position == position {
                    return graph;
                }
                let mut moved = (**node).clone();
                moved.metadata.position = position;
                changed = true;
                graph.replace_node(Arc::new(moved))
            });
        if changed {
            self.commit_graph(graph, None, cx);
        }
    }

    pub(super) fn on_fit_view(
        &mut self,
        _: &ViewFit,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fit_view();
        Self::trace_action(cx, CommandId::ViewFit, "fit_view");
        cx.notify();
    }

    pub(super) fn fit_view(&mut self) {
        let rects: Vec<(f32, f32, f32, f32)> = self
            .graph
            .nodes()
            .filter(|n| !n.metadata.synthetic)
            .map(|n| {
                let (w, h) = painting::node_size_or_default(
                    &self.render_cache.node_sizes,
                    n,
                    self.viewport.zoom,
                    self.flow_direction,
                );
                let unzoomed_w = w / self.viewport.zoom;
                let unzoomed_h = h / self.viewport.zoom;
                (
                    n.metadata.position.0,
                    n.metadata.position.1,
                    unzoomed_w,
                    unzoomed_h,
                )
            })
            .collect();
        let (cw, ch) = self.canvas_size.get();
        self.viewport.fit_to_content(&rects, cw, ch, 40.0);
        self.refresh_node_sizes();
    }

    /// Set the bypass flag of every bypassable target node to `bypass` as
    /// one structural Document undo step. Bypassed nodes keep their wiring
    /// and pass a type-matching input through to each output unchanged (see
    /// the bypass notes in `ravel_core::eval`); non-bypassable nodes (pure
    /// generators, partially matched multi-output nodes, see
    /// [`Node::is_bypassable`]) are left untouched. Network boundary nodes
    /// (`net.in` / `net.out`) are filtered out up front — they are the
    /// network's fixed interface (REQ-LAYER-002) and can never be bypassed.
    /// A call that changes nothing records no undo step.
    pub(super) fn set_bypass(&mut self, targets: &[NodeId], bypass: bool, cx: &mut Context<Self>) {
        let mut changed = false;
        let graph = Self::editable_targets(&self.graph, targets.iter().copied())
            .into_iter()
            .fold(self.graph.clone(), |graph, id| {
                let Some(node) = graph.node(id) else {
                    return graph;
                };
                if !node.is_bypassable() || node.metadata.bypassed == bypass {
                    return graph;
                }
                let mut updated = (**node).clone();
                updated.metadata.bypassed = bypass;
                changed = true;
                graph.replace_node(Arc::new(updated))
            });
        if changed {
            self.commit_graph(graph, None, cx);
        }
    }

    /// Publish the current selection to the Properties panel. The target
    /// only identifies the network and node ids; the panel resolves live
    /// values (and driven state) from the document. The Viewer is
    /// untouched: it always shows the root composition output
    /// (REQ-LAYER-007).
    ///
    /// The ownership rule and the id order both live in
    /// [`super::publish_node_properties_target`], shared with the Viewer's
    /// selection publisher. What matters here: with nothing selected the panel
    /// withdraws only its *own* target, because opening a network as a
    /// consequence of a layer being selected must not blank the Properties
    /// panel that same selection just filled.
    pub(super) fn notify_properties_selection(&self, cx: &mut App) {
        let sel = Self::selected_nodes(cx);
        super::publish_node_properties_target(self.context.as_ref(), &sel, cx);
    }

    /// Adopt `style` and remember it.
    ///
    /// The choice is a preference rather than a property of this panel, this
    /// window or this project, so it is written to the global settings layer
    /// and read back by whatever node editor is built next
    /// (`M5-ux/node-graph-readability.md`, `NGR-3`). The field is kept in step
    /// so the current panel repaints without waiting to be rebuilt.
    pub(super) fn set_edge_style(&mut self, style: EdgeStyle, cx: &mut Context<Self>) {
        self.edge_style = style;
        crate::app_settings::update(
            crate::app_settings::SettingsScope::Global,
            |layer| layer.node_editor.edge_style = Some(style),
            cx,
        );
        cx.notify();
    }

    /// Adopt `flow` through the settings layer; the settings observer in
    /// [`Self::new`] re-measures and repaints every Node Editor, this one
    /// included. Positions are untouched — an alignment is a separate,
    /// undoable command.
    pub(super) fn set_flow_direction(&mut self, flow: FlowDirection, cx: &mut Context<Self>) {
        super::set_node_flow_direction(flow, cx);
    }

    pub(super) fn build_toolbar(&self, cx: &mut Context<Self>) -> Div {
        // Not `cx.listener`: that holds this panel mid-update, and the panel's
        // own `on_action` handler (alignment, fit) would then update it again.
        let dispatch = |command: CommandId| {
            let handle = self.focus_handle.clone();
            move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                handle.dispatch_action(
                    crate::workspace::command_action(command).as_ref(),
                    window,
                    cx,
                );
            }
        };
        let (flow_icon, flow_label) = toolbar_flow_face(self.flow_direction);
        let (edge_icon, edge_label) = toolbar_edge_face(self.edge_style);
        // Rule 6: with nothing drawn there is nothing to align or fit.
        let has_nodes = self.graph.nodes().any(|n| !n.metadata.synthetic);
        // Icon-only buttons: the tooltip names the *current* value for the
        // stateful ones, and doubles as the accessibility label (rule 7 — a
        // glyph alone does not say what it does).
        let icon_button = |id: &'static str, icon: RavelIcon, label: SharedString| {
            Button::new(id)
                // Test hook for `VisualTestContext::debug_bounds`.
                .debug_selector(|| id.into())
                .compact()
                .ghost()
                .icon(Icon::new(icon))
                .tooltip(label.clone())
                .accessibility_label(label)
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .flex_none()
            .gap_1()
            .px_1()
            .py(px(2.0))
            .border_b_1()
            .border_color(cx.tokens().colors.border)
            .child(
                icon_button("node-editor-flow-direction", flow_icon, flow_label.into())
                    .on_click(dispatch(CommandId::ViewToggleNodeFlowDirection)),
            )
            .child(
                icon_button("node-editor-edge-style", edge_icon, edge_label.into())
                    .on_click(dispatch(CommandId::ViewCycleNodeEdgeStyle)),
            )
            .child(
                icon_button(
                    "node-editor-auto-layout",
                    RavelIcon::AlignNodes,
                    t!(CommandId::NodeAutoLayout.label_key()).into(),
                )
                .disabled(!has_nodes)
                .on_click(dispatch(CommandId::NodeAutoLayout)),
            )
            .child(
                icon_button(
                    "node-editor-param-values",
                    RavelIcon::ParamValues,
                    t!(CommandId::ViewToggleNodeParamValues.label_key()).into(),
                )
                .selected(self.show_param_values)
                .on_click(dispatch(CommandId::ViewToggleNodeParamValues)),
            )
            .child(
                icon_button(
                    "node-editor-fit",
                    RavelIcon::ZoomFit,
                    t!(CommandId::ViewFit.label_key()).into(),
                )
                .disabled(!has_nodes)
                .on_click(dispatch(CommandId::ViewFit)),
            )
    }

    pub(super) fn build_breadcrumb_bar(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.tokens().colors;
        let crumbs = self.breadcrumbs(cx);

        let mut bar = div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(24.0))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(colors.tab_bar())
            .border_b_1()
            .border_color(colors.border)
            .text_xs();

        if crumbs.is_empty() {
            return bar;
        }

        let last = crumbs.len() - 1;
        for (i, (label, depth)) in crumbs.into_iter().enumerate() {
            if i > 0 {
                bar = bar.child(
                    div()
                        .flex_shrink_0()
                        .text_color(colors.muted_foreground)
                        .child(SharedString::from("/")),
                );
            }
            let color = if i == last {
                colors.foreground
            } else {
                colors.muted_foreground
            };
            // A crumb is a composition or node name: keep the trail on one
            // line and ellipsize the crumbs that no longer fit.
            let mut crumb = div()
                .id(SharedString::from(format!("crumb-{i}")))
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(SharedString::from(label));
            if let Some(depth) = depth
                && i != last
            {
                crumb = crumb.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        if let Some(context) = &this.context {
                            this.open_network(context.truncated(depth), cx);
                        }
                    }),
                );
            }
            bar = bar.child(crumb);
        }
        bar
    }
}

impl Focusable for NodeEditorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NodeEditorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.graph.clone();
        let viewport = self.viewport;
        let selected = Self::selected_nodes(cx);
        let selected_edges = Arc::clone(&self.selected_edges);
        let node_sizes = Arc::clone(&self.render_cache.node_sizes);
        let canvas_origin = self.canvas_origin.clone();
        let edge_style = self.edge_style;
        let flow = self.flow_direction;
        let colors = cx.tokens().colors;
        // Top-down nodes print no port names, so a name is drawn where the
        // user is pointing: the dot under the idle pointer, or the target a
        // dragged wire has snapped to (no dwell delay).
        let port_label = if flow == FlowDirection::Vertical {
            match &self.drag {
                DragMode::None => self.hovered_port.as_ref(),
                DragMode::Connect { snap, .. } => snap.as_ref(),
                _ => None,
            }
            .and_then(|hit| {
                painting::port_name(&self.graph, hit)
                    .map(|name| (name.to_string(), hit.center, hit.is_output))
            })
        } else {
            None
        };
        let draft_line = match &self.drag {
            DragMode::Connect {
                from,
                to_point,
                snap,
            } => {
                let to = snap.as_ref().map(|s| s.center).unwrap_or(*to_point);
                Some((from.center, to))
            }
            _ => None,
        };
        let selection_box = match &self.drag {
            DragMode::SelectBox { start, current } => Some((*start, *current)),
            _ => None,
        };
        let canvas_cursor = self.pointer_hint.cursor();
        let active_drag_cursor = drag_cursor(&self.drag);

        let entity = cx.entity().downgrade();
        let add_node_menu = self.add_node_menu.clone();
        // Per-node load readouts, header tints, labels, parameter text, and
        // z-order: all are functions of the displayed graph and are rebuilt when
        // it changes (`refresh_graph_caches`), so a repaint only bumps `Arc`
        // refcounts (`MED-UI-08`, `LOW-UI-01`).
        let timings = Arc::clone(&self.render_cache.displayed_timings);
        let categories = Arc::clone(&self.render_cache.node_categories);
        let labels = Arc::clone(&self.render_cache.node_labels);
        let param_texts = Arc::clone(&self.render_cache.param_texts);
        let z_order = Arc::clone(&self.render_cache.z_order);
        // The very flag `node_sizes` above was measured with, so the picture
        // and the geometry can never disagree.
        let show_param_values = self.show_param_values;

        let breadcrumb = self.build_breadcrumb_bar(cx);
        let toolbar = self.build_toolbar(cx);

        // Hover info popover (DISC-2): always rendered, open or closed, so
        // the keyed PopoverState survives across frames. The zero-size
        // trigger anchors the deferred content below the hovered node
        // without adding a canvas hit target, and the content is rebuilt
        // from the document on every repaint, so animated values follow the
        // displayed frame without any evaluation request.
        // The anchor follows the hovered node even before the dwell opens
        // the popover: the popover positions itself from the trigger's
        // previous layout, so an anchor that only moved on the opening frame
        // would open at the canvas origin until something repainted.
        let hovered_node = self
            .hover_popover
            .target()
            .and_then(|id| self.graph.node(id));
        let anchor = hovered_node.map_or(point(px(0.0), px(0.0)), |node| {
            let (sx, sy) = self
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (w, _) = painting::node_size_or_default(
                &self.render_cache.node_sizes,
                node,
                self.viewport.zoom,
                self.flow_direction,
            );
            // Beside the node, not under it: a popover too tall for the room
            // below flips or slides upward, and from under the node that
            // lands it on top of the node it describes.
            point(px(sx + w + POPOVER_GAP), px(sy))
        });
        let hover_popover = match self
            .hover_popover
            .open_target()
            .and_then(|id| self.graph.node(id))
        {
            Some(node) => {
                let frame = self.current_local_frame(cx).unwrap_or(0);
                let eval = self.display_eval_context(cx);
                let info = hover_info(node, &self.registry, frame, &eval);
                hover_popover_element(Some(&info), anchor, true, cx)
            }
            None => hover_popover_element(None, anchor, false, cx),
        };

        // With no network open, say *why*: a multi-layer selection is a closed
        // state the user asked for, not a missing selection (REQ-UI-013).
        let no_network = self.context.is_none().then(|| {
            let message = if super::layer_selection(cx).layers().len() > 1 {
                t!("node_graph.multiple_layers")
            } else {
                t!("node_graph.no_network")
            };
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(colors.muted_foreground)
                .child(SharedString::from(message))
        });

        // A refused custom-port edit says why, in the canvas corner. The node
        // editor has no section footer to put the reason under (the
        // Properties Ports list does), and the message belongs to the panel
        // rather than to any one node, so it sits over the canvas until the
        // next port edit or the next context menu replaces it.
        let port_notice = self.port_error.clone().map(|message| {
            div()
                .absolute()
                .left_2()
                .bottom_2()
                .px_2()
                .py_1()
                .bg(colors.raised_surface())
                .border_1()
                .border_color(colors.border)
                .rounded_md()
                .shadow_sm()
                .text_xs()
                .text_color(colors.danger)
                .child(message)
        });

        let canvas_area = div()
            .id("node-editor-canvas")
            .relative()
            .flex_grow_1()
            .overflow_hidden()
            .cursor(canvas_cursor)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.canvas_left_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let (lx, ly) = this.local_from_event(event.position);
                    this.hover_popover.cancel();
                    this.drag = DragMode::Pan {
                        start_mouse: (lx, ly),
                        start_viewport: (this.viewport.x, this.viewport.y),
                    };
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let (lx, ly) = this.local_from_event(event.position);
                    if this.hover_popover.cancel() {
                        cx.notify();
                    }
                    // The refusal notice belongs to the edit that was just
                    // attempted; opening the menu again starts a new one.
                    if this.port_error.take().is_some() {
                        cx.notify();
                    }
                    this.last_right_click.set((lx, ly));
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    let drag = this.drag.clone();
                    match &drag {
                        DragMode::Connect {
                            from,
                            snap: Some(target),
                            ..
                        } => {
                            let (src_node, src_port, tgt_node, tgt_port) = if from.is_output {
                                (
                                    from.node_id,
                                    OutputPortIndex(from.port_index),
                                    target.node_id,
                                    InputPortIndex(target.port_index),
                                )
                            } else {
                                (
                                    target.node_id,
                                    OutputPortIndex(target.port_index),
                                    from.node_id,
                                    InputPortIndex(from.port_index),
                                )
                            };

                            this.connect_ports(src_node, src_port, tgt_node, tgt_port, cx);
                        }
                        DragMode::Connect {
                            from, snap: None, ..
                        } => {
                            let (lx, ly) = this.local_from_event(event.position);
                            let empty = this.port_at_local_pos(lx, ly).is_none()
                                && this.node_at_local_pos(lx, ly).is_none()
                                && painting::edge_at_local_pos(
                                    &this.graph,
                                    &this.viewport,
                                    lx,
                                    ly,
                                    5.0,
                                    this.edge_style,
                                    this.flow_direction,
                                )
                                .is_none();
                            if empty {
                                // A wire dropped on empty canvas opens the
                                // search palette offering only types that can
                                // connect to the dragged port (DISC-3).
                                this.open_search_palette(
                                    Some(from.clone()),
                                    (lx, ly),
                                    event.position,
                                    window,
                                    cx,
                                );
                            }
                        }
                        DragMode::MoveNodes { moved: true, .. } => {
                            this.commit_graph(this.graph.clone(), None, cx);
                        }
                        _ => {}
                    }
                    let was_select_box = matches!(this.drag, DragMode::SelectBox { .. });
                    this.drag = DragMode::None;
                    if was_select_box {
                        this.notify_properties_selection(cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    this.drag = DragMode::None;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.canvas_mouse_moved(event, cx);
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _window, cx| {
                let delta = event.delta.pixel_delta(px(20.0));
                let (lx, ly) = this.local_from_event(event.position);
                // The view moves under the pointer: the hover anchor is stale.
                this.hover_popover.cancel();

                if event.modifiers.platform || event.modifiers.control {
                    let zoom_delta = -<Pixels as Into<f32>>::into(delta.y) * 0.01;
                    this.viewport
                        .zoom_toward(this.viewport.zoom + zoom_delta, lx, ly);
                    this.refresh_node_sizes();
                } else {
                    this.viewport.x += <Pixels as Into<f32>>::into(delta.x);
                    this.viewport.y += <Pixels as Into<f32>>::into(delta.y);
                }
                cx.notify();
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _window, cx| {
                let (lx, ly) = this.local_from_event(event.position);
                this.hover_popover.cancel();
                let new_zoom = this.viewport.zoom * (1.0 + event.delta);
                this.viewport.zoom_toward(new_zoom, lx, ly);
                this.refresh_node_sizes();
                cx.notify();
            }))
            .context_menu({
                let entity = entity.clone();
                let add_node_menu = add_node_menu.clone();
                let right_click = self.last_right_click.clone();
                let graph_snap = self.graph.clone();
                let vp_snap = self.viewport;
                let sizes_snap = self.render_cache.node_sizes.clone();
                let selected_snap = Self::selected_nodes(cx);
                let es = self.edge_style;
                let flow = self.flow_direction;
                move |menu, window, cx| {
                    let (lx, ly) = right_click.get();
                    let hit_edge =
                        painting::edge_at_local_pos(&graph_snap, &vp_snap, lx, ly, 5.0, es, flow);
                    let hit_node = NodeEditorPanel::node_hit_at(
                        &graph_snap,
                        &vp_snap,
                        flow,
                        &sizes_snap,
                        lx,
                        ly,
                    );
                    let hit_port = NodeEditorPanel::port_hit_at(
                        &graph_snap,
                        &vp_snap,
                        flow,
                        &sizes_snap,
                        lx,
                        ly,
                    );

                    let entity_add = entity.clone();
                    let groups = add_node_menu.clone();
                    let mut menu = menu.submenu(
                        t!("panel.node_graph_menu.add_node"),
                        window,
                        cx,
                        move |sub, window, cx| {
                            groups.iter().fold(sub, |sub, group| {
                                let items = group.items.clone();
                                let category = group.category;
                                let entity_add = entity_add.clone();
                                sub.submenu(
                                    node_category_label(group.category),
                                    window,
                                    cx,
                                    move |sub, _window, _cx| {
                                        items.iter().fold(sub, |sub, item| {
                                            let entity = entity_add.clone();
                                            let type_key = item.type_key.clone();
                                            sub.item(
                                                PopupMenuItem::new(SharedString::from(
                                                    item.label.clone(),
                                                ))
                                                // `PopupMenuItem` is still
                                                // gpui-component's, so its
                                                // icon is too: `RavelIcon`
                                                // converts through
                                                // `IconNamed`, which is why
                                                // no `Icon` type is named
                                                // here.
                                                .icon(RavelIcon::for_node_type(
                                                    &item.type_key,
                                                    Some(category),
                                                ))
                                                .on_click(move |_, _window, cx| {
                                                    entity
                                                        .update(cx, |this, cx| {
                                                            this.add_node_from_template(
                                                                &type_key,
                                                                (lx, ly),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        })
                                                        .ok();
                                                }),
                                            )
                                        })
                                    },
                                )
                            })
                        },
                    );

                    if let Some(node_id) = hit_node
                        && let Some(node) = graph_snap.node(node_id)
                    {
                        let params = expose_param_menu_model(node);
                        if !params.is_empty() {
                            let entity_expose = entity.clone();
                            menu = menu.separator().submenu(
                                t!("panel.node_graph_menu.expose_parameter"),
                                window,
                                cx,
                                move |sub, _window, _cx| {
                                    params.iter().fold(sub, |sub, param| {
                                        let entity = entity_expose.clone();
                                        let key = param.key.clone();
                                        sub.item(
                                            PopupMenuItem::new(SharedString::from(
                                                param.key.clone(),
                                            ))
                                            .checked(param.checked)
                                            .on_click(move |_, _window, cx| {
                                                entity
                                                    .update(cx, |this, cx| {
                                                        this.toggle_param_port(node_id, &key, cx);
                                                        cx.notify();
                                                    })
                                                    .ok();
                                            }),
                                        )
                                    })
                                },
                            );
                        }
                    }

                    // Port operations sit above the node ones: the cursor is
                    // on a port, which is also on a node, and the narrower
                    // target reads first.
                    if let Some(hit) = hit_port
                        && let Some(port) = port_menu_model(&graph_snap, &hit)
                    {
                        let center = hit.center;
                        let entity_rename = entity.clone();
                        let rename_port = port.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(t!("panel.node_graph_menu.rename_port"))
                                .disabled(!rename_port.enabled)
                                .on_click(move |_, window, cx| {
                                    entity_rename
                                        .update(cx, |this, cx| {
                                            // Focus belongs to the click, not
                                            // to the panel's own construction.
                                            if let Some(input) = this.begin_port_rename(
                                                rename_port.node_id,
                                                rename_port.name.clone(),
                                                center,
                                                window,
                                                cx,
                                            ) {
                                                input.update(cx, |state, cx| {
                                                    state.focus(window, cx);
                                                });
                                            }
                                        })
                                        .ok();
                                }),
                        );

                        let entity_delete = entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new(t!("panel.node_graph_menu.delete_port"))
                                .disabled(!port.enabled)
                                .on_click(move |_, _window, cx| {
                                    entity_delete
                                        .update(cx, |this, cx| {
                                            this.delete_port_from_menu(&port, cx);
                                        })
                                        .ok();
                                }),
                        );
                    }

                    if hit_node.is_some() || !selected_snap.is_empty() {
                        // Boundary nodes (net.in / net.out) are excluded from
                        // deletion and bypass (REQ-LAYER-002).
                        let targets = NodeEditorPanel::editable_targets(
                            &graph_snap,
                            if selected_snap.is_empty() {
                                hit_node.into_iter().collect::<Vec<_>>()
                            } else {
                                selected_snap.iter().copied().collect()
                            },
                        );

                        let entity_del = entity.clone();
                        let del_targets = targets.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(t!("panel.node_graph_menu.delete_node"))
                                .disabled(del_targets.is_empty())
                                .on_click(move |_, _window, cx| {
                                    entity_del
                                        .update(cx, |this, cx| {
                                            this.delete_items(Vec::new(), del_targets.clone(), cx);
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        );

                        let entity_bypass = entity.clone();
                        let bypass_targets = targets.clone();
                        let bypass_model = bypass_menu_model(&graph_snap, &bypass_targets);
                        menu = menu.item(
                            PopupMenuItem::new(t!("panel.node_graph_menu.bypass_node"))
                                .checked(bypass_model.checked)
                                .disabled(!bypass_model.enabled)
                                .on_click(move |_, _window, cx| {
                                    entity_bypass
                                        .update(cx, |this, cx| {
                                            this.set_bypass(
                                                &bypass_targets,
                                                !bypass_model.checked,
                                                cx,
                                            );
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        );

                        // Collapse / Extract (REQ-LAYER-003). Both act on the
                        // same targets as Delete and Bypass above, and both
                        // land in one Document undo step.
                        let subnet_model = subnet_menu_model(&graph_snap, &targets);
                        let entity_collapse = entity.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(t!(CommandId::NodeCollapseToSubnet.label_key()))
                                .disabled(!subnet_model.collapse)
                                .on_click(move |_, _window, cx| {
                                    entity_collapse
                                        .update(cx, |this, cx| {
                                            this.collapse_to_subnet(&targets, cx);
                                        })
                                        .ok();
                                }),
                        );

                        let entity_extract = entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new(t!(CommandId::NodeExtractSubnet.label_key()))
                                .disabled(subnet_model.extract.is_none())
                                .on_click(move |_, _window, cx| {
                                    let Some(node_id) = subnet_model.extract else {
                                        return;
                                    };
                                    entity_extract
                                        .update(cx, |this, cx| {
                                            this.extract_subnet(node_id, cx);
                                        })
                                        .ok();
                                }),
                        );
                    }

                    if let Some(edge_id) = hit_edge {
                        let entity_del = entity.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new(t!("panel.node_graph_menu.delete_edge")).on_click(
                                move |_, _window, cx| {
                                    entity_del
                                        .update(cx, |this, cx| {
                                            this.remove_edge(edge_id, cx);
                                            cx.notify();
                                        })
                                        .ok();
                                },
                            ),
                        );
                    }

                    let entity_flow = entity.clone();
                    menu = menu.separator().submenu(
                        t!("panel.node_graph_menu.flow_direction"),
                        window,
                        cx,
                        move |sub, _window, _cx| {
                            let horizontal = entity_flow.clone();
                            let vertical = entity_flow.clone();
                            sub.item(
                                PopupMenuItem::new(t!(
                                    "panel.node_graph_menu.flow_direction_horizontal"
                                ))
                                .checked(flow == FlowDirection::Horizontal)
                                .on_click(
                                    move |_, _window, cx| {
                                        horizontal
                                            .update(cx, |this, cx| {
                                                this.set_flow_direction(
                                                    FlowDirection::Horizontal,
                                                    cx,
                                                );
                                            })
                                            .ok();
                                    },
                                ),
                            )
                            .item(
                                PopupMenuItem::new(t!(
                                    "panel.node_graph_menu.flow_direction_vertical"
                                ))
                                .checked(flow == FlowDirection::Vertical)
                                .on_click(
                                    move |_, _window, cx| {
                                        vertical
                                            .update(cx, |this, cx| {
                                                this.set_flow_direction(
                                                    FlowDirection::Vertical,
                                                    cx,
                                                );
                                            })
                                            .ok();
                                    },
                                ),
                            )
                        },
                    );

                    let entity_es = entity.clone();
                    menu.submenu(
                        t!("panel.node_graph_menu.edge_style"),
                        window,
                        cx,
                        move |sub, _window, _cx| {
                            let e1 = entity_es.clone();
                            let e2 = entity_es.clone();
                            let e3 = entity_es.clone();
                            sub.item(
                                PopupMenuItem::new(t!("panel.node_graph_menu.edge_style_bezier"))
                                    .on_click(move |_, _window, cx| {
                                        e1.update(cx, |this, cx| {
                                            this.set_edge_style(EdgeStyle::Bezier, cx);
                                        })
                                        .ok();
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(t!("panel.node_graph_menu.edge_style_straight"))
                                    .on_click(move |_, _window, cx| {
                                        e2.update(cx, |this, cx| {
                                            this.set_edge_style(EdgeStyle::Straight, cx);
                                        })
                                        .ok();
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(t!("panel.node_graph_menu.edge_style_step"))
                                    .on_click(move |_, _window, cx| {
                                        e3.update(cx, |this, cx| {
                                            this.set_edge_style(EdgeStyle::Step, cx);
                                        })
                                        .ok();
                                    }),
                            )
                        },
                    )
                }
            })
            .child(
                canvas(
                    {
                        let co = canvas_origin.clone();
                        let cs = self.canvas_size.clone();
                        move |bounds: Bounds<Pixels>, _window, _cx| {
                            let ox: f32 = bounds.origin.x.into();
                            let oy: f32 = bounds.origin.y.into();
                            co.set((ox, oy));
                            let w: f32 = bounds.size.width.into();
                            let h: f32 = bounds.size.height.into();
                            cs.set((w, h));
                        }
                    },
                    move |bounds: Bounds<Pixels>, _, window, cx| {
                        painting::paint_background(&bounds, colors.background, window);
                        painting::paint_grid(&bounds, &viewport, &colors, window);
                        painting::paint_edges(
                            &graph,
                            &viewport,
                            &bounds,
                            &selected_edges,
                            edge_style,
                            flow,
                            &colors,
                            window,
                        );
                        painting::paint_nodes(
                            &graph,
                            &z_order,
                            &viewport,
                            &bounds,
                            &selected,
                            &node_sizes,
                            &timings,
                            &categories,
                            &labels,
                            &param_texts,
                            show_param_values,
                            flow,
                            &colors,
                            window,
                            cx,
                        );
                        if let Some((from, to)) = draft_line {
                            painting::paint_connection_draft(
                                from, to, flow, &bounds, &colors, window,
                            );
                        }
                        if let Some((name, center, is_output)) = &port_label {
                            painting::paint_port_label(
                                name, *center, *is_output, &bounds, &colors, window, cx,
                            );
                        }
                        if let Some((start, current)) = selection_box {
                            painting::paint_selection_box(start, current, &bounds, &colors, window);
                        }
                        if let Some(cursor) = active_drag_cursor {
                            window.set_window_cursor_style(cursor);
                        }
                    },
                )
                .size_full(),
            )
            .child(hover_popover)
            .children(no_network)
            .children(port_notice);

        let palette_overlay = self.palette.as_ref().map(|open| {
            deferred(
                // Window-origin anchored so the window-sized scrim actually
                // covers the whole window: any click outside the palette
                // dismisses it, wherever the panel sits.
                anchored().position(point(px(0.0), px(0.0))).child(
                    div()
                        .w(window.bounds().size.width)
                        .h(window.bounds().size.height)
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        // Click outside the palette dismisses it.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.dismiss_palette(cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _window, cx| this.dismiss_palette(cx)),
                        )
                        .child(
                            anchored()
                                .position(open.anchor)
                                .snap_to_window_with_margin(px(8.))
                                .child(open.palette.clone()),
                        ),
                ),
            )
            .with_priority(1)
        });

        // The port rename floats at its port: a canvas port has no row to
        // edit in place. Clicking anywhere else blurs the Input, which
        // commits and closes it, so the editor needs no scrim of its own.
        let rename_overlay = self.port_rename.as_ref().map(|rename| {
            let (ox, oy) = self.canvas_origin.get();
            let input = rename.input.clone();
            let commit_input = rename.input.clone();
            deferred(
                anchored()
                    .position(point(px(ox + rename.center.0), px(oy + rename.center.1)))
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(px(180.0))
                            .p_1()
                            .bg(colors.raised_surface())
                            .border_1()
                            .border_color(colors.border)
                            .rounded_md()
                            .shadow_lg()
                            // The capture phase fires before the focused
                            // Input's own handlers, the same way the search
                            // palette takes Enter and Escape: Enter confirms
                            // the name, Escape abandons the edit. `InputState`
                            // has no Escape event of its own, and taking Enter
                            // here keeps one commit path — blur still commits
                            // through the subscription.
                            .capture_action(cx.listener(move |this, _: &Enter, _window, cx| {
                                let name = commit_input.read(cx).value().to_string();
                                this.commit_port_rename(name, cx);
                                cx.stop_propagation();
                            }))
                            .capture_action(cx.listener(|this, _: &Escape, _window, cx| {
                                this.cancel_port_rename(cx);
                                cx.stop_propagation();
                            }))
                            .child(Input::new(&input).compact()),
                    ),
            )
            .with_priority(1)
        });

        div()
            .id("node-editor-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .key_context(KEY_CONTEXT)
            // Escape abandons the live gesture (invariant 4). Raw key handling
            // rather than an Action, the way the Viewer's own drag cancel is
            // wired: this is a transient drag mode, not a command, and it only
            // consumes the key while a drag is actually standing.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.key.as_str() == "escape" && this.cancel_drag(cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_duplicate))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_fit_view))
            .on_action(cx.listener(Self::on_search_palette))
            .on_action(cx.listener(Self::on_collapse_to_subnet))
            .on_action(cx.listener(Self::on_extract_subnet))
            .on_action(cx.listener(Self::on_auto_layout))
            .child(breadcrumb)
            .child(toolbar)
            .child(canvas_area)
            .children(palette_overlay)
            .children(rename_overlay)
    }
}
