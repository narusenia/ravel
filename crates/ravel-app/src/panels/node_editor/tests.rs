// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::interaction::*;
use super::overlays::*;
use super::*;
use crate::node_editor::EdgeStyle;
use crate::node_editor::hover_popover::HOVER_DWELL;
use crate::node_editor::painting::{EvalReadout, PortHit};
use ravel_core::edit::network::connect_edge_and_update_variadic_inputs;
use ravel_core::graph::PortSide;
use ravel_core::network::CustomPortType;
use ravel_core::registry::NodeCategory;
use ravel_ui::node_editor::FlowDirection;
use std::collections::HashMap;
// `use super::*` re-exports gpui's `test` attribute macro (via the
// panel's `use gpui::*`); shadow it back to the built-in one so
// `#[gpui::test]`'s generated `#[test]` resolves correctly.
use core::prelude::v1::test;
use gpui::TestAppContext;
use ravel_core::composition::Layer;
use ravel_core::graph::ParameterValue;
use ravel_core::id::{DataTypeId, LayerId};
use ravel_core::registry::NodeTemplate;
use ravel_ui::document::replace_network;
use ravel_ui::properties::PropertyValue;
#[test]
fn add_node_menu_model_groups_and_sorts_templates() {
    let mut registry = NodeRegistry::new();
    registry.register(NodeTemplate::new("image.zulu", "Zulu", NodeCategory::Image));
    registry.register(NodeTemplate::new(
        CUSTOM_PATH_TYPE_KEY,
        "Custom Path",
        NodeCategory::Geometry,
    ));
    registry.register(NodeTemplate::new(
        "geometry.beta",
        "Beta",
        NodeCategory::Geometry,
    ));
    registry.register(NodeTemplate::new(
        "image.alpha",
        "Alpha",
        NodeCategory::Image,
    ));

    // These fake types have no locale entry, so their menu labels fall
    // back to the type key (a keyed type would show its localized label).
    assert_eq!(
        add_node_menu_model(&registry),
        vec![
            AddNodeMenuGroup {
                category: NodeCategory::Geometry,
                items: vec![AddNodeMenuItem {
                    label: "geometry.beta".into(),
                    type_key: "geometry.beta".into(),
                }],
            },
            AddNodeMenuGroup {
                category: NodeCategory::Image,
                items: vec![
                    AddNodeMenuItem {
                        label: "image.alpha".into(),
                        type_key: "image.alpha".into(),
                    },
                    AddNodeMenuItem {
                        label: "image.zulu".into(),
                        type_key: "image.zulu".into(),
                    },
                ],
            },
        ]
    );
}

#[test]
fn first_compatible_port_for_output_drag_skips_incompatible_inputs() {
    let source = Node::new(NodeId::new(1), "source").with_output("out", DataTypeId::SCALAR);
    let candidate = Node::new(NodeId::new(2), "candidate")
        .with_input("color", &[DataTypeId::COLOR])
        .with_input("any", &[]);
    let graph = Graph::new().add_node(source).unwrap();
    let from = PortHit {
        node_id: NodeId::new(1),
        is_output: true,
        port_index: 0,
        center: (0.0, 0.0),
    };

    assert_eq!(first_compatible_port(&graph, &from, &candidate), Some(1));
}

#[test]
fn first_compatible_port_for_input_drag_picks_accepted_output() {
    let target = Node::new(NodeId::new(1), "target").with_input("in", &[DataTypeId::SCALAR]);
    let candidate = Node::new(NodeId::new(2), "candidate")
        .with_output("color", DataTypeId::COLOR)
        .with_output("scalar", DataTypeId::SCALAR);
    let graph = Graph::new().add_node(target).unwrap();
    let from = PortHit {
        node_id: NodeId::new(1),
        is_output: false,
        port_index: 0,
        center: (0.0, 0.0),
    };

    assert_eq!(first_compatible_port(&graph, &from, &candidate), Some(1));
}

#[test]
fn first_compatible_port_returns_none_without_a_match() {
    let source = Node::new(NodeId::new(1), "source").with_output("out", DataTypeId::SCALAR);
    let candidate =
        Node::new(NodeId::new(2), "candidate").with_input("color", &[DataTypeId::COLOR]);
    let graph = Graph::new().add_node(source).unwrap();
    let from = PortHit {
        node_id: NodeId::new(1),
        is_output: true,
        port_index: 0,
        center: (0.0, 0.0),
    };

    assert_eq!(first_compatible_port(&graph, &from, &candidate), None);
}

#[test]
fn expose_param_menu_model_lists_supported_params_and_checked_state() {
    let node_id = NodeId::new(41);
    let node = Node::new(node_id, "test")
        .with_param("radius", ParameterValue::Float(12.0))
        .with_param("label", ParameterValue::String("hello".into()))
        .with_param(
            "position_3d",
            ParameterValue::Channel3([
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
            ]),
        )
        .with_param("enabled", ParameterValue::Bool(true));
    let graph = Graph::new()
        .add_node(node)
        .unwrap()
        .expose_param_port(node_id, "enabled")
        .unwrap();

    // `position_3d` is listed: a `Channel3` exposes a VEC3 port. Only
    // `label` is skipped — a String has no driving node.
    assert_eq!(
        expose_param_menu_model(graph.node(node_id).unwrap()),
        vec![
            ExposeParamMenuItem {
                key: "radius".into(),
                checked: false,
            },
            ExposeParamMenuItem {
                key: "position_3d".into(),
                checked: false,
            },
            ExposeParamMenuItem {
                key: "enabled".into(),
                checked: true,
            },
        ]
    );

    let interface = Node::new(NodeId::new(42), ravel_core::network::NET_IN_TYPE_KEY)
        .with_param("value", ParameterValue::Float(0.0));
    assert!(expose_param_menu_model(&interface).is_empty());
}

#[test]
fn bypass_menu_model_reflects_bypassability_and_flag_state() {
    let filter = Node::new(NodeId::new(1), "test")
        .with_input("in", &[DataTypeId::FRAME_BUFFER])
        .with_output("out", DataTypeId::FRAME_BUFFER);
    let generator = Node::new(NodeId::new(2), "constant").with_output("out", DataTypeId::SCALAR);
    let graph = Graph::new()
        .add_node(filter)
        .unwrap()
        .add_node(generator)
        .unwrap();

    // A lone generator cannot be bypassed: the item is disabled.
    assert_eq!(
        bypass_menu_model(&graph, &[NodeId::new(2)]),
        BypassMenuItem {
            enabled: false,
            checked: false,
        }
    );
    // A bypassable node starts enabled and unchecked.
    assert_eq!(
        bypass_menu_model(&graph, &[NodeId::new(1)]),
        BypassMenuItem {
            enabled: true,
            checked: false,
        }
    );

    // Once every bypassable target is bypassed the item is checked;
    // non-bypassable targets in the selection do not affect the state.
    let mut bypassed = (**graph.node(NodeId::new(1)).unwrap()).clone();
    bypassed.metadata.bypassed = true;
    let graph = graph.replace_node(Arc::new(bypassed));
    assert_eq!(
        bypass_menu_model(&graph, &[NodeId::new(1), NodeId::new(2)]),
        BypassMenuItem {
            enabled: true,
            checked: true,
        }
    );
}

/// Boundary nodes never count as bypass targets (REQ-LAYER-002): a
/// boundary-only selection disables the item even when the boundary
/// nodes are bypassable, and a mixed selection ignores them.
#[test]
fn bypass_menu_model_excludes_boundary_nodes() {
    // Both boundary nodes are shaped bypassable (a type-matching input
    // for the output), so only the boundary exclusion can disable the
    // item.
    let in_node = Node::new(NodeId::new(1), ravel_core::network::NET_IN_TYPE_KEY)
        .with_input("in", &[DataTypeId::FRAME_BUFFER])
        .with_output("out", DataTypeId::FRAME_BUFFER);
    let out_node = Node::new(NodeId::new(2), ravel_core::network::NET_OUT_TYPE_KEY)
        .with_input("in", &[DataTypeId::FRAME_BUFFER])
        .with_output("out", DataTypeId::FRAME_BUFFER);
    let filter = Node::new(NodeId::new(3), "test")
        .with_input("in", &[DataTypeId::FRAME_BUFFER])
        .with_output("out", DataTypeId::FRAME_BUFFER);
    let graph = Graph::new()
        .add_node(in_node)
        .unwrap()
        .add_node(out_node)
        .unwrap()
        .add_node(filter)
        .unwrap();

    assert_eq!(
        bypass_menu_model(&graph, &[NodeId::new(1), NodeId::new(2)]),
        BypassMenuItem {
            enabled: false,
            checked: false,
        }
    );
    assert_eq!(
        bypass_menu_model(&graph, &[NodeId::new(1), NodeId::new(3)]),
        BypassMenuItem {
            enabled: true,
            checked: false,
        }
    );
}

/// The port menu names the port under the cursor whatever it is, and only
/// enables Rename / Delete for a custom port of an interface node.
#[test]
fn port_menu_model_enables_only_interface_custom_ports() {
    use ravel_core::network as net;

    // The In node carries three fixed outputs and one custom port; `f`
    // without a parameter is the built-in frame index, so it is fixed.
    let in_node = Node::new(NodeId::new(1), net::NET_IN_TYPE_KEY)
        .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
        .with_output(net::PORT_TIME, DataTypeId::SCALAR)
        .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR)
        .with_output("amount", DataTypeId::SCALAR)
        .with_param("amount", ParameterValue::Float(1.0));
    let out_node = Node::new(NodeId::new(2), net::NET_OUT_TYPE_KEY)
        .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER])
        .with_input("extra", &[DataTypeId::SCALAR]);
    let ordinary = Node::new(NodeId::new(3), "test")
        .with_input("in", &[DataTypeId::FRAME_BUFFER])
        .with_output("out", DataTypeId::FRAME_BUFFER);
    // A subnet node's pins are derived from its inner network, not
    // declared here, so they are not editable from the outside.
    let subnet = Node::new(NodeId::new(4), "subnet")
        .with_input("value", &[DataTypeId::SCALAR])
        .with_subnet(Graph::new());
    let graph = Graph::new()
        .add_node(in_node)
        .unwrap()
        .add_node(out_node)
        .unwrap()
        .add_node(ordinary)
        .unwrap()
        .add_node(subnet)
        .unwrap();

    let model = |node: u64, is_output: bool, port_index: u32| {
        port_menu_model(
            &graph,
            &PortHit {
                node_id: NodeId::new(node),
                is_output,
                port_index,
                center: (0.0, 0.0),
            },
        )
        .expect("the hit names a declared port")
    };
    let named = |model: PortMenuModel| (model.name, model.enabled);

    // In node: the three built-ins are protected, the custom port is not.
    assert_eq!(
        named(model(1, true, 0)),
        (net::PORT_BASE_GEOMETRY.to_string(), false)
    );
    assert_eq!(
        named(model(1, true, 1)),
        (net::PORT_TIME.to_string(), false)
    );
    assert_eq!(
        named(model(1, true, 2)),
        (net::PORT_FRAME_INDEX.to_string(), false)
    );
    assert_eq!(named(model(1, true, 3)), ("amount".to_string(), true));
    assert_eq!(model(1, true, 3).side, PortSide::Output);

    // Out node: `frame` is the shell's, `extra` is the user's.
    assert_eq!(
        named(model(2, false, 0)),
        (net::PORT_FRAME.to_string(), false)
    );
    assert_eq!(named(model(2, false, 1)), ("extra".to_string(), true));
    assert_eq!(model(2, false, 1).side, PortSide::Input);

    // An ordinary node has no custom-port concept on either side.
    assert!(!model(3, false, 0).enabled);
    assert!(!model(3, true, 0).enabled);

    // Neither does a subnet pin (unit 5 owns the inner-port derivation).
    assert!(!model(4, false, 0).enabled);

    // A hit that names a port the node does not declare yields no model.
    assert!(
        port_menu_model(
            &graph,
            &PortHit {
                node_id: NodeId::new(1),
                is_output: true,
                port_index: 9,
                center: (0.0, 0.0),
            },
        )
        .is_none()
    );
}

/// The legacy `net.in` `f`: with a same-named parameter beside it, it is a
/// user-defined port that predates the built-in frame index, and
/// `is_fixed_port` — the only authority the menu consults — keeps it
/// editable.
#[test]
fn port_menu_model_follows_the_legacy_frame_index_exception() {
    use ravel_core::network as net;

    let graph = Graph::new()
        .add_node(
            Node::new(NodeId::new(1), net::NET_IN_TYPE_KEY)
                .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR)
                .with_param(net::PORT_FRAME_INDEX, ParameterValue::Float(0.0)),
        )
        .unwrap();

    let model = port_menu_model(
        &graph,
        &PortHit {
            node_id: NodeId::new(1),
            is_output: true,
            port_index: 0,
            center: (0.0, 0.0),
        },
    )
    .expect("the port is declared");
    assert!(model.enabled);
}

#[test]
fn driven_params_report_connected_ports_with_static_values() {
    let source = Node::new(NodeId::new(1), "value.constant")
        .with_output("out", DataTypeId::SCALAR)
        .with_param("value", ParameterValue::Float(12.0));
    let noise = Node::new(NodeId::new(3), "field.noise").with_output("out", DataTypeId::SCALAR);
    let target = Node::new(NodeId::new(2), "test")
        .with_output("out", DataTypeId::SCALAR)
        .with_param("radius", ParameterValue::Float(0.0))
        .with_param("amount", ParameterValue::Float(0.0))
        .with_param("spare", ParameterValue::Float(0.0));
    let graph = Graph::new()
        .add_node(source)
        .unwrap()
        .add_node(noise)
        .unwrap()
        .add_node(target)
        .unwrap()
        .expose_param_port(NodeId::new(2), "radius")
        .unwrap()
        .expose_param_port(NodeId::new(2), "amount")
        .unwrap()
        .expose_param_port(NodeId::new(2), "spare")
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(1),
            OutputPortIndex(0),
            NodeId::new(2),
            InputPortIndex(0),
        )
        .unwrap()
        .add_edge(
            EdgeId::new(2),
            NodeId::new(3),
            OutputPortIndex(0),
            NodeId::new(2),
            InputPortIndex(1),
        )
        .unwrap();

    let mut registry = NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut registry);
    let driven = driven_params(&graph, graph.node(NodeId::new(2)).unwrap(), &registry);
    assert_eq!(driven.len(), 2, "unconnected exposed port not reported");
    assert_eq!(driven[0].key, "radius");
    assert_eq!(driven[0].source, "value.constant");
    assert_eq!(driven[0].value.as_deref(), Some("12.000"));
    assert_eq!(driven[1].key, "amount");
    assert_eq!(driven[1].source, "field.noise");
    assert_eq!(driven[1].value, None, "non-constant sources show connected");
}

/// Builds a ProjectState (eval disabled) whose root comp has one layer
/// containing a blur node, registers the global handle, and returns the
/// panel plus the layer's network path.
fn setup(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<NodeEditorPanel>,
    Entity<ProjectState>,
    NetworkPath,
    NodeId,
) {
    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
    });

    let blur_id = NodeId::next();
    let (path, comp_id, layer_id) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let blur = registry
            .create_node("image.blur", blur_id)
            .expect("blur node");
        let network = Graph::new().add_node(blur).unwrap();
        let layer_id = LayerId::next();
        let layer = Layer::new(layer_id, "Blur Layer", network).with_time(0, 0, 300);
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (NetworkPath::layer(comp_id, layer_id), comp_id, layer_id)
    });
    let _ = (comp_id, layer_id);

    let window = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();
    (window, project, path, blur_id)
}

fn blur_radius(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node: NodeId,
    cx: &mut TestAppContext,
) -> f32 {
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), path).expect("network");
        let node = graph.node(node).expect("blur node");
        match node
            .parameters
            .iter()
            .find(|p| p.key == "radius")
            .map(|p| &p.value)
        {
            Some(ParameterValue::Float(v)) => *v,
            other => panic!("unexpected radius parameter: {other:?}"),
        }
    })
}

fn change(
    panel: &mut NodeEditorPanel,
    node: NodeId,
    value: f32,
    commit: bool,
    cx: &mut Context<NodeEditorPanel>,
) {
    panel.apply_property_change(&[node], "radius", &PropertyValue::Float(value), commit, cx);
}

fn positioned_node(id: u64, z: u64) -> Node {
    let mut node = Node::new(NodeId::new(id), "test").with_position(0.0, 0.0);
    node.metadata.z = z;
    node
}

/// Raising assigns the targets the top z slots, above every other
/// node, keeping their relative stacking order.
#[test]
fn raised_to_front_assigns_top_slots_preserving_relative_order() {
    let graph = Graph::new()
        .add_node(positioned_node(1, 5))
        .unwrap()
        .add_node(positioned_node(2, 1))
        .unwrap()
        .add_node(positioned_node(3, 3))
        .unwrap();
    let ids: HashSet<NodeId> = [NodeId::new(2), NodeId::new(3)].into();

    let raised = NodeEditorPanel::raised_to_front(&graph, &ids);
    let z = |id: u64| raised.node(NodeId::new(id)).unwrap().metadata.z;
    assert_eq!(z(1), 5, "non-target keeps its z");
    assert_eq!(z(2), 6, "lower target raised first");
    assert_eq!(z(3), 7, "higher target stays above the lower one");
}

/// Re-grabbing nodes that are already frontmost must not churn the
/// graph (no spurious document commit on every drag).
#[test]
fn raised_to_front_keeps_graph_unchanged_when_already_front() {
    let graph = Graph::new()
        .add_node(positioned_node(1, 0))
        .unwrap()
        .add_node(positioned_node(2, 7))
        .unwrap();
    let ids: HashSet<NodeId> = [NodeId::new(2)].into();

    let raised = NodeEditorPanel::raised_to_front(&graph, &ids);
    assert_eq!(raised, graph);
}

/// Overlapping nodes hit-test in paint order: the higher-z node wins
/// even when it iterates earlier in the graph.
#[test]
fn node_hit_prefers_higher_z_node() {
    let graph = Graph::new()
        .add_node(positioned_node(1, 9))
        .unwrap()
        .add_node(positioned_node(2, 2))
        .unwrap();
    let viewport = Viewport {
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
    };
    let sizes: HashMap<NodeId, (f32, f32)> = [
        (NodeId::new(1), (160.0, 60.0)),
        (NodeId::new(2), (160.0, 60.0)),
    ]
    .into();

    assert_eq!(
        NodeEditorPanel::node_hit_at(
            &graph,
            &viewport,
            FlowDirection::Horizontal,
            &sizes,
            10.0,
            10.0
        ),
        Some(NodeId::new(1))
    );
}

