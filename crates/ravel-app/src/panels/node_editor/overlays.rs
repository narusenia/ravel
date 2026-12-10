// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Add-node menu/palette, port-rename inline overlay, context menu models,
//! and hover-popover dwell management for [`super::NodeEditorPanel`].

use gpui::*;
use ravel_core::edit::{EditOp, Endpoint, NodeRef, PortRef};
use ravel_core::graph::{Graph, Node, PortSide};
use ravel_core::id::NodeId;
use ravel_core::network::{is_fixed_port, is_in_node, is_out_node};
use ravel_core::registry::{NodeCategory, NodeRegistry};
use ravel_i18n::t;
use ravel_ui::document::NetworkPath;
use ravel_widgets::{InputEvent, InputState};

use super::interaction::{DragMode, first_compatible_port};
use super::{CUSTOM_PATH_TYPE_KEY, NEW_NODE_ALIAS, NodeEditorPanel};
use crate::node_editor::hover_popover::HOVER_DWELL;
use crate::node_editor::painting::PortHit;
use crate::node_editor::palette::{PaletteEvent, SearchPalette, retain_connectable};
use crate::panels::port_error_message;
use crate::workspace::NodeSearchPalette;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddNodeMenuItem {
    pub(crate) label: String,
    pub(crate) type_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddNodeMenuGroup {
    pub(crate) category: NodeCategory,
    pub(crate) items: Vec<AddNodeMenuItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExposeParamMenuItem {
    pub(super) key: String,
    pub(super) checked: bool,
}

/// Menu state of the Bypass context-menu item: enabled when at least one
/// target can be bypassed (every output port has a type-matching input, see
/// [`Node::is_bypassable`]); checked when every bypassable target is
/// currently bypassed. Clicking applies `!checked` to all bypassable
/// targets. Network boundary nodes (`net.in` / `net.out`, REQ-LAYER-002) are
/// excluded before the state is computed, so a boundary-only selection
/// disables the item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BypassMenuItem {
    pub(super) enabled: bool,
    pub(super) checked: bool,
}

pub(super) fn bypass_menu_model(graph: &Graph, targets: &[NodeId]) -> BypassMenuItem {
    let bypassable: Vec<_> = NodeEditorPanel::editable_targets(graph, targets.iter().copied())
        .into_iter()
        .filter_map(|id| graph.node(id))
        .filter(|node| node.is_bypassable())
        .collect();
    BypassMenuItem {
        enabled: !bypassable.is_empty(),
        checked: !bypassable.is_empty() && bypassable.iter().all(|node| node.metadata.bypassed),
    }
}

/// Menu state of the Collapse / Extract items for the nodes the menu is
/// acting on (REQ-LAYER-003).
///
/// Both items are always shown and only ever disabled, for the reason
/// [`PortMenuModel`] gives: an item that comes and goes never teaches that the
/// operation exists.
///
/// **Collapse** is the core's own answer
/// ([`ravel_core::network::can_collapse`]), so the menu offers exactly what
/// the transform accepts — something left to move once the boundary and
/// synthetic nodes are dropped, and no path that leaves the selection and
/// comes back.
///
/// **Extract** names the one subnet node it would open, so it is enabled only
/// for a single target that owns an inner graph. A selection of several nodes
/// gives no answer to "which one", and a `subnet` node without an inner graph
/// has nothing to give back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SubnetMenuModel {
    pub(super) collapse: bool,
    pub(super) extract: Option<NodeId>,
}

pub(super) fn subnet_menu_model(graph: &Graph, targets: &[NodeId]) -> SubnetMenuModel {
    let extract = match targets {
        [id] => graph
            .node(*id)
            .filter(|node| ravel_core::network::is_subnet_node(node) && node.subnet.is_some())
            .map(|node| node.id),
        _ => None,
    };
    SubnetMenuModel {
        collapse: ravel_core::network::can_collapse(graph, targets.iter().copied()),
        extract,
    }
}