/// PGRP-5: the measured size and the hit test are one thing, so hiding
/// the parameter rows moves the body's lower boundary with them. A point
/// that sat in the parameter band hits the node while the rows are drawn
/// and misses once they are off — the divergence `MED-APP-13` was.
#[test]
fn hiding_the_parameter_values_moves_the_body_hit_boundary() {
    let node = positioned_node(1, 1)
        .with_output("out", DataTypeId::SCALAR)
        .with_param("a", ParameterValue::Float(1.0))
        .with_param("b", ParameterValue::Float(2.0));
    let graph = Graph::new().add_node(node).unwrap();
    let viewport = Viewport {
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
    };

    let shown = NodeEditorPanel::compute_all_sizes(
        &graph,
        viewport.zoom,
        true,
        FlowDirection::Horizontal,
        &HashMap::new(),
    );
    let hidden = NodeEditorPanel::compute_all_sizes(
        &graph,
        viewport.zoom,
        false,
        FlowDirection::Horizontal,
        &HashMap::new(),
    );
    let (_, shown_h) = shown[&NodeId::new(1)];
    let (_, hidden_h) = hidden[&NodeId::new(1)];
    assert!(hidden_h < shown_h, "hiding the rows must shrink the node");

    // Inside the band the rows occupied, which is body with them and
    // empty canvas without.
    let y = (hidden_h + shown_h) / 2.0;
    assert_eq!(
        NodeEditorPanel::node_hit_at(
            &graph,
            &viewport,
            FlowDirection::Horizontal,
            &shown,
            10.0,
            y
        ),
        Some(NodeId::new(1))
    );
    assert_eq!(
        NodeEditorPanel::node_hit_at(
            &graph,
            &viewport,
            FlowDirection::Horizontal,
            &hidden,
            10.0,
            y
        ),
        None,
        "the hit box must not keep the height of rows nobody paints"
    );
    // The header is body either way: the toggle moves the bottom edge and
    // nothing else.
    assert_eq!(
        NodeEditorPanel::node_hit_at(
            &graph,
            &viewport,
            FlowDirection::Horizontal,
            &hidden,
            10.0,
            10.0
        ),
        Some(NodeId::new(1))
    );
}

#[test]
fn front_node_body_occludes_a_rear_port() {
    let mut rear = positioned_node(1, 2).with_output("out", DataTypeId::SCALAR);
    rear.metadata.position = (0.0, 0.0);
    let mut front = positioned_node(2, 9);
    front.metadata.position = (150.0, 30.0);
    let graph = Graph::new()
        .add_node(front)
        .unwrap()
        .add_node(rear)
        .unwrap();
    let viewport = Viewport {
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
    };
    let sizes: HashMap<NodeId, (f32, f32)> = [
        (NodeId::new(1), (160.0, 80.0)),
        (NodeId::new(2), (160.0, 80.0)),
    ]
    .into();
    let (x, y) = painting::output_port_screen_center((0.0, 0.0), 0, 1.0);

    assert!(
        painting::port_at_local_pos(&graph, &viewport, FlowDirection::Horizontal, x, y).is_some()
    );
    assert!(
        NodeEditorPanel::port_hit_at(&graph, &viewport, FlowDirection::Horizontal, &sizes, x, y)
            .is_none()
    );
    assert_eq!(
        NodeEditorPanel::pointer_hint_at_in(
            &graph,
            &viewport,
            FlowDirection::Horizontal,
            &sizes,
            EdgeStyle::Bezier,
            x,
            y,
        ),
        PointerHint::Node,
        "hover follows the same frontmost target as mouse-down"
    );
}

#[test]
fn pointer_hint_notifies_only_on_change_and_drag_cursor_tracks_snap() {
    assert_eq!(
        pointer_hint_transition(PointerHint::Empty, PointerHint::Port, false),
        Some(PointerHint::Port)
    );
    assert_eq!(
        pointer_hint_transition(PointerHint::Port, PointerHint::Port, false),
        None
    );
    assert_eq!(
        pointer_hint_transition(PointerHint::Port, PointerHint::Node, true),
        None
    );

    let from = PortHit {
        node_id: NodeId::new(1),
        port_index: 0,
        is_output: true,
        center: (0.0, 0.0),
    };
    let target = PortHit {
        node_id: NodeId::new(2),
        port_index: 0,
        is_output: false,
        center: (10.0, 10.0),
    };
    assert_eq!(
        drag_cursor(&DragMode::Connect {
            from: from.clone(),
            to_point: (5.0, 5.0),
            snap: None,
        }),
        Some(CursorStyle::Crosshair)
    );
    assert_eq!(
        drag_cursor(&DragMode::Connect {
            from,
            to_point: (10.0, 10.0),
            snap: Some(target),
        }),
        Some(CursorStyle::DragLink)
    );
}

/// New nodes always land on top of the existing stack.
#[test]
fn next_z_places_new_nodes_above_everything() {
    let graph = Graph::new()
        .add_node(positioned_node(1, 4))
        .unwrap()
        .add_node(positioned_node(2, 11))
        .unwrap();
    assert_eq!(NodeEditorPanel::next_z(&graph), 12);
    assert_eq!(NodeEditorPanel::next_z(&Graph::new()), 0);
}

/// The add-node menu drops the new node at the clicked canvas position
/// converted to flow coordinates, not at a fixed offset.
/// The header tint and the display label of each node are functions of
/// the graph, so they are built when the graph moves and never during a
/// repaint — a pan, a hover or a playback frame must not pay for a
/// registry lookup and a locale lookup per node (issue HIGH-21).
///
/// Poisoned entries make the "never during a repaint" half observable:
/// a `render()` that rebuilt the maps would wipe them.
#[gpui::test]
fn graph_derived_caches_are_built_on_graph_change_not_on_render(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.node_labels.contains_key(&blur),
                "opening a network fills the caches"
            );
            Arc::make_mut(&mut panel.render_cache.node_labels).insert(blur, "POISON".to_string());
            Arc::make_mut(&mut panel.render_cache.node_categories).remove(&blur);
        })
        .unwrap();

    for _ in 0..5 {
        window
            .update(cx, |panel, window, cx| {
                let _ = panel.render(window, cx);
            })
            .unwrap();
    }

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel
                    .render_cache
                    .node_labels
                    .get(&blur)
                    .map(String::as_str),
                Some("POISON"),
                "render must not rebuild the label cache"
            );
            assert!(
                !panel.render_cache.node_categories.contains_key(&blur),
                "render must not rebuild the category cache"
            );
        })
        .unwrap();

    // A graph change is what rebuilds them, so no stale label survives it.
    window
        .update(cx, |panel, _window, cx| {
            panel.add_node_from_template("image.blur", (0.0, 0.0), cx);
        })
        .unwrap();

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.render_cache.node_labels.len(),
                panel.graph.nodes().count()
            );
            for node in panel.graph.nodes() {
                assert_eq!(
                    panel
                        .render_cache
                        .node_labels
                        .get(&node.id)
                        .map(String::as_str),
                    Some(crate::node_locale::display_label(node, &panel.registry).as_str()),
                    "every cached label matches the graph"
                );
            }
            assert!(panel.render_cache.node_categories.contains_key(&blur));
        })
        .unwrap();
}

/// PGRP-5 end to end: the View-menu command writes the global, this panel
/// follows it, and the nodes it has already measured shrink — a repaint is
/// not what re-measures them, so a stale `node_sizes` would keep the old
/// hit boxes forever.
#[gpui::test]
fn toggling_the_node_parameter_values_re_measures_the_open_network(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    let shown = window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.show_param_values, "the rows are drawn by default");
            panel.render_cache.node_sizes[&blur]
        })
        .unwrap();

    // What `CommandId::ViewToggleNodeParamValues` does.
    cx.update(|cx| {
        assert!(!crate::panels::toggle_node_param_values(cx));
    });

    let hidden = window
        .update(cx, |panel, _window, _cx| {
            assert!(!panel.show_param_values);
            panel.render_cache.node_sizes[&blur]
        })
        .unwrap();
    assert_eq!(hidden.0, shown.0, "the width does not move");
    assert!(
        hidden.1 < shown.1,
        "the node must lose the row height it no longer draws: {shown:?} -> {hidden:?}"
    );

    cx.update(|cx| {
        assert!(crate::panels::toggle_node_param_values(cx));
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.show_param_values);
            assert_eq!(
                panel.render_cache.node_sizes[&blur], shown,
                "flipping back restores it"
            );
        })
        .unwrap();
}

/// The load readouts are a function of (displayed graph, timings global)
/// and must be re-resolved whenever the graph is replaced. Carrying the
/// previous graph's map over would show nothing under a node that just
/// appeared and — since node ids are reused across networks and
/// documents — another node's measurement under one that did not.
#[gpui::test]
fn a_graph_change_re_resolves_the_load_readouts(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, _cx| {
            // Stands in for a readout inherited from a previous graph:
            // nothing in the timings global backs it.
            Arc::make_mut(&mut panel.render_cache.displayed_timings)
                .insert(blur, EvalReadout::of(std::time::Duration::from_millis(42)));
        })
        .unwrap();

    for _ in 0..3 {
        window
            .update(cx, |panel, window, cx| {
                let _ = panel.render(window, cx);
            })
            .unwrap();
    }
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.displayed_timings.contains_key(&blur),
                "render must not rebuild the readouts either"
            );
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.add_node_from_template("image.blur", (0.0, 0.0), cx);
        })
        .unwrap();

    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.displayed_timings.is_empty(),
                "a graph change re-resolves the readouts from the global, \
                 which holds nothing for this network"
            );
        })
        .unwrap();
}

/// A bypassed node draws no readout (the pass-through records no timing),
/// so its measurement must not reach the repaint gate: a change nobody
/// can see must not cost a frame.
#[gpui::test]
fn a_bypassed_node_contributes_no_readout(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    cx.update(|cx| {
        let mut timings = crate::project_state::NodeEvalTimings::default();
        Arc::make_mut(&mut timings.0).insert(blur, std::time::Duration::from_millis(12));
        cx.set_global(timings);
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.displayed_timings.contains_key(&blur),
                "a live node's readout is collected"
            );
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.set_bypass(&[blur], true, cx);
        })
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.graph.node(blur).expect("blur node").metadata.bypassed,
                "the node is bypassed"
            );
            assert!(
                panel.render_cache.displayed_timings.is_empty(),
                "a bypassed node draws no readout, so it collects none"
            );
        })
        .unwrap();

    // A new measurement for the bypassed node changes nothing visible.
    cx.update(|cx| {
        let mut timings = crate::project_state::NodeEvalTimings::default();
        Arc::make_mut(&mut timings.0).insert(blur, std::time::Duration::from_millis(90));
        cx.set_global(timings);
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.render_cache.displayed_timings.is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn add_node_from_template_places_node_at_click_position(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.viewport = Viewport {
                x: 50.0,
                y: 30.0,
                zoom: 2.0,
            };
            panel.add_node_from_template("image.blur", (250.0, 130.0), cx);
        })
        .unwrap();

    // screen_to_flow(250, 130) with x=50, y=30, zoom=2 → (100, 50).
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert!(
            graph.nodes().any(|n| n.metadata.position == (100.0, 50.0)),
            "node placed at the flow position of the click"
        );
    });
}

/// New shape generators default to the composition center (the test
/// project's root comp is 1920x1080), while non-shape nodes and the
/// registry template defaults stay untouched.
#[gpui::test]
fn added_shape_node_defaults_to_comp_center(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.add_node_from_template("shape.ellipse", (0.0, 0.0), cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        let ellipse = graph
            .nodes()
            .find(|n| n.type_key == "shape.ellipse")
            .expect("ellipse node");
        let vector = |key: &str| match ellipse
            .parameters
            .iter()
            .find(|p| p.key == key)
            .map(|p| &p.value)
        {
            Some(ParameterValue::Channel2(chs)) => chs
                .iter()
                .map(|ch| match ch.source {
                    ravel_core::animation::channel::ChannelSource::Constant(v) => v,
                    ref other => panic!("unexpected {key} component: {other:?}"),
                })
                .collect::<Vec<_>>(),
            other => panic!("unexpected {key} parameter: {other:?}"),
        };
        assert_eq!(vector("center"), vec![960.0, 540.0]);
        assert_eq!(
            vector("radius"),
            vec![50.0, 50.0],
            "non-center params keep defaults"
        );
    });
}

#[gpui::test]
fn edge_drop_adds_and_connects_node_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.viewport = Viewport {
                x: 50.0,
                y: 30.0,
                zoom: 2.0,
            };
            panel.add_node_from_edge_drop(
                "image.blur",
                PortHit {
                    node_id: blur,
                    is_output: true,
                    port_index: 0,
                    center: (0.0, 0.0),
                },
                (250.0, 130.0),
                cx,
            );
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 2);
        assert_eq!(graph.edges().count(), 1);
        assert!(
            graph
                .nodes()
                .any(|node| { node.id != blur && node.metadata.position == (100.0, 50.0) })
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 1);
        assert_eq!(graph.edges().count(), 0);
    });
}

/// A palette accept takes the same document path as the add-node context
/// menu: exactly one node added, reverted by exactly one undo step.
#[gpui::test]
fn palette_accept_adds_node_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(None, (250.0, 130.0), point(px(0.0), px(0.0)), window, cx);
            assert!(panel.palette.is_some());
            panel.accept_palette("image.blur", window, cx);
            assert!(panel.palette.is_none(), "accept closes the palette");
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 2);
    });
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 1);
    });
}

/// `MED-APP-27`: Tab opens the palette where the pointer is, so the same
/// palette does not appear in two different places depending on how it
/// was invoked. Off the canvas it still falls back to the center.
#[gpui::test]
fn the_keyboard_palette_opens_under_the_pointer(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    window
        .update(cx, |panel, _window, _cx| {
            panel.canvas_size.set((800.0, 600.0));

            panel.last_pointer = Some((210.0, 90.0));
            assert_eq!(panel.pointer_or_canvas_center(), (210.0, 90.0));

            panel.last_pointer = Some((-30.0, 90.0));
            assert_eq!(
                panel.pointer_or_canvas_center(),
                (400.0, 300.0),
                "a pointer off the canvas falls back to the center"
            );

            panel.last_pointer = Some((210.0, 1000.0));
            assert_eq!(
                panel.pointer_or_canvas_center(),
                (400.0, 300.0),
                "a drag that carried the pointer past the bottom edge too"
            );

            panel.last_pointer = None;
            assert_eq!(
                panel.pointer_or_canvas_center(),
                (400.0, 300.0),
                "a pointer that never entered the canvas falls back too"
            );
        })
        .unwrap();
}

/// A wire-invoked palette offers only connectable types, and its accept
/// is the same document change as the former edge-drop menu (one undo).
#[gpui::test]
fn palette_wire_accept_filters_and_connects_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(
                Some(PortHit {
                    node_id: blur,
                    is_output: true,
                    port_index: 0,
                    center: (0.0, 0.0),
                }),
                (250.0, 130.0),
                point(px(0.0), px(0.0)),
                window,
                cx,
            );
            let palette = &panel.palette.as_ref().expect("palette open").palette;
            let offered: Vec<String> = palette.read_with(cx, |palette, _cx| {
                palette
                    .visible
                    .iter()
                    .map(|&index| palette.candidates[index].type_key.clone())
                    .collect()
            });
            assert!(
                offered.iter().any(|key| key == "image.blur"),
                "blur takes a frame buffer: {offered:?}"
            );
            assert!(
                !offered.iter().any(|key| key == "value.constant"),
                "constant has no inputs: {offered:?}"
            );
            panel.accept_palette("image.blur", window, cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 2);
        assert_eq!(graph.edges().count(), 1);
    });
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        assert_eq!(graph.nodes().count(), 1);
        assert_eq!(graph.edges().count(), 0);
    });
}

/// Closing the palette drops everything typed or filtered: the next open
/// builds a fresh entity with an empty query, no category filter, and
/// the selection back on the first row.
#[gpui::test]
fn closing_and_reopening_the_palette_keeps_no_state(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    // Everything happens in one update: rendering a reopened palette
    // would paint the query `Input`, which needs a
    // `gpui_component::Root` window root the panel test window does not
    // have — so the palette is closed again before the update ends.
    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(None, (10.0, 10.0), point(px(0.0), px(0.0)), window, cx);
            let first = panel
                .palette
                .as_ref()
                .expect("palette open")
                .palette
                .clone();
            first.update(cx, |palette, cx| {
                palette
                    .input
                    .update(cx, |input, cx| input.set_value("blur", window, cx));
                palette.set_category_filter(Some(NodeCategory::Image), cx);
                palette.move_selection(1, cx);
            });
            panel.dismiss_palette(cx);
            assert!(panel.palette.is_none());

            panel.open_search_palette(None, (10.0, 10.0), point(px(0.0), px(0.0)), window, cx);
            let second = panel
                .palette
                .as_ref()
                .expect("palette open")
                .palette
                .clone();
            assert_ne!(
                first.entity_id(),
                second.entity_id(),
                "a reopen builds a fresh palette entity"
            );
            second.read_with(cx, |palette, cx| {
                assert!(palette.query(cx).is_empty(), "query must not survive");
                assert_eq!(palette.category_filter, None);
                assert_eq!(palette.selected, 0);
            });
            panel.dismiss_palette(cx);
        })
        .unwrap();
}

/// Accepting through the palette records the type as recently used.
#[gpui::test]
fn accepting_a_node_records_it_as_recent(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(None, (10.0, 10.0), point(px(0.0), px(0.0)), window, cx);
            panel.accept_palette("image.rasterize", window, cx);
            assert_eq!(
                panel.recent_types.first().map(String::as_str),
                Some("image.rasterize")
            );
        })
        .unwrap();
}

/// The edge-drop accept path records the recents the same way (a wire
/// drop is just another way to add a node).
#[gpui::test]
fn edge_drop_accept_records_the_type_as_recent(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.add_node_from_edge_drop(
                "image.blur",
                PortHit {
                    node_id: blur,
                    is_output: true,
                    port_index: 0,
                    center: (0.0, 0.0),
                },
                (200.0, 100.0),
                cx,
            );
            assert_eq!(
                panel.recent_types.first().map(String::as_str),
                Some("image.blur")
            );
        })
        .unwrap();
}

/// A document change from another panel (or undo) replaces the graph the
/// palette's placement context refers to: the palette closes instead of
/// accepting into stale coordinates, and focus returns to the canvas.
#[gpui::test]
fn a_document_change_dismisses_an_open_palette(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(
                Some(PortHit {
                    node_id: blur,
                    is_output: true,
                    port_index: 0,
                    center: (0.0, 0.0),
                }),
                (10.0, 10.0),
                point(px(0.0), px(0.0)),
                window,
                cx,
            );
            let palette_focus = panel
                .palette
                .as_ref()
                .expect("palette open")
                .palette
                .read(cx)
                .input_focus_handle(cx);
            assert!(
                window.focused(cx).is_some_and(|f| f == palette_focus),
                "the palette input holds focus while open"
            );

            // A change from outside the panel: drop the layer's whole
            // network (stand-in for any external Document edit).
            let document = project.read(cx).document(cx).clone();
            let empty =
                ravel_ui::document::update_layer(&document, path.comp, path.layer, |layer| {
                    layer.network = Graph::new();
                })
                .expect("layer exists");
            project.update(cx, |project, cx| {
                project.commit_document(empty, InvalidationHint::Structural, cx);
            });

            panel.refresh_from_document(cx);

            assert!(
                panel.palette.is_none(),
                "a graph swap dismisses the palette"
            );
        })
        .unwrap();

    // The refocus is deferred (see `dismiss_palette`): it has run by
    // the time the update above unwound. A second update never paints
    // the palette (it is gone), so no `gpui_component::Root` is needed.
    window
        .update(cx, |panel, window, cx| {
            assert!(
                window
                    .focused(cx)
                    .is_some_and(|f| f == panel.focus_handle(cx)),
                "focus returns to the canvas"
            );
        })
        .unwrap();
}

/// Switching or closing the network under an open palette runs the same
/// teardown (palette gone, focus back on the canvas).
#[gpui::test]
fn closing_the_network_dismisses_the_palette(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.open_search_palette(None, (10.0, 10.0), point(px(0.0), px(0.0)), window, cx);
            assert!(panel.palette.is_some());

            panel.close_network(cx);

            assert!(panel.palette.is_none());
        })
        .unwrap();

    window
        .update(cx, |panel, window, cx| {
            assert!(
                window
                    .focused(cx)
                    .is_some_and(|f| f == panel.focus_handle(cx)),
                "focus returns to the canvas"
            );
        })
        .unwrap();
}

/// A custom port's name is also its parameter key, and an exposed
/// parameter declaration binds to that key (REQ-PROJ-006). Renaming the
/// port through the panel has to carry the declaration with it in the same
/// Document commit — the graph and the project's external contract cannot
/// be one undo step apart.
#[gpui::test]
fn renaming_a_port_moves_the_exposed_declaration_in_the_same_commit(cx: &mut TestAppContext) {
    use ravel_core::exposed::{ExposedBinding, ExposedParameter, ExposedParameters, ExposedValue};

    let (window, project, _path, _blur) = setup(cx);
    let in_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let in_node = ravel_core::graph::Node::new(in_id, ravel_core::network::NET_IN_TYPE_KEY)
                .with_output("t", ravel_core::id::DataTypeId::SCALAR);
            let graph = panel.graph.clone().add_node(in_node).unwrap();
            panel.commit_graph(graph, None, cx);
            panel
                .add_custom_port(in_id, "headline", CustomPortType::Float, cx)
                .expect("a float port is allowed at a layer root");
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let declarations = ExposedParameters::from_declarations([ExposedParameter::inferred(
            "headline",
            ExposedValue::Float(0.0),
            ExposedBinding::new(in_id, "headline"),
        )
        .unwrap()])
        .unwrap();
        let doc = project
            .document(cx)
            .clone()
            .with_exposed_parameters(declarations);
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel
                .rename_custom_port(in_id, "headline", "title", cx)
                .expect("the port is custom");
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let declaration = project
            .document(cx)
            .exposed_parameters
            .get("headline")
            .expect("the declaration survives an edit to the port behind it");
        assert_eq!(
            declaration.binding(),
            &ExposedBinding::new(in_id, "title"),
            "the binding followed the parameter key"
        );
    });

    // The two halves are one undo step, in both directions. A rename that
    // could be half-undone would leave the project's external contract
    // pointing at a key the graph no longer has — with nothing in the UI
    // to show for it and no edit that repairs it.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        port_and_binding(&project, in_id, cx),
        (Some("headline".to_string()), Some("headline".to_string())),
        "undo takes the port name and the binding back together"
    );

    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        port_and_binding(&project, in_id, cx),
        (Some("title".to_string()), Some("title".to_string())),
        "and redo moves both forward again"
    );
}

/// The custom port's name on the In node, and the parameter key the
/// `headline` declaration is bound to — the two halves a rename has to
/// keep in step.
fn port_and_binding(
    project: &Entity<ProjectState>,
    in_id: NodeId,
    cx: &mut TestAppContext,
) -> (Option<String>, Option<String>) {
    project.read_with(cx, |project, cx| {
        let document = project.document(cx);
        let node = document
            .compositions
            .values()
            .flat_map(|comp| comp.layers.iter())
            .find_map(|layer| layer.network.node(in_id))
            .expect("the In node");
        let port = node
            .outputs
            .iter()
            .map(|port| port.name.clone())
            .find(|name| name == "headline" || name == "title");
        let binding = document
            .exposed_parameters
            .get("headline")
            .map(|declaration| declaration.binding().key.clone());
        (port, binding)
    })
}

#[gpui::test]
fn edge_drop_grows_new_scatter_variadic_input_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    let source_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let source = panel
                .registry
                .create_node("shape.rect", source_id)
                .expect("shape template");
            let graph = panel.graph.clone().add_node(source).unwrap();
            panel.commit_graph(graph, None, cx);
            panel.add_node_from_edge_drop(
                "scatter.grid",
                PortHit {
                    node_id: source_id,
                    is_output: true,
                    port_index: 0,
                    center: (0.0, 0.0),
                },
                (200.0, 100.0),
                cx,
            );
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        let scatter = graph
            .nodes()
            .find(|node| node.type_key == "scatter.grid")
            .expect("scatter node");
        assert_eq!(scatter.inputs.len(), 2);
        assert_eq!(
            graph
                .edges()
                .filter(|edge| edge.target == scatter.id)
                .count(),
            1
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(graph.nodes().all(|node| node.type_key != "scatter.grid"));
        assert!(graph.node(source_id).is_some());
    });
}

#[gpui::test]
fn edge_drop_from_input_replaces_existing_edge(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let existing_source = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let source = panel
                .registry
                .create_node("image.blur", existing_source)
                .expect("blur template");
            let graph = panel
                .graph
                .clone()
                .add_node(source)
                .unwrap()
                .add_edge(
                    EdgeId::next(),
                    existing_source,
                    OutputPortIndex(0),
                    blur,
                    InputPortIndex(0),
                )
                .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.add_node_from_edge_drop(
                "image.blur",
                PortHit {
                    node_id: blur,
                    is_output: false,
                    port_index: 0,
                    center: (0.0, 0.0),
                },
                (200.0, 100.0),
                cx,
            );
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        let incoming: Vec<_> = graph
            .edges()
            .filter(|edge| edge.target == blur && edge.target_port == InputPortIndex(0))
            .collect();
        assert_eq!(incoming.len(), 1);
        assert_ne!(incoming[0].source, existing_source);
        assert_eq!(graph.nodes().count(), 3);
    });
}

#[gpui::test]
fn variadic_ports_grow_and_compact_with_edge_undo(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    let source_id = NodeId::next();
    let scatter_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let source = panel
                .registry
                .create_node("shape.rect", source_id)
                .expect("shape template");
            let scatter = panel
                .registry
                .create_node("scatter.grid", scatter_id)
                .expect("scatter template");
            let graph = panel
                .graph
                .clone()
                .add_node(source)
                .unwrap()
                .add_node(scatter)
                .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.toggle_param_port(scatter_id, "count_x", cx);
            panel.connect_ports(
                source_id,
                OutputPortIndex(0),
                scatter_id,
                InputPortIndex(0),
                cx,
            );
        })
        .unwrap();

    let assert_graph = |expected_ports, expected_edges, cx: &TestAppContext| {
        project.read_with(cx, |project, cx| {
            let graph = resolve_network(project.document(cx), &path).unwrap();
            let scatter = graph.node(scatter_id).unwrap();
            assert_eq!(scatter.inputs.len(), expected_ports);
            let param = scatter.inputs.last().expect("parameter port");
            assert_eq!(param.name, "count_x");
            assert!(param.is_param);
            assert!(!param.is_variadic);
            assert_eq!(graph.edge_count(), expected_edges);
        });
    };
    assert_graph(3, 1, cx);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_graph(2, 0, cx);
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_graph(3, 1, cx);

    window
        .update(cx, |panel, _window, cx| {
            let edge_id = panel.graph.edges().next().expect("connected edge").id;
            panel.remove_edge(edge_id, cx);
        })
        .unwrap();
    assert_graph(2, 0, cx);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_graph(3, 1, cx);
}

#[gpui::test]
fn duplicate_scatter_preserves_variadic_ports_verbatim(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    let first_source = NodeId::next();
    let second_source = NodeId::next();
    let scatter_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let source_a = panel
                .registry
                .create_node("shape.rect", first_source)
                .expect("shape template");
            let source_b = panel
                .registry
                .create_node("shape.ellipse", second_source)
                .expect("shape template");
            let scatter = panel
                .registry
                .create_node("scatter.grid", scatter_id)
                .expect("scatter template");
            let graph = panel
                .graph
                .clone()
                .add_node(source_a)
                .unwrap()
                .add_node(source_b)
                .unwrap()
                .add_node(scatter)
                .unwrap();
            let graph = connect_edge_and_update_variadic_inputs(
                graph,
                EdgeId::next(),
                first_source,
                OutputPortIndex(0),
                scatter_id,
                InputPortIndex(0),
            )
            .unwrap();
            let graph = connect_edge_and_update_variadic_inputs(
                graph,
                EdgeId::next(),
                second_source,
                OutputPortIndex(0),
                scatter_id,
                InputPortIndex(1),
            )
            .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.set_selected_nodes([scatter_id].into_iter().collect(), cx);
            panel.duplicate_selected(cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        let scatters: Vec<_> = graph
            .nodes()
            .filter(|node| node.type_key == "scatter.grid")
            .collect();
        assert_eq!(scatters.len(), 2);
        for scatter in scatters {
            assert_eq!(scatter.inputs.len(), 3);
            assert_eq!(scatter.inputs[0].name, "instance_source");
            assert_eq!(scatter.inputs[1].name, "instance_source_2");
            assert_eq!(scatter.inputs[2].name, "instance_source_3");
            assert!(scatter.inputs.iter().all(|input| input.is_variadic));
        }
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert_eq!(
            graph
                .nodes()
                .filter(|node| node.type_key == "scatter.grid")
                .count(),
            1
        );
    });
}

/// Changing `attribute.set`'s `type` reshapes its `value`, re-types the
/// exposed parameter port, and drops the edge that can no longer feed it
/// — all in the single Document snapshot one undo step restores.
#[gpui::test]
fn changing_attribute_set_type_retypes_value_and_its_port_in_one_undo(cx: &mut TestAppContext) {
    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);
    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
    });

    let (set_id, driver_id) = (NodeId::next(), NodeId::next());
    let path = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let network = Graph::new()
            .add_node(registry.create_node("attribute.set", set_id).unwrap())
            .unwrap()
            .add_node(registry.create_node("value.constant", driver_id).unwrap())
            .unwrap()
            .expose_param_port(set_id, "value")
            .unwrap();
        let port = network
            .node(set_id)
            .unwrap()
            .param_port_index("value")
            .unwrap();
        let network = network
            .add_edge(
                ravel_core::id::EdgeId::next(),
                driver_id,
                ravel_core::id::OutputPortIndex(0),
                set_id,
                port,
            )
            .unwrap();
        let layer_id = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(layer_id, "Attr", network).with_time(0, 0, 300),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        NetworkPath::layer(comp_id, layer_id)
    });

    let inspect = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            let graph = resolve_network(project.document(cx), &path).expect("network");
            let node = graph.node(set_id).expect("attribute.set").clone();
            let port = node.param_port_index("value");
            let accepted = port.map(|p| node.inputs[p.0 as usize].accepted_types.clone());
            let arity = node
                .parameters
                .iter()
                .find(|p| p.key == "value")
                .and_then(|p| p.value.channels())
                .map(|chs| chs.len());
            (arity, accepted, graph.edge_count())
        })
    };
    assert_eq!(
        inspect(cx),
        (Some(1), Some(vec![DataTypeId::SCALAR]), 1),
        "a fresh attribute.set has a scalar value driven by one edge"
    );

    let window = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
            panel.apply_property_change(
                &[set_id],
                "type",
                &PropertyValue::String("vec3".into()),
                true,
                cx,
            );
        })
        .unwrap();

    assert_eq!(
        inspect(cx),
        (Some(3), Some(vec![DataTypeId::VEC3]), 0),
        "value widened to 3 components, its port became VEC3, and the \
         scalar edge that can no longer feed it was dropped"
    );

    // One Document undo restores the value, the port and the edge together.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert_eq!(
        inspect(cx),
        (Some(1), Some(vec![DataTypeId::SCALAR]), 1),
        "the whole retype is one undo step"
    );
}

/// Changing `layer.ref`'s `port` retypes its **output**, drops the edge
/// the new type cannot travel, and restores value, port and edge together
/// on one undo. A reference that then stops resolving leaves the type
/// where it is rather than falling back to the template default — which
/// would take the remaining edges with it.
#[gpui::test]
fn changing_a_layer_reference_port_retypes_its_output_in_one_undo(cx: &mut TestAppContext) {
    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);
    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
    });

    let (ref_id, merge_id) = (NodeId::next(), NodeId::next());
    let target_layer = LayerId::next();
    let (comp_id, path) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);

        // The referenced layer: one `net.out` offering a frame and a
        // geometry port.
        let out =
            ravel_core::graph::Node::new(NodeId::next(), ravel_core::network::NET_OUT_TYPE_KEY)
                .with_input(ravel_core::network::PORT_FRAME, &[DataTypeId::FRAME_BUFFER])
                .with_input("geo", &[DataTypeId::GEOMETRY]);
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(target_layer, "Target", Graph::new().add_node(out).unwrap())
                .with_time(0, 0, 300),
        )
        .unwrap();

        // The referring layer: a `layer.ref` on the target's `frame`,
        // feeding a merge input that takes frames only.
        let mut layer_ref = registry.create_node("layer.ref", ref_id).unwrap();
        for param in &mut layer_ref.parameters {
            if param.key == "layer" {
                param.value = ParameterValue::String(target_layer.raw().to_string());
            }
        }
        let network = Graph::new()
            .add_node(layer_ref)
            .unwrap()
            .add_node(registry.create_node("image.merge", merge_id).unwrap())
            .unwrap()
            .add_edge(
                ravel_core::id::EdgeId::next(),
                ref_id,
                ravel_core::id::OutputPortIndex(0),
                merge_id,
                ravel_core::id::InputPortIndex(0),
            )
            .unwrap();
        let source_layer = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            &doc,
            comp_id,
            Layer::new(source_layer, "Ref", network).with_time(0, 0, 300),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, NetworkPath::layer(comp_id, source_layer))
    });

    let inspect = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            let graph = resolve_network(project.document(cx), &path).expect("network");
            let node = graph.node(ref_id).expect("layer.ref");
            (node.outputs[0].data_type, graph.edge_count())
        })
    };
    assert_eq!(
        inspect(cx),
        (DataTypeId::FRAME_BUFFER, 1),
        "the template's output type, feeding the merge"
    );

    let window = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
            panel.apply_property_change(
                &[ref_id],
                "port",
                &PropertyValue::String("geo".into()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(
        inspect(cx),
        (DataTypeId::GEOMETRY, 0),
        "the output follows the referenced port, and the frame edge goes"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        inspect(cx),
        (DataTypeId::FRAME_BUFFER, 1),
        "the value, the output type and the edge are one undo step"
    );

    // Forward again, then delete the layer the reference names: the type
    // stays geometry, because an unresolvable reference decides nothing.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::remove_layer(project.document(cx), comp_id, target_layer)
            .expect("the target layer is there");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.apply_property_change(
                &[ref_id],
                "port",
                &PropertyValue::String("frame".into()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(
        inspect(cx).0,
        DataTypeId::GEOMETRY,
        "a reference that no longer resolves must not reset the output type"
    );
}

/// A scrub gesture (many live changes + one commit) lands in the
/// document and records exactly one Document-level undo step
/// (REQ-LAYER-009).
#[gpui::test]
fn scrub_gesture_records_a_single_document_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    let original = blur_radius(&project, &path, blur, cx);
    window
        .update(cx, |panel, _window, cx| {
            change(panel, blur, 10.0, false, cx);
            change(panel, blur, 20.0, false, cx);
            change(panel, blur, 42.0, true, cx);
        })
        .unwrap();
    assert!((blur_radius(&project, &path, blur, cx) - 42.0).abs() < f32::EPSILON);

    // One Document undo returns to the pre-gesture value.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert!((blur_radius(&project, &path, blur, cx) - original).abs() < f32::EPSILON);
}

#[gpui::test]
fn property_change_clamps_to_hard_range(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            // blur.radius hard range is 0..=500.
            change(panel, blur, 9999.0, true, cx);
        })
        .unwrap();
    assert!(
        (blur_radius(&project, &path, blur, cx) - ravel_nodes::builtin::MAX_BLUR_RADIUS).abs()
            < f32::EPSILON
    );
}

/// The key toggle converts a constant Float parameter into a keyframed
/// channel holding the current value (REQ-LAYER-004); one Document
/// undo restores the constant.
#[gpui::test]
fn toggle_param_keyframe_keys_a_float_param_and_undoes(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    let original = blur_radius(&project, &path, blur, cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(blur, "radius", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        let node = graph.node(blur).expect("blur node");
        let param = node
            .parameters
            .iter()
            .find(|p| p.key == "radius")
            .expect("radius parameter");
        let ParameterValue::Channel(channel) = &param.value else {
            panic!("radius converted to a channel: {:?}", param.value);
        };
        let ChannelSource::Keyframes(curve) = &channel.source else {
            panic!("keyed at the current frame: {:?}", channel.source);
        };
        assert_eq!(curve.len(), 1);
        assert!((curve.sample(0.0) - original).abs() < f32::EPSILON);
    });

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert!((blur_radius(&project, &path, blur, cx) - original).abs() < f32::EPSILON);
}