/// What the port context menu offers for the port under the cursor
/// (REQ-LAYER-002, REQ-LAYER-003).
///
/// Rename and Delete act on the custom ports of a network-interface node and
/// on nothing else, but the items are *shown* on every port: a menu whose
/// contents change with where the cursor landed never teaches that the
/// operation exists, so only `enabled` differs.
///
/// Disabled covers three cases, all of them "the network owns this port, the
/// user does not":
///
/// - a **fixed** port of an In / Out node. [`is_fixed_port`] is the authority,
///   which also keeps the legacy `f` exception: a `net.in` output named `f`
///   that carries its own parameter is a user-defined port and stays editable;
/// - any port of an ordinary node, which has no custom-port concept, and the
///   non-custom side of an interface node (In declares custom ports as
///   outputs, Out as inputs);
/// - a **Subnet** node's pins. Those are derived from the inner network's
///   In / Out nodes rather than declared on the subnet node, so the port to
///   edit is the inner one — `ravel_core::network::remove_custom_port` accepts
///   `net.in` / `net.out` only. Editing pins from the outside waits for the
///   pin synchronization of unit 5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PortMenuModel {
    pub(super) node_id: NodeId,
    pub(super) side: PortSide,
    pub(super) name: String,
    pub(super) enabled: bool,
}

pub(super) fn port_menu_model(graph: &Graph, hit: &PortHit) -> Option<PortMenuModel> {
    let node = graph.node(hit.node_id)?;
    let index = hit.port_index as usize;
    let (side, name) = if hit.is_output {
        (PortSide::Output, node.outputs.get(index)?.name.clone())
    } else {
        (PortSide::Input, node.inputs.get(index)?.name.clone())
    };
    let custom_side = if is_in_node(node) {
        Some(PortSide::Output)
    } else if is_out_node(node) {
        Some(PortSide::Input)
    } else {
        None
    };
    let enabled = custom_side == Some(side) && !is_fixed_port(node, side, &name);
    Some(PortMenuModel {
        node_id: hit.node_id,
        side,
        name,
        enabled,
    })
}

pub(crate) fn node_category_order(category: NodeCategory) -> u8 {
    match category {
        NodeCategory::Geometry => 0,
        NodeCategory::Scene => 1,
        NodeCategory::Field => 2,
        NodeCategory::Image => 3,
        NodeCategory::Color => 4,
        NodeCategory::Time => 5,
        NodeCategory::Utility => 6,
    }
}

/// Localized menu label of a category.
///
/// `pub` rather than `pub(crate)` for the same reason
/// [`crate::node_editor::hover_popover::data_type_name`] is: the lib unit
/// tests run with an empty i18n store, so the catalog coverage of these
/// labels can only be asserted from an integration test that loads the real
/// catalogs (`tests/node_hover_popover.rs`).
pub fn node_category_label(category: NodeCategory) -> String {
    match category {
        NodeCategory::Geometry => t!("panel.node_graph_menu.category.geometry"),
        NodeCategory::Scene => t!("panel.node_graph_menu.category.scene"),
        NodeCategory::Field => t!("panel.node_graph_menu.category.field"),
        NodeCategory::Image => t!("panel.node_graph_menu.category.image"),
        NodeCategory::Color => t!("panel.node_graph_menu.category.color"),
        NodeCategory::Time => t!("panel.node_graph_menu.category.time"),
        NodeCategory::Utility => t!("panel.node_graph_menu.category.utility"),
    }
}

pub(crate) fn add_node_menu_model(registry: &NodeRegistry) -> Vec<AddNodeMenuGroup> {
    let mut categories = registry.categories();
    categories.sort_by_key(|category| node_category_order(*category));

    categories
        .into_iter()
        .filter_map(|category| {
            let mut items: Vec<_> = registry
                .list_by_category(category)
                .into_iter()
                // Custom Path stays hidden: its `points` parameter is only
                // editable through the pen tool (tool-system plan unit 7);
                // adding it from the menu would create an uneditable node.
                .filter(|template| template.type_key != CUSTOM_PATH_TYPE_KEY)
                .map(|template| AddNodeMenuItem {
                    label: crate::node_locale::type_label(&template.type_key),
                    type_key: template.type_key.clone(),
                })
                .collect();
            items.sort_by(|left, right| {
                left.label
                    .cmp(&right.label)
                    .then_with(|| left.type_key.cmp(&right.type_key))
            });

            (!items.is_empty()).then_some(AddNodeMenuGroup { category, items })
        })
        .collect()
}