/// Add a registry node of `type_key` to the layer's open network and
/// return its id, so a toggle test can reach a parameter kind the blur
/// node does not have.
fn add_node_of(
    window: &gpui::WindowHandle<NodeEditorPanel>,
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    type_key: &str,
    cx: &mut TestAppContext,
) -> NodeId {
    let id = NodeId::next();
    project.update(cx, |project, cx| {
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let node = registry.create_node(type_key, id).expect("registry node");
        let graph = resolve_network(project.document(cx), path)
            .expect("network")
            .clone()
            .add_node(node)
            .unwrap();
        let doc = replace_network(project.document(cx), path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();
    id
}

fn param_of(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> ParameterValue {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .expect("network")
            .node(node)
            .expect("node")
            .parameters
            .iter()
            .find(|p| p.key == key)
            .expect("parameter")
            .value
            .clone()
    })
}

/// The key toggle re-types a constant `Int` to an `IntChannel` holding the
/// same number, and toggling the last key back off leaves the channel
/// holding it as a constant — the same round trip a `Float` makes, and the
/// number survives both halves of it. One Document undo per click.
#[gpui::test]
fn toggle_param_keyframe_round_trips_an_int_param(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let polygon = add_node_of(&window, &project, &path, "shape.polygon", cx);
    assert_eq!(
        param_of(&project, &path, polygon, "sides", cx),
        ParameterValue::Int(6)
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(polygon, "sides", cx);
        })
        .unwrap();
    let ParameterValue::IntChannel(channel) = param_of(&project, &path, polygon, "sides", cx)
    else {
        panic!("sides re-typed to an int channel");
    };
    let ravel_core::animation::int_channel::IntChannelSource::Keyframes(curve) = &channel.source
    else {
        panic!("keyed at the current frame: {:?}", channel.source);
    };
    assert_eq!(curve.len(), 1);
    assert_eq!(curve.sample(0.0), 6, "the key holds the number it had");

    // Off again: the last key goes and the value is still 6.
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(polygon, "sides", cx);
        })
        .unwrap();
    let ParameterValue::IntChannel(channel) = param_of(&project, &path, polygon, "sides", cx)
    else {
        panic!("an unkeyed int channel stays an int channel");
    };
    assert!(matches!(
        channel.source,
        ravel_core::animation::int_channel::IntChannelSource::Constant(6)
    ));

    // One click, one undo step: the first undo restores the keyed channel,
    // the second the constant `Int`.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(matches!(
        param_of(&project, &path, polygon, "sides", cx),
        ParameterValue::IntChannel(_)
    ));
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        param_of(&project, &path, polygon, "sides", cx),
        ParameterValue::Int(6)
    );
}

/// The same round trip for a string, which has one variant more to travel:
/// keying re-types it to `StringSteps` and removing the last key returns a
/// plain `String` holding the text that key had.
#[gpui::test]
fn toggle_param_keyframe_round_trips_a_string_param(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let layer_ref = add_node_of(&window, &project, &path, "layer.ref", cx);
    assert_eq!(
        param_of(&project, &path, layer_ref, "port", cx),
        ParameterValue::String("frame".into())
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(layer_ref, "port", cx);
        })
        .unwrap();
    let ParameterValue::StringSteps(steps) = param_of(&project, &path, layer_ref, "port", cx)
    else {
        panic!("port re-typed to a step curve");
    };
    assert_eq!(steps.len(), 1);
    assert!(steps.contains_key(0));
    assert_eq!(steps.sample(0.0), "frame", "the key holds the text it had");

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(layer_ref, "port", cx);
        })
        .unwrap();
    assert_eq!(
        param_of(&project, &path, layer_ref, "port", cx),
        ParameterValue::String("frame".into()),
        "the last key removed returns the constant spelling"
    );
}

/// The value the parameter had before it was keyed is what removing the
/// last key restores — not whichever key happened to go last.
///
/// Two keys, edited to two different strings, then both removed: the
/// parameter must come back holding the original constant. Returning the
/// removed key's value instead passes the single-key round trip above and
/// fails here, which is the whole reason this test exists separately.
#[gpui::test]
fn removing_the_last_string_key_restores_the_original_constant(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let layer_ref = add_node_of(&window, &project, &path, "layer.ref", cx);
    assert_eq!(
        param_of(&project, &path, layer_ref, "port", cx),
        ParameterValue::String("frame".into()),
        "the original constant"
    );

    // Key at frame 0, then edit that key to something else, so the curve
    // no longer holds the original anywhere among its keys.
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(layer_ref, "port", cx);
            panel.apply_property_change(
                &[layer_ref],
                "port",
                &ravel_ui::properties::PropertyValue::String("edited".into()),
                true,
                cx,
            );
        })
        .unwrap();
    let ParameterValue::StringSteps(steps) = param_of(&project, &path, layer_ref, "port", cx)
    else {
        panic!("still a step curve");
    };
    assert_eq!(steps.sample(0.0), "edited");
    assert_eq!(
        steps.default_value(),
        "frame",
        "the default still carries the original"
    );

    // Remove the only key: the original comes back, not "edited".
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(layer_ref, "port", cx);
        })
        .unwrap();
    assert_eq!(
        param_of(&project, &path, layer_ref, "port", cx),
        ParameterValue::String("frame".into()),
        "removing the last key restores the constant the parameter was keyed from"
    );
}

/// A media node's `asset_id` holds a raw `AssetId` as a **string**, and
/// `node_asset_reference` reads a plain `String` and nothing else — so
/// animating it would hide the reference from the id watermark scan and let
/// a later mint reuse an id a key still names. The row carries no toggle
/// and the toggle refuses the parameter when called directly.
#[gpui::test]
fn toggle_param_keyframe_refuses_a_media_asset_reference(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let media = add_node_of(&window, &project, &path, "image.media", cx);
    let before = param_of(&project, &path, media, "asset_id", cx);
    assert!(matches!(before, ParameterValue::String(_)));

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(media, "asset_id", cx);
        })
        .unwrap();
    assert_eq!(
        param_of(&project, &path, media, "asset_id", cx),
        before,
        "an asset reference is left exactly as it was"
    );
}

/// The same rule for the *port* half: a Scalar wire into an identifier
/// parameter makes the referenced id a function of the frame, which the id
/// scan cannot see either. Exposing is refused; removing a port that
/// already exists is not, so a document holding one is never stuck.
#[gpui::test]
fn toggle_param_port_refuses_to_expose_an_identifier(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let layer_ref = add_node_of(&window, &project, &path, "layer.ref", cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_port(layer_ref, "layer", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        assert!(
            resolve_network(project.document(cx), &path)
                .expect("network")
                .node(layer_ref)
                .expect("layer.ref node")
                .param_port_index("layer")
                .is_none(),
            "an identifier parameter cannot be exposed as a port"
        );
    });

    // A plain `Int` on another node still exposes, so the refusal is the
    // parameter's identity and not "ints cannot be driven".
    let polygon = add_node_of(&window, &project, &path, "shape.polygon", cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_port(polygon, "sides", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        assert!(
            resolve_network(project.document(cx), &path)
                .expect("network")
                .node(polygon)
                .expect("polygon node")
                .param_port_index("sides")
                .is_some(),
            "an ordinary animatable count is still exposable"
        );
    });

    // A port that already exists — put there through the graph API, which
    // this fix deliberately leaves open — can still be removed from the UI.
    // Refusing that half too would strand a document holding one.
    //
    // Shown on `precomp`'s `comp_id`, because that is the identifier still
    // held as an `Int`: `layer.ref`'s `layer` became a `String` in
    // `.ravprj` v13 and a `String` has no wire type, so not even the graph
    // API can put a port on it any more.
    // Built by hand rather than from the registry: `precomp` has no
    // builtin template yet (its `Int` `comp_id` is fixed by
    // `validate::PRECOMP_COMP_ID_PARAM`, not by a node type).
    let precomp = NodeId::next();
    project.update(cx, |project, cx| {
        let node = Node::new(precomp, "precomp")
            .with_param("comp_id", ParameterValue::Int(3))
            .with_output("out", DataTypeId::FRAME_BUFFER);
        let graph = resolve_network(project.document(cx), &path)
            .expect("network")
            .clone()
            .add_node(node)
            .unwrap()
            .expose_param_port(precomp, "comp_id")
            .expect("the graph API still allows it");
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
            panel.toggle_param_port(precomp, "comp_id", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        assert!(
            resolve_network(project.document(cx), &path)
                .expect("network")
                .node(precomp)
                .expect("precomp node")
                .param_port_index("comp_id")
                .is_none(),
            "an existing identifier port is still removable"
        );
    });
}

/// An identifier parameter is not animatable: `layer.ref`'s `layer` names a
/// layer, not a number, and a curve through it would leave
/// `Document::id_watermarks` with no finite set of ids to reserve. The
/// toggle refuses it even when called directly, not only when the row
/// hides the button.
#[gpui::test]
fn toggle_param_keyframe_refuses_an_identifier_param(cx: &mut TestAppContext) {
    let (window, project, path, _) = setup(cx);
    let layer_ref = add_node_of(&window, &project, &path, "layer.ref", cx);
    let before = param_of(&project, &path, layer_ref, "layer", cx);
    assert!(matches!(before, ParameterValue::String(_)));

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(layer_ref, "layer", cx);
        })
        .unwrap();
    assert_eq!(
        param_of(&project, &path, layer_ref, "layer", cx),
        before,
        "an identifier parameter is left exactly as it was"
    );
}

/// Expose and unexpose each commit exactly one structural Document
/// snapshot. Undoing unexpose restores both the port and its edge.
#[gpui::test]
fn toggle_param_port_roundtrips_through_document_undo(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_port(blur, "radius", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(
            graph
                .node(blur)
                .unwrap()
                .param_port_index("radius")
                .is_some()
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(
            graph
                .node(blur)
                .unwrap()
                .param_port_index("radius")
                .is_none()
        );
    });
    project.update(cx, |project, cx| assert!(project.redo(cx)));

    let source_id = NodeId::next();
    project.update(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let target_port = graph
            .node(blur)
            .unwrap()
            .param_port_index("radius")
            .unwrap();
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let source = registry
            .create_node("value.constant", source_id)
            .expect("constant node");
        let graph = graph
            .add_node(source)
            .unwrap()
            .add_edge(
                EdgeId::next(),
                source_id,
                OutputPortIndex(0),
                blur,
                target_port,
            )
            .unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_port(blur, "radius", cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(
            graph
                .node(blur)
                .unwrap()
                .param_port_index("radius")
                .is_none()
        );
        assert_eq!(
            graph.edge_count(),
            0,
            "unexpose removes the edge atomically"
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(
            graph
                .node(blur)
                .unwrap()
                .param_port_index("radius")
                .is_some()
        );
        assert_eq!(graph.edge_count(), 1, "one undo restores port and edge");
    });
}

/// Bypass is a metadata flag toggle committed through the document: one
/// undo step restores the un-bypassed node (and redo re-applies it).
#[gpui::test]
fn bypass_toggle_roundtrips_through_document_undo(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    let is_bypassed = |project: &Entity<ProjectState>, cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            resolve_network(project.document(cx), &path)
                .expect("network")
                .node(blur)
                .expect("blur node")
                .metadata
                .bypassed
        })
    };

    assert!(!is_bypassed(&project, cx));
    window
        .update(cx, |panel, _window, cx| {
            panel.set_bypass(&[blur], true, cx);
        })
        .unwrap();
    assert!(is_bypassed(&project, cx));

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(!is_bypassed(&project, cx));
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!(is_bypassed(&project, cx));
}

/// Scrubbing a keyframed channel inserts/updates a key at the current
/// frame instead of flattening the channel to a constant
/// (REQ-LAYER-004).
#[gpui::test]
fn property_change_keys_an_animated_channel_instead_of_flattening(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_keyframe(blur, "radius", cx);
        })
        .unwrap();
    window
        .update(cx, |panel, _window, cx| {
            change(panel, blur, 10.0, false, cx);
            change(panel, blur, 42.0, true, cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        let node = graph.node(blur).expect("blur node");
        let param = node
            .parameters
            .iter()
            .find(|p| p.key == "radius")
            .expect("radius parameter");
        let ParameterValue::Channel(channel) = &param.value else {
            panic!("radius stays a channel: {:?}", param.value);
        };
        let ChannelSource::Keyframes(curve) = &channel.source else {
            panic!("radius stays keyframed: {:?}", channel.source);
        };
        assert_eq!(curve.len(), 1, "live changes overwrite the same key");
        assert!((curve.sample(0.0) - 42.0).abs() < f32::EPSILON);
    });
}

/// Structural edits (delete) go through the document, and undoing the
/// document restores the editor's display graph via the observer.
#[gpui::test]
fn delete_and_document_undo_roundtrip(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes([blur].into_iter().collect(), cx);
            panel.delete_selected(cx);
            assert!(panel.graph.node(blur).is_none());
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).unwrap();
        assert!(graph.node(blur).is_none());
    });

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.graph.node(blur).is_some(),
                "observer resyncs after undo"
            );
        })
        .unwrap();
}

/// Deleting the opened layer pops the editor back to no context instead
/// of leaving a dangling path.
#[gpui::test]
fn context_pops_when_the_layer_disappears(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);

    project.update(cx, |project, cx| {
        let doc =
            ravel_ui::document::remove_layer(project.document(cx), path.comp, path.layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.context().is_none());
            assert_eq!(panel.graph.node_count(), 0);
        })
        .unwrap();
}

/// A synthetic node inside the displayed graph is not hit-testable
/// (REQ-LAYER-011; painting skips are covered in `painting::tests`).
#[gpui::test]
fn synthetic_nodes_are_not_selectable(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);

    let synthetic_id = NodeId::next();
    project.update(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let mut node =
            Node::new(synthetic_id, "comp.opacity").with_output("output", DataTypeId::FRAME_BUFFER);
        node.metadata.position = (500.0, 500.0);
        node.metadata.synthetic = true;
        let graph = graph.add_node(node).unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, _cx| {
            panel.viewport = Viewport {
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            };
            let (sx, sy) = panel.viewport.flow_to_screen(500.0, 500.0);
            assert_eq!(panel.node_at_local_pos(sx + 10.0, sy + 10.0), None);
        })
        .unwrap();
}

/// Boundary nodes (net.in / net.out) are the network's fixed interface
/// (REQ-LAYER-002): copy, delete, duplicate, and bypass must never
/// target them, so each network keeps exactly one In and one Out.
#[gpui::test]
fn boundary_nodes_survive_delete_duplicate_and_bypass(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    // Give the layer network its interface nodes.
    let in_id = NodeId::next();
    let out_id = NodeId::next();
    project.update(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let graph = graph
            .add_node(
                Node::new(in_id, ravel_core::network::NET_IN_TYPE_KEY)
                    .with_output("f", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(out_id, ravel_core::network::NET_OUT_TYPE_KEY)
                    .with_input("frame", &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            let count = |panel: &NodeEditorPanel, pred: fn(&Node) -> bool| {
                panel.graph.nodes().filter(|n| pred(n)).count()
            };
            let is_in = |n: &Node| ravel_core::network::is_in_node(n);
            let is_out = |n: &Node| ravel_core::network::is_out_node(n);

            // Copy of a mixed selection stores only editable nodes.
            panel.set_selected_nodes([in_id, out_id, blur].into_iter().collect(), cx);
            panel.copy_selected(cx);
            let clipboard = panel.clipboard.as_ref().expect("copy stored nodes");
            assert_eq!(clipboard.nodes.len(), 1);
            assert_eq!(clipboard.nodes[0].id, blur);

            // Delete removes the blur node but keeps both boundaries.
            panel.delete_selected(cx);
            assert!(panel.graph.node(blur).is_none());
            assert_eq!(count(panel, is_in), 1);
            assert_eq!(count(panel, is_out), 1);

            // Duplicate of a boundary-only selection is a no-op.
            panel.set_selected_nodes([in_id, out_id].into_iter().collect(), cx);
            panel.duplicate_selected(cx);
            assert_eq!(count(panel, is_in), 1);
            assert_eq!(count(panel, is_out), 1);

            // Bypass of a boundary-only selection is a no-op: the flags
            // stay clear and the nodes stay put.
            panel.set_bypass(&[in_id, out_id], true, cx);
            assert_eq!(count(panel, is_in), 1);
            assert_eq!(count(panel, is_out), 1);
            assert!(!panel.graph.node(in_id).unwrap().metadata.bypassed);
            assert!(!panel.graph.node(out_id).unwrap().metadata.bypassed);
        })
        .unwrap();

    // The bypass call recorded no undo step: the single Document undo
    // reverts the blur deletion above, not a no-op bypass snapshot.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.graph.node(blur).is_some());
        })
        .unwrap();
}

/// Collapse takes only what the selection is allowed to give it: the
/// network's own In / Out interface and the compiler's synthetic nodes
/// stay behind, and the whole move is one Document undo step
/// (REQ-LAYER-003).
#[gpui::test]
fn collapse_takes_one_undo_step_and_leaves_the_boundary_behind(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);

    let in_id = NodeId::next();
    let out_id = NodeId::next();
    let synthetic_id = NodeId::next();
    project.update(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let mut synthetic =
            Node::new(synthetic_id, "comp.opacity").with_output("output", DataTypeId::FRAME_BUFFER);
        synthetic.metadata.synthetic = true;
        let graph = graph
            .add_node(
                Node::new(in_id, ravel_core::network::NET_IN_TYPE_KEY)
                    .with_output(ravel_core::network::PORT_TIME, DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(out_id, ravel_core::network::NET_OUT_TYPE_KEY)
                    .with_input(ravel_core::network::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap()
            .add_node(synthetic)
            .unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    let subnet = window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes(
                [in_id, out_id, synthetic_id, blur].into_iter().collect(),
                cx,
            );
            panel.collapse_to_subnet(&[in_id, out_id, synthetic_id, blur], cx);

            assert!(ravel_core::network::is_in_node(
                panel.graph.node(in_id).expect("the In node stays")
            ));
            assert!(ravel_core::network::is_out_node(
                panel.graph.node(out_id).expect("the Out node stays")
            ));
            assert!(
                panel
                    .graph
                    .node(synthetic_id)
                    .expect("the synthetic node stays")
                    .metadata
                    .synthetic
            );
            assert!(
                panel.graph.node(blur).is_none(),
                "the one collapsible node moved a level down"
            );

            let subnet = panel
                .graph
                .nodes()
                .find(|node| ravel_core::network::is_subnet_node(node))
                .expect("a subnet node took its place")
                .id;
            assert_eq!(
                NodeEditorPanel::selected_nodes(cx),
                [subnet].into_iter().collect::<HashSet<_>>(),
                "the selection follows the nodes into the node that owns them"
            );
            subnet
        })
        .unwrap();

    // One undo, and the network is exactly what it was.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.graph.node(blur).is_some());
            assert!(panel.graph.node(subnet).is_none());
        })
        .unwrap();
}

/// Extract is the way back, and it also takes one undo step.
#[gpui::test]
fn extract_returns_the_collapsed_nodes_to_the_network(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let _ = path;

    window
        .update(cx, |panel, _window, cx| {
            panel.collapse_to_subnet(&[blur], cx);
            let subnet = panel
                .graph
                .nodes()
                .find(|node| ravel_core::network::is_subnet_node(node))
                .expect("a subnet node")
                .id;
            panel.extract_subnet(subnet, cx);

            assert!(panel.graph.node(blur).is_some(), "the node came back");
            assert!(
                !panel
                    .graph
                    .nodes()
                    .any(|node| ravel_core::network::is_subnet_node(node)),
                "the subnet node is gone"
            );
            assert_eq!(
                NodeEditorPanel::selected_nodes(cx),
                [blur].into_iter().collect::<HashSet<_>>(),
                "what came out is what is selected"
            );
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel
                    .graph
                    .nodes()
                    .any(|node| ravel_core::network::is_subnet_node(node)),
                "one undo puts the subnet node back"
            );
        })
        .unwrap();
}

// ----- auto layout (NGR-2) ----------------------------------------------

/// Every drawn node as `(x, y, w, h)` in network coordinates.
fn drawn_rects(panel: &NodeEditorPanel) -> Vec<(f32, f32, f32, f32)> {
    panel
        .graph
        .nodes()
        .filter(|node| !node.metadata.synthetic)
        .map(|node| {
            let (w, h) = panel
                .render_cache
                .node_sizes
                .get(&node.id)
                .copied()
                .unwrap_or((160.0, 60.0));
            let zoom = panel.viewport.zoom;
            (
                node.metadata.position.0,
                node.metadata.position.1,
                w / zoom,
                h / zoom,
            )
        })
        .collect()
}

fn rects_overlap(rects: &[(f32, f32, f32, f32)]) -> bool {
    rects.iter().enumerate().any(|(i, a)| {
        rects[i + 1..]
            .iter()
            .any(|b| a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3)
    })
}

fn positions(panel: &NodeEditorPanel) -> HashMap<NodeId, (f32, f32)> {
    panel
        .graph
        .nodes()
        .map(|node| (node.id, node.metadata.position))
        .collect()
}

/// Add `count` extra blur nodes, all stacked on the origin with the one
/// `setup` already made.
fn pile_up_nodes(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    count: usize,
    cx: &mut TestAppContext,
) -> Vec<NodeId> {
    let ids: Vec<NodeId> = (0..count).map(|_| NodeId::next()).collect();
    project.update(cx, |project, cx| {
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);
        let mut graph = resolve_network(project.document(cx), path).unwrap().clone();
        for &id in &ids {
            let node = registry.create_node("image.blur", id).expect("blur node");
            graph = graph.add_node(node).unwrap();
        }
        let doc = replace_network(project.document(cx), path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    ids
}

/// The alignment writes `NodeMetadata::position`, so it is a document edit
/// like any other: one undo puts every node back where it was.
#[gpui::test]
fn one_undo_restores_every_position_the_alignment_moved(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    pile_up_nodes(&project, &path, 3, cx);

    let before = window
        .update(cx, |panel, _window, _cx| positions(panel))
        .unwrap();
    assert!(
        rects_overlap(
            &window
                .update(cx, |panel, _window, _cx| drawn_rects(panel))
                .unwrap()
        ),
        "the fixture starts with nodes on top of each other"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.clear_selected_nodes(cx);
            panel.auto_layout_nodes(cx);
            assert_ne!(positions(panel), before, "the alignment moved something");
            assert!(!rects_overlap(&drawn_rects(panel)));
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(positions(panel), before, "one undo is the whole alignment");
        })
        .unwrap();
}

/// A partial selection is a promise: nothing outside it moves.
#[gpui::test]
fn aligning_a_selection_leaves_every_other_node_alone(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let extra = pile_up_nodes(&project, &path, 3, cx);

    let before = window
        .update(cx, |panel, _window, _cx| positions(panel))
        .unwrap();
    let selected: HashSet<NodeId> = [blur, extra[0]].into_iter().collect();

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes(selected.clone(), cx);
            panel.auto_layout_nodes(cx);
            let after = positions(panel);
            for (id, position) in &before {
                if selected.contains(id) {
                    continue;
                }
                assert_eq!(after.get(id), Some(position), "{id:?} must not move");
            }
            assert_ne!(after[&extra[0]], before[&extra[0]]);
        })
        .unwrap();
}

/// The case the command exists for, in the gesture the user actually
/// makes: collapse, then press the alignment key. The collapse leaves its
/// new subnet node *selected*, and that one-node selection has to reach
/// the whole network or the alignment would move nothing.
#[gpui::test]
fn aligning_right_after_a_collapse_pulls_the_nodes_apart(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let extra = pile_up_nodes(&project, &path, 2, cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.collapse_to_subnet(&[blur], cx);
            assert_eq!(
                NodeEditorPanel::selected_nodes(cx).len(),
                1,
                "the collapse leaves its subnet node selected"
            );
            assert!(
                rects_overlap(&drawn_rects(panel)),
                "the collapse left the subnet node overlapping"
            );

            panel.auto_layout_nodes(cx);
            assert!(!rects_overlap(&drawn_rects(panel)));
            assert_eq!(panel.graph.nodes().count(), extra.len() + 1);
        })
        .unwrap();
}

// ----- top-down flow (NGR-5) -----------------------------------------------

/// The View command writes the setting; the panel follows it, re-measures
/// the nodes narrower, and leaves every position where the document has it
/// — switching is not an alignment.
#[gpui::test]
fn switching_the_flow_direction_re_measures_without_moving_nodes(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    pile_up_nodes(&project, &path, 2, cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });

    let (before_positions, before_width) = window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.flow_direction, FlowDirection::Horizontal);
            (positions(panel), panel.render_cache.node_sizes[&blur].0)
        })
        .unwrap();

    // What `CommandId::ViewToggleNodeFlowDirection` does.
    cx.update(crate::panels::toggle_node_flow_direction);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.flow_direction, FlowDirection::Vertical);
            let node = panel.graph.node(blur).unwrap();
            assert!(
                painting::vertical_box_size(node, panel.viewport.zoom).0 < before_width,
                "the top-down box is narrower than the horizontal node"
            );
            assert_eq!(
                positions(panel),
                before_positions,
                "no auto-layout on switch"
            );
        })
        .unwrap();

    // A panel opened afterwards starts in the chosen flow.
    let reopened = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(1), window, cx)
    });
    reopened
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.flow_direction, FlowDirection::Vertical);
        })
        .unwrap();

    cx.update(crate::panels::toggle_node_flow_direction);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.flow_direction, FlowDirection::Horizontal);
            assert_eq!(
                panel.render_cache.node_sizes[&blur].0, before_width,
                "flipping back restores it"
            );
        })
        .unwrap();
}

/// The name beside a top-down box is part of the node: a press on it hits
/// the node, a press past the label does not, and ports stay on the box.
#[gpui::test]
fn the_vertical_label_is_part_of_the_nodes_hit_area(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);

    window
        .update(cx, |panel, _window, _cx| {
            let node = panel.graph.node(blur).unwrap().clone();
            let z = panel.viewport.zoom;
            let (sx, sy) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (box_w, box_h) = painting::vertical_box_size(&node, z);
            let (extent_w, _) = panel.render_cache.node_sizes[&blur];

            let on_label = (sx + box_w + 20.0 * z, sy + box_h / 2.0);
            assert_eq!(panel.node_at_local_pos(on_label.0, on_label.1), Some(blur));
            assert!(
                panel.port_at_local_pos(on_label.0, on_label.1).is_none(),
                "the label carries no port"
            );
            assert!(
                panel
                    .node_at_local_pos(sx + extent_w + 5.0, sy + 2.0)
                    .is_none()
            );
        })
        .unwrap();
}

/// The label column is measured from the real text: a short name leaves the
/// extent — and with it the hover popover's anchor — just right of the
/// name, a longer name widens it, and a rename re-measures.
#[gpui::test]
fn the_vertical_extent_tracks_the_measured_label(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);

    window
        .update(cx, |panel, _window, cx| {
            // Values off: the fixture's value lines are wider than the name.
            panel.show_param_values = false;
            panel.refresh_node_sizes();
            let z = panel.viewport.zoom;
            let node = panel.graph.node(blur).unwrap().clone();
            let (box_w, _) = painting::vertical_box_size(&node, z);
            let cap = painting::compute_node_size(&node, z, false, FlowDirection::Vertical).0;

            let short_w = panel.render_cache.node_sizes[&blur].0;
            assert!(short_w > box_w, "the label has some width");
            assert!(
                short_w < cap,
                "{short_w} is not narrower than the cap {cap}"
            );

            // Rename to something long: the extent widens (to the cap).
            let mut renamed = (*node).clone();
            renamed.metadata.label = Some("A very long user supplied node name indeed".into());
            panel.graph = panel.graph.clone().replace_node(Arc::new(renamed));
            panel.refresh_graph_caches(cx);
            assert_eq!(
                panel.render_cache.node_sizes[&blur].0, cap,
                "a long name is capped"
            );

            // And back to a short one.
            let mut renamed = (**panel.graph.node(blur).unwrap()).clone();
            renamed.metadata.label = Some("Out".into());
            panel.graph = panel.graph.clone().replace_node(Arc::new(renamed));
            panel.refresh_graph_caches(cx);
            assert!(panel.render_cache.node_sizes[&blur].0 < short_w);

            // The popover opens just right of that short extent.
            let (sx, _) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (w, _) = panel.render_cache.node_sizes[&blur];
            assert!(
                w - box_w < 60.0 * z,
                "the anchor ({}) hugs the label",
                sx + w
            );
        })
        .unwrap();
}

/// A marquee that only touches the label still takes the node.
#[gpui::test]
fn a_marquee_over_the_vertical_label_selects_the_node(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);

    window
        .update(cx, |panel, _window, cx| {
            let node = panel.graph.node(blur).unwrap().clone();
            let z = panel.viewport.zoom;
            let (sx, sy) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (box_w, _) = painting::vertical_box_size(&node, z);
            let origin = panel.canvas_origin.get();
            // A band wholly right of the box, inside the label column.
            let from = (sx + box_w + 30.0 * z, sy - 4.0);
            let to = (sx + box_w + 60.0 * z, sy + 10.0);
            panel.drag = DragMode::SelectBox {
                start: from,
                current: from,
                initial: HashSet::new(),
            };
            panel.canvas_mouse_moved(
                &pointer_move((to.0 + origin.0, to.1 + origin.1), Some(MouseButton::Left)),
                cx,
            );
            assert!(NodeEditorPanel::selected_nodes(cx).contains(&blur));
        })
        .unwrap();
}

/// Top-down nodes print no port names, so the dot under the idle pointer
/// is tracked for its name tag; horizontal nodes never track it.
#[gpui::test]
fn the_hovered_port_is_tracked_only_in_vertical_flow(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);

    window
        .update(cx, |panel, _window, cx| {
            let node = panel.graph.node(blur).unwrap().clone();
            let screen = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (x, y) = painting::port_screen_center(
                &node,
                screen,
                panel.viewport.zoom,
                panel.flow_direction,
                false,
                0,
            );
            panel.update_hovered_port(x, y, cx);
            let hovered = panel.hovered_port.clone().expect("the dot is hovered");
            assert_eq!((hovered.node_id, hovered.is_output), (blur, false));
            assert!(painting::port_name(&panel.graph, &hovered).is_some());

            panel.update_hovered_port(x + 500.0, y + 500.0, cx);
            assert!(panel.hovered_port.is_none(), "leaving the dot clears it");
        })
        .unwrap();
}

/// In top-down flow the alignment passes the vertical axis: a connected
/// chain stacks downwards, one layer per row, without overlapping.
#[gpui::test]
fn aligning_in_vertical_flow_stacks_the_layers_downwards(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    let extra = pile_up_nodes(&project, &path, 2, cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);

    window
        .update(cx, |panel, _window, cx| {
            panel.connect_ports(
                extra[0],
                OutputPortIndex(0),
                extra[1],
                InputPortIndex(0),
                cx,
            );
            panel.clear_selected_nodes(cx);
            panel.auto_layout_nodes(cx);
            let after = positions(panel);
            assert!(
                after[&extra[1]].1 > after[&extra[0]].1,
                "the downstream layer is below: {after:?}"
            );
            assert!(!rects_overlap(&drawn_rects(panel)));
        })
        .unwrap();
}

// ----- toolbar (NGR-9) ---------------------------------------------------

/// Every toolbar button is on screen and a click runs the panel's own
/// command handler — the same result as the key or the menu item, because
/// the click dispatches the same Action. The alignment is the one the
/// panel handles itself, so it is the one this window can observe.
#[gpui::test]
fn the_toolbar_shows_five_controls_and_a_click_aligns(cx: &mut TestAppContext) {
    let (window, project, path, _blur) = setup(cx);
    pile_up_nodes(&project, &path, 2, cx);
    let before = window
        .update(cx, |panel, _window, _cx| positions(panel))
        .unwrap();
    assert!(
        rects_overlap(
            &window
                .update(cx, |panel, _window, _cx| drawn_rects(panel))
                .unwrap()
        ),
        "the fixture starts with nodes on top of each other"
    );

    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    for id in [
        "node-editor-flow-direction",
        "node-editor-edge-style",
        "node-editor-auto-layout",
        "node-editor-param-values",
        "node-editor-fit",
    ] {
        assert!(visual.debug_bounds(id).is_some(), "{id} is not on screen");
    }

    let align = visual
        .debug_bounds("node-editor-auto-layout")
        .expect("align button")
        .center();
    visual.simulate_click(align, gpui::Modifiers::none());
    visual.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            assert_ne!(positions(panel), before, "the click aligned the network");
            assert!(!rects_overlap(&drawn_rects(panel)));
        })
        .unwrap();
}

/// Narrow panel: the row wraps onto a second line instead of clipping, so
/// every control stays on screen (UX rule 5). The test font is far wider
/// than the real one, so only the wrapping is asserted, not the widths.
#[gpui::test]
fn a_narrow_toolbar_wraps_instead_of_dropping_controls(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(60.0), px(400.0)));
    visual.run_until_parked();
    let ys: Vec<_> = [
        "node-editor-flow-direction",
        "node-editor-edge-style",
        "node-editor-auto-layout",
        "node-editor-param-values",
        "node-editor-fit",
    ]
    .into_iter()
    .map(|id| {
        visual
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} vanished at a narrow width"))
            .origin
            .y
    })
    .collect();
    assert!(
        ys.iter().any(|y| *y > ys[0]),
        "the buttons stayed on one row: {ys:?}"
    );
}

/// The toolbar is icon-only, so the glyph carries the current value and
/// the tooltip names it: every state of the two stateful buttons has its
/// own glyph and its own non-empty text, in the locale in force.
#[test]
fn the_stateful_toolbar_buttons_show_their_value_by_glyph_and_tooltip() {
    let flows: Vec<_> = [FlowDirection::Horizontal, FlowDirection::Vertical]
        .into_iter()
        .map(toolbar_flow_face)
        .collect();
    let edges: Vec<_> = [EdgeStyle::Bezier, EdgeStyle::Straight, EdgeStyle::Step]
        .into_iter()
        .map(toolbar_edge_face)
        .collect();
    for faces in [&flows, &edges] {
        for (i, (icon, tip)) in faces.iter().enumerate() {
            assert!(!tip.is_empty());
            for (other_icon, other_tip) in &faces[i + 1..] {
                assert_ne!(icon, other_icon, "one glyph for two states");
                assert_ne!(tip, other_tip);
            }
        }
    }
}

/// The toolbar reads the same fields the canvas paints from, so a change
/// made elsewhere (menu command, settings) shows on its buttons.
#[gpui::test]
fn the_toolbar_follows_the_settings(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });
    cx.update(crate::panels::toggle_node_flow_direction);
    cx.update(crate::panels::cycle_node_edge_style);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.flow_direction, FlowDirection::Vertical);
            assert_eq!(panel.edge_style, EdgeStyle::Straight);
        })
        .unwrap();
}

// ----- edge style persistence (NGR-3) ------------------------------------

/// The style used to live and die with the panel. It is a setting now, so
/// a panel built after the choice starts on it.
#[gpui::test]
fn the_chosen_edge_style_outlives_the_panel_that_chose_it(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);
    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx)
    });

    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(panel.edge_style, EdgeStyle::Bezier, "the default is Bezier");
            panel.set_edge_style(EdgeStyle::Step, cx);
        })
        .unwrap();

    // A second panel is what "close it and open it again" amounts to.
    let reopened = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(1), window, cx)
    });
    reopened
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.edge_style, EdgeStyle::Step);
        })
        .unwrap();
}

/// The Collapse / Extract items are offered on every node and only ever
/// disabled, so what the menu shows is what the core would accept.
#[test]
fn subnet_menu_items_track_what_the_core_accepts() {
    let interface = Node::new(NodeId::new(1), ravel_core::network::NET_IN_TYPE_KEY)
        .with_output(ravel_core::network::PORT_TIME, DataTypeId::SCALAR);
    let plain = Node::new(NodeId::new(2), "blur").with_input("a", &[DataTypeId::SCALAR]);
    let mut subnet = Node::new(NodeId::new(3), ravel_core::network::SUBNET_TYPE_KEY);
    ravel_core::network::seed_subnet_node(&mut subnet);
    let hollow = Node::new(NodeId::new(4), ravel_core::network::SUBNET_TYPE_KEY);
    let graph = Graph::new()
        .add_node(interface)
        .unwrap()
        .add_node(plain)
        .unwrap()
        .add_node(subnet)
        .unwrap()
        .add_node(hollow)
        .unwrap();

    // A boundary node alone gives the collapse nothing to move.
    let model = subnet_menu_model(&graph, &[NodeId::new(1)]);
    assert!(!model.collapse);
    assert_eq!(model.extract, None);

    // An ordinary node collapses; it is not a subnet, so it cannot be
    // extracted.
    let model = subnet_menu_model(&graph, &[NodeId::new(2)]);
    assert!(model.collapse);
    assert_eq!(model.extract, None);

    // A subnet node is both: it can be nested one level deeper, and it
    // can be opened up.
    let model = subnet_menu_model(&graph, &[NodeId::new(3)]);
    assert!(model.collapse);
    assert_eq!(model.extract, Some(NodeId::new(3)));

    // A `subnet` node without an inner graph has nothing to give back.
    assert_eq!(subnet_menu_model(&graph, &[NodeId::new(4)]).extract, None);

    // Extract names one node, so several targets give no answer.
    assert_eq!(
        subnet_menu_model(&graph, &[NodeId::new(2), NodeId::new(3)]).extract,
        None
    );
}