pub(super) fn expose_param_menu_model(node: &Node) -> Vec<ExposeParamMenuItem> {
    if !node.supports_param_ports() {
        return Vec::new();
    }

    node.parameters
        .iter()
        .filter(|param| param.value.port_data_type().is_some())
        .map(|param| ExposeParamMenuItem {
            key: param.key.clone(),
            checked: node.param_port_index(&param.key).is_some(),
        })
        .collect()
}

pub(super) struct PaletteOpen {
    pub(super) palette: Entity<SearchPalette>,
    /// The dragged port when the palette was invoked from a wire drop.
    pub(super) from: Option<PortHit>,
    /// Canvas-local position the new node is placed at.
    pub(super) local: (f32, f32),
    /// Window-space anchor of the overlay.
    pub(super) anchor: Point<Pixels>,
    #[allow(dead_code)]
    pub(super) event_sub: Subscription,
}

/// An open custom-port rename editor.
///
/// The Outliner's layer rename is the shape this follows — an `InputState`
/// the panel owns, committed on Enter or on blur, cancelled with Escape —
/// floated over the canvas at the port instead of living in a row, because a
/// canvas port has no row to edit in place.
pub(super) struct PortRename {
    pub(super) node_id: NodeId,
    pub(super) old_name: String,
    /// Canvas-local center of the port, turned into a window-space anchor at
    /// paint time so the popover follows the canvas origin.
    pub(super) center: (f32, f32),
    pub(super) input: Entity<InputState>,
    /// The name already sent for this port, if the graph refused it. Enter
    /// and the blur that follows it report the same text, and a refused
    /// rename stays open to be blurred later — resending would repeat a
    /// failure the user can already read.
    pub(super) attempted: Option<String>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

impl NodeEditorPanel {
    // ----- port context menu (REQ-LAYER-002, REQ-LAYER-003) -----------------

    /// Whether the node still declares a `side` port named `name`.
    pub(super) fn declares_port(&self, node_id: NodeId, side: PortSide, name: &str) -> bool {
        let Some(node) = self.graph.node(node_id) else {
            return false;
        };
        match side {
            PortSide::Input => node.inputs.iter().any(|p| p.name == name),
            PortSide::Output => node.outputs.iter().any(|p| p.name == name),
        }
    }

    /// Drop the interactions that a change to a port list invalidates.
    ///
    /// Both of them are positional. A [`PortHit`] — the source of a wire drag
    /// and its snap target — names a port by index, and removing or reordering
    /// a port shifts every port after it. `Graph::add_edge` validates neither
    /// the index nor the type, so dropping a wire through a stale `PortHit`
    /// does not fail: it writes an edge to a slot nothing reads, and the
    /// evaluator treats the input as unconnected. That silently dead edge is
    /// the exact failure this work exists to remove, so a live wire drag is
    /// cancelled rather than repaired. The rename editor is anchored to canvas
    /// coordinates that the same reindexing moves, so it closes for the same
    /// reason — reanchoring it would still leave it editing whatever port has
    /// since taken the name it was opened on.
    pub(super) fn invalidate_port_interactions(&mut self, cx: &mut Context<Self>) {
        // Only `Connect` carries port indices; a pan, a box selection or a
        // node move survives an unrelated port edit untouched.
        if matches!(self.drag, DragMode::Connect { .. }) {
            self.drag = DragMode::None;
            cx.notify();
        }
        self.cancel_port_rename(cx);
    }