/// A layer network whose In node carries two custom scalar ports, each
/// wired to its own input of a sink node. Returns the In node and the
/// sink.
fn setup_custom_ports(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<NodeEditorPanel>,
    Entity<ProjectState>,
    NetworkPath,
    NodeId,
    NodeId,
) {
    let (window, project, path, _blur) = setup(cx);
    let in_id = NodeId::next();
    let sink_id = NodeId::next();
    project.update(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        // Both built-in outputs are declared up front: load-time
        // normalization appends a missing frame index, and an In node
        // that grew one behind the test's back would shift every index
        // the assertions name.
        let in_node = Node::new(in_id, ravel_core::network::NET_IN_TYPE_KEY)
            .with_output(
                ravel_core::network::PORT_BASE_GEOMETRY,
                DataTypeId::GEOMETRY,
            )
            .with_output(ravel_core::network::PORT_FRAME_INDEX, DataTypeId::SCALAR)
            .with_output("amount", DataTypeId::SCALAR)
            .with_param("amount", ParameterValue::Float(1.0))
            .with_output("gain", DataTypeId::SCALAR)
            .with_param("gain", ParameterValue::Float(1.0));
        let sink = Node::new(sink_id, "test")
            .with_input("a", &[DataTypeId::SCALAR])
            .with_input("b", &[DataTypeId::SCALAR]);
        let graph = graph
            .add_node(in_node)
            .unwrap()
            .add_node(sink)
            .unwrap()
            .add_edge(
                EdgeId::next(),
                in_id,
                OutputPortIndex(2),
                sink_id,
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::next(),
                in_id,
                OutputPortIndex(3),
                sink_id,
                InputPortIndex(1),
            )
            .unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| panel.refresh_from_document(cx))
        .unwrap();
    (window, project, path, in_id, sink_id)
}

/// The menu model a right-click on the In node's output port `name`
/// carries into the Delete item.
fn in_port_model(in_id: NodeId, name: &str) -> PortMenuModel {
    PortMenuModel {
        node_id: in_id,
        side: PortSide::Output,
        name: name.to_string(),
        enabled: true,
    }
}

/// The In node's custom ports, in declaration order.
fn custom_port_names(panel: &NodeEditorPanel, in_id: NodeId) -> Vec<String> {
    panel
        .graph
        .node(in_id)
        .expect("the In node")
        .outputs
        .iter()
        .map(|port| port.name.clone())
        .collect()
}

/// Deleting a custom port takes its edges with it and leaves every other
/// port's wiring intact — the remaining port moves down an index, and the
/// edge has to move with it.
#[gpui::test]
fn deleting_a_custom_port_drops_its_edges_and_keeps_the_rest(cx: &mut TestAppContext) {
    let (window, project, _path, in_id, sink_id) = setup_custom_ports(cx);

    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(panel.graph.edges().count(), 2);
            panel.delete_port_from_menu(&in_port_model(in_id, "amount"), cx);

            assert_eq!(panel.port_error, None, "the delete was accepted");
            assert_eq!(
                custom_port_names(panel, in_id),
                vec![
                    ravel_core::network::PORT_BASE_GEOMETRY.to_string(),
                    ravel_core::network::PORT_FRAME_INDEX.to_string(),
                    "gain".to_string()
                ]
            );
            assert!(
                !panel
                    .graph
                    .node(in_id)
                    .unwrap()
                    .parameters
                    .iter()
                    .any(|p| p.key == "amount"),
                "the port's parameter goes with it"
            );

            // One edge left: the surviving port's, re-pointed at its new
            // output index.
            let edges: Vec<_> = panel.graph.edges().collect();
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].source, in_id);
            assert_eq!(edges[0].source_port, OutputPortIndex(2));
            assert_eq!(edges[0].target, sink_id);
            assert_eq!(edges[0].target_port, InputPortIndex(1));
        })
        .unwrap();

    // Port, parameter and edge came back in one undo step.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                custom_port_names(panel, in_id),
                vec![
                    ravel_core::network::PORT_BASE_GEOMETRY.to_string(),
                    ravel_core::network::PORT_FRAME_INDEX.to_string(),
                    "amount".to_string(),
                    "gain".to_string()
                ]
            );
            assert_eq!(panel.graph.edges().count(), 2);
        })
        .unwrap();
}

/// A port edit that changes nothing does not reach the document: no undo
/// step, no dirty flag. Setting the group a port already has is the case
/// the Properties row produces twice per commit (Enter, then blur), and a
/// move that runs into a fixed neighbour is the other one.
#[gpui::test]
fn a_port_edit_that_changes_nothing_pushes_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel
                .set_custom_port_group(in_id, "amount", "Size", cx)
                .expect("assign the group");
        })
        .unwrap();
    let after_assign = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            // The same group again: `network::set_custom_port_group` hands
            // back the graph it was given.
            panel
                .set_custom_port_group(in_id, "amount", "Size", cx)
                .expect("the repeat is accepted");
            // And a move that cannot go anywhere: `amount` is already as
            // far forward as a custom port may sit.
            panel
                .move_custom_port(in_id, "amount", -1, cx)
                .expect("the blocked move is accepted");
        })
        .unwrap();

    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        after_assign,
        "neither no-op reached the document"
    );

    // One undo returns to no group at all — proof the repeat did not
    // stack a second step on top of the assignment.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.graph.node(in_id).unwrap().param_groups.is_empty(),
                "the assignment was the only step"
            );
        })
        .unwrap();
}

/// Renaming a custom port from the menu keeps the port where it is, and
/// with it every edge; one undo puts the old name back.
#[gpui::test]
fn renaming_a_custom_port_keeps_its_index_and_edges(cx: &mut TestAppContext) {
    let (window, project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, window, cx| {
            panel
                .begin_port_rename(in_id, "amount".into(), (10.0, 20.0), window, cx)
                .expect("the port exists, so the editor opens");
            panel.commit_port_rename("strength".into(), cx);

            assert_eq!(panel.port_error, None);
            assert!(panel.port_rename.is_none(), "a commit closes the editor");
            assert_eq!(
                custom_port_names(panel, in_id),
                vec![
                    ravel_core::network::PORT_BASE_GEOMETRY.to_string(),
                    ravel_core::network::PORT_FRAME_INDEX.to_string(),
                    "strength".to_string(),
                    "gain".to_string()
                ]
            );
            assert!(
                panel
                    .graph
                    .node(in_id)
                    .unwrap()
                    .parameters
                    .iter()
                    .any(|p| p.key == "strength"),
                "the parameter is carried along"
            );
            assert_eq!(panel.graph.edges().count(), 2);

            // The blur that follows Enter reports the same text; the
            // closed editor swallows it instead of renaming twice.
            panel.commit_port_rename("strength".into(), cx);
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                custom_port_names(panel, in_id).contains(&"amount".to_string()),
                "one undo is enough, so only one rename was committed"
            );
        })
        .unwrap();
}

/// A refused rename says why and keeps the editor open, so the name can be
/// corrected without reopening the menu. The blur that follows the refused
/// Enter must not repeat the same failure.
#[gpui::test]
fn a_refused_port_rename_keeps_the_editor_open_with_its_reason(cx: &mut TestAppContext) {
    let (window, _project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, window, cx| {
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");

            // A name the sibling port already holds.
            panel.commit_port_rename("amount".into(), cx);
            assert_eq!(
                panel.port_error.as_deref(),
                Some(ravel_i18n::translate("properties.ports.error.duplicate").as_str())
            );
            assert!(
                panel.port_rename.is_some(),
                "the editor stays open to be corrected"
            );
            assert!(custom_port_names(panel, in_id).contains(&"gain".to_string()));

            // The blur behind the refused Enter carries the same text.
            panel.commit_port_rename("amount".into(), cx);
            assert!(
                panel.port_rename.is_none(),
                "the repeat closes the editor rather than failing again"
            );
            assert!(panel.port_error.is_some(), "and the reason stays readable");
        })
        .unwrap();

    // A retry under another name goes through, and clears the notice.
    window
        .update(cx, |panel, window, cx| {
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            assert_eq!(panel.port_error, None, "a new edit clears the notice");
            panel.commit_port_rename("volume".into(), cx);
            assert_eq!(panel.port_error, None);
            assert!(custom_port_names(panel, in_id).contains(&"volume".to_string()));
        })
        .unwrap();
}

/// Escape abandons the rename, and a port that disappears under an open
/// editor closes it — a later blur then has nothing to commit to.
#[gpui::test]
fn a_port_rename_is_abandoned_by_escape_and_by_a_vanished_port(cx: &mut TestAppContext) {
    let (window, _project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, window, cx| {
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            panel.cancel_port_rename(cx);
            assert!(panel.port_rename.is_none());
            assert!(custom_port_names(panel, in_id).contains(&"gain".to_string()));

            // Now delete the port under an open editor.
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            panel.delete_port_from_menu(&in_port_model(in_id, "gain"), cx);
            assert!(panel.port_rename.is_none());

            // The Input's late blur finds no editor and renames nothing.
            panel.commit_port_rename("volume".into(), cx);
            assert!(
                !custom_port_names(panel, in_id).contains(&"volume".to_string()),
                "a late blur must not resurrect the port"
            );
        })
        .unwrap();
}

/// Every edge names its ports by index, and the panel must never be able
/// to write one that is out of range.
fn assert_edge_indices_in_range(panel: &NodeEditorPanel) {
    for edge in panel.graph.edges() {
        let source = panel.graph.node(edge.source).expect("edge source");
        assert!(
            (edge.source_port.0 as usize) < source.outputs.len(),
            "edge {:?} points past the source's output list",
            edge.id
        );
        let target = panel.graph.node(edge.target).expect("edge target");
        assert!(
            (edge.target_port.0 as usize) < target.inputs.len(),
            "edge {:?} points past the target's input list",
            edge.id
        );
    }
}

/// A wire drag holds its source port by index, and `Graph::add_edge`
/// checks neither the index nor the type — dropping through a stale
/// `PortHit` would write an edge to a slot nothing reads instead of
/// failing. So a port list that changes under a live drag cancels it,
/// whether the change came from this panel's own menu or arrived from the
/// document.
#[gpui::test]
fn a_live_wire_drag_is_cancelled_when_the_port_list_moves(cx: &mut TestAppContext) {
    let (window, project, _path, in_id, _sink) = setup_custom_ports(cx);

    // Dragging from the last custom output — the one an earlier removal
    // reindexes.
    let drag_from_gain = |panel: &mut NodeEditorPanel| {
        let index = panel
            .graph
            .node(in_id)
            .unwrap()
            .outputs
            .iter()
            .position(|p| p.name == "gain")
            .expect("the gain port") as u32;
        panel.drag = DragMode::Connect {
            from: PortHit {
                node_id: in_id,
                is_output: true,
                port_index: index,
                center: (0.0, 0.0),
            },
            to_point: (0.0, 0.0),
            snap: None,
        };
    };

    // 1. An edit made here. The port edit writes straight into
    //    `self.graph`, so the document observer finds nothing to re-sync
    //    and only the edit funnel can catch this.
    window
        .update(cx, |panel, _window, cx| {
            drag_from_gain(panel);
            panel.delete_port_from_menu(&in_port_model(in_id, "amount"), cx);
            assert!(
                matches!(panel.drag, DragMode::None),
                "the drag's port index no longer names the port it started on"
            );
            assert_edge_indices_in_range(panel);
        })
        .unwrap();

    // 2. An edit that arrives from the document (undo here, the Properties
    //    Ports section or another window in practice).
    window
        .update(cx, |panel, _window, _cx| drag_from_gain(panel))
        .unwrap();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                matches!(panel.drag, DragMode::None),
                "a document change reindexed the ports under the drag"
            );
            assert_edge_indices_in_range(panel);
        })
        .unwrap();
}

/// A move gesture in the state a canvas press leaves behind.
fn begin_node_move(panel: &mut NodeEditorPanel, node: NodeId) -> ((f32, f32), u64) {
    let placed = panel.graph.node(node).expect("the dragged node");
    let position = placed.metadata.position;
    let z = placed.metadata.z;
    panel.drag = DragMode::MoveNodes {
        origin_mouse: (0.0, 0.0),
        node_origins: vec![NodeMoveOrigin {
            id: node,
            position,
            z,
        }],
        moved: false,
    };
    (position, z)
}

fn pointer_move(at: (f32, f32), pressed: Option<MouseButton>) -> MouseMoveEvent {
    MouseMoveEvent {
        position: point(px(at.0), px(at.1)),
        pressed_button: pressed,
        modifiers: Modifiers::default(),
    }
}

/// Place the two fixture nodes apart so a press can name one of them, and
/// return a left press over `node`'s body.
fn press_on_node(panel: &NodeEditorPanel, node: NodeId) -> MouseDownEvent {
    let placed = panel.graph.node(node).expect("the pressed node");
    let (sx, sy) = panel
        .viewport
        .flow_to_screen(placed.metadata.position.0, placed.metadata.position.1);
    let (ox, oy) = panel.canvas_origin.get();
    MouseDownEvent {
        button: MouseButton::Left,
        position: point(px(ox + sx + 5.0), px(oy + sy + 5.0)),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }
}

/// Invariant 3 (one action, one undo step): clicking a node to select it
/// is not an edit. The press used to raise the clicked node in the panel's
/// own graph without committing anything, so the z change either vanished
/// on the next refresh or rode along inside the next unrelated
/// `commit_graph` — and undoing *that* step then restacked the graph
/// behind the user's back (`LOW-APP-02`).
///
/// **What this test drops**: the `moved && !was_moved` gate on the raise
/// in [`NodeEditorPanel::canvas_mouse_moved`], or putting the raise back
/// into [`NodeEditorPanel::canvas_left_mouse_down`]. Either way the press
/// below changes the stacking order with nothing to commit it, and the
/// second half of the test — the raise a real move *does* apply — is what
/// keeps the fix from being "never raise at all".
#[gpui::test]
fn a_node_click_raises_nothing_until_the_drag_moves(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let other = add_node_of(&window, &project, &path, "image.blur", cx);

    // Two nodes at the same spot cannot be told apart by a press.
    project.update(cx, |project, cx| {
        let mut graph = resolve_network(project.document(cx), &path)
            .expect("network")
            .clone();
        for (id, position) in [(blur, (0.0, 0.0)), (other, (400.0, 0.0))] {
            let node = graph.node(id).expect("fixture node");
            let mut updated = (**node).clone();
            updated.metadata.position = position;
            graph = graph.replace_node(Arc::new(updated));
        }
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx)
        })
        .unwrap();

    window
        .update(cx, |panel, window, cx| {
            let before = panel.graph.node(blur).unwrap().metadata.z;
            let press = press_on_node(panel, blur);
            panel.canvas_left_mouse_down(&press, window, cx);
            assert!(
                matches!(panel.drag, DragMode::MoveNodes { .. }),
                "the press arms a move on the node under it"
            );
            assert_eq!(
                panel.graph.node(blur).unwrap().metadata.z,
                before,
                "the press restacked the graph with nothing to commit the change"
            );

            // A gesture that actually moves does raise, and its mouse-up
            // commits the raise together with the positions.
            let at: (f32, f32) = (press.position.x.into(), press.position.y.into());
            panel.canvas_mouse_moved(
                &pointer_move((at.0 + 100.0, at.1 + 100.0), Some(MouseButton::Left)),
                cx,
            );
            assert!(
                panel.graph.node(blur).unwrap().metadata.z > before,
                "a move raises the nodes it drags"
            );
        })
        .unwrap();
}

/// Invariant 4: a drag ends when the button holding it is no longer down.
/// A mouse-up outside the canvas (an alt-tab, a system dialog, a trackpad
/// hiccup) left the gesture armed, and re-entering the canvas kept moving
/// the node with nothing held.
///
/// **What this test drops**: the `pressed_button` guard at the top of
/// [`NodeEditorPanel::canvas_mouse_moved`]. Without it the buttonless move
/// below drags the node further instead of abandoning the gesture. Dropping
/// the restore in [`NodeEditorPanel::cancel_drag`] instead fails the last
/// two assertions: the abandoned drag leaves the node drifted and raised,
/// which is what the next unrelated commit would bake in.
#[gpui::test]
fn a_node_move_ends_when_the_button_is_no_longer_down(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    // A second node, so the raise the gesture applies has something to
    // raise above.
    add_node_of(&window, &project, &path, "image.blur", cx);

    window
        .update(cx, |panel, _window, cx| {
            let (start, z) = begin_node_move(panel, blur);

            panel.canvas_mouse_moved(&pointer_move((100.0, 100.0), Some(MouseButton::Left)), cx);
            assert_ne!(
                panel.graph.node(blur).unwrap().metadata.position,
                start,
                "the node followed the pointer while the button was down"
            );

            // The release this window never received.
            panel.canvas_mouse_moved(&pointer_move((150.0, 150.0), None), cx);
            assert!(
                matches!(panel.drag, DragMode::None),
                "the gesture stayed armed with no button held"
            );
            let node = panel.graph.node(blur).unwrap();
            assert_eq!(
                node.metadata.position, start,
                "the abandoned drag left the node where it dropped it"
            );
            assert_eq!(
                node.metadata.z, z,
                "the abandoned drag left its raise standing"
            );
        })
        .unwrap();
}

/// The other half of invariant 4: Escape abandons the drag. The node
/// editor had no cancel at all — the key reached nothing.
///
/// **What this test drops**: the `on_key_down` handler on the panel root.
/// Without it Escape leaves the gesture armed and the node drifted.
///
/// (macOS does not deliver a bare Escape to GPUI at all — `MED-APP-43`,
/// a platform-fork bug — so this path is only reachable there once that
/// is fixed. The wiring itself is what this test pins.)
#[gpui::test]
fn escape_abandons_a_node_move(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    add_node_of(&window, &project, &path, "image.blur", cx);

    let start = window
        .update(cx, |panel, window, cx| {
            let (start, _z) = begin_node_move(panel, blur);
            panel.canvas_mouse_moved(&pointer_move((100.0, 100.0), Some(MouseButton::Left)), cx);
            panel.focus_handle.focus(window, cx);
            start
        })
        .unwrap();

    let mut visual = VisualTestContext::from_window(*window, cx);
    visual.update(|window, _cx| window.refresh());
    visual.run_until_parked();
    visual.simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::default(),
            key: "escape".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                matches!(panel.drag, DragMode::None),
                "Escape left the gesture armed"
            );
            assert_eq!(
                panel.graph.node(blur).unwrap().metadata.position,
                start,
                "Escape left the node where the drag had dragged it"
            );
        })
        .unwrap();
}

/// A pan or a box selection holds no port index, so an unrelated port edit
/// leaves it alone — cancelling every gesture would make the Properties
/// panel interrupt work in the node editor for no reason.
#[gpui::test]
fn a_port_edit_leaves_gestures_without_port_indices_alone(cx: &mut TestAppContext) {
    let (window, _project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = DragMode::SelectBox {
                start: (0.0, 0.0),
                current: (10.0, 10.0),
                initial: HashSet::new(),
            };
            panel.delete_port_from_menu(&in_port_model(in_id, "amount"), cx);
            assert!(matches!(panel.drag, DragMode::SelectBox { .. }));
        })
        .unwrap();
}

/// The Delete item carries the name the menu was built with, and the click
/// that runs it blurs an open rename editor first — so the name can be
/// stale by the time it executes. Deleting whatever now sits at that slot
/// would be a destructive guess, so a name that is gone is a no-op, and a
/// no-op is not something to report.
#[gpui::test]
fn deleting_a_port_that_was_renamed_first_does_nothing_quietly(cx: &mut TestAppContext) {
    let (window, _project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, window, cx| {
            // The menu is built while the port is still called "gain".
            let menu_model = in_port_model(in_id, "gain");

            // Clicking the item blurs the editor, which renames it.
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            panel.commit_port_rename("volume".into(), cx);
            assert!(custom_port_names(panel, in_id).contains(&"volume".to_string()));

            let before = custom_port_names(panel, in_id);
            panel.delete_port_from_menu(&menu_model, cx);
            assert_eq!(
                custom_port_names(panel, in_id),
                before,
                "the renamed port is not the one the user pointed at by name"
            );
            assert_eq!(panel.port_error, None, "and nothing went wrong to report");
        })
        .unwrap();
}

/// Closing the rename editor moves focus back to the canvas — but only
/// when the Input being dropped is what holds it. An editor torn down
/// after the user has already clicked into another panel must not pull the
/// focus back out of it (`.agents/rules/gpui.md`, focus ownership).
///
/// Only the negative half is covered here: focusing an `InputState` needs
/// a real platform window, which the test harness does not provide.
#[gpui::test]
fn closing_a_rename_editor_that_has_no_focus_does_not_take_any(cx: &mut TestAppContext) {
    let (window, _project, _path, in_id, _sink) = setup_custom_ports(cx);

    let before = window
        .update(cx, |panel, window, cx| {
            let before = window.focused(cx);
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            // Nothing focused the editor: opening one never grabs focus by
            // itself, the click that opens it does.
            panel.cancel_port_rename(cx);
            before
        })
        .unwrap();
    cx.update(|_cx| {});
    assert_eq!(
        window
            .update(cx, |_, window, cx| window.focused(cx))
            .unwrap(),
        before,
        "the teardown left the focus where it was"
    );
}

/// The refusal notice describes a graph state. A document change replaces
/// that state, so the message goes with it instead of hanging over an
/// editor it no longer applies to.
#[gpui::test]
fn a_document_change_clears_the_port_refusal_notice(cx: &mut TestAppContext) {
    let (window, project, _path, in_id, _sink) = setup_custom_ports(cx);

    window
        .update(cx, |panel, window, cx| {
            panel
                .begin_port_rename(in_id, "gain".into(), (10.0, 20.0), window, cx)
                .expect("the port exists");
            panel.commit_port_rename("amount".into(), cx);
            assert!(panel.port_error.is_some(), "a duplicate name is refused");
        })
        .unwrap();

    // An edit arrives from the document — here the undo of the commit that
    // built the ports, in practice any edit from another panel or window.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.port_error, None);
            assert!(
                panel.port_rename.is_none(),
                "and the editor it belonged to closed with it"
            );
        })
        .unwrap();
}

#[gpui::test]
fn duplicate_does_not_replace_the_copy_clipboard(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    let other = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes(HashSet::from([blur]), cx);
            panel.copy_selected(cx);

            let graph = panel
                .graph
                .clone()
                .add_node(Node::new(other, "math.scalar"))
                .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.set_selected_nodes(HashSet::from([other]), cx);
            panel.duplicate_selected(cx);

            let clipboard = panel.clipboard.as_ref().expect("copy remains available");
            assert_eq!(clipboard.nodes.len(), 1);
            assert_eq!(clipboard.nodes[0].id, blur);

            panel.paste((20.0, 20.0), cx);
            assert_eq!(
                panel
                    .graph
                    .nodes()
                    .filter(|node| node.type_key == "image.blur")
                    .count(),
                2,
                "Paste still duplicates the node copied before Duplicate"
            );
            assert_eq!(
                panel
                    .graph
                    .nodes()
                    .filter(|node| node.type_key == "math.scalar")
                    .count(),
                2,
                "Duplicate created the independently selected node"
            );
        })
        .unwrap();
}

/// Every node id in a graph hierarchy, the subnet graphs included.
fn hierarchy_ids(graph: &Graph, out: &mut HashSet<NodeId>) {
    for node in graph.nodes() {
        out.insert(node.id);
        if let Some(inner) = node.subnet.as_deref() {
            hierarchy_ids(inner, out);
        }
    }
}

/// Pasting a subnet has to renumber the graph it owns, at every depth.
/// `NodeId`s are global and the evaluator keys its processor registry by
/// the bare id, so a copy whose inner nodes kept their ids would make the
/// original and the copy fight over one entry.
#[gpui::test]
fn pasting_a_subnet_renumbers_its_whole_inner_hierarchy(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    let deep = Node::new(NodeId::next(), "math.scalar");
    let deep_id = deep.id;
    let inner_inner = Graph::new().add_node(deep).unwrap();
    let mid = Node::new(NodeId::next(), "graph.subnet").with_subnet(inner_inner);
    let mid_id = mid.id;
    let inner = Graph::new().add_node(mid).unwrap();
    let outer_id = NodeId::next();

    let (original, pasted) = window
        .update(cx, |panel, _window, cx| {
            let graph = panel
                .graph
                .clone()
                .add_node(Node::new(outer_id, "graph.subnet").with_subnet(inner))
                .unwrap();
            panel.commit_graph(graph, None, cx);

            panel.set_selected_nodes(HashSet::from([outer_id]), cx);
            panel.copy_selected(cx);
            panel.paste((20.0, 20.0), cx);

            let subnets: Vec<NodeId> = panel
                .graph
                .nodes()
                .filter(|node| node.type_key == "graph.subnet")
                .map(|node| node.id)
                .collect();
            assert_eq!(subnets.len(), 2, "the paste added a second subnet node");
            let copy_id = *subnets
                .iter()
                .find(|id| **id != outer_id)
                .expect("the copy is the subnet that is not the original");

            let ids = |root: NodeId| {
                let mut set = HashSet::new();
                let node = panel.graph.node(root).expect("subnet node");
                set.insert(node.id);
                hierarchy_ids(node.subnet.as_deref().expect("inner graph"), &mut set);
                set
            };
            (ids(outer_id), ids(copy_id))
        })
        .unwrap();

    assert_eq!(original.len(), 3, "outer + mid + deep");
    assert_eq!(pasted.len(), 3);
    assert!(
        original.is_disjoint(&pasted),
        "the copy shares no node id with the original at any depth \
         (original {original:?}, copy {pasted:?})"
    );
    assert!(!pasted.contains(&mid_id) && !pasted.contains(&deep_id));
}

/// A pasted subnet's inner edges point at the pasted inner nodes.
#[gpui::test]
fn pasting_a_subnet_repoints_its_inner_edges(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    let source = Node::new(NodeId::next(), "math.scalar").with_output("out", DataTypeId::SCALAR);
    let source_id = source.id;
    let sink = Node::new(NodeId::next(), "math.scalar").with_input("in", &[DataTypeId::SCALAR]);
    let sink_id = sink.id;
    let inner = Graph::new()
        .add_node(source)
        .unwrap()
        .add_node(sink)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            sink_id,
            InputPortIndex(0),
        )
        .unwrap();
    let outer_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let graph = panel
                .graph
                .clone()
                .add_node(Node::new(outer_id, "graph.subnet").with_subnet(inner))
                .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.set_selected_nodes(HashSet::from([outer_id]), cx);
            panel.copy_selected(cx);
            panel.paste((20.0, 20.0), cx);

            let copy = panel
                .graph
                .nodes()
                .find(|node| node.type_key == "graph.subnet" && node.id != outer_id)
                .expect("the pasted subnet");
            let copied_inner = copy.subnet.as_deref().expect("inner graph");
            let edge = copied_inner
                .edges()
                .next()
                .expect("the inner edge survived");
            assert!(
                copied_inner.node(edge.source).is_some()
                    && copied_inner.node(edge.target).is_some(),
                "the inner edge stays inside the copy"
            );
            assert_ne!(edge.source, source_id);
            assert_ne!(edge.target, sink_id);
        })
        .unwrap();
}

/// A parameter inside a pasted subnet that is driven by another node
/// inside the same subnet has to follow the copy.
///
/// `ChannelSource::NodeOutput` is a second way a graph names a node, one
/// the edge list does not carry, and it is remapped by the same pass that
/// renumbers the nodes. Left pointing at the original, the copy would be
/// animated by a node in a different subnet — a dependency the user cannot
/// see anywhere in the network they are looking at.
#[gpui::test]
fn pasting_a_subnet_repoints_its_inner_node_output_bindings(cx: &mut TestAppContext) {
    let (window, _project, _path, _blur) = setup(cx);

    let driver = Node::new(NodeId::next(), "math.scalar").with_output("out", DataTypeId::SCALAR);
    let driver_id = driver.id;
    let driven = Node::new(NodeId::next(), "math.scalar").with_param(
        "value",
        ParameterValue::Channel(ravel_core::animation::channel::AnimationChannel::new(
            ravel_core::animation::channel::ChannelSource::NodeOutput(
                driver_id,
                OutputPortIndex(0),
            ),
        )),
    );
    let inner = Graph::new()
        .add_node(driver)
        .unwrap()
        .add_node(driven)
        .unwrap();
    let outer_id = NodeId::next();

    window
        .update(cx, |panel, _window, cx| {
            let graph = panel
                .graph
                .clone()
                .add_node(Node::new(outer_id, "graph.subnet").with_subnet(inner))
                .unwrap();
            panel.commit_graph(graph, None, cx);
            panel.set_selected_nodes(HashSet::from([outer_id]), cx);
            panel.copy_selected(cx);
            panel.paste((20.0, 20.0), cx);

            let copy = panel
                .graph
                .nodes()
                .find(|node| node.type_key == "graph.subnet" && node.id != outer_id)
                .expect("the pasted subnet");
            let copied_inner = copy.subnet.as_deref().expect("inner graph");
            // Found by shape, not by id: an id-keyed lookup would fail on
            // the renumbering this test is not about and never reach the
            // binding assertion below.
            let bound = copied_inner
                .nodes()
                .find(|node| !node.parameters.is_empty())
                .expect("the driven node came across");
            let source_kind = match &bound.parameters[0].value {
                ParameterValue::Channel(channel) => channel.source.clone(),
                other => panic!("unexpected parameter: {other:?}"),
            };
            let ravel_core::animation::channel::ChannelSource::NodeOutput(source, port) =
                source_kind
            else {
                panic!("the binding collapsed instead of being remapped");
            };
            assert_eq!(port, OutputPortIndex(0));
            assert_ne!(source, driver_id, "the copy does not name the original");
            assert!(
                copied_inner.node(source).is_some(),
                "it names the driver inside the copy"
            );
        })
        .unwrap();
}

/// The `CanvasSelection` global reflects every selection mutation that
/// the node editor performs (click, clear, delete, duplicate, network
/// switch). External consumers will read this global for bbox/tool
/// overlay.
#[gpui::test]
fn canvas_selection_global_tracks_node_editor_selection(cx: &mut TestAppContext) {
    let (window, _project, path, blur) = setup(cx);

    let read_sel = |cx: &mut TestAppContext| cx.read(crate::panels::canvas_selection);

    // Initially empty after open_network.
    let sel = read_sel(cx);
    assert!(sel.nodes.is_empty());
    assert_eq!(sel.path.as_ref(), Some(&path));

    // Programmatic selection propagates to the global.
    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes([blur].into_iter().collect(), cx);
        })
        .unwrap();
    let sel = read_sel(cx);
    assert_eq!(sel.nodes.len(), 1);
    assert!(sel.nodes.contains(&blur));

    // Delete clears the global.
    window
        .update(cx, |panel, _window, cx| {
            panel.delete_selected(cx);
        })
        .unwrap();
    let sel = read_sel(cx);
    assert!(sel.nodes.is_empty());
}

/// The node ids the Properties target carries are ordered by id, not by
/// whatever order the selection's `HashSet` happens to iterate in.
///
/// Consumers follow `ids.first()`: Properties resolves the keyframe target
/// from it, and the request assembly declares the scoped evaluation target
/// an inspection panel reads from it. An unsorted publication makes that
/// "first" node vary between runs of the same selection — and differ from
/// the Viewer's publication of the *same* nodes, which has always sorted.
#[gpui::test]
fn the_published_properties_selection_is_ordered_by_node_id(cx: &mut TestAppContext) {
    let (window, _project, path, _blur) = setup(cx);
    // Ids that are not in ascending order to begin with, so "sorted" and
    // "as they were written down" cannot be the same answer.
    let ids: Vec<NodeId> = [907, 431, 998, 102, 555, 880, 213, 660]
        .into_iter()
        .map(NodeId::new)
        .collect();
    let selection: HashSet<NodeId> = ids.iter().copied().collect();
    let mut expected = ids.clone();
    expected.sort_by_key(|id| id.raw());
    // Vacuity guard: publishing the set unsorted would hand over its hash
    // order, so a run where that order is already ascending proves nothing
    // and has to say so rather than pass.
    let hash_order: Vec<NodeId> = selection.iter().copied().collect();
    assert_ne!(
        hash_order, expected,
        "this run's hash order is already sorted, so it cannot tell a \
         sorted publication from an unsorted one",
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes(selection.clone(), cx);
            panel.notify_properties_selection(cx);

            let crate::panels::PropertiesTarget::Nodes {
                network,
                ids: published,
            } = crate::panels::properties_target(cx)
            else {
                panic!("the node selection was not published as a node target");
            };
            assert_eq!(network, path);
            assert_eq!(published, expected);
            assert!(
                published.windows(2).all(|w| w[0].raw() < w[1].raw()),
                "the published ids are not strictly ascending: {published:?}",
            );
        })
        .unwrap();
}

/// `selection_matches` is what lets `refresh_from_document` skip
/// republishing an identical `CanvasSelection` on every graph change
/// (HIGH-07). It has to require the network context *and* the node set to
/// agree: either alone would let a selection from another network read as
/// a match and suppress a publish that was needed.
#[gpui::test]
fn selection_matches_requires_both_context_and_node_set(cx: &mut TestAppContext) {
    let (window, _project, path, blur) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            // `open_network` in `setup` leaves the published selection
            // empty in this context.
            assert!(panel.selection_matches(&HashSet::new(), cx));
            assert!(!panel.selection_matches(&[blur].into_iter().collect(), cx));

            panel.set_selected_nodes([blur].into_iter().collect(), cx);
            assert!(panel.selection_matches(&[blur].into_iter().collect(), cx));
            // Same context, different node set.
            assert!(!panel.selection_matches(&HashSet::new(), cx));

            // Same node ids published under a different network's path
            // must not read as a match against this panel's open network.
            crate::panels::set_canvas_selection(
                Some(NetworkPath::layer(path.comp, LayerId::next())),
                [blur].into_iter().collect(),
                cx,
            );
            assert!(!panel.selection_matches(&[blur].into_iter().collect(), cx));
        })
        .unwrap();
}

/// The other side of the HIGH-07 guard: it may only suppress a *no-op*
/// republish. When a document change actually prunes the selected node out
/// of the graph, the panel still has to publish the shrunken selection —
/// the Viewer and Outliner read that global to drop gesture targets and
/// highlighting for a node that no longer exists.
#[gpui::test]
fn pruning_the_selected_node_still_republishes_the_selection(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes([blur].into_iter().collect(), cx);
        })
        .unwrap();

    // Counts publications, not value changes: `set_global` wakes observers
    // on every call, which is the cost the guard removes.
    struct SelectionProbe {
        publishes: usize,
        _sub: Subscription,
    }
    let probe = cx.new(|cx| SelectionProbe {
        publishes: 0,
        _sub: cx.observe_global::<crate::panels::SelectionState>(
            |this: &mut SelectionProbe, _cx| this.publishes += 1,
        ),
    });
    cx.run_until_parked();
    let before = probe.read_with(cx, |probe, _cx| probe.publishes);

    // Replace the layer's network with an empty graph: the same network
    // stays open, but the selected node is gone from it.
    project.update(cx, |project, cx| {
        let document =
            ravel_ui::document::replace_network(project.document(cx), &path, Graph::new()).unwrap();
        project.apply_document(document, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();

    assert!(
        probe.read_with(cx, |probe, _cx| probe.publishes) > before,
        "pruning the selected node out of the graph must republish"
    );
    let sel = cx.read(crate::panels::canvas_selection);
    assert!(
        sel.nodes.is_empty(),
        "the pruned node must not remain in the published selection"
    );
}

/// A rubber band publishes only when the set it encloses actually
/// changes. Every mouse move recomputes that set, and republishing an
/// unchanged one wakes the Viewer and Outliner through `CanvasSelection`
/// and makes the Properties panel re-resolve every section through
/// `SelectedPropertiesTarget` — the visible thrash while dragging a band.
#[gpui::test]
fn a_band_move_over_the_same_nodes_publishes_nothing(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    struct Probe {
        publishes: usize,
        _sub: Subscription,
    }
    let selection = cx.new(|cx| Probe {
        publishes: 0,
        _sub: cx.observe_global::<crate::panels::SelectionState>(|this: &mut Probe, _cx| {
            this.publishes += 1
        }),
    });
    let properties = cx.new(|cx| {
        let mut last = crate::panels::selection_revisions(cx).target;
        Probe {
            publishes: 0,
            _sub: cx.observe_global::<crate::panels::SelectionState>(
                move |this: &mut Probe, cx| {
                    let rev = crate::panels::selection_revisions(cx).target;
                    if rev != last {
                        last = rev;
                        this.publishes += 1;
                    }
                },
            ),
        }
    });
    cx.run_until_parked();
    let counts = |cx: &mut TestAppContext| {
        (
            selection.read_with(cx, |probe, _cx| probe.publishes),
            properties.read_with(cx, |probe, _cx| probe.publishes),
        )
    };
    let before = counts(cx);

    // The band first encloses the node: both globals move.
    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.publish_band_selection([blur].into_iter().collect(), cx));
        })
        .unwrap();
    cx.run_until_parked();
    let after_first = counts(cx);
    assert!(
        after_first.0 > before.0 && after_first.1 > before.1,
        "the first enclosing move publishes both globals"
    );

    // Every later move that still encloses exactly the same node is
    // silent — including the Properties target, which is what thrashed.
    window
        .update(cx, |panel, _window, cx| {
            for _ in 0..5 {
                assert!(!panel.publish_band_selection([blur].into_iter().collect(), cx));
            }
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        counts(cx),
        after_first,
        "a band that encloses the same nodes must publish nothing"
    );

    // Shrinking the band back to nothing is a real change again.
    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.publish_band_selection(HashSet::new(), cx));
        })
        .unwrap();
    cx.run_until_parked();
    let after_empty = counts(cx);
    assert!(after_empty.0 > after_first.0 && after_empty.1 > after_first.1);
}