    /// Open the rename editor for the custom port under the cursor. The
    /// caller focuses the returned Input — a panel never grabs focus on its
    /// own (`.agents/rules/gpui.md`).
    pub(super) fn begin_port_rename(
        &mut self,
        node_id: NodeId,
        old_name: String,
        center: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InputState>> {
        // The menu was built from a snapshot; the node may be gone by now.
        self.graph.node(node_id)?;
        self.port_error = None;
        let input = cx.new(|cx| InputState::new(window, cx).default_value(old_name.clone()));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, state, event: &InputEvent, _window, cx| match event {
                // Enter and blur both commit: leaving the field is the same
                // intent as confirming it (the Outliner's rename rule).
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let name = state.read(cx).value().to_string();
                    this.commit_port_rename(name, cx);
                }
                _ => {}
            },
        );
        self.port_rename = Some(PortRename {
            node_id,
            old_name,
            center,
            input: input.clone(),
            attempted: None,
            sub,
        });
        cx.notify();
        Some(input)
    }

    /// Apply an edited port name as one Document undo step (the commit path
    /// is [`Self::rename_custom_port`]). A blank or unchanged name just
    /// closes the editor — neither is a failure. A refusal keeps the editor
    /// open with the reason beside it, so the name can be corrected without
    /// reopening the menu.
    pub(super) fn commit_port_rename(&mut self, new_name: String, cx: &mut Context<Self>) {
        let Some(mut rename) = self.port_rename.take() else {
            return;
        };
        cx.notify();
        let new_name = new_name.trim().to_string();
        if new_name.is_empty()
            || new_name == rename.old_name
            || rename.attempted.as_deref() == Some(new_name.as_str())
        {
            self.release_rename_focus(&rename, cx);
            return;
        }
        self.port_error = None;
        let (node_id, old_name) = (rename.node_id, rename.old_name.clone());
        match self.rename_custom_port(node_id, &old_name, &new_name, cx) {
            Ok(()) => self.release_rename_focus(&rename, cx),
            Err(err) => {
                // The editor stays open and keeps the focus it has: the point
                // of leaving it up is that the name can be corrected in place.
                self.port_error = Some(port_error_message(&err));
                rename.attempted = Some(new_name);
                self.port_rename = Some(rename);
            }
        }
    }

    /// Abandon a port rename, keeping the port's current name.
    pub(super) fn cancel_port_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(rename) = self.port_rename.take() {
            self.release_rename_focus(&rename, cx);
            cx.notify();
        }
    }

    /// Hand focus back to the canvas when the closing rename editor is what
    /// holds it.
    ///
    /// Same shape as [`Self::dismiss_palette`], and for the same reasons: the
    /// teardown contexts (document observers, network switches) have no
    /// `Window` at hand, so the check goes through the window list, and it is
    /// deferred because that window is often mid-update. The condition is what
    /// keeps this inside the focus-ownership rule — focus returns to the panel
    /// only when the Input being dropped still owns it, so an editor closed
    /// after the user has already clicked into another panel does not pull the
    /// focus back out of it.
    pub(super) fn release_rename_focus(&self, rename: &PortRename, cx: &mut Context<Self>) {
        let input_focus = rename.input.focus_handle(cx);
        let panel_focus = self.focus_handle.clone();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let input_focus = input_focus.clone();
                let panel_focus = panel_focus.clone();
                handle
                    .update(cx, move |_, window, cx| {
                        if window.focused(cx).is_some_and(|f| f == input_focus) {
                            panel_focus.focus(window, cx);
                        }
                    })
                    .ok();
            }
        });
    }

    /// Delete the custom port the context menu named (the commit path is
    /// [`Self::remove_custom_port`], so the port, its parameter and its edges
    /// land in one undo step).
    ///
    /// The name comes from the paint-time snapshot the menu was built from,
    /// and the click that runs this can itself have committed an in-flight
    /// rename of that very port first (the menu click blurs the Input). So the
    /// port is looked up again here, **by name**: the user pointed at a name,
    /// not at a slot, and deleting whatever has since moved into that slot
    /// would be a destructive guess. A name that is gone is a no-op — nothing
    /// was destroyed and there is nothing the user needs to be told.
    ///
    /// A port that is still there but refused is a different matter: the menu
    /// disables the item for everything the core rejects, so a refusal means
    /// the graph moved under the open menu, and that is reported.
    pub(super) fn delete_port_from_menu(&mut self, port: &PortMenuModel, cx: &mut Context<Self>) {
        if !self.declares_port(port.node_id, port.side, &port.name) {
            return;
        }
        self.port_error = None;
        if let Err(err) = self.remove_custom_port(port.node_id, &port.name, cx) {
            self.port_error = Some(port_error_message(&err));
        }
        cx.notify();
    }

    pub(super) fn arm_hover_dwell(&mut self, cx: &mut Context<Self>) {
        let generation = self.hover_popover.generation();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DWELL).await;
            this.update(cx, |this, cx| {
                if matches!(this.drag, DragMode::None)
                    && this.hover_popover.dwell_elapsed(generation)
                {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Remembers `type_key` as most recently used (driving the search
    /// palette's recency ranking); the list is capped and session-only.
    pub(super) fn record_recent_type(&mut self, type_key: &str) {
        const MAX_RECENT_TYPES: usize = 10;
        self.recent_types.retain(|key| key != type_key);
        self.recent_types.insert(0, type_key.to_string());
        self.recent_types.truncate(MAX_RECENT_TYPES);
    }

    // ----- node search palette (DISC-3) --------------------------------------

    /// Opens the search palette. `from` is the dragged port when invoked
    /// from a wire drop — then only connectable types are offered. `local`
    /// is the canvas-local point the new node is placed at; `anchor` the
    /// window-space position of the overlay.
    pub(super) fn open_search_palette(
        &mut self,
        from: Option<PortHit>,
        local: (f32, f32),
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context.is_none() {
            return;
        }
        let mut candidates = crate::node_editor::palette::search_candidates(&self.registry);
        if let Some(port) = &from {
            candidates = retain_connectable(candidates, &self.registry, &self.graph, port);
        }
        let palette =
            cx.new(|cx| SearchPalette::new(candidates, self.recent_types.clone(), window, cx));
        let event_sub = cx.subscribe_in(
            &palette,
            window,
            |this, _palette, event: &PaletteEvent, window, cx| match event {
                PaletteEvent::Accept(type_key) => {
                    let type_key = type_key.clone();
                    this.accept_palette(&type_key, window, cx);
                }
                PaletteEvent::Dismiss => this.dismiss_palette(cx),
            },
        );
        palette.update(cx, |palette, cx| palette.focus_input(window, cx));
        self.palette = Some(PaletteOpen {
            palette,
            from,
            local,
            anchor,
            event_sub,
        });
        cx.notify();
    }

    /// Accepts the palette's pick: the same document change as the
    /// equivalent context-menu or edge-drop-menu pick (one undo step).
    pub(super) fn accept_palette(
        &mut self,
        type_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.palette.take() else {
            return;
        };
        self.focus_handle.focus(window, cx);
        match open.from {
            Some(from) => self.add_node_from_edge_drop(type_key, from, open.local, cx),
            None => self.add_node_from_template(type_key, open.local, cx),
        }
        cx.notify();
    }

    /// Drops the open palette, if any, moving focus back to the canvas when
    /// the palette actually holds it — the check goes through the window
    /// list because the teardown contexts that need this (document
    /// observers, network switches) have no `Window` at hand, and a palette
    /// left open in another window must not steal focus. This is the single
    /// teardown path; `accept_palette` takes the placement context out of
    /// [`PaletteOpen`] first and restores focus with its own `Window`.
    /// Nothing of the palette survives: a fresh entity is built on the next
    /// open.
    pub(super) fn dismiss_palette(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.palette.take() else {
            return;
        };
        let palette_focus = open.palette.read(cx).input_focus_handle(cx);
        let panel_focus = self.focus_handle.clone();
        // Refocusing needs a `Window`, and this teardown often runs while
        // that very window is mid-update (event handlers, observers), where
        // a nested window update would fail — so it is deferred to the end
        // of the current update.
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let palette_focus = palette_focus.clone();
                let panel_focus = panel_focus.clone();
                handle
                    .update(cx, move |_, window, cx| {
                        // Only take focus back when the palette actually
                        // holds it; a palette left open in another window
                        // must not steal that window's focus.
                        if window.focused(cx).is_some_and(|f| f == palette_focus) {
                            panel_focus.focus(window, cx);
                        }
                    })
                    .ok();
            }
        });
        cx.notify();
    }

    /// Tab in the node editor toggles the palette under the pointer.
    ///
    /// The double-click path opens the same palette at the click, so a fixed
    /// canvas center made one palette appear in two places and put the node it
    /// places somewhere the hand was not (`MED-APP-27`). Before the pointer
    /// has ever been over the canvas there is no better answer than the
    /// center.
    pub(super) fn on_search_palette(
        &mut self,
        _: &NodeSearchPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() {
            self.dismiss_palette(cx);
            return;
        }
        let local = self.pointer_or_canvas_center();
        let origin = self.canvas_origin.get();
        self.open_search_palette(
            None,
            local,
            point(px(origin.0 + local.0), px(origin.1 + local.1)),
            window,
            cx,
        );
    }

    /// Places the selected template and connects its first compatible port.
    /// If the template has no compatible port, the node is still placed
    /// without a connection, matching edge-drop menu behavior.
    pub(super) fn add_node_from_edge_drop(
        &mut self,
        type_key: &str,
        from: PortHit,
        local: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.context.is_none() {
            cx.notify();
            return;
        }
        let Some(probe) = self.registry.create_node(type_key, NodeId::next()) else {
            cx.notify();
            return;
        };
        let (fx, fy) = self.viewport.screen_to_flow(local.0, local.1);
        let params = self.new_node_params(type_key, cx);
        let add = |path: &NetworkPath| EditOp::AddNode {
            path: path.clone().into(),
            type_key: type_key.to_string(),
            position: Some((fx, fy)),
            params: params.clone(),
            alias: Some(NEW_NODE_ALIAS.to_string()),
        };
        let new_node = || NodeRef::Alias(NEW_NODE_ALIAS.to_string());
        let existing = |port: u32| Endpoint {
            node: NodeRef::Id(from.node_id),
            port: PortRef::Index(port),
        };
        let fresh = |port: u32| Endpoint {
            node: new_node(),
            port: PortRef::Index(port),
        };
        let connect = first_compatible_port(&self.graph, &from, &probe).map(|port| {
            move |path: &NetworkPath| {
                let (from_end, to_end) = if from.is_output {
                    (existing(from.port_index), fresh(port))
                } else {
                    (fresh(port), existing(from.port_index))
                };
                EditOp::Connect {
                    path: path.clone().into(),
                    from: from_end,
                    to: to_end,
                }
            }
        });
        // The node and its first wire are one undo step. A wire the graph
        // refuses must not lose the node, so it is retried without the wire.
        let placed = connect
            .is_some_and(|connect| self.network_edit(|path| vec![add(path), connect(path)], cx))
            || self.network_edit(|path| vec![add(path)], cx);
        if placed {
            self.record_recent_type(type_key);
        }
        cx.notify();
    }

    /// The parameter writes a node of `type_key` starts with: new shape
    /// generators begin at the composition center instead of the registry
    /// default `(0, 0)`. Registry templates and existing documents keep
    /// their values.
    pub(super) fn new_node_params(
        &self,
        type_key: &str,
        cx: &Context<Self>,
    ) -> std::collections::BTreeMap<String, ravel_core::edit::ParamInput> {
        let mut params = std::collections::BTreeMap::new();
        let has_center = type_key.starts_with(ravel_nodes::keys::SHAPE_TYPE_PREFIX)
            && self
                .registry
                .create_node(type_key, NodeId::next())
                .is_some_and(|node| {
                    node.parameters
                        .iter()
                        .any(|p| p.key == ravel_nodes::keys::PARAM_CENTER)
                });
        if let (true, Some((x, y))) = (has_center, self.comp_center(cx)) {
            params.insert(
                ravel_nodes::keys::PARAM_CENTER.to_string(),
                ravel_core::edit::ParamInput::Vector(vec![x, y]),
            );
        }
        params
    }
}