/// The guard that matters to every caller, seen on its own: the band test
/// above stops at `publish_band_selection`, so it would still pass with
/// the drop inside `set_selected_nodes` removed. `CanvasSelection` is a
/// durable global — writing the set it already holds wakes the Viewer and
/// the Outliner for nothing — so the drop lives where all callers pass.
#[gpui::test]
fn republishing_the_same_selection_writes_nothing(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    struct Probe {
        publishes: usize,
        _sub: Subscription,
    }
    let probe = cx.new(|cx| Probe {
        publishes: 0,
        _sub: cx.observe_global::<crate::panels::SelectionState>(|this: &mut Probe, _cx| {
            this.publishes += 1
        }),
    });
    cx.run_until_parked();
    let publishes = |cx: &mut TestAppContext| probe.read_with(cx, |probe, _cx| probe.publishes);

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes([blur].into_iter().collect(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    let after_first = publishes(cx);
    assert!(after_first > 0, "the first selection is published");

    window
        .update(cx, |panel, _window, cx| {
            panel.set_selected_nodes([blur].into_iter().collect(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        publishes(cx),
        after_first,
        "the same set published twice must write the global once"
    );
}

/// The hover popover opens only once the dwell timer actually fires, and
/// stays closed when a gesture is active at fire time (DISC-2). The
/// state-machine transitions are unit-tested in
/// `node_editor::hover_popover`; this drives the panel's real timer path.
#[gpui::test]
fn hover_popover_opens_after_the_dwell_and_not_during_a_gesture(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    // Arm the dwell on the blur node: before it elapses nothing opens.
    window
        .update(cx, |panel, _window, cx| {
            let (_repaint, arm) = panel.hover_popover.pointer_moved(Some(blur));
            assert!(arm, "hovering a node arms the dwell");
            panel.arm_hover_dwell(cx);
            assert_eq!(
                panel.hover_popover.open_target(),
                None,
                "no popover before the dwell"
            );
        })
        .unwrap();
    cx.executor().advance_clock(HOVER_DWELL * 2);
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.hover_popover.open_target(),
                Some(blur),
                "the popover opens once the dwell fires"
            );
        })
        .unwrap();

    // Re-arm, then start a gesture: the timer firing mid-gesture is
    // suppressed.
    window
        .update(cx, |panel, _window, cx| {
            panel.hover_popover.cancel();
            panel.hover_popover.pointer_moved(Some(blur));
            panel.arm_hover_dwell(cx);
            panel.drag = DragMode::Pan {
                start_mouse: (0.0, 0.0),
                start_viewport: (0.0, 0.0),
            };
        })
        .unwrap();
    cx.executor().advance_clock(HOVER_DWELL * 2);
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.hover_popover.open_target(),
                None,
                "a gesture at fire time keeps the popover closed"
            );
        })
        .unwrap();
}

/// The anchor is already on the hovered node while the dwell runs: the
/// popover positions itself from the wrapper's previous layout, so an
/// anchor that moved only on the opening frame opened the popover at the
/// canvas origin whenever nothing else repainted (playback stopped).
#[gpui::test]
fn the_popover_anchor_sits_on_the_hovered_node_before_it_opens(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.hover_popover.pointer_moved(Some(blur));
            cx.notify();
        })
        .unwrap();
    let mut visual = VisualTestContext::from_window(*window, cx);
    visual.update(|window, _cx| window.refresh());
    visual.run_until_parked();
    let open = window
        .update(cx, |panel, _window, _cx| panel.hover_popover.open_target())
        .unwrap();
    assert_eq!(open, None, "still inside the dwell");
    let bounds = visual
        .debug_bounds("node-hover-popover-anchor")
        .expect("the anchor wrapper renders while closed");
    let (expected_x, expected_y) = window
        .update(cx, |panel, _window, _cx| {
            let node = panel.graph.node(blur).expect("blur node");
            let (sx, sy) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (w, _) = painting::node_size_or_default(
                &panel.render_cache.node_sizes,
                node,
                panel.viewport.zoom,
                panel.flow_direction,
            );
            let (ox, oy) = panel.canvas_origin.get();
            (ox + sx + w + POPOVER_GAP, oy + sy)
        })
        .unwrap();
    let origin_x: f32 = bounds.origin.x.into();
    let origin_y: f32 = bounds.origin.y.into();
    assert!(
        (origin_x - expected_x).abs() < 1.0,
        "x {origin_x} vs {expected_x}"
    );
    assert!(
        (origin_y - expected_y).abs() < 1.0,
        "y {origin_y} vs {expected_y}"
    );
}

/// The popover anchor wrapper is laid out just right of the hovered
/// node's top-right corner in window coordinates: gpui-component's Popover
/// resolves its position from the wrapper's prepaint bounds, so the
/// wrapper itself must land on the node — positioning only the trigger
/// child would leave the popover opening at the canvas origin.
#[gpui::test]
fn the_popover_anchor_tracks_the_hovered_nodes_position(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);

    // Open the popover through the real dwell path.
    window
        .update(cx, |panel, _window, cx| {
            panel.hover_popover.pointer_moved(Some(blur));
            panel.arm_hover_dwell(cx);
        })
        .unwrap();
    cx.executor().advance_clock(HOVER_DWELL * 2);
    cx.run_until_parked();

    let mut visual = VisualTestContext::from_window(*window, cx);
    visual.update(|window, _cx| window.refresh());
    visual.run_until_parked();
    let bounds = visual
        .debug_bounds("node-hover-popover-anchor")
        .expect("the anchor wrapper renders while the popover is open");

    let (expected_x, expected_y) = window
        .update(cx, |panel, _window, _cx| {
            let node = panel.graph.node(blur).expect("blur node");
            let (sx, sy) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let (w, _) = painting::node_size_or_default(
                &panel.render_cache.node_sizes,
                node,
                panel.viewport.zoom,
                panel.flow_direction,
            );
            let (ox, oy) = panel.canvas_origin.get();
            (ox + sx + w + POPOVER_GAP, oy + sy)
        })
        .unwrap();

    let origin_x: f32 = bounds.origin.x.into();
    let origin_y: f32 = bounds.origin.y.into();
    assert!(
        (origin_x - expected_x).abs() < 1.0,
        "anchor x {origin_x} must sit just right of the node {expected_x}"
    );
    assert!(
        (origin_y - expected_y).abs() < 1.0,
        "anchor y {origin_y} must match the node's bottom edge {expected_y}"
    );
}

/// Closing the network cancels the hover popover; reopening the same
/// network must not resurrect it without a fresh dwell — the reopened
/// network carries the same node ids.
#[gpui::test]
fn closing_and_reopening_the_network_cancels_the_hover_popover(cx: &mut TestAppContext) {
    let (window, _project, path, blur) = setup(cx);
    window
        .update(cx, |panel, _window, _cx| {
            panel.hover_popover.pointer_moved(Some(blur));
            let generation = panel.hover_popover.generation();
            assert!(panel.hover_popover.dwell_elapsed(generation));
            assert_eq!(panel.hover_popover.open_target(), Some(blur));
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| panel.close_network(cx))
        .unwrap();
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx)
        })
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.hover_popover.open_target(),
                None,
                "reopening must not resurrect the popover without a dwell"
            );
        })
        .unwrap();
}

/// Deleting the hovered node closes the popover instead of anchoring it
/// to a stale id (the `refresh_from_document` prune).
#[gpui::test]
fn deleting_the_hovered_node_closes_the_popover(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    window
        .update(cx, |panel, _window, _cx| {
            panel.hover_popover.pointer_moved(Some(blur));
            let generation = panel.hover_popover.generation();
            assert!(panel.hover_popover.dwell_elapsed(generation));
            assert_eq!(panel.hover_popover.open_target(), Some(blur));
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let document =
            ravel_ui::document::replace_network(project.document(cx), &path, Graph::new()).unwrap();
        project.apply_document(document, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.hover_popover.open_target(),
                None,
                "the popover must not anchor to a deleted node"
            );
        })
        .unwrap();
}

/// `NodeEditorPanel` reads the `ProjectState` registry rather than
/// building its own builtins-only copy, so a template registered on the
/// project appears in the Add Node menu.
#[gpui::test]
fn add_node_menu_uses_project_registry_templates(cx: &mut TestAppContext) {
    use ravel_core::registry::NodeTemplate;

    let _project = cx.update(|cx| {
        crate::project_state::disable_background_eval_for_tests();
        let mut custom = NodeRegistry::new();
        register_builtins(&mut custom);
        custom.register(NodeTemplate::new(
            "test.project_only",
            "Project Only",
            NodeCategory::Utility,
        ));
        let project = cx.new(crate::project_state::ProjectState::new);
        project.update(cx, |state, cx| {
            state.set_registry(std::sync::Arc::new(custom), cx)
        });
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
        project
    });

    let window = cx.add_window(|window, cx| {
        NodeEditorPanel::new(ravel_ui::layout::PanelInstanceId(901), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            let found = panel
                .add_node_menu
                .iter()
                .flat_map(|group| group.items.iter())
                .any(|entry| entry.type_key == "test.project_only");
            assert!(
                found,
                "Add Node menu must reflect ProjectState's shared registry"
            );
        })
        .unwrap();
}

/// `LOW-UI-02`: while the node editor is hidden behind another tab,
/// `NodeEvalTimings` updates are deferred rather than collecting readouts and
/// repainting; returning to the front catches up once.
#[gpui::test]
fn hidden_node_editor_skips_timings_updates_until_visible(cx: &mut TestAppContext) {
    let (window, _project, _path, blur) = setup(cx);
    let instance = window.read_with(cx, |panel, _| panel.instance).unwrap();

    // Hide the node editor instance via VisiblePanels.
    cx.update(|cx| cx.set_global(crate::panels::VisiblePanels(HashSet::new())));

    cx.update(|cx| {
        let mut timings = crate::project_state::NodeEvalTimings::default();
        Arc::make_mut(&mut timings.0).insert(blur, std::time::Duration::from_millis(14));
        cx.set_global(timings);
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.displayed_timings.is_empty(),
                "hidden node editor must not collect timings on global update"
            );
            assert!(panel.timings_dirty_while_hidden);
        })
        .unwrap();

    // Bring the node editor back into view: the deferred timings apply once.
    cx.update(|cx| cx.set_global(crate::panels::VisiblePanels(HashSet::from([instance]))));

    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.render_cache.displayed_timings.contains_key(&blur),
                "becoming visible must apply the deferred timings"
            );
            assert!(!panel.timings_dirty_while_hidden);
        })
        .unwrap();
}

/// When hidden behind another tab, an unrelated document edit (such as renaming
/// the composition, which leaves the open network unchanged) combined with a
/// new timing update must still apply the pending timings upon returning to
/// view even though `refresh_from_document` skips rebuilding graph caches.
#[gpui::test]
fn hidden_node_editor_applies_pending_timings_after_unrelated_doc_edit(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    let instance = window.read_with(cx, |panel, _| panel.instance).unwrap();

    // Match real app state where the open network is the selected layer in the
    // active composition so `follow_layer_selection` keeps it open on return.
    cx.update(|cx| {
        crate::panels::set_active_composition_for_tests(Some(path.comp), cx);
        crate::panels::set_layer_selection(vec![path.layer], cx);
    });

    cx.update(|cx| cx.set_global(crate::panels::VisiblePanels(HashSet::new())));

    // Unrelated document edit: rename the composition without touching the
    // open layer network.
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_composition(project.document(cx), path.comp, |comp| {
            ravel_core::composition::Composition {
                name: "Renamed".into(),
                ..comp
            }
        })
        .unwrap();
        project.commit_document(
            doc,
            ravel_core::runtime::InvalidationHint::Params(Vec::new()),
            cx,
        );
    });

    // Publish new timings while still hidden.
    cx.update(|cx| {
        let mut timings = crate::project_state::NodeEvalTimings::default();
        Arc::make_mut(&mut timings.0).insert(blur, std::time::Duration::from_millis(22));
        cx.set_global(timings);
    });

    window
        .read_with(cx, |panel, _| {
            assert!(panel.doc_dirty_while_hidden);
            assert!(panel.timings_dirty_while_hidden);
            assert!(panel.render_cache.displayed_timings.is_empty());
        })
        .unwrap();

    // Returning to view must sync AND apply the pending timings even though
    // the network graph itself did not change.
    cx.update(|cx| cx.set_global(crate::panels::VisiblePanels(HashSet::from([instance]))));

    window
        .read_with(cx, |panel, _| {
            assert!(
                panel.render_cache.displayed_timings.contains_key(&blur),
                "pending timings must apply even when an unrelated doc edit skipped graph rebuild"
            );
            assert!(!panel.doc_dirty_while_hidden);
            assert!(!panel.timings_dirty_while_hidden);
        })
        .unwrap();
}

/// Switching the UI locale at runtime through `AppSettings` must rebuild both
/// `add_node_menu` and cached `node_labels` (while preserving explicit user
/// renames) without requiring a panel reopen (`SWEEP-4-09`, `MED-APP-51`).
///
/// Uses `ravel_i18n::enter_scope` so it runs in parallel with all other lib
/// tests without mutating the process-global locale store (`SWEEP-4-08`).
#[gpui::test]
fn runtime_locale_switch_rebuilds_add_node_menu_and_node_labels(cx: &mut TestAppContext) {
    let locale_dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/locales");
    let en_snapshot = ravel_i18n::LocaleSnapshot::load(&locale_dir, "en")
        .expect("shipped en locale catalog must load");
    let _locale_guard = ravel_i18n::enter_scope(en_snapshot);

    cx.update(|cx| {
        crate::app_settings::install(crate::app_settings::GlobalSettingsFile::default(), cx);
    });

    let (window, _project, _path, blur) = setup(cx);

    let find_menu_label = |groups: &[AddNodeMenuGroup], type_key: &str| -> String {
        groups
            .iter()
            .flat_map(|g| g.items.iter())
            .find(|item| item.type_key == type_key)
            .map(|item| item.label.clone())
            .expect("image.blur must exist in add_node_menu")
    };

    let (en_menu_label, en_node_label) = window
        .read_with(cx, |panel, _| {
            (
                find_menu_label(&panel.add_node_menu, "image.blur"),
                panel
                    .render_cache
                    .node_labels
                    .get(&blur)
                    .cloned()
                    .expect("blur label cached"),
            )
        })
        .unwrap();
    assert_eq!(
        en_menu_label,
        ravel_i18n::translate("node.image.blur.label")
    );
    assert_eq!(en_node_label, en_menu_label);

    // Switch runtime locale to Japanese via AppSettings.
    cx.update(|cx| {
        crate::app_settings::update(
            crate::app_settings::SettingsScope::Global,
            |layer| layer.locale = Some("ja".to_string()),
            cx,
        );
    });

    let expected_ja = ravel_i18n::translate("node.image.blur.label");
    assert_ne!(
        expected_ja, en_menu_label,
        "ja and en catalogs must differ for image.blur so the test proves a switch"
    );

    let (ja_menu_label, ja_node_label) = window
        .read_with(cx, |panel, _| {
            (
                find_menu_label(&panel.add_node_menu, "image.blur"),
                panel
                    .render_cache
                    .node_labels
                    .get(&blur)
                    .cloned()
                    .expect("blur label cached after locale switch"),
            )
        })
        .unwrap();
    assert_eq!(
        ja_menu_label, expected_ja,
        "add_node_menu must rebuild in the new locale"
    );
    assert_eq!(
        ja_node_label, expected_ja,
        "cached node_labels must rebuild in the new locale"
    );
}

#[gpui::test]
fn shift_box_select_extends_existing_selection(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    // Add a second node positioned away from `blur`.
    let other = NodeId::next();
    project.update(cx, |project, cx| {
        let mut graph = ravel_ui::document::resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let mut node = Node::new(other, "value.constant");
        node.metadata.position = (600.0, 300.0);
        graph = graph.add_node(node).unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
            // Pre-select `other`.
            panel.publish_band_selection(HashSet::from([other]), cx);
            assert_eq!(NodeEditorPanel::selected_nodes(cx), HashSet::from([other]));

            // Start a Shift-drag box that covers only `blur`.
            let node = panel.graph.node(blur).unwrap().clone();
            let (sx, sy) = panel
                .viewport
                .flow_to_screen(node.metadata.position.0, node.metadata.position.1);
            let origin = panel.canvas_origin.get();
            let from = (sx - 20.0, sy - 20.0);
            let to = (sx + 200.0, sy + 120.0);
            panel.drag = DragMode::SelectBox {
                start: from,
                current: from,
                initial: NodeEditorPanel::selected_nodes(cx),
            };
            panel.canvas_mouse_moved(
                &pointer_move((to.0 + origin.0, to.1 + origin.1), Some(MouseButton::Left)),
                cx,
            );

            let selected = NodeEditorPanel::selected_nodes(cx);
            assert!(
                selected.contains(&other),
                "Shift box selection must preserve pre-existing selection"
            );
            assert!(
                selected.contains(&blur),
                "Shift box selection must add newly boxed nodes"
            );
        })
        .unwrap();
}

#[gpui::test]
fn roundtrip_node_drag_restores_z_and_leaves_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, path, blur) = setup(cx);
    // Add another node with higher z so raising `blur` changes its z slot.
    let top = NodeId::next();
    project.update(cx, |project, cx| {
        let mut graph = ravel_ui::document::resolve_network(project.document(cx), &path)
            .unwrap()
            .clone();
        let mut node = Node::new(top, "value.constant");
        node.metadata.position = (400.0, 0.0);
        node.metadata.z = graph.node(blur).unwrap().metadata.z + 10;
        graph = graph.add_node(node).unwrap();
        let doc = replace_network(project.document(cx), &path, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();

    let before_doc = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, window, cx| {
            let before_z = panel.graph.node(blur).unwrap().metadata.z;
            let before_pos = panel.graph.node(blur).unwrap().metadata.position;
            let press = press_on_node(panel, blur);
            panel.canvas_left_mouse_down(&press, window, cx);
            let at: (f32, f32) = (press.position.x.into(), press.position.y.into());

            // Drag away: node moves and raises to front.
            panel.canvas_mouse_moved(
                &pointer_move((at.0 + 100.0, at.1 + 100.0), Some(MouseButton::Left)),
                cx,
            );
            assert!(panel.graph.node(blur).unwrap().metadata.z > before_z);
            assert!(matches!(
                panel.drag,
                DragMode::MoveNodes { moved: true, .. }
            ));

            // Drag back to the starting point: position, z, and `moved` all revert.
            panel.canvas_mouse_moved(&pointer_move(at, Some(MouseButton::Left)), cx);
            assert_eq!(
                panel.graph.node(blur).unwrap().metadata.position,
                before_pos
            );
            assert_eq!(panel.graph.node(blur).unwrap().metadata.z, before_z);
            assert!(
                matches!(panel.drag, DragMode::MoveNodes { moved: false, .. }),
                "returning to the starting point must clear `moved` so release does not commit"
            );
        })
        .unwrap();

    // Document must remain unchanged (no z-only undo step committed).
    let after_doc = project.read_with(cx, |project, cx| project.document(cx).clone());
    assert_eq!(after_doc, before_doc);
}
