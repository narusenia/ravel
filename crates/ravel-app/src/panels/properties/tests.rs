// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::bindings::*;
use super::expression::*;
use super::rows::*;
use super::*;
use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
use ravel_core::color::ColorSpace;
use ravel_core::exposed::ExposedParameter;
use ravel_core::expression::Span;
use ravel_ui::properties::exposed::ExposedRow;
use ravel_ui::properties::expression;
use ravel_widgets::{
    ColorPickerEvent, ColorPickerState, EditorState, ParamCurveEditorState, ParamRampEditorState,
    ScrubInputState,
};
// `use gpui::*` pulls in gpui's `test` attribute macro; shadow it back
// to the built-in one.
use core::prelude::v1::test;
use gpui::TestAppContext;
use ravel_core::animation::channel::ParameterExpression;
use ravel_core::composition::{AudioSource, BlendMode, Layer};
use ravel_core::graph::{Graph, Node, ParameterValue};
use ravel_core::id::{DataTypeId, EdgeId, LayerId, OutputPortIndex};
use ravel_core::network as net;
use ravel_core::param_curve::CurveParam;
use ravel_ui::properties::layer::PARENT_NONE;

/// The key toggle appears on `Int` and `String` rows — those parameters
/// are animatable now — and on the animated spellings of both, reporting
/// whether a key sits at the frame.
#[test]
fn int_and_string_rows_offer_the_key_toggle() {
    use ravel_core::animation::{IntChannel, IntKeyframeCurve, Interpolation, StepCurve};
    let mut curve = IntKeyframeCurve::new();
    curve.insert(4, 6, Interpolation::Linear);
    let mut steps = StepCurve::new("a".to_string());
    steps.insert(4, "b".to_string());
    let node = Node::new(NodeId::new(1), "shape.polygon")
        .with_param("sides", ParameterValue::Int(6))
        .with_param("label", ParameterValue::String("hi".into()))
        .with_param(
            "keyed_sides",
            ParameterValue::IntChannel(IntChannel::keyframes(curve)),
        )
        .with_param("keyed_label", ParameterValue::StringSteps(steps));

    assert_eq!(node_param_keyed(&node, "sides", Some(4)), Some(false));
    assert_eq!(node_param_keyed(&node, "label", Some(4)), Some(false));
    assert_eq!(node_param_keyed(&node, "keyed_sides", Some(4)), Some(true));
    assert_eq!(node_param_keyed(&node, "keyed_sides", Some(5)), Some(false));
    assert_eq!(node_param_keyed(&node, "keyed_label", Some(4)), Some(true));
    assert_eq!(node_param_keyed(&node, "keyed_label", Some(5)), Some(false));
    // Without a local frame, any key at all counts as keyed.
    assert_eq!(node_param_keyed(&node, "keyed_label", None), Some(true));
}

/// An identifier parameter carries no toggle whatever its kind: the row
/// must not offer to animate a reference (`layer.ref`'s `layer`, `precomp`'s
/// `comp_id`). A same-named parameter on any other node type is unaffected.
#[test]
fn identifier_rows_carry_no_key_toggle() {
    let layer_ref = Node::new(NodeId::new(1), "layer.ref")
        .with_param("layer", ParameterValue::Int(3))
        .with_param("port", ParameterValue::String("frame".into()));
    assert_eq!(node_param_keyed(&layer_ref, "layer", Some(0)), None);
    assert_eq!(
        node_param_keyed(&layer_ref, "port", Some(0)),
        Some(false),
        "only the identifier is excluded, not the whole node"
    );

    let precomp =
        Node::new(NodeId::new(2), "precomp").with_param("comp_id", ParameterValue::Int(1));
    assert_eq!(node_param_keyed(&precomp, "comp_id", Some(0)), None);

    let unrelated =
        Node::new(NodeId::new(3), "scatter.grid").with_param("layer", ParameterValue::Int(3));
    assert_eq!(
        node_param_keyed(&unrelated, "layer", Some(0)),
        Some(false),
        "the key alone does not make a parameter an identifier"
    );
}

fn network_with_custom_param() -> Graph {
    use ravel_core::animation::channel::AnimationChannel;
    let in_node = Node::new(NodeId::next(), net::NET_IN_TYPE_KEY)
        .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
        .with_output(net::PORT_TIME, DataTypeId::SCALAR)
        .with_output("amount", DataTypeId::SCALAR)
        .with_param("amount", ParameterValue::Float(1.0))
        .with_output("tint", DataTypeId::COLOR)
        .with_param(
            "tint",
            ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        );
    let out = Node::new(NodeId::next(), net::NET_OUT_TYPE_KEY)
        .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
    Graph::new()
        .add_node(in_node)
        .unwrap()
        .add_node(out)
        .unwrap()
}

/// A layer network whose custom parameter is a three-component vector.
/// A layer-root In node offers no four-component type but `Color`
/// (`CustomPortType::allowed_for_in`), so three is the widest Vector row
/// this path can produce.
fn network_with_vector_param() -> Graph {
    use ravel_core::animation::channel::AnimationChannel;
    let in_node = Node::new(NodeId::next(), net::NET_IN_TYPE_KEY)
        .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
        .with_output(net::PORT_TIME, DataTypeId::SCALAR)
        .with_output("offset", DataTypeId::VEC3)
        .with_param(
            "offset",
            ParameterValue::Channel3([
                AnimationChannel::constant(-123.456),
                AnimationChannel::constant(-123.456),
                AnimationChannel::constant(-123.456),
            ]),
        );
    let out = Node::new(NodeId::next(), net::NET_OUT_TYPE_KEY)
        .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
    Graph::new()
        .add_node(in_node)
        .unwrap()
        .add_node(out)
        .unwrap()
}

/// [`setup`] against a layer whose custom parameter renders as a Vector
/// row.
fn setup_vector_layer(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    Entity<ProjectState>,
    CompId,
    LayerId,
) {
    setup_with_network(cx, network_with_vector_param())
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    Entity<ProjectState>,
    CompId,
    LayerId,
) {
    setup_with_network(cx, network_with_custom_param())
}

fn setup_with_network(
    cx: &mut TestAppContext,
    network: Graph,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    Entity<ProjectState>,
    CompId,
    LayerId,
) {
    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
    });

    let (comp_id, lid) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let lid = LayerId::next();
        let layer = Layer::new(lid, "L", network).with_time(0, 0, 300);
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, lid)
    });

    let window = cx.add_window(|window, cx| {
        PropertiesGpuiPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            panel.target = PropertiesTarget::Layer {
                comp_id,
                layer_id: lid,
            };
        })
        .unwrap();
    (window, project, comp_id, lid)
}

fn layer(
    project: &Entity<ProjectState>,
    comp: CompId,
    lid: LayerId,
    cx: &mut TestAppContext,
) -> Layer {
    project.read_with(cx, |project, cx| {
        project
            .document(cx)
            .get_composition(comp)
            .unwrap()
            .get_layer(lid)
            .unwrap()
            .clone()
    })
}

/// Red component of the layer's custom `tint` channel at frame 0.
fn tint_red(layer: &Layer) -> f32 {
    let eval =
        ravel_core::eval::EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (16, 16));
    let ParameterValue::Channel4(channels) = &net::find_in_node(&layer.network)
        .unwrap()
        .parameters
        .iter()
        .find(|p| p.key == "tint")
        .unwrap()
        .value
    else {
        panic!("expected Channel4");
    };
    channels[0].evaluate(0.0, &eval)
}

fn setup_node_target(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    gpui::WindowHandle<super::super::node_editor::NodeEditorPanel>,
    Entity<ProjectState>,
    ravel_ui::document::NetworkPath,
    NodeId,
) {
    let node_id = NodeId::next();
    let node = Node::new(node_id, "test")
        .with_param("amount", ParameterValue::Float(1.0))
        .with_param("name", ParameterValue::String("Original".into()))
        .with_param("enabled", ParameterValue::Bool(false))
        .with_param(
            "tint",
            ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        );
    setup_target_for_node(cx, node)
}

/// Selects `node` in a fresh layer network and returns the Properties
/// panel bound to it, plus the node editor the panel routes edits through.
fn setup_target_for_node(
    cx: &mut TestAppContext,
    node: Node,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    gpui::WindowHandle<super::super::node_editor::NodeEditorPanel>,
    Entity<ProjectState>,
    ravel_ui::document::NetworkPath,
    NodeId,
) {
    let (properties, project, comp_id, lid) = setup(cx);
    let node_id = node.id;
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |layer| {
            layer.network = layer.network.clone().add_node(node.clone()).unwrap();
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    let path = ravel_ui::document::NetworkPath::layer(comp_id, lid);
    cx.update(|cx| {
        super::super::set_canvas_selection(Some(path.clone()), [node_id].into_iter().collect(), cx);
    });
    let editor = cx.add_window(|window, cx| {
        super::super::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });
    editor
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();
    properties
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();

    (properties, editor, project, path, node_id)
}

/// Apply a graph change that makes a scalar parameter driven without
/// adding a separate undo step. This models an external graph update
/// arriving while Properties still owns the old row's gesture.
fn document_with_driven_amount(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    cx: &mut TestAppContext,
) -> Document {
    let document = project.read_with(cx, |project, cx| project.document(cx).clone());
    let graph = resolve_network(&document, path).expect("network").clone();
    let graph = graph
        .expose_param_port(node_id, "amount")
        .expect("amount can be exposed");
    let target_port = graph
        .node(node_id)
        .and_then(|node| node.param_port_index("amount"))
        .expect("the exposed amount port");
    let source_id = NodeId::next();
    let graph = graph
        .add_node(Node::new(source_id, "test").with_output("value", DataTypeId::SCALAR))
        .expect("source node");
    let graph = graph
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            node_id,
            target_port,
        )
        .expect("source drives amount");
    ravel_ui::document::replace_network(&document, path, graph).expect("replace network")
}

fn apply_document(project: &Entity<ProjectState>, document: Document, cx: &mut TestAppContext) {
    project.update(cx, |project, cx| {
        project.apply_document(document, InvalidationHint::Structural, cx);
    });
}

fn document_without_node(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    cx: &mut TestAppContext,
) -> Document {
    let document = project.read_with(cx, |project, cx| project.document(cx).clone());
    let graph = resolve_network(&document, path).expect("network").clone();
    let graph = graph.remove_node(node_id).expect("node exists");
    ravel_ui::document::replace_network(&document, path, graph).expect("replace network")
}

/// Selects the In node of the layer network `setup` builds and returns
/// the Properties panel bound to it, plus the node editor its port edits
/// route through.
fn setup_in_node_target(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    Entity<ProjectState>,
    ravel_ui::document::NetworkPath,
    NodeId,
) {
    let (properties, project, comp_id, lid) = setup(cx);
    let path = ravel_ui::document::NetworkPath::layer(comp_id, lid);
    let in_id = project.read_with(cx, |project, cx| {
        let graph = resolve_network(project.document(cx), &path).expect("network");
        net::find_in_node(graph)
            .expect("the layer network has an In node")
            .id
    });
    cx.update(|cx| {
        super::super::set_canvas_selection(Some(path.clone()), [in_id].into_iter().collect(), cx);
    });
    let editor = cx.add_window(|window, cx| {
        super::super::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });
    editor
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();
    properties
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    (properties, project, path, in_id)
}

/// The Ports section's rows as `(name, type, fixed)`, re-resolved from the
/// live document.
fn port_rows(
    properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
    cx: &mut TestAppContext,
) -> Vec<(String, Option<CustomPortType>, bool)> {
    properties
        .update(cx, |panel, window, cx| {
            panel.refresh_values(cx);
            panel.rebuild_widgets(window, cx);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::PortList { rows, .. } => Some(
                        rows.iter()
                            .map(|row| (row.name.clone(), row.port_type, row.fixed))
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .expect("the In node has a Ports section")
        })
        .unwrap()
}

fn node_parameter(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> ParameterValue {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .and_then(|graph| graph.node(node_id))
            .and_then(|node| node.parameters.iter().find(|param| param.key == key))
            .map(|param| param.value.clone())
            .unwrap_or_else(|| panic!("missing {key} parameter"))
    })
}

/// A multi-layer target shows the count and the fields the layers agree on,
/// read-only: no editable widget is built, and a routed edit is refused so a
/// widget left from the previous single-layer target cannot write through it
/// (REQ-UI-013 v1).
#[gpui::test]
fn a_multi_layer_target_is_read_only(cx: &mut TestAppContext) {
    let (window, project, comp_id, first) = setup(cx);
    let second = project.update(cx, |project, cx| {
        let second = LayerId::next();
        let mut layer =
            Layer::new(second, "Other", network_with_custom_param()).with_time(0, 0, 300);
        layer.muted = true;
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        second
    });

    window
        .update(cx, |panel, window, cx| {
            panel.target = PropertiesTarget::Layers {
                comp_id,
                layer_ids: vec![first, second],
            };
            panel.rebuild_widgets(window, cx);
            panel.refresh_values(cx);

            let field = |key: &str| {
                panel
                    .sections
                    .iter()
                    .flat_map(|section| &section.fields)
                    .find(|field| field.key() == key)
                    .cloned()
                    .unwrap_or_else(|| panic!("{key} missing"))
            };
            let read_only = |key: &str| match field(key) {
                ravel_ui::properties::PropertyField::ReadOnly { value, .. } => value,
                other => panic!("{key} must be read-only: {other:?}"),
            };
            assert_eq!(read_only("selected_count"), "2");
            assert_eq!(read_only("name"), ravel_ui::properties::layer::MIXED_VALUE);
            assert_eq!(read_only("muted"), ravel_ui::properties::layer::MIXED_VALUE);
            assert_eq!(read_only("start_frame"), "0", "a shared value resolves");
            // A merged boolean is a locale key; the panel translates it
            // at the display boundary (the loaded catalog decides the word).
            assert_eq!(read_only("locked"), ravel_ui::properties::layer::VALUE_OFF);
            assert!(
                panel.fields.scrubs.is_empty() && panel.fields.strings.is_empty(),
                "a read-only target builds no editable widget"
            );

            // A stale binding from the previous target must not edit.
            panel.route_change("position_x", PropertyValue::Float(42.0), true, &[], cx);
        })
        .unwrap();

    let eval =
        ravel_core::eval::EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (16, 16));
    assert_eq!(
        layer(&project, comp_id, first, cx).transform.position[0].evaluate(0.0, &eval),
        0.0,
        "a multi-layer target applies no edit in v1"
    );
}

/// A shell scrub gesture edits the document with one undo step.
#[gpui::test]
fn shell_edit_lands_in_the_document_with_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change("position_x", PropertyValue::Float(10.0), false, cx);
            panel.apply_layer_change("position_x", PropertyValue::Float(30.0), true, cx);
        })
        .unwrap();
    let eval =
        ravel_core::eval::EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (16, 16));
    assert!(
        (layer(&project, comp_id, lid, cx).transform.position[0].evaluate(0.0, &eval) - 30.0).abs()
            < f32::EPSILON
    );

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert!(layer(&project, comp_id, lid, cx).transform.position[0].evaluate(0.0, &eval) == 0.0);
}

/// The Audio section uses the same shell-channel toggle and Document undo
/// path as opacity. Redo is part of the assertion because `undo()` also
/// returns true when it merely reverts an uncommitted preview.
#[gpui::test]
fn audio_gain_keyframe_is_one_undo_step_and_redoes(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |layer| {
            layer.audio = Some(AudioSource::new(ravel_core::id::AssetId::next(), 0));
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    window
        .update(cx, |panel, _window, cx| panel.toggle_key("gain", cx))
        .unwrap();
    let is_keyframed = |layer: &Layer| {
        matches!(
            layer.audio.as_ref().unwrap().gain.source,
            ChannelSource::Keyframes(ref curve)
                if curve.keyframes().iter().any(|key| key.frame == 0)
        )
    };
    assert!(is_keyframed(&layer(&project, comp_id, lid, cx)));

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(matches!(
        layer(&project, comp_id, lid, cx)
            .audio
            .as_ref()
            .unwrap()
            .gain
            .source,
        ChannelSource::Constant(value) if (value - 1.0).abs() < f32::EPSILON
    ));

    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!(
        is_keyframed(&layer(&project, comp_id, lid, cx)),
        "redo must restore the committed gain keyframe"
    );
}

/// The Audio section's stream picker lists the asset's audio streams from
/// the document (never a probe) and applies the selected container index
/// to the shell (audio-plan unit 4).
#[gpui::test]
fn audio_stream_picker_lists_and_applies_the_container_streams(cx: &mut TestAppContext) {
    use ravel_core::composition::{AudioStreamMetadata, MediaAssetEntry};
    use ravel_core::id::AssetId;

    let (window, project, comp_id, lid) = setup(cx);
    let clip = AssetId::new(1);
    project.update(cx, |project, cx| {
        let mut entry = MediaAssetEntry::from_absolute("/media/clip.mov");
        entry.metadata.audio_stream_count = 2;
        entry.metadata.audio_streams = vec![
            AudioStreamMetadata {
                stream_index: 1,
                codec: Some("aac".into()),
                sample_rate: 48_000,
                channels: 2,
            },
            AudioStreamMetadata {
                stream_index: 2,
                codec: Some("pcm_s16le".into()),
                sample_rate: 44_100,
                channels: 1,
            },
        ];
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset_entry(clip, entry);
        let doc = update_layer(&doc, comp_id, lid, |layer| {
            layer.audio = Some(AudioSource::new(clip, 1));
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    let options = window
        .update(cx, |panel, _window, cx| {
            panel.refresh_values(cx);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::Enum { key, options, .. } if key == "stream_index" => {
                        Some(options.clone())
                    }
                    _ => None,
                })
                .expect("stream picker")
        })
        .unwrap();
    assert_eq!(
        options,
        [
            ParamOption::new("1", "1: aac 48000 Hz 2 ch"),
            ParamOption::new("2", "2: pcm_s16le 44100 Hz 1 ch"),
        ],
        "the streams recorded on the asset, not a probe"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change(
                "stream_index",
                PropertyValue::String(options[1].value.clone()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(
        layer(&project, comp_id, lid, cx)
            .audio
            .as_ref()
            .unwrap()
            .stream_index,
        2
    );
}

/// Unit 6: a media asset target shows the file reference and routes both
/// of its edits — the path text and the form it is stored in — into the
/// document as one undo step each.
///
/// The routing is what this pins: a target whose branch is missing from
/// `route_change` renders its widgets and silently swallows every edit.
#[gpui::test]
fn media_asset_path_edits_route_into_the_document(cx: &mut TestAppContext) {
    use ravel_core::id::AssetId;
    use ravel_ui::properties::media_asset::{FIELD_PATH, FIELD_PATH_KIND, PATH_ABSOLUTE};

    let (window, project, ..) = setup(cx);
    let clip = AssetId::new(7);
    project.update(cx, |project, cx| {
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset(clip, "/media/clip.mov");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    window
        .update(cx, |panel, window, cx| {
            panel.target = PropertiesTarget::MediaAsset { id: clip };
            panel.rebuild_widgets(window, cx);
        })
        .unwrap();

    let entry = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_media_asset(clip)
                .expect("the asset")
                .clone()
        })
    };

    // The reference is on screen, editable, and the placeholder is gone.
    let path_field = window
        .update(cx, |panel, _window, _cx| {
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find(|field| field.key() == FIELD_PATH)
                .cloned()
                .expect("the path row")
        })
        .unwrap();
    assert!(matches!(
        path_field,
        PropertyField::String { ref value, .. } if value == "/media/clip.mov"
    ));

    // Typing another path re-resolves the reference.
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_string_change(FIELD_PATH, "/media/other.mov".into(), &[], cx);
        })
        .unwrap();
    assert_eq!(
        entry(cx).resolved.as_deref(),
        Some(std::path::Path::new("/media/other.mov"))
    );

    // Switching the form to the one it already has is not an edit, so it
    // records no second step: one undo puts the original path back.
    window
        .update(cx, |panel, _window, cx| {
            panel.route_change(
                FIELD_PATH_KIND,
                PropertyValue::String(PATH_ABSOLUTE.into()),
                true,
                &[],
                cx,
            );
        })
        .unwrap();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        entry(cx).resolved.as_deref(),
        Some(std::path::Path::new("/media/clip.mov"))
    );
}

/// A refused string edit leaves the panel showing the document rather
/// than the rejected text: a blank asset path changes nothing, so nothing
/// else would ever restore the row.
#[gpui::test]
fn a_refused_string_edit_snaps_the_row_back_to_the_document(cx: &mut TestAppContext) {
    use ravel_core::id::AssetId;
    use ravel_ui::properties::media_asset::FIELD_PATH;

    let (window, project, ..) = setup(cx);
    let clip = AssetId::new(11);
    project.update(cx, |project, cx| {
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset(clip, "/media/clip.mov");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    let shown = window
        .update(cx, |panel, window, cx| {
            panel.target = PropertiesTarget::MediaAsset { id: clip };
            panel.rebuild_widgets(window, cx);
            panel.commit_string_change(FIELD_PATH, "   ".into(), &[], cx);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::String { key, value } if key == FIELD_PATH => {
                        Some(value.clone())
                    }
                    _ => None,
                })
                .expect("the path row")
        })
        .unwrap();
    assert_eq!(
        shown, "/media/clip.mov",
        "the row shows the reference the document still holds"
    );
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_media_asset(clip)
                .expect("the asset")
                .path,
            ravel_core::composition::AssetPath::Absolute("/media/clip.mov".into()),
            "a refused edit changed no document"
        );
    });
}

/// Enter commits the string edit, and the following blur is ignored as
/// unchanged so the layer rename records exactly one undo step.
#[gpui::test]
fn string_edit_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.rebuild_widgets(window, cx);
            panel.commit_string_change("name", "Renamed".into(), &[], cx);
            panel.commit_string_change("name", "Renamed".into(), &[], cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, lid, cx).name, "Renamed");

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert_eq!(layer(&project, comp_id, lid, cx).name, "L");
}

/// A color picker gesture (multiple `Change` events) applies live and
/// records exactly one Document undo step after the debounce quiet
/// period.
#[gpui::test]
fn color_picker_gesture_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    let tint = |l: &Layer| -> f32 {
        let eval = ravel_core::eval::EvalContext::new(
            0,
            ravel_core::types::FrameRate::new(30, 1),
            (16, 16),
        );
        let ParameterValue::Channel4(chs) = &net::find_in_node(&l.network)
            .unwrap()
            .parameters
            .iter()
            .find(|p| p.key == "tint")
            .unwrap()
            .value
        else {
            panic!("expected Channel4");
        };
        chs[0].evaluate(0.0, &eval)
    };

    window
        .update(cx, |panel, _window, cx| {
            for r in [0.2, 0.4, 0.6] {
                panel.apply_color_change(
                    "custom.tint",
                    PropertyValue::Color {
                        r,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                    &[],
                    cx,
                );
            }
        })
        .unwrap();
    // Live changes applied, commit still pending.
    assert!((tint(&layer(&project, comp_id, lid, cx)) - 0.6).abs() < 1e-6);

    cx.executor().advance_clock(COLOR_COMMIT_QUIET * 2);
    cx.run_until_parked();

    // One undo restores the pre-gesture color.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert!((tint(&layer(&project, comp_id, lid, cx)) - 1.0).abs() < 1e-6);
}

/// The other half of the same discipline: a pending color commit is not
/// dropped when the slot carrying it goes away.
///
/// The picker has no gesture-end event, so the commit is debounced. A
/// target switch inside the quiet window used to clear the slot — the
/// live value was already in the document, so the color survived with no
/// undo step of its own and folded into whatever the user did next.
#[gpui::test]
fn a_color_commit_survives_a_target_switch_inside_the_quiet_window(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_color_change(
                "custom.tint",
                PropertyValue::Color {
                    r: 0.25,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
                &[],
                cx,
            );
        })
        .unwrap();
    assert!((tint_red(&layer(&project, comp_id, lid, cx)) - 0.25).abs() < 1e-6);

    // Well inside the quiet window, the user selects something else.
    cx.update(|cx| {
        super::super::set_properties_target(PropertiesTarget::Composition { comp_id }, cx);
    });
    cx.run_until_parked();
    window
        .read_with(cx, |panel, _cx| {
            assert!(
                panel.scrub_gesture.pending_color_commit.is_none(),
                "the switch consumed the pending commit"
            );
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        (tint_red(&layer(&project, comp_id, lid, cx)) - 1.0).abs() < 1e-6,
        "one undo returns the pre-gesture color"
    );
    // Only a committed step can be redone.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!((tint_red(&layer(&project, comp_id, lid, cx)) - 0.25).abs() < 1e-6);
}

/// The same slot, reused rather than cleared: a second color gesture on a
/// *different* row inside the quiet window commits the first one instead
/// of overwriting it. Reusing the slot for the same row stays a
/// supersede — that is the debounce merging one gesture's ticks.
#[gpui::test]
fn a_second_color_gesture_on_another_row_commits_the_first(cx: &mut TestAppContext) {
    use ravel_core::animation::channel::AnimationChannel;
    let color = |r: f32| {
        ParameterValue::Channel4([
            AnimationChannel::constant(r),
            AnimationChannel::constant(0.0),
            AnimationChannel::constant(0.0),
            AnimationChannel::constant(1.0),
        ])
    };
    let node = Node::new(NodeId::next(), "test")
        .with_param("tint", color(1.0))
        .with_param("rim", color(1.0));
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, node);

    let red = |key: &str, cx: &mut TestAppContext| {
        let ParameterValue::Channel4(channels) = node_parameter(&project, &path, node_id, key, cx)
        else {
            panic!("{key} stays a color channel");
        };
        let ChannelSource::Constant(value) = channels[0].source else {
            panic!("{key} stays constant");
        };
        value
    };

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_color_change(
                "tint",
                PropertyValue::Color {
                    r: 0.25,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
                &[node_id],
                cx,
            );
            // No clock advance: the first commit is still pending.
            panel.apply_color_change(
                "rim",
                PropertyValue::Color {
                    r: 0.5,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
                &[node_id],
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(COLOR_COMMIT_QUIET * 2);
    cx.run_until_parked();

    assert!((red("tint", cx) - 0.25).abs() < 1e-6);
    assert!((red("rim", cx) - 0.5).abs() < 1e-6);

    // Two gestures, two undo steps — the first was not swallowed.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!((red("rim", cx) - 1.0).abs() < 1e-6);
    assert!(
        (red("tint", cx) - 0.25).abs() < 1e-6,
        "the first edit stands"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!((red("tint", cx) - 1.0).abs() < 1e-6);
}

/// Blend / adjustment edits route through with a structural hint (the
/// compiled merge chain changes shape).
#[gpui::test]
fn compositing_edits_apply(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change(
                "blend_mode",
                PropertyValue::String("Screen".into()),
                true,
                cx,
            );
            panel.apply_layer_change("adjustment", PropertyValue::Bool(true), true, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, lid, cx);
    assert_eq!(l.blend_mode, BlendMode::Screen);
    assert!(l.adjustment);
}

/// Node-target booleans use the same deferred direct-call route as the
/// other node parameter editors and still produce one undo step.
#[gpui::test]
fn node_bool_edit_routes_as_one_commit(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_node_target(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.route_change("enabled", PropertyValue::Bool(true), true, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        node_parameter(&project, &path, node_id, "enabled", cx),
        ParameterValue::Bool(true)
    );
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert_eq!(
        node_parameter(&project, &path, node_id, "enabled", cx),
        ParameterValue::Bool(false)
    );
    // Redo proves the edit was *committed*: `DocumentStore::undo` also
    // returns true when it merely reverts an uncommitted live preview, and
    // that path leaves nothing to redo.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "enabled", cx),
        ParameterValue::Bool(true)
    );
}

/// CPO-2: `layer.ref`'s target is a picker of the composition's other
/// layers, and confirming one writes that layer's id as a single undo
/// step. The panel is what supplies the context the candidates come from,
/// so nothing below `ravel-ui` can prove this end to end.
#[gpui::test]
fn the_layer_ref_target_picker_writes_the_chosen_layer_id(cx: &mut TestAppContext) {
    let node = Node::new(NodeId::next(), "layer.ref")
        .with_param("layer", ParameterValue::String(String::new()))
        .with_param("port", ParameterValue::String("frame".into()))
        .with_output("output", DataTypeId::FRAME_BUFFER);
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, node);

    // A sibling to pick. Without one the row is a reason, not a dropdown —
    // which is the other half of the unit and is tested in `ravel-ui`.
    let sibling = LayerId::next();
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            path.comp,
            Layer::new(sibling, "Backdrop", Graph::new()),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    let options = window
        .update(cx, |panel, _window, cx| {
            panel.refresh_values(cx);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::Enum { key, options, .. } if key == "layer" => {
                        Some(options.clone())
                    }
                    _ => None,
                })
                .expect("the layer picker")
        })
        .unwrap();
    assert!(
        options
            .iter()
            .any(|option| option.value == sibling.raw().to_string()),
        "the sibling layer is offered: {options:?}"
    );
    assert!(
        options
            .iter()
            .all(|option| option.value != path.layer.raw().to_string()),
        "the owning layer is not offered as its own reference"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.route_change(
                "layer",
                PropertyValue::String(sibling.raw().to_string()),
                true,
                &[node_id],
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_parameter(&project, &path, node_id, "layer", cx),
        ParameterValue::String(sibling.raw().to_string())
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "layer", cx),
        ParameterValue::String(String::new()),
        "one undo takes the whole pick back"
    );
    // Only a committed step can be redone, so this is what proves the
    // pick was one commit rather than an uncommitted live preview.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "layer", cx),
        ParameterValue::String(sibling.raw().to_string())
    );
}

/// Live node scrubs refresh the displayed section through the document
/// observer, without the removed self-observed one-shot Global. The final
/// call still commits the whole gesture as one undo step.
#[gpui::test]
fn node_scrub_refreshes_display_and_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_node_target(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.route_change("amount", PropertyValue::Float(10.0), false, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "amount"), Some(10.0));
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.route_change("amount", PropertyValue::Float(20.0), true, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        ParameterValue::Float(20.0)
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        ParameterValue::Float(1.0)
    );
    // The gesture really committed: only a committed step can be redone
    // (undo of an uncommitted preview is a revert with no redo entry).
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        ParameterValue::Float(20.0)
    );
}

/// A rebuild asked for *during* a scrub must wait for the gesture to end.
///
/// Scrubbing an expression-driven parameter collapses the channel to a
/// plain float on the first live `Change`, so the row's shape changes and
/// `refresh_values_checked` asks for new widgets. Rebuilding there would
/// drop the `ScrubBinding` — and with it the subscription the
/// gesture-ending `Commit` travels on — leaving the live value in the
/// document with no undo step in front of it, so Undo jumps to whatever
/// the user did before the scrub.
#[gpui::test]
fn a_scrub_survives_a_rebuild_requested_mid_gesture(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();

    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "amount")
                .map(|(_, binding)| binding.state.clone())
                .expect("a scrub widget for the amount row")
        })
        .unwrap();

    // Drag: the live `Change` writes the document without recording undo.
    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(120.0, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();
    let scrubbed = scrub.read_with(cx, |state, _cx| state.value());
    assert_ne!(scrubbed, 1.0, "the drag moved the value");
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        ParameterValue::Float(scrubbed),
        "the live change collapsed the expression channel"
    );

    // The shape change asked for a rebuild, and the frame that ran above
    // (the panel notified, so it drew) had to leave it pending: the
    // rebuild is where the widgets — and the subscription carrying the
    // commit — would be dropped.
    window
        .read_with(cx, |panel, cx| {
            assert!(panel.gesture_in_flight(cx));
            assert!(
                panel.needs_rebuild,
                "the rebuild is requested and still waiting for the gesture"
            );
            assert!(
                panel
                    .fields
                    .scrubs
                    .iter()
                    .any(|(key, binding)| key == "amount"
                        && binding.state.entity_id() == scrub.entity_id()),
                "the widget carrying the pending commit is still bound"
            );
        })
        .unwrap();

    // Release: the `Commit` reaches the panel and records the undo step.
    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let restored = node_parameter(&project, &path, node_id, "amount", cx);
    assert!(
        expression::component_expression(&restored, 0).is_some(),
        "one undo returns the pre-scrub expression, got {restored:?}"
    );
    // Only a *committed* step can be redone: undoing an uncommitted live
    // preview also returns true but leaves nothing behind it.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        ParameterValue::Float(scrubbed)
    );
}

/// If an external graph update drives the parameter while its scrub row
/// is still dragging, the editable row disappears. The panel must end the
/// old gesture before rebuilding and record exactly one gesture step.
#[gpui::test]
fn a_scrub_ends_before_rebuild_when_its_row_becomes_driven(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());
    let before = node_parameter(&project, &path, node_id, "amount", cx);
    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "amount")
                .expect("amount scrub")
                .1
                .state
                .clone()
        })
        .unwrap();
    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(100.0, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();

    apply_document(
        &project,
        document_with_driven_amount(&project, &path, node_id, cx),
        cx,
    );
    cx.run_until_parked();

    window
        .read_with(cx, |panel, cx| {
            assert!(!panel.gesture_in_flight(cx));
            assert!(!panel.needs_rebuild, "the rebuild was not left pending");
            assert!(
                panel.fields.scrubs.iter().all(|(key, _)| key != "amount"),
                "the stale editable binding was dropped"
            );
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "amount", cx),
        before,
        "the forced gesture end took exactly one undo step"
    );
}

/// The other side of the same rule: keeping a widget alive across a
/// *target* switch would aim it at the wrong row.
///
/// A `Commit` travels on a subscription and GPUI delivers it after the
/// callback that switched the target has returned, and a `ScrubBinding`
/// carries no target of its own — so a scrub of layer A, released after
/// layer B was selected, would route through `self.target` and silently
/// rewrite a value on B. The switch ends the gesture on A instead.
#[gpui::test]
fn a_scrub_in_flight_commits_on_the_target_it_started_on(cx: &mut TestAppContext) {
    let (window, project, comp_id, a) = setup(cx);
    let b = project.update(cx, |project, cx| {
        let b = LayerId::next();
        let layer = Layer::new(b, "B", network_with_custom_param()).with_time(0, 0, 300);
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        b
    });
    let position_x = |lid: LayerId, cx: &mut TestAppContext| {
        let eval = ravel_core::eval::EvalContext::new(
            0,
            ravel_core::types::FrameRate::new(30, 1),
            (16, 16),
        );
        layer(&project, comp_id, lid, cx).transform.position[0].evaluate(0.0, &eval)
    };

    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "position_x")
                .map(|(_, binding)| binding.state.clone())
                .expect("a scrub widget for the layer's position")
        })
        .unwrap();

    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(120.0, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();
    let scrubbed = scrub.read_with(cx, |state, _cx| state.value());
    assert_ne!(scrubbed, 0.0, "the drag moved the value");

    // The user selects another layer with the pointer still down.
    cx.update(|cx| {
        super::super::set_properties_target(
            PropertiesTarget::Layer {
                comp_id,
                layer_id: b,
            },
            cx,
        );
    });
    cx.run_until_parked();
    // The pointer comes up on a widget the panel no longer owns.
    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    assert_eq!(
        position_x(b, cx),
        0.0,
        "the layer selected mid-drag was never scrubbed"
    );
    assert!(
        (position_x(a, cx) - scrubbed).abs() < 1e-6,
        "the scrubbed value stayed on the layer it was scrubbed on"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        position_x(a, cx),
        0.0,
        "one undo returns the pre-scrub value"
    );
    // Only a committed step can be redone.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!((position_x(a, cx) - scrubbed).abs() < 1e-6);
}

/// Enter followed by blur is still de-duplicated locally while the actual
/// node write uses the deferred direct call.
#[gpui::test]
fn node_string_edit_commits_once_without_self_observation(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_node_target(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.commit_string_change("name", "Renamed".into(), &[node_id], cx);
            panel.commit_string_change("name", "Renamed".into(), &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_parameter(&project, &path, node_id, "name", cx),
        ParameterValue::String("Renamed".into())
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_parameter(&project, &path, node_id, "name", cx),
        ParameterValue::String("Original".into())
    );
    // Exactly one committed step: the redo restores the rename, and a
    // second undo would have to reach past it if the blur had committed
    // again.
    project.update(cx, |project, cx| {
        assert!(project.redo(cx));
        assert!(!project.redo(cx), "the blur did not commit a second step");
    });
    assert_eq!(
        node_parameter(&project, &path, node_id, "name", cx),
        ParameterValue::String("Renamed".into())
    );
}

/// A held arrow key on the picker's face is one undo step, the same as a
/// drag.
///
/// The debounce exists because the picker has no gesture-end event, and
/// the arrow keys are the input that stresses it hardest: 25 presses are
/// 25 `Change`s through the same `update_color` a pointer uses, and each
/// one supersedes the last in the pending slot. This drives the widget's
/// own value road — `nudged` then `update_color` — rather than calling
/// `apply_color_change` directly, so a keyboard path that bypassed the
/// event would fail here with no undo step at all.
#[gpui::test]
fn a_held_arrow_on_a_colour_row_records_one_undo_step(cx: &mut TestAppContext) {
    // A registered type whose `color` the registry declares a colour:
    // the picker exists because of that declaration, not because the
    // value has four components (`MED-APP-19`).
    let node = Node::new(NodeId::next(), "style.fill").with_param(
        "color",
        ParameterValue::Channel4([
            AnimationChannel::constant(1.0),
            AnimationChannel::constant(1.0),
            AnimationChannel::constant(1.0),
            AnimationChannel::constant(1.0),
        ]),
    );
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, node);

    let picker = window
        .update(cx, |panel, _window, _cx| {
            panel
                .fields
                .colors
                .iter()
                .find(|(key, _)| key == "color")
                .expect("the color row has a picker")
                .1
                .state
                .clone()
        })
        .unwrap();

    // The *green* channel, not the red one: the seeded colour is white and
    // the face's horizontal axis is saturation, so nudging right from the
    // white edge pulls the colour towards its hue — which for hue 0 leaves
    // red pinned at 1.0 and drops the other two. Watching red would read
    // as "nothing happened".
    let green = |cx: &mut TestAppContext| {
        let ParameterValue::Channel4(channels) =
            node_parameter(&project, &path, node_id, "color", cx)
        else {
            panic!("color remains a colour channel");
        };
        let ChannelSource::Constant(value) = channels[1].source else {
            panic!("tint remains constant");
        };
        value
    };
    let original = green(cx);

    window
        .update(cx, |_panel, window, cx| {
            for _ in 0..25 {
                let current = picker
                    .read(cx)
                    .displayed_color()
                    .expect("the row seeded the picker");
                let next = ravel_widgets::nudged(
                    current,
                    ravel_widgets::PickerSurface::Face,
                    ravel_widgets::Nudge::Right,
                    false,
                )
                .expect("the face has room to the right");
                picker.update(cx, |picker, cx| picker.update_color(next, window, cx));
            }
        })
        .unwrap();
    cx.run_until_parked();

    // Every press applied live, with no commit yet.
    assert!(
        (green(cx) - original).abs() > 1e-6,
        "the arrow presses never reached the document"
    );
    window
        .read_with(cx, |panel, _cx| {
            assert!(
                panel.scrub_gesture.pending_color_commit.is_some(),
                "the presses committed instead of debouncing"
            );
        })
        .unwrap();
    let live = green(cx);

    cx.executor().advance_clock(COLOR_COMMIT_QUIET * 2);
    cx.run_until_parked();

    // One step for the whole hold: one undo returns the pre-gesture
    // colour, and there is nothing behind it to undo twice.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        (green(cx) - original).abs() < 1e-6,
        "one undo did not restore"
    );
    project.update(cx, |project, cx| {
        assert!(project.redo(cx));
        assert!(!project.redo(cx), "25 presses recorded a second step");
    });
    assert!((green(cx) - live).abs() < 1e-6);
}

/// Node color edits remain live while the quiet-period commit is pending,
/// then record exactly one undo step through the same direct route.
#[gpui::test]
fn node_color_picker_debounce_commits_once_without_self_observation(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_node_target(cx);

    window
        .update(cx, |panel, _window, cx| {
            for r in [0.2, 0.4, 0.6] {
                panel.apply_color_change(
                    "tint",
                    PropertyValue::Color {
                        r,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                    &[node_id],
                    cx,
                );
            }
        })
        .unwrap();
    cx.run_until_parked();
    let ParameterValue::Channel4(channels) = node_parameter(&project, &path, node_id, "tint", cx)
    else {
        panic!("tint remains a color channel");
    };
    assert!(matches!(channels[0].source, ChannelSource::Constant(0.6)));

    cx.executor().advance_clock(COLOR_COMMIT_QUIET * 2);
    cx.run_until_parked();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let ParameterValue::Channel4(channels) = node_parameter(&project, &path, node_id, "tint", cx)
    else {
        panic!("tint remains a color channel");
    };
    assert!(matches!(channels[0].source, ChannelSource::Constant(1.0)));

    // The quiet period committed once: the redo brings the last live value
    // back, and there is no second step behind it.
    project.update(cx, |project, cx| {
        assert!(project.redo(cx));
        assert!(!project.redo(cx), "the gesture is one undo step");
    });
    let ParameterValue::Channel4(channels) = node_parameter(&project, &path, node_id, "tint", cx)
    else {
        panic!("tint remains a color channel");
    };
    assert!(matches!(channels[0].source, ChannelSource::Constant(0.6)));
}

/// Custom In-node parameters edit the layer's network (REQ-LAYER-002).
#[gpui::test]
fn custom_parameter_edit_updates_the_in_node(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change("custom.amount", PropertyValue::Float(7.5), true, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, lid, cx);
    let value = net::find_in_node(&l.network)
        .unwrap()
        .parameters
        .iter()
        .find(|p| p.key == "amount")
        .and_then(|p| p.value.as_float());
    assert_eq!(value, Some(7.5));
}

/// The key toggle converts a constant custom parameter into a keyframed
/// channel in the document, and one undo restores the constant
/// (REQ-LAYER-004).
#[gpui::test]
fn key_toggle_converts_the_custom_param_and_undoes(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_key("custom.amount", cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, lid, cx);
    let param = net::find_in_node(&l.network)
        .unwrap()
        .parameters
        .iter()
        .find(|p| p.key == "amount")
        .unwrap();
    let ParameterValue::Channel(channel) = &param.value else {
        panic!("custom param converted to a channel: {:?}", param.value);
    };
    let ravel_core::animation::channel::ChannelSource::Keyframes(curve) = &channel.source else {
        panic!("keyed at the current frame: {:?}", channel.source);
    };
    assert_eq!(curve.len(), 1);
    assert!((curve.sample(0.0) - 1.0).abs() < f32::EPSILON);

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    let l = layer(&project, comp_id, lid, cx);
    let value = net::find_in_node(&l.network)
        .unwrap()
        .parameters
        .iter()
        .find(|p| p.key == "amount")
        .and_then(|p| p.value.as_float());
    assert_eq!(value, Some(1.0));
}

/// When the sections exceed the panel height, the scroll container must
/// see the full content height (regression: the Accordion's fill sizing
/// squashed the sections into the panel height, so nothing scrolled).
#[gpui::test]
fn overflowing_sections_give_the_root_scrollable_content(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _lid) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.rebuild_widgets(window, cx);
        })
        .unwrap();

    // Shrink the window so the sections cannot possibly fit.
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(320.0), px(160.0)));
    cx.run_until_parked();

    let root = visual
        .debug_bounds("properties-panel")
        .expect("panel root bounds");
    let content = visual
        .debug_bounds("properties-scroll-content")
        .expect("scroll content bounds");
    assert!(
        content.size.height > root.size.height,
        "content {:?} must overflow the panel {:?}",
        content.size,
        root.size,
    );
}

/// Rule 7: each Vector component carries its axis letter, so X is told
/// from Y by name and not by position (`MED-APP-20`). The letters follow
/// the value's arity — a 3-vector has no `W` row to label.
#[gpui::test]
fn vector_components_carry_their_axis_letters(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _lid) = setup_vector_layer(cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();

    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(400.0), px(600.0)));
    cx.run_until_parked();

    // The letter each selector ends in is the assertion: a label drawn
    // blank, or drawn with the wrong axis, has no selector to find.
    for (component, label_selector, cell_selector) in [
        (
            "x",
            "vector-label-custom.offset#x:X",
            "vector-cell-custom.offset#x",
        ),
        (
            "y",
            "vector-label-custom.offset#y:Y",
            "vector-cell-custom.offset#y",
        ),
        (
            "z",
            "vector-label-custom.offset#z:Z",
            "vector-cell-custom.offset#z",
        ),
    ] {
        let label = visual.debug_bounds(label_selector).unwrap_or_else(|| {
            panic!(
                "component {component} carries no `{label_selector}` label: \
                 it is unnamed, or named something else"
            )
        });
        let cell = visual
            .debug_bounds(cell_selector)
            .expect("vector component cell");
        assert!(
            label.left() >= cell.left() && label.right() <= cell.right(),
            "the {component} letter sits outside its own component cell"
        );
    }
    assert!(
        visual
            .debug_bounds("vector-label-custom.offset#w:W")
            .is_none(),
        "a three-component vector grew a fourth label"
    );
}

/// Rule 5, "operable at any width": every component of a Vector row stays
/// inside the panel however narrow it gets. It fails if the row goes back
/// to one `justify_between` line — the component cells carry a minimum
/// width of their own, so on that line the last one hangs past the right
/// edge of a panel that has no horizontal scroll to bring it back
/// (`MED-UI-07`: 160px panel, cells ending at 211px).
///
/// Verified to fail on three mutations: putting the one-line
/// `justify_between` row back (z lands at 161..220px), dropping
/// `flex_wrap` (z lands at 131..179px), and letting the cells shrink past
/// the scrub's own minimum with `min_w_0` (37.5px cells, the number
/// clipped instead of the label).
#[gpui::test]
fn a_narrow_panel_keeps_every_vector_component_inside_it(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _lid) = setup_vector_layer(cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();

    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    // 160px is the width the issue measured at; 120px is narrower than
    // three components can sit side by side, so the line has to wrap.
    for width in [160.0, 120.0] {
        visual.simulate_resize(size(px(width), px(600.0)));
        cx.run_until_parked();

        let root = visual
            .debug_bounds("properties-panel")
            .expect("panel root bounds");
        for component in [
            "vector-cell-custom.offset#x",
            "vector-cell-custom.offset#y",
            "vector-cell-custom.offset#z",
        ] {
            let cell = visual
                .debug_bounds(component)
                .expect("vector component cell");
            assert!(
                cell.right() <= root.right() && cell.left() >= root.left(),
                "at {width}px component {component} sits at {:?}..{:?}, \
                 outside the panel {:?}..{:?}: it is unreachable",
                cell.left(),
                cell.right(),
                root.left(),
                root.right(),
            );
            assert!(
                cell.size.width >= px(ravel_widgets::scrub_input::MIN_WIDTH),
                "at {width}px component {component} is {:?} wide, under the \
                 scrub's own minimum: the value is clipped instead of the \
                 label",
                cell.size.width,
            );
        }
    }
}

/// Current value shown for a `Float` field, as displayed by the panel.
fn displayed_float(panel: &PropertiesGpuiPanel, key: &str) -> Option<f32> {
    panel
        .sections
        .iter()
        .flat_map(|section| &section.fields)
        .find_map(|field| match field {
            PropertyField::Float {
                key: field_key,
                value,
                ..
            } if field_key == key => Some(*value),
            _ => None,
        })
}

/// A document edit committed outside the panel (no republish of
/// `SelectedPropertiesTarget`) is reflected in the displayed value.
#[gpui::test]
fn external_commit_refreshes_the_displayed_value(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    window
        .update(cx, |panel, _window, cx| panel.refresh_values(cx))
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(0.0));
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            l.transform.position[0] = AnimationChannel::constant(42.0);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(42.0));
        })
        .unwrap();
}

/// Publish which panel instances are at the front of a tab area, the way
/// `WindowHost::show_tree` does.
fn set_visible(instances: &[ravel_ui::layout::PanelInstanceId], cx: &mut TestAppContext) {
    let visible = instances.iter().copied().collect();
    cx.update(|cx| cx.set_global(crate::panels::VisiblePanels(visible)));
    cx.run_until_parked();
}

/// The visibility gate delays work, it does not drop it (`MED-UI-02`): an
/// edit made while the panel sits behind another tab is not resolved
/// there, and *is* resolved the moment the tab comes back.
///
/// Both halves are one test because the second is only meaningful after
/// the first: a panel that never skipped anything has nothing to catch up
/// on, so a passing catch-up assertion would prove nothing on its own.
#[gpui::test]
fn a_hidden_panel_catches_up_when_it_returns(cx: &mut TestAppContext) {
    let panel_instance = ravel_ui::layout::PanelInstanceId(0);
    let (window, project, comp_id, lid) = setup(cx);
    window
        .update(cx, |panel, _window, cx| panel.refresh_values(cx))
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(0.0));
        })
        .unwrap();

    // Behind another tab: nothing is published for this instance.
    set_visible(&[], cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            l.transform.position[0] = AnimationChannel::constant(42.0);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                displayed_float(panel, "position_x"),
                Some(0.0),
                "a hidden panel must not resolve the edit"
            );
        })
        .unwrap();

    // Back at the front. The skipped edit is owed, and this is where it is
    // paid: the epoch was deliberately left unrecorded while hidden.
    set_visible(&[panel_instance], cx);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                displayed_float(panel, "position_x"),
                Some(42.0),
                "returning to the front must show the edit made while hidden"
            );
        })
        .unwrap();
}

/// Moving the playhead updates the displayed value of a keyframed
/// layer channel (previously layer targets skipped playback updates).
#[gpui::test]
fn playback_position_updates_animated_layer_values(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            let mut curve = ravel_core::animation::curve::KeyframeCurve::new();
            curve.insert(
                0,
                0.0,
                ravel_core::animation::interpolation::Interpolation::Linear,
            );
            curve.insert(
                100,
                100.0,
                ravel_core::animation::interpolation::Interpolation::Linear,
            );
            l.transform.position[0] = AnimationChannel::new(ChannelSource::Keyframes(curve));
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    window
        .update(cx, |panel, _window, cx| panel.refresh_values(cx))
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(0.0));
        })
        .unwrap();

    cx.update(|cx| {
        cx.set_global(crate::panels::PlaybackPosition {
            frame: 50,
            fps: ravel_core::types::FrameRate::new(30, 1),
        });
    });

    window
        .update(cx, |panel, _window, _cx| {
            let value = displayed_float(panel, "position_x").expect("position_x field");
            assert!((value - 50.0).abs() < 1e-3, "expected 50.0, got {value}");
        })
        .unwrap();
}

/// Keys `position_x` on layer `lid` as a 0 -> 100 ramp over frames 0..100
/// and parks the playhead at `frame`.
fn ramp_position_x(
    project: &Entity<ProjectState>,
    comp_id: CompId,
    lid: LayerId,
    frame: u64,
    cx: &mut TestAppContext,
) {
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            let mut curve = ravel_core::animation::curve::KeyframeCurve::new();
            let linear = ravel_core::animation::interpolation::Interpolation::Linear;
            curve.insert(0, 0.0, linear);
            curve.insert(100, 100.0, linear);
            l.transform.position[0] = AnimationChannel::new(ChannelSource::Keyframes(curve));
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    set_playback_frame(frame, cx);
}

fn set_playback_frame(frame: u64, cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(crate::panels::PlaybackPosition {
            frame,
            fps: ravel_core::types::FrameRate::new(30, 1),
        });
    });
    cx.run_until_parked();
}

fn layer_position_x_at(
    project: &Entity<ProjectState>,
    comp_id: CompId,
    lid: LayerId,
    frame: u64,
    cx: &mut TestAppContext,
) -> f32 {
    let eval = ravel_core::eval::EvalContext::new(
        frame,
        ravel_core::types::FrameRate::new(30, 1),
        (16, 16),
    );
    layer(project, comp_id, lid, cx).transform.position[0].evaluate(frame as f64, &eval)
}

fn position_x_scrub(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    cx: &mut TestAppContext,
) -> Entity<ScrubInputState> {
    window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "position_x")
                .map(|(_, binding)| binding.state.clone())
                .expect("a scrub widget for position_x")
        })
        .unwrap()
}

/// A value typed while playback runs is keyed at the frame that showed
/// when the field opened, not at the frame playback has reached.
#[gpui::test]
fn a_typed_layer_value_keys_the_frame_the_edit_started_on(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    ramp_position_x(&project, comp_id, lid, 10, cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    let scrub = position_x_scrub(&window, cx);

    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    set_playback_frame(50, cx);
    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| {
                let editor = state.editor().cloned().expect("editor open");
                editor.update(cx, |input, cx| input.set_value("777", window, cx));
                state.commit_edit(cx);
            });
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(layer_position_x_at(&project, comp_id, lid, 10, cx), 777.0);
    assert_eq!(layer_position_x_at(&project, comp_id, lid, 100, cx), 100.0);
    // A key at 50 would pull this off the 10 -> 100 segment's value of
    // 777 -> 100 interpolated: it must still be that ramp.
    let at_50 = layer_position_x_at(&project, comp_id, lid, 50, cx);
    assert!(
        (at_50 - (777.0 + (100.0 - 777.0) * 40.0 / 90.0)).abs() < 1e-2,
        "no key was written at the frame playback moved to: {at_50}"
    );
}

/// Clicking into a scrub field and leaving it during playback writes no
/// key and no undo step.
#[gpui::test]
fn leaving_a_layer_scrub_untouched_during_playback_records_nothing(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    ramp_position_x(&project, comp_id, lid, 10, cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    let scrub = position_x_scrub(&window, cx);
    let before = layer(&project, comp_id, lid, cx);

    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    set_playback_frame(50, cx);
    scrub.update(cx, |state, cx| state.commit_edit(cx));
    cx.run_until_parked();

    assert_eq!(layer(&project, comp_id, lid, cx), before);
    let shown = scrub.read_with(cx, |state, _cx| state.value());
    assert!(
        (shown - 50.0).abs() < 1e-3,
        "the field shows the live value again once the editor closes: {shown}"
    );
}

/// Undoing a panel edit is reflected in the displayed value.
#[gpui::test]
fn undo_refreshes_the_displayed_value(cx: &mut TestAppContext) {
    let (window, project, _comp_id, _lid) = setup(cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change("position_x", PropertyValue::Float(30.0), true, cx);
        })
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(30.0));
        })
        .unwrap();

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(displayed_float(panel, "position_x"), Some(0.0));
        })
        .unwrap();
}

/// Deleting the shown layer leaves the panel in the empty state.
#[gpui::test]
fn deleted_layer_shows_the_empty_state(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    window
        .update(cx, |panel, _window, cx| panel.refresh_values(cx))
        .unwrap();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(!panel.sections.is_empty());
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::remove_layer(project.document(cx), comp_id, lid).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.sections.is_empty());
        })
        .unwrap();
}

// ----- Parent picker (layer-shell-wiring plan, unit 5) ------------------

/// The `parent` row as the panel currently resolves it.
fn parent_row(panel: &PropertiesGpuiPanel) -> (String, Vec<ParamOption>) {
    panel
        .sections
        .iter()
        .flat_map(|section| &section.fields)
        .find_map(|field| match field {
            PropertyField::Enum {
                key,
                value,
                options,
            } if key == "parent" => Some((value.clone(), options.clone())),
            _ => None,
        })
        .expect("the layer sections carry a Parent picker")
}

/// Add a second layer under the shown one, to parent it to.
fn add_sibling(
    project: &Entity<ProjectState>,
    comp_id: CompId,
    name: &str,
    cx: &mut TestAppContext,
) -> LayerId {
    project.update(cx, |project, cx| {
        let lid = LayerId::next();
        let layer = Layer::new(lid, name, network_with_custom_param()).with_time(0, 0, 300);
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        lid
    })
}

/// Picking a parent reaches the document and one undo takes it back —
/// the same granularity as every other shell edit.
#[gpui::test]
fn picking_a_parent_reaches_the_document_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    let other = add_sibling(&project, comp_id, "Parent", cx);
    window
        .update(cx, |panel, _window, cx| panel.refresh_values(cx))
        .unwrap();

    let option = window
        .update(cx, |panel, _window, _cx| {
            let (value, options) = parent_row(panel);
            assert_eq!(value, PARENT_NONE, "the layer starts unparented");
            options
                .into_iter()
                .find(|option| option.value == other.raw().to_string())
                .expect("the sibling is offered as a parent")
                .value
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change("parent", PropertyValue::String(option), true, cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, lid, cx).parent, Some(other));

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        layer(&project, comp_id, lid, cx).parent,
        None,
        "one undo takes the whole re-parenting back"
    );
    project.update(cx, |project, cx| {
        assert!(project.redo(cx));
        assert!(!project.redo(cx), "the edit is one undo step");
    });
    assert_eq!(layer(&project, comp_id, lid, cx).parent, Some(other));
}

/// Clearing the link is one undo step too — "(none)" is an ordinary
/// option of the picker, not a separate gesture.
#[gpui::test]
fn clearing_the_parent_is_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    let other = add_sibling(&project, comp_id, "Parent", cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            l.parent = Some(other)
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change(
                "parent",
                PropertyValue::String(PARENT_NONE.into()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, lid, cx).parent, None);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, lid, cx).parent, Some(other));
}

// ----- Track matte and time remap (layer-shell-wiring plan, units 3) ----

/// Picking a matte source reaches the document in one undo step, and the
/// compiled composition then carries the matte stage and no longer merges
/// the source on its own — the edit changes what is evaluated.
#[gpui::test]
fn picking_a_track_matte_rewires_the_composite_in_one_undo_step(cx: &mut TestAppContext) {
    use ravel_core::composition::TrackMatteKind;
    use ravel_core::composition::compile::{NodeRole, compile_composition, deterministic_node_id};

    let (window, project, comp_id, lid) = setup(cx);
    let source = add_sibling(&project, comp_id, "Matte", cx);
    let compiled = |cx: &mut TestAppContext| {
        let comp = project.read_with(cx, |p, cx| {
            p.document(cx).get_composition(comp_id).unwrap().clone()
        });
        let result = compile_composition(&comp, Graph::new()).unwrap();
        let has = |layer: LayerId, role: NodeRole| {
            result
                .graph
                .node(deterministic_node_id(comp_id, layer, role))
                .is_some()
        };
        (has(lid, NodeRole::Matte), has(source, NodeRole::Merge))
    };
    assert_eq!(
        compiled(cx),
        (false, true),
        "both layers composite at first"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change(
                "track_matte",
                PropertyValue::String(source.raw().to_string()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(
        layer(&project, comp_id, lid, cx)
            .track_matte
            .map(|m| m.layer),
        Some(source)
    );
    assert_eq!(
        compiled(cx),
        (true, false),
        "the layer is matted and the source stopped compositing"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.apply_layer_change(
                "track_matte_kind",
                PropertyValue::String(ravel_ui::properties::layer::MATTE_LUMA_INVERTED.into()),
                true,
                cx,
            );
        })
        .unwrap();
    assert_eq!(
        layer(&project, comp_id, lid, cx)
            .track_matte
            .map(|m| m.kind),
        Some(TrackMatteKind::LumaInverted)
    );

    // Each edit is one undo step: kind, then source.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        layer(&project, comp_id, lid, cx)
            .track_matte
            .map(|m| m.kind),
        Some(TrackMatteKind::Alpha)
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, lid, cx).track_matte, None);
    assert_eq!(compiled(cx), (false, true));
}

/// The Time Remap switch is one undo step each way, and switching on does
/// not change the layer's timing: the starting remap is the identity.
#[gpui::test]
fn the_time_remap_switch_is_one_undo_step_and_starts_as_an_identity(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    let toggle =
        |on: bool, window: &gpui::WindowHandle<PropertiesGpuiPanel>, cx: &mut TestAppContext| {
            window
                .update(cx, |panel, _window, cx| {
                    panel.apply_layer_change("time_remap", PropertyValue::Bool(on), true, cx);
                })
                .unwrap();
        };

    toggle(true, &window, cx);
    let on = layer(&project, comp_id, lid, cx);
    let remap = on.time_remap.as_ref().expect("the remap is on");
    let eval =
        ravel_core::eval::EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (16, 16));
    for frame in [0.0, 100.5, 299.0] {
        assert!(
            (f64::from(remap.evaluate(frame, &eval)) - frame).abs() < 1e-3,
            "frame {frame}"
        );
    }

    toggle(false, &window, cx);
    assert_eq!(layer(&project, comp_id, lid, cx).time_remap, None);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(layer(&project, comp_id, lid, cx).time_remap.is_some());
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, lid, cx).time_remap, None);
}

/// A layer never offers itself or one of its descendants as a parent: the
/// picker is what keeps a parenting cycle out of the document.
#[gpui::test]
fn the_picker_omits_the_candidates_that_would_close_a_cycle(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    let child = add_sibling(&project, comp_id, "Child", cx);
    let grandchild = add_sibling(&project, comp_id, "Grandchild", cx);
    let free = add_sibling(&project, comp_id, "Free", cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, child, |l| {
            l.parent = Some(lid)
        })
        .unwrap();
        let doc = update_layer(&doc, comp_id, grandchild, |l| l.parent = Some(child)).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.refresh_values(cx);
            let (_, options) = parent_row(panel);
            let offered: Vec<&str> = options.iter().map(|option| option.value.as_str()).collect();
            assert_eq!(
                offered,
                [PARENT_NONE, &free.raw().to_string()],
                "only (none) and the unrelated layer: {options:?}"
            );
        })
        .unwrap();
}

/// The picker's options come from the document, so a change to the stack
/// restocks the Select. A widget left holding the old list would offer —
/// and then write — a layer id that is no longer there.
#[gpui::test]
fn a_change_to_the_stack_restocks_the_parent_picker(cx: &mut TestAppContext) {
    /// Identity of the picker's Select widget: a rebuild replaces the
    /// entity, an in-place value refresh keeps it.
    fn select_id(panel: &PropertiesGpuiPanel) -> gpui::EntityId {
        panel
            .fields
            .selects
            .iter()
            .find(|(key, _)| key == "parent")
            .map(|(_, binding)| binding.state.entity_id())
            .expect("the Parent picker has a Select")
    }

    let (window, project, comp_id, _lid) = setup(cx);
    let before = window
        .update(cx, |panel, window, cx| {
            panel.rebuild_widgets(window, cx);
            assert_eq!(
                parent_row(panel).1,
                [ParamOption::fixed(PARENT_NONE)],
                "nothing to parent to"
            );
            select_id(panel)
        })
        .unwrap();

    let other = add_sibling(&project, comp_id, "Parent", cx);
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            let (_, options) = parent_row(panel);
            assert_eq!(options.len(), 2);
            assert_eq!(options[1].value, other.raw().to_string());
            assert_ne!(
                select_id(panel),
                before,
                "the Select is rebuilt from the new option list — an in-place \
                 value refresh cannot restock it"
            );
        })
        .unwrap();
}

/// An enum's options are part of its field shape: they come from the
/// document for the Parent and audio-stream pickers, and only a rebuild
/// can restock the widget built from them.
#[test]
fn an_enum_field_shape_covers_its_options() {
    let picker = |options: &[ParamOption]| PropertyField::Enum {
        key: "parent".into(),
        value: PARENT_NONE.into(),
        options: options.to_vec(),
    };
    let none = ParamOption::fixed(PARENT_NONE);
    let second = ParamOption::new("2", "2. L");
    let renamed = ParamOption::new("2", "2. Renamed");
    assert_eq!(
        field_shape_key(&picker(&[none.clone(), second.clone()])),
        field_shape_key(&picker(&[none.clone(), second.clone()])),
    );
    assert_ne!(
        field_shape_key(&picker(std::slice::from_ref(&none))),
        field_shape_key(&picker(&[none.clone(), second.clone()])),
    );
    assert_ne!(
        field_shape_key(&picker(&[none.clone(), second])),
        field_shape_key(&picker(&[none, renamed])),
        "a renamed layer is a new option list even at the same layer id"
    );
}

/// Deleting the parent leaves the child unparented rather than holding a
/// layer id the composition no longer has.
#[gpui::test]
fn deleting_the_parent_layer_unparents_the_child(cx: &mut TestAppContext) {
    let (window, project, comp_id, lid) = setup(cx);
    let other = add_sibling(&project, comp_id, "Parent", cx);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, lid, |l| {
            l.parent = Some(other)
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::remove_layer(project.document(cx), comp_id, other).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    assert_eq!(layer(&project, comp_id, lid, cx).parent, None);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(parent_row(panel).0, PARENT_NONE);
        })
        .unwrap();

    // Undo restores both the layer and the link it carried.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, lid, cx).parent, Some(other));
}

// ----- inline curve editor (properties parameter-editor plan, unit 2) ---

/// A node with two curve parameters, so expansion can be shown to be
/// per-row rather than exclusive.
fn curve_node() -> Node {
    Node::new(NodeId::next(), "test")
        .with_param("amount", ParameterValue::Float(1.0))
        .with_param(
            "points",
            ParameterValue::Curve(CurveParam::linear([(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)])),
        )
        .with_param(
            "shape",
            ParameterValue::Curve(CurveParam::linear([(0.0, 1.0), (1.0, 0.0)])),
        )
}

/// Widget size the headless curve gestures below are expressed in.
const CURVE_TEST_SIZE: (f32, f32) = (200.0, 100.0);

fn curve_editor_state(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    cx: &mut TestAppContext,
) -> Entity<ParamCurveEditorState> {
    window
        .update(cx, |panel, _window, _cx| {
            panel
                .fields
                .curves
                .iter()
                .find(|(k, _)| k == key)
                .unwrap_or_else(|| panic!("{key} has no curve editor"))
                .1
                .state
                .clone()
        })
        .unwrap()
}

/// The stored curve of a node parameter, or `None` once the node is gone.
fn node_curve(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> Option<CurveParam> {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .and_then(|graph| graph.node(node_id))
            .and_then(|node| node.parameters.iter().find(|param| param.key == key))
            .and_then(|param| match &param.value {
                ParameterValue::Curve(curve) => Some(curve.clone()),
                _ => None,
            })
    })
}

/// Widget position of a data point inside the row's editor.
fn curve_widget_pos(
    state: &Entity<ParamCurveEditorState>,
    x: f32,
    y: f32,
    cx: &mut TestAppContext,
) -> ravel_widgets::curve_editor::CurvePoint {
    state.read_with(cx, |state, _cx| {
        ravel_widgets::param_curve_editor::transform_for(state.view(), CURVE_TEST_SIZE)
            .data_to_widget(ravel_widgets::curve_editor::CurvePoint::new(
                x as f64, y as f64,
            ))
    })
}

/// A folded parameter group is remembered under `(type_key, group)` — not
/// per node — and unfolding forgets it again. The project save path reads
/// the same global into `ui_state.json`, which is what carries the fold
/// across a restart; the default (nothing recorded) is all-expanded.
///
/// Sections that are not parameter groups (the info section here) are
/// never recorded: they have no fold identity, so a click that reports
/// them closed must not put anything in the set.
#[gpui::test]
fn folding_a_parameter_group_records_it_by_node_type(cx: &mut TestAppContext) {
    let mut registry = ravel_core::registry::NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut registry);
    let node = registry
        .create_node("scatter.grid", NodeId::next())
        .expect("scatter.grid is registered");
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, node.clone());

    window
        .update(cx, |panel, _window, cx| {
            let groups = ravel_ui::properties::node::param_group_titles(&node, &panel.registry);
            assert_eq!(
                groups.iter().map(|(g, _)| g.as_str()).collect::<Vec<_>>(),
                vec!["layout", "source", "transform"],
                "scatter.grid declares its own groups, leaves nothing \
                 ungrouped, and carries the transform section last"
            );
            // The fold identity of each section, from the same helper
            // `render` uses. Only the parameter sections have one.
            let keys = param_group_keys(&node, &panel.registry, &panel.sections);
            assert_eq!(
                keys.iter().filter(|key| key.is_some()).count(),
                3,
                "the info and ports sections are not foldable"
            );
            let source = keys
                .iter()
                .position(|key| key.as_ref().is_some_and(|(_, g)| g == "source"))
                .expect("the Source section is foldable");

            assert!(
                crate::panels::collapsed_param_groups(cx).is_empty(),
                "nothing is folded before the first click"
            );

            // Every section open but Source — and the info section
            // reported closed too, which must record nothing.
            let open: Vec<usize> = (0..keys.len()).filter(|i| *i != source).collect();
            panel.apply_param_group_folds(&keys, &open, cx);
            assert!(crate::panels::is_param_group_collapsed(
                "scatter.grid",
                "source",
                cx
            ));
            assert!(!crate::panels::is_param_group_collapsed(
                "scatter.grid",
                "layout",
                cx
            ));
            assert_eq!(
                crate::panels::collapsed_param_groups(cx).len(),
                1,
                "only the parameter group is recorded"
            );

            // Unfolding it forgets the entry rather than storing "open".
            let open: Vec<usize> = (0..keys.len()).collect();
            panel.apply_param_group_folds(&keys, &open, cx);
            assert!(crate::panels::collapsed_param_groups(cx).is_empty());
        })
        .unwrap();
}

/// Curve parameters reach the panel as curve rows with a curve editor
/// bound to each, and rows expand independently — a curve is compared
/// against its neighbours, so expansion is not an exclusive accordion.
#[gpui::test]
fn curve_rows_expand_independently(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, curve_node());

    window
        .update(cx, |panel, _window, cx| {
            let keys: Vec<&str> = panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .filter_map(|field| match field {
                    PropertyField::Curve { key, .. } => Some(key.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(keys, vec!["points", "shape"]);
            assert_eq!(panel.fields.curves.len(), 2, "one editor per curve row");

            assert!(!panel.is_row_expanded("points"));
            panel.toggle_row_expanded("points", cx);
            panel.toggle_row_expanded("shape", cx);
            assert!(panel.is_row_expanded("points"));
            assert!(
                panel.is_row_expanded("shape"),
                "expanding one row must not collapse the other"
            );

            panel.toggle_row_expanded("points", cx);
            assert!(!panel.is_row_expanded("points"));
            assert!(panel.is_row_expanded("shape"));
        })
        .unwrap();
}

/// Expanding and collapsing is view state: it changes no value and pushes
/// nothing onto the undo stack — the first undo still reaches the commit
/// that added the node.
#[gpui::test]
fn expanding_a_curve_row_changes_no_value_and_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let before = node_curve(&project, &path, node_id, "points", cx).expect("curve parameter");

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("points", cx);
            panel.toggle_row_expanded("shape", cx);
            panel.toggle_row_expanded("shape", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_curve(&project, &path, node_id, "points", cx).as_ref(),
        Some(&before),
        "expansion must not touch the value"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        node_curve(&project, &path, node_id, "points", cx).is_none(),
        "the first undo reached the node's own commit, so no expansion \
         step was pushed in between"
    );
}

/// Dragging a control point applies live and commits once: one gesture,
/// one Document undo step.
#[gpui::test]
fn dragging_a_curve_point_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let original = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("points", cx)
        })
        .unwrap();

    let state = curve_editor_state(&window, "points", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });
    let start = curve_widget_pos(&state, 0.5, 0.5, cx);
    let mid = curve_widget_pos(&state, 0.5, 0.7, cx);
    let end = curve_widget_pos(&state, 0.5, 0.9, cx);

    state.update(cx, |state, cx| {
        state.pointer_down(start, 1, cx);
        state.drag_to(mid, cx);
    });
    cx.run_until_parked();
    let live = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    assert!(
        (live.evaluate(0.5) - 0.7).abs() < 1e-3,
        "the live drag applies to the document: {live:?}"
    );

    state.update(cx, |state, cx| {
        state.drag_to(end, cx);
        state.end_drag(cx);
    });
    cx.run_until_parked();
    let committed = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    assert!(
        (committed.evaluate(0.5) - 0.9).abs() < 1e-3,
        "{committed:?}"
    );

    // One undo for the whole gesture, and it really committed (only a
    // committed step can be redone).
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_curve(&project, &path, node_id, "points", cx).as_ref(),
        Some(&original)
    );
    // Undo restored the value without touching the view: the row the
    // gesture was made in is still open.
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.is_row_expanded("points"));
        })
        .unwrap();
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!(
        (node_curve(&project, &path, node_id, "points", cx)
            .expect("curve")
            .evaluate(0.5)
            - 0.9)
            .abs()
            < 1e-3
    );
}

/// A curve drag is an edit gesture like any other: the target switch ends
/// it on the row it started on instead of letting its `Commit` land after
/// the panel has moved on (and, before that, instead of dropping it).
#[gpui::test]
fn a_curve_drag_commits_on_the_target_it_started_on(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let original = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("points", cx)
        })
        .unwrap();

    let state = curve_editor_state(&window, "points", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });
    let start = curve_widget_pos(&state, 0.5, 0.5, cx);
    let end = curve_widget_pos(&state, 0.5, 0.9, cx);
    state.update(cx, |state, cx| {
        state.pointer_down(start, 1, cx);
        state.drag_to(end, cx);
    });
    cx.run_until_parked();
    window
        .read_with(cx, |panel, cx| assert!(panel.gesture_in_flight(cx)))
        .unwrap();

    // Another target is selected with the pointer still down.
    cx.update(|cx| {
        super::super::set_properties_target(
            PropertiesTarget::Composition { comp_id: path.comp },
            cx,
        );
    });
    cx.run_until_parked();
    state.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    let curve = |cx: &mut TestAppContext| {
        node_curve(&project, &path, node_id, "points", cx).expect("curve")
    };
    assert!(
        (curve(cx).evaluate(0.5) - 0.9).abs() < 1e-3,
        "{:?}",
        curve(cx)
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(curve(cx), original);
    // Only a committed step can be redone.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!((curve(cx).evaluate(0.5) - 0.9).abs() < 1e-3);
}

/// A curve row removed while its point is being dragged cannot deliver a
/// release. The panel ends the old editor before rebuilding and keeps one
/// undo step for the gesture.
#[gpui::test]
fn a_curve_drag_ends_before_rebuild_when_its_row_disappears(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("points", cx)
        })
        .unwrap();
    let state = curve_editor_state(&window, "points", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });
    let start = curve_widget_pos(&state, 0.5, 0.5, cx);
    let end = curve_widget_pos(&state, 0.5, 0.8, cx);
    state.update(cx, |state, cx| {
        state.pointer_down(start, 1, cx);
        state.drag_to(end, cx);
    });
    cx.run_until_parked();

    apply_document(
        &project,
        document_without_node(&project, &path, node_id, cx),
        cx,
    );
    cx.run_until_parked();

    window
        .read_with(cx, |panel, cx| {
            assert!(!panel.gesture_in_flight(cx));
            assert!(!panel.needs_rebuild);
            assert!(
                panel.fields.curves.is_empty(),
                "the removed editor was dropped"
            );
        })
        .unwrap();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(node_curve(&project, &path, node_id, "points", cx).is_some());
}

/// The selected point's value fields write through to the Document with
/// the usual gesture granularity: live changes apply, the commit records
/// one undo step.
#[gpui::test]
fn editing_the_selected_point_numerically_reaches_the_document(cx: &mut TestAppContext) {
    use ravel_widgets::param_curve_editor::PointAxis;
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let original = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    let state = curve_editor_state(&window, "points", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });

    let pointer = curve_widget_pos(&state, 0.5, 0.5, cx);
    state.update(cx, |state, cx| {
        state.pointer_down(pointer, 1, cx);
        state.end_drag(cx);
        assert!(state.selected_point().is_some(), "the point is selected");
        state.set_selected_component(PointAxis::Output, 0.9, false, cx);
        state.set_selected_component(PointAxis::Output, 0.75, true, cx);
    });
    cx.run_until_parked();

    let edited = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    assert!((edited.evaluate(0.5) - 0.75).abs() < 1e-4, "{edited:?}");
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_curve(&project, &path, node_id, "points", cx).as_ref(),
        Some(&original),
        "one undo step for the whole edit"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
}

/// Zooming and fitting the editor's view is view state: it changes no
/// value and records no undo step.
#[gpui::test]
fn changing_the_curve_view_range_never_touches_the_document(cx: &mut TestAppContext) {
    use ravel_widgets::param_curve_editor::ViewPoint;
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let before = node_curve(&project, &path, node_id, "points", cx).expect("curve");
    let state = curve_editor_state(&window, "points", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });

    state.update(cx, |state, cx| {
        state.zoom(2.0, false, ViewPoint::new(100.0, 50.0), cx);
        state.zoom(1.0, true, ViewPoint::new(100.0, 50.0), cx);
        state.fit(cx);
    });
    cx.run_until_parked();

    assert_eq!(
        node_curve(&project, &path, node_id, "points", cx).as_ref(),
        Some(&before)
    );
    // The first undo still reaches the commit that added the node, so no
    // view change was pushed in between.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(node_curve(&project, &path, node_id, "points", cx).is_none());
}

/// Adding and removing a point each reach the document as their own undo
/// step.
#[gpui::test]
fn adding_and_removing_curve_points_reach_the_document(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, curve_node());
    let state = curve_editor_state(&window, "shape", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), CURVE_TEST_SIZE)
    });
    assert_eq!(
        node_curve(&project, &path, node_id, "shape", cx)
            .expect("curve")
            .len(),
        2
    );

    // A double-click on empty space adds a point where the pointer is.
    let empty = curve_widget_pos(&state, 0.25, 0.9, cx);
    state.update(cx, |state, cx| state.pointer_down(empty, 2, cx));
    cx.run_until_parked();
    let added = node_curve(&project, &path, node_id, "shape", cx).expect("curve");
    assert_eq!(added.len(), 3);
    assert!((added.evaluate(0.25) - 0.9).abs() < 1e-3, "{added:?}");

    // A double-click on that point removes it again.
    let point = curve_widget_pos(&state, 0.25, 0.9, cx);
    state.update(cx, |state, cx| state.pointer_down(point, 2, cx));
    cx.run_until_parked();
    assert_eq!(
        node_curve(&project, &path, node_id, "shape", cx)
            .expect("curve")
            .len(),
        2
    );

    // Two edits, two undo steps.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_curve(&project, &path, node_id, "shape", cx)
            .expect("curve")
            .len(),
        3
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_curve(&project, &path, node_id, "shape", cx)
            .expect("curve")
            .len(),
        2
    );
}

/// Expansion belongs to the target the panel is showing: selecting
/// another node collapses the rows, and coming back shows them collapsed
/// (a bare key like `points` says nothing about the node it came from).
#[gpui::test]
fn switching_the_target_collapses_curve_rows(cx: &mut TestAppContext) {
    let (window, _editor, _project, path, node_id) = setup_target_for_node(cx, curve_node());
    let target = PropertiesTarget::Nodes {
        network: path.clone(),
        ids: vec![node_id],
    };
    cx.update(|cx| super::super::set_properties_target(target.clone(), cx));
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("points", cx);
            assert!(panel.is_row_expanded("points"));
        })
        .unwrap();

    // Selecting the layer instead, then this node again.
    cx.update(|cx| super::super::set_properties_target(PropertiesTarget::Empty, cx));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(!panel.is_row_expanded("points"));
        })
        .unwrap();
    cx.update(|cx| super::super::set_properties_target(target, cx));
    window
        .update(cx, |panel, window, cx| {
            panel.rebuild_widgets(window, cx);
            assert!(
                !panel.is_row_expanded("points"),
                "returning to the node shows the row collapsed"
            );
            assert_eq!(panel.fields.curves.len(), 2, "the editors are rebuilt");
        })
        .unwrap();
}

// ----- inline gradient editor (properties parameter-editor plan, unit 4)

/// A node with a curve *and* a ramp, so the two row kinds can be shown to
/// share one expansion behaviour.
fn ramp_node() -> Node {
    use ravel_core::param_ramp::RampParam;
    Node::new(NodeId::next(), "test")
        .with_param(
            "points",
            ParameterValue::Curve(CurveParam::linear([(0.0, 0.0), (1.0, 1.0)])),
        )
        .with_param(
            "stops",
            ParameterValue::Ramp(RampParam::linear([
                (0.0, ravel_core::types::Color::BLACK),
                (1.0, ravel_core::types::Color::WHITE),
            ])),
        )
}

/// Widget size the headless ramp gestures below are expressed in: 200 px
/// wide, so one ramp position unit is 200 px.
const RAMP_TEST_SIZE: (f32, f32) = (200.0, 60.0);

fn ramp_editor_state(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    cx: &mut TestAppContext,
) -> Entity<ParamRampEditorState> {
    window
        .update(cx, |panel, _window, _cx| {
            panel
                .fields
                .ramps
                .iter()
                .find(|(k, _)| k == key)
                .unwrap_or_else(|| panic!("{key} has no ramp editor"))
                .1
                .state
                .clone()
        })
        .unwrap()
}

fn ramp_picker(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    cx: &mut TestAppContext,
) -> Entity<ColorPickerState> {
    window
        .update(cx, |panel, _window, _cx| {
            panel
                .fields
                .ramps
                .iter()
                .find(|(k, _)| k == key)
                .expect("ramp binding")
                .1
                .picker
                .clone()
        })
        .unwrap()
}

/// The stored ramp of a node parameter, or `None` once the node is gone.
fn node_ramp(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> Option<ravel_core::param_ramp::RampParam> {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .and_then(|graph| graph.node(node_id))
            .and_then(|node| node.parameters.iter().find(|param| param.key == key))
            .and_then(|param| match &param.value {
                ParameterValue::Ramp(ramp) => Some(ramp.clone()),
                _ => None,
            })
    })
}

/// A ramp parameter reaches the panel as a ramp row with an editor bound
/// to it, and it expands through the *same* state a curve row uses: both
/// can be open at once, and neither closes the other. This is the unit 4
/// completion criterion "the expansion behaviour matches unit 2" — they
/// match because there is one implementation, not two.
#[gpui::test]
fn ramp_rows_expand_through_the_same_state_as_curve_rows(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, ramp_node());

    window
        .update(cx, |panel, _window, cx| {
            let kinds: Vec<&str> = panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .filter_map(|field| match field {
                    PropertyField::Curve { key, .. } | PropertyField::Ramp { key, .. } => {
                        Some(key.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(kinds, vec!["points", "stops"]);
            assert_eq!(panel.fields.ramps.len(), 1, "one editor per ramp row");

            assert!(!panel.is_row_expanded("stops"));
            panel.toggle_row_expanded("stops", cx);
            panel.toggle_row_expanded("points", cx);
            assert!(panel.is_row_expanded("stops"));
            assert!(
                panel.is_row_expanded("points"),
                "expanding a ramp must not collapse a curve"
            );

            // The height drag is the same state too.
            assert_eq!(panel.row_height("stops"), INLINE_EDITOR_HEIGHT);
            panel.begin_row_resize("stops".to_string(), 0.0);
            panel.row_resize_to(40.0, cx);
            panel.end_row_resize();
            assert_eq!(panel.row_height("stops"), INLINE_EDITOR_HEIGHT + 40.0);
            assert_eq!(
                panel.row_height("points"),
                INLINE_EDITOR_HEIGHT,
                "each row keeps its own height"
            );

            panel.toggle_row_expanded("stops", cx);
            assert!(!panel.is_row_expanded("stops"));
            assert!(panel.is_row_expanded("points"));
        })
        .unwrap();
}

/// Losing the left button during an inline-editor resize clears the
/// resize state, so later drag moves cannot keep changing its height.
#[gpui::test]
fn losing_the_button_ends_an_inline_editor_resize(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, ramp_node());
    window
        .update(cx, |panel, _window, cx| {
            panel.begin_row_resize("stops".into(), 10.0);
            panel.row_resize_to(50.0, cx);
            let height = panel.row_height("stops");
            assert!(panel.row_layout.resize.is_some());

            panel.end_row_resize_without_pointer();
            assert!(panel.row_layout.resize.is_none());
            panel.row_resize_to(500.0, cx);
            assert_eq!(panel.row_height("stops"), height);
        })
        .unwrap();
}

/// Expanding and collapsing a ramp row is view state: it changes no value
/// and pushes nothing onto the undo stack.
#[gpui::test]
fn expanding_a_ramp_row_changes_no_value_and_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let before = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp parameter");

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("stops", cx);
            panel.toggle_row_expanded("stops", cx);
            panel.toggle_row_expanded("stops", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx).as_ref(),
        Some(&before),
        "expansion must not touch the value"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        node_ramp(&project, &path, node_id, "stops", cx).is_none(),
        "the first undo reached the node's own commit, so no expansion \
         step was pushed in between"
    );
}

/// Dragging a stop applies live and commits once: one gesture, one
/// Document undo step — and the stop never leaves the `0..=1` band.
#[gpui::test]
fn dragging_a_ramp_stop_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let original = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_expanded("stops", cx)
        })
        .unwrap();

    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });

    // Grab the stop at 0 and drag it right, then far past the band's end.
    state.update(cx, |state, cx| {
        state.pointer_down(0.0, 1, cx);
        state.drag_to(40.0, cx);
    });
    cx.run_until_parked();
    let live = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert!(
        (live.stops()[0].position - 0.2).abs() < 1e-3,
        "the live drag applies to the document: {live:?}"
    );

    state.update(cx, |state, cx| {
        state.drag_to(10_000.0, cx);
        state.end_drag(cx);
    });
    cx.run_until_parked();
    let committed = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert_eq!(committed.len(), 2, "no stop was merged away");
    assert!(
        committed
            .stops()
            .iter()
            .all(|stop| (0.0..=1.0).contains(&stop.position)),
        "a stop cannot leave the band: {committed:?}"
    );

    // One undo for the whole gesture, and it really committed (only a
    // committed step can be redone).
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx).as_ref(),
        Some(&original)
    );
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.is_row_expanded("stops"), "undo left the view alone");
        })
        .unwrap();
    project.update(cx, |project, cx| assert!(project.redo(cx)));
}

/// A ramp drag is an edit gesture like any other: the target switch ends
/// it on the row it started on rather than dropping its undo step.
#[gpui::test]
fn a_ramp_drag_commits_on_the_target_it_started_on(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let original = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });
    state.update(cx, |state, cx| {
        state.pointer_down(0.0, 1, cx);
        state.drag_to(60.0, cx);
    });
    cx.run_until_parked();
    window
        .read_with(cx, |panel, cx| assert!(panel.gesture_in_flight(cx)))
        .unwrap();

    cx.update(|cx| {
        super::super::set_properties_target(
            PropertiesTarget::Composition { comp_id: path.comp },
            cx,
        );
    });
    cx.run_until_parked();

    let moved = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert!((moved.stops()[0].position - 0.3).abs() < 1e-3, "{moved:?}");
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx).as_ref(),
        Some(&original)
    );
    // Only a committed step can be redone.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
}

/// A ramp row removed while a stop is being dragged cannot deliver a
/// release. The panel ends the old editor before rebuilding and keeps one
/// undo step for the gesture.
#[gpui::test]
fn a_ramp_drag_ends_before_rebuild_when_its_row_disappears(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });
    state.update(cx, |state, cx| {
        state.pointer_down(0.0, 1, cx);
        state.drag_to(60.0, cx);
    });
    cx.run_until_parked();

    apply_document(
        &project,
        document_without_node(&project, &path, node_id, cx),
        cx,
    );
    cx.run_until_parked();

    window
        .read_with(cx, |panel, cx| {
            assert!(!panel.gesture_in_flight(cx));
            assert!(!panel.needs_rebuild);
            assert!(
                panel.fields.ramps.is_empty(),
                "the removed editor was dropped"
            );
        })
        .unwrap();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(node_ramp(&project, &path, node_id, "stops", cx).is_some());
}

/// Adding and removing a stop each reach the document as their own undo
/// step, and the last stop is never removed.
#[gpui::test]
fn adding_and_removing_ramp_stops_reach_the_document(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .len(),
        2
    );

    // A double-click on empty band adds a stop where the pointer is.
    state.update(cx, |state, cx| state.pointer_down(100.0, 2, cx));
    cx.run_until_parked();
    let added = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert_eq!(added.len(), 3);
    assert!((added.stops()[1].position - 0.5).abs() < 1e-3, "{added:?}");

    // A double-click on that stop removes it again.
    state.update(cx, |state, cx| state.pointer_down(100.0, 2, cx));
    cx.run_until_parked();
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .len(),
        2
    );

    // Two edits, two undo steps.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .len(),
        3
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .len(),
        2
    );
}

/// The floor is one stop, not two: a one-stop ramp is a legitimate flat
/// colour, but a ramp with none has no colour to evaluate.
#[gpui::test]
fn the_last_ramp_stop_cannot_be_removed(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });

    state.update(cx, |state, cx| state.pointer_down(0.0, 2, cx));
    cx.run_until_parked();
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .len(),
        1
    );

    state.update(cx, |state, cx| state.pointer_down(200.0, 2, cx));
    cx.run_until_parked();
    let ramp = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert_eq!(ramp.len(), 1, "the last stop stays: {ramp:?}");
    assert_eq!(
        ramp.evaluate(0.5),
        ravel_core::types::Color::WHITE,
        "and it still answers everywhere"
    );
}

/// The picker beside the editor recolours the *selected* stop and reaches
/// the document through the same debounced commit a Color row uses: one
/// gesture, one undo step.
#[gpui::test]
fn recolouring_the_selected_stop_reaches_the_document_once(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let original = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    let state = ramp_editor_state(&window, "stops", cx);
    state.read_with(cx, |state, _cx| {
        state.set_bounds_for_tests((0.0, 0.0), RAMP_TEST_SIZE)
    });
    let picker = ramp_picker(&window, "stops", cx);

    // Nothing is selected yet, so a picker change edits nothing.
    picker.update(cx, |_, cx| {
        cx.emit(ColorPickerEvent::Change(Some(gpui::red())));
    });
    cx.run_until_parked();
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx).as_ref(),
        Some(&original),
        "a picker with no selected stop edits nothing"
    );

    // Select the stop at 1.0 (white) and drive the picker.
    state.update(cx, |state, cx| {
        state.pointer_down(200.0, 1, cx);
        state.end_drag(cx);
    });
    // Mid grey, not a primary: `r > b` holds for pure red whether or not
    // the display encoding is undone, so a primary cannot tell a working
    // conversion from a missing one. Half-way in display light is about
    // 0.21 linear, and the stored stop is linear (`CM-2`).
    let picked = gpui::rgb_to_hsla(gpui::Rgba::new(0.5, 0.5, 0.5, 1.0));
    let rgba = gpui::hsla_to_rgba(picked);
    let expected =
        ColorSpace::DISPLAY.to_linear([rgba.color.red, rgba.color.green, rgba.color.blue])[0];
    for _ in 0..3 {
        picker.update(cx, |_, cx| {
            cx.emit(ColorPickerEvent::Change(Some(picked)));
        });
    }
    cx.run_until_parked();
    let live = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert!(
        (live.evaluate(1.0).r - expected).abs() < 1e-3,
        "the live change applied in linear light: {live:?} vs {expected}"
    );
    assert_eq!(live.evaluate(0.0), original.evaluate(0.0), "only one stop");

    cx.executor().advance_clock(COLOR_COMMIT_QUIET * 2);
    cx.run_until_parked();
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx).as_ref(),
        Some(&original),
        "the whole picker gesture is one undo step"
    );
    project.update(cx, |project, cx| {
        assert!(project.redo(cx));
        assert!(!project.redo(cx), "there is no second step behind it");
    });
}

/// Switching the interpolation is one click, one undo step, and it keeps
/// the stops it was switched over.
#[gpui::test]
fn switching_the_ramp_interpolation_reaches_the_document(cx: &mut TestAppContext) {
    use ravel_core::param_ramp::RampInterpolation;
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, ramp_node());
    let state = ramp_editor_state(&window, "stops", cx);
    state.update(cx, |state, cx| {
        state.set_interpolation(RampInterpolation::Constant, cx)
    });
    cx.run_until_parked();
    let edited = node_ramp(&project, &path, node_id, "stops", cx).expect("ramp");
    assert_eq!(edited.interpolation(), RampInterpolation::Constant);
    assert_eq!(edited.len(), 2);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        node_ramp(&project, &path, node_id, "stops", cx)
            .expect("ramp")
            .interpolation(),
        RampInterpolation::Linear
    );
}

/// Selecting the In node shows its whole interface, the shell's ports
/// marked apart from the user's (REQ-LAYER-002).
#[gpui::test]
fn the_ports_section_separates_builtin_and_custom_ports(cx: &mut TestAppContext) {
    let (properties, _project, _path, _in_id) = setup_in_node_target(cx);
    assert_eq!(
        port_rows(&properties, cx),
        vec![
            (
                net::PORT_BASE_GEOMETRY.to_string(),
                Some(CustomPortType::Geometry),
                true
            ),
            (
                net::PORT_TIME.to_string(),
                Some(CustomPortType::Float),
                true
            ),
            ("amount".to_string(), Some(CustomPortType::Float), false),
            ("tint".to_string(), Some(CustomPortType::Color), false),
        ]
    );
}

/// Add → retype → reorder → remove, each driven from the Ports section
/// and each landing as exactly one Document undo step: undoing back
/// through the four returns the list it had before each one.
#[gpui::test]
fn each_port_edit_is_one_undo_step(cx: &mut TestAppContext) {
    let (properties, project, _path, _in_id) = setup_in_node_target(cx);
    let mut history = vec![port_rows(&properties, cx)];

    // Add: the trailing row's name plus the type its Select shows
    // (the first the context offers, Float at a layer root).
    let add_name = properties
        .update(cx, |panel, _window, _cx| {
            panel.ports.add.as_ref().expect("an add row").name.clone()
        })
        .unwrap();
    properties
        .update(cx, |_panel, window, cx| {
            add_name.update(cx, |state, cx| state.set_value("gain", window, cx));
        })
        .unwrap();
    properties
        .update(cx, |panel, _window, cx| panel.add_port(cx))
        .unwrap();
    cx.run_until_parked();
    history.push(port_rows(&properties, cx));
    assert_eq!(
        history.last().unwrap().last(),
        Some(&("gain".to_string(), Some(CustomPortType::Float), false))
    );

    // Retype: the Select hands back its translated label, which the
    // panel maps back to the type.
    properties
        .update(cx, |panel, _window, cx| {
            panel.retype_port("gain", &port_type_label(Some(CustomPortType::Vec2)), cx);
        })
        .unwrap();
    cx.run_until_parked();
    history.push(port_rows(&properties, cx));
    assert_eq!(
        history.last().unwrap().last(),
        Some(&("gain".to_string(), Some(CustomPortType::Vec2), false))
    );

    // Reorder: one slot earlier, past `tint` but never past the shell's.
    properties
        .update(cx, |panel, _window, cx| panel.move_port("gain", -1, cx))
        .unwrap();
    cx.run_until_parked();
    history.push(port_rows(&properties, cx));
    assert_eq!(
        history
            .last()
            .unwrap()
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect::<Vec<_>>(),
        vec![
            net::PORT_BASE_GEOMETRY,
            net::PORT_TIME,
            "amount",
            "gain",
            "tint"
        ]
    );

    // Remove.
    properties
        .update(cx, |panel, _window, cx| panel.remove_port("gain", cx))
        .unwrap();
    cx.run_until_parked();
    history.push(port_rows(&properties, cx));
    assert!(
        history
            .last()
            .unwrap()
            .iter()
            .all(|(name, _, _)| name != "gain")
    );

    while history.len() > 1 {
        let expected = history[history.len() - 2].clone();
        project.update(cx, |project, cx| assert!(project.undo(cx)));
        assert_eq!(
            port_rows(&properties, cx),
            expected,
            "edit {} is a single undo step",
            history.len() - 1
        );
        history.pop();
    }
}

/// Selects a `layer.info` node in a layer network and returns the
/// Properties panel bound to it, with the node editor its port edits
/// route through already open on the same network.
fn setup_info_node_target(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<PropertiesGpuiPanel>,
    Entity<ProjectState>,
    ravel_ui::document::NetworkPath,
    NodeId,
) {
    let mut registry = ravel_core::registry::NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut registry);
    let info_id = NodeId::next();
    let info = registry
        .create_node("layer.info", info_id)
        .expect("layer.info is registered");
    let network = network_with_custom_param().add_node(info).unwrap();

    let (properties, project, comp_id, lid) = setup_with_network(cx, network);
    let path = ravel_ui::document::NetworkPath::layer(comp_id, lid);
    let target_path = path.clone();
    cx.update(|cx| {
        super::super::set_canvas_selection(Some(path.clone()), [info_id].into_iter().collect(), cx);
    });
    let editor = cx.add_window(|window, cx| {
        super::super::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });
    editor
        .update(cx, |panel, _window, cx| {
            panel.open_network(path.clone(), cx);
        })
        .unwrap();
    properties
        .update(cx, |panel, window, cx| {
            panel.target = PropertiesTarget::Nodes {
                network: path,
                ids: vec![info_id],
            };
            panel.rebuild_widgets(window, cx);
        })
        .unwrap();
    (properties, project, target_path, info_id)
}

/// The candidates the picker shows, as `(name, picked)`, re-resolved from
/// the live document.
fn port_candidates(
    properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
    cx: &mut TestAppContext,
) -> Vec<(String, bool)> {
    properties
        .update(cx, |panel, window, cx| {
            panel.refresh_values(cx);
            panel.rebuild_widgets(window, cx);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::PortPicker { candidates, .. } => Some(
                        candidates
                            .iter()
                            .map(|c| (c.name.clone(), c.present))
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .expect("the info node has a Ports section")
        })
        .unwrap()
}

fn picked(rows: &[(String, bool)]) -> Vec<&str> {
    rows.iter()
        .filter(|(_, present)| *present)
        .map(|(name, _)| name.as_str())
        .collect()
}

/// Checking and unchecking a candidate is one Document undo step each,
/// and a toggle that asks for the state the node already has is none at
/// all (UX invariant 3).
#[gpui::test]
fn each_port_pick_is_one_undo_step(cx: &mut TestAppContext) {
    let (properties, project, _path, _info_id) = setup_info_node_target(cx);
    let mut history = vec![port_candidates(&properties, cx)];
    assert_eq!(
        picked(history.last().unwrap()),
        ["index", "size", "local_t"],
        "a new info node starts on the template's three defaults"
    );

    for (name, present, expected) in [
        (
            "rotation",
            true,
            vec!["index", "size", "local_t", "rotation"],
        ),
        ("size", false, vec!["index", "local_t", "rotation"]),
    ] {
        properties
            .update(cx, |panel, _window, cx| {
                panel.set_output_option(name, present, cx)
            })
            .unwrap();
        cx.run_until_parked();
        history.push(port_candidates(&properties, cx));
        assert_eq!(picked(history.last().unwrap()), expected, "{name}");
    }

    // A checkbox that answers with the state it already shows changes
    // nothing, so there is no step to undo past.
    let before = port_candidates(&properties, cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.set_output_option("index", true, cx)
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(port_candidates(&properties, cx), before);

    while history.len() > 1 {
        let expected = history[history.len() - 2].clone();
        project.update(cx, |project, cx| assert!(project.undo(cx)));
        assert_eq!(
            port_candidates(&properties, cx),
            expected,
            "pick {} is a single undo step",
            history.len() - 1
        );
        history.pop();
    }
}

/// The info node's output port names as the **document** holds them.
fn info_outputs(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    info_id: NodeId,
    cx: &mut TestAppContext,
) -> Vec<String> {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .and_then(|graph| graph.node(info_id))
            .expect("the info node is still in the network")
            .outputs
            .iter()
            .map(|port| port.name.clone())
            .collect()
    })
}

/// The **rendered** checkbox reaches the document — by pointer and by
/// keyboard, through the same handler (UX invariant 10).
///
/// The other picker tests call `set_output_option` directly, so every one
/// of them keeps passing if the checkbox stops being wired to it. This one
/// clicks the control the panel actually draws, then presses Space on the
/// control that click focused, and asks the Document both times.
#[gpui::test]
fn the_drawn_checkbox_reaches_the_document_from_pointer_and_keyboard(cx: &mut TestAppContext) {
    let (properties, project, path, info_id) = setup_info_node_target(cx);
    assert!(
        !info_outputs(&project, &path, info_id, cx).contains(&"rotation".to_string()),
        "the fixture starts without the candidate this test picks"
    );

    let mut visual = gpui::VisualTestContext::from_window(properties.into(), cx);
    visual.simulate_resize(size(px(360.0), px(800.0)));
    cx.run_until_parked();

    let checkbox = visual
        .debug_bounds("port-option-rotation")
        .expect("the picker draws a checkbox for every candidate");
    visual.simulate_click(checkbox.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(
        info_outputs(&project, &path, info_id, cx).contains(&"rotation".to_string()),
        "clicking the drawn checkbox did not reach the document"
    );

    // The click also focused it, so Space is the same control's other
    // activation — and it has to travel the same way back out.
    visual.update(|window, cx| {
        assert!(
            window.focused(cx).is_some(),
            "the checkbox did not take focus from the click"
        );
    });
    let keystroke = gpui::Keystroke::parse("space").expect("the test keystroke parses");
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
    assert!(
        !info_outputs(&project, &path, info_id, cx).contains(&"rotation".to_string()),
        "Space on the focused checkbox did not reach the document"
    );
}

/// Unchecking a wired candidate takes its edge with it — and only its
/// edge: the ports that stay keep the connections they had across the
/// re-index.
#[gpui::test]
fn unpicking_a_wired_port_drops_its_edge_and_keeps_the_others(cx: &mut TestAppContext) {
    let (properties, project, path, info_id) = setup_info_node_target(cx);

    // Wire the first and the third default port into two nodes, so
    // removing the first shifts the third.
    let (sink_a, sink_b) = project.update(cx, |project, cx| {
        let document = project.document(cx).clone();
        let graph = resolve_network(&document, &path).expect("network").clone();
        let sink_a = NodeId::next();
        let sink_b = NodeId::next();
        let graph = graph
            .add_node(Node::new(sink_a, "math.abs").with_input("x", &[DataTypeId::SCALAR]))
            .unwrap()
            .add_node(Node::new(sink_b, "math.abs").with_input("x", &[DataTypeId::SCALAR]))
            .unwrap()
            .add_edge(
                ravel_core::id::EdgeId::next(),
                info_id,
                ravel_core::id::OutputPortIndex(0),
                sink_a,
                ravel_core::id::InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                ravel_core::id::EdgeId::next(),
                info_id,
                ravel_core::id::OutputPortIndex(2),
                sink_b,
                ravel_core::id::InputPortIndex(0),
            )
            .unwrap();
        let document =
            ravel_ui::document::replace_network(&document, &path, graph).expect("replace");
        project.commit_document(document, InvalidationHint::Structural, cx);
        (sink_a, sink_b)
    });

    // Which info port each sink reads, by name, so the answer survives a
    // re-index.
    let wired = |project: &Entity<ProjectState>, cx: &mut TestAppContext, sink: NodeId| {
        project.read_with(cx, |project, cx| {
            let graph = resolve_network(project.document(cx), &path).expect("network");
            let edge = graph.edges().find(|e| e.target == sink)?;
            graph
                .node(edge.source)?
                .outputs
                .get(edge.source_port.0 as usize)
                .map(|p| p.name.clone())
        })
    };
    assert_eq!(wired(&project, cx, sink_a).as_deref(), Some("index"));
    assert_eq!(wired(&project, cx, sink_b).as_deref(), Some("local_t"));

    properties
        .update(cx, |panel, _window, cx| {
            panel.set_output_option("index", false, cx)
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        wired(&project, cx, sink_a),
        None,
        "the edge into the unchecked port goes with it"
    );
    assert_eq!(
        wired(&project, cx, sink_b).as_deref(),
        Some("local_t"),
        "and the port that stayed keeps the edge it had"
    );
}

/// The Ports row's group cell assigns an In node's custom parameter to a
/// Properties group, and the parameters split into sections accordingly
/// (PGRP-4). Clearing the cell takes the parameter out of the group again.
#[gpui::test]
fn the_ports_group_cell_assigns_a_custom_parameter_to_a_section(cx: &mut TestAppContext) {
    let (properties, project, path, in_id) = setup_in_node_target(cx);

    let group_of = |properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
                    cx: &mut TestAppContext,
                    name: &str| {
        properties
            .update(cx, |panel, _window, _cx| {
                panel.port_row(name).and_then(|row| row.group.clone())
            })
            .unwrap()
    };
    let section_titles = |properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
                          cx: &mut TestAppContext| {
        properties
            .update(cx, |panel, _window, _cx| {
                panel
                    .sections
                    .iter()
                    .map(|section| section.title.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };

    assert_eq!(
        group_of(&properties, cx, "amount").as_deref(),
        Some(""),
        "a custom parameter starts in no group"
    );
    assert_eq!(
        group_of(&properties, cx, net::PORT_TIME),
        None,
        "a fixed port has no parameter, so no group cell"
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.set_port_group("amount", " Look ".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        project.read_with(cx, |project, cx| {
            resolve_network(project.document(cx), &path)
                .and_then(|graph| graph.node(in_id))
                .and_then(|node| node.param_groups.get("amount").cloned())
        }),
        Some("Look".to_string()),
        "the graph holds the trimmed group name"
    );
    assert_eq!(
        properties
            .update(cx, |panel, _window, _cx| panel.ports.error.clone())
            .unwrap(),
        None
    );
    assert_eq!(
        section_titles(&properties, cx),
        vec![
            "properties.section.node_info".to_string(),
            // `tint` is still ungrouped, so the leading section stays.
            "properties.section.parameters".to_string(),
            "Look".to_string(),
            "properties.section.ports".to_string(),
        ]
    );

    // Clearing the cell takes it back out; whitespace counts as empty.
    properties
        .update(cx, |panel, _window, cx| {
            panel.set_port_group("amount", "   ".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        section_titles(&properties, cx),
        vec![
            "properties.section.node_info".to_string(),
            "properties.section.parameters".to_string(),
            "properties.section.ports".to_string(),
        ]
    );
    assert_eq!(group_of(&properties, cx, "amount").as_deref(), Some(""));
}

/// A refused edit says why. Dropping it silently would look like the
/// panel ignored the user, and the graph never changes either way.
#[gpui::test]
fn a_refused_port_edit_shows_its_reason(cx: &mut TestAppContext) {
    let (properties, _project, _path, _in_id) = setup_in_node_target(cx);
    let before = port_rows(&properties, cx);

    // A name another port already holds — the core refuses it.
    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_port("tint", "amount".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    let message = properties
        .update(cx, |panel, _window, _cx| panel.ports.error.clone())
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some(ravel_i18n::translate("properties.ports.error.duplicate").as_str())
    );
    assert_eq!(port_rows(&properties, cx), before, "and nothing moved");

    // An empty name never reaches the graph: the panel refuses it itself,
    // because the core would report it as a duplicate of nothing.
    properties
        .update(cx, |panel, _window, cx| panel.add_port(cx))
        .unwrap();
    cx.run_until_parked();
    let message = properties
        .update(cx, |panel, _window, _cx| panel.ports.error.clone())
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some(ravel_i18n::translate("properties.ports.error.empty_name").as_str())
    );
    assert_eq!(port_rows(&properties, cx), before);
}

/// A row's name Input reports Enter *and* the blur that follows it. The
/// second report carries the same pair — the old name is baked into the
/// subscription and the Input still holds the new text — so it must not
/// reach the graph: the port is already renamed, and the `PortNotFound`
/// coming back would put a failure under an edit that worked.
#[gpui::test]
fn a_renames_own_blur_does_not_commit_it_twice(cx: &mut TestAppContext) {
    let (properties, project, _path, _in_id) = setup_in_node_target(cx);

    // Enter, then the blur of the same widget, before any rebuild.
    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_port("amount", "gain".into(), cx);
            panel.rename_port("amount", "gain".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        properties
            .update(cx, |panel, _window, _cx| panel.ports.error.clone())
            .unwrap(),
        None,
        "the rename succeeded, so nothing is reported"
    );
    let rows = port_rows(&properties, cx);
    assert!(rows.iter().any(|(name, _, _)| name == "gain"));
    assert!(rows.iter().all(|(name, _, _)| name != "amount"));

    // And it was one edit: a single undo puts the old name back.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let rows = port_rows(&properties, cx);
    assert!(
        rows.iter().any(|(name, _, _)| name == "amount"),
        "one undo is enough, so only one rename was committed"
    );
}

/// A refused rename can be retried immediately under another name: the
/// repeat guard keys on the pair, not on the row.
#[gpui::test]
fn a_refused_rename_can_be_retried_with_another_name(cx: &mut TestAppContext) {
    let (properties, _project, _path, _in_id) = setup_in_node_target(cx);

    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_port("tint", "amount".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        properties
            .update(cx, |panel, _window, _cx| panel.ports.error.is_some())
            .unwrap()
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_port("tint", "shade".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        port_rows(&properties, cx)
            .iter()
            .any(|(name, _, _)| name == "shade")
    );
}

/// Re-picking the type a row already has is not an edit. The Select emits
/// `Confirm` for the entry that is already selected, and committing the
/// unchanged graph would leave an undo step that undoes to an identical
/// document.
#[gpui::test]
fn retyping_a_row_to_its_current_type_records_nothing(cx: &mut TestAppContext) {
    let (properties, project, _path, _in_id) = setup_in_node_target(cx);
    let before = port_rows(&properties, cx);

    properties
        .update(cx, |panel, _window, cx| {
            panel.retype_port("amount", &port_type_label(Some(CustomPortType::Float)), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(port_rows(&properties, cx), before);

    // The undo stack is untouched: the next undo reaches the layer the
    // fixture committed, not a no-op port edit in front of it.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        properties
            .update(cx, |panel, _window, cx| {
                panel.refresh_values(cx);
                panel.sections.is_empty()
            })
            .unwrap(),
        "undo removed the layer itself, so no port edit was stacked on top"
    );
}

/// The shell's ports get no widgets: `is_fixed_port` refuses every edit
/// to one, so offering an Input or a Select would promise something the
/// core then rejects.
#[gpui::test]
fn builtin_port_rows_carry_no_editors(cx: &mut TestAppContext) {
    let (properties, _project, _path, _in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, _cx| {
            let named: Vec<&str> = panel.ports.names.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(named, vec!["amount", "tint"]);
            let typed: Vec<&str> = panel.ports.types.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(typed, vec!["amount", "tint"]);
        })
        .unwrap();
}

/// A type without a locale description gets no description field — same
/// rule as the popover, which skips the section. The positive direction
/// (a type with a description) needs a real catalog and lives in the
/// `node_hover_popover` integration test, because initializing the
/// global i18n store here would leak into every other test of this
/// binary (they run with an empty store).
#[test]
fn node_info_section_omits_the_description_when_the_type_has_none() {
    let mut registry = NodeRegistry::new();
    register_builtins(&mut registry);
    let node = Node::new(NodeId::new(1), "plugin.unknown");
    let eval = EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080));
    let mut sections = sections_for_node(
        &node,
        &registry,
        0,
        &eval,
        &[],
        NodeContext::detached(ravel_core::network::NetworkContext::LayerRoot),
    );
    let fields_before = sections[0].fields.len();
    append_node_description(&mut sections, &node.type_key);
    assert_eq!(sections[0].fields.len(), fields_before);
}

// ----- Exposed parameter declarations (REQ-PROJ-006, EXPO-5) -----------

/// The project's declarations, as the panel's Project target renders them.
fn declaration_rows(
    properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
    cx: &mut TestAppContext,
) -> Vec<ExposedRow> {
    properties
        .update(cx, |panel, window, cx| {
            let restore = panel.target.clone();
            panel.target = PropertiesTarget::Project;
            panel.refresh_values(cx);
            panel.rebuild_widgets(window, cx);
            let rows = panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::ExposedList { rows, .. } => Some(rows.clone()),
                    _ => None,
                })
                .expect("the Project target has a declarations section");
            panel.target = restore;
            panel.refresh_values(cx);
            panel.rebuild_widgets(window, cx);
            rows
        })
        .unwrap()
}

// ---- expression rows --------------------------------------------------

fn node_param(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> ParameterValue {
    project.read_with(cx, |project, cx| {
        resolve_network(project.document(cx), path)
            .expect("network")
            .node(node_id)
            .expect("node")
            .parameters
            .iter()
            .find(|p| p.key == key)
            .expect("parameter")
            .value
            .clone()
    })
}

fn expression_row(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    cx: &mut TestAppContext,
) -> ExpressionRow {
    window
        .read_with(cx, |panel, _cx| {
            panel
                .expressions
                .rows
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, row)| row.clone())
                .expect("an expression row for the parameter")
        })
        .unwrap()
}

fn declaration_names(
    properties: &gpui::WindowHandle<PropertiesGpuiPanel>,
    cx: &mut TestAppContext,
) -> Vec<String> {
    declaration_rows(properties, cx)
        .into_iter()
        .map(|row| row.name)
        .collect()
}

/// `CommandId::ProjectExposedParameters` sets the target and *then* opens
/// Properties, so a panel that has to be created must read the selection
/// that is already there — the observer only sees later writes.
#[gpui::test]
fn a_panel_opened_after_the_selection_shows_it(cx: &mut TestAppContext) {
    let (_properties, project, _path, in_id) = setup_in_node_target(cx);
    cx.update(|cx| {
        super::super::set_properties_target(PropertiesTarget::Project, cx);
    });
    project.update(cx, |project, cx| {
        let declaration = ExposedParameter::inferred(
            "amount",
            ravel_core::exposed::ExposedValue::Float(1.0),
            ExposedBinding::new(in_id, "amount"),
        )
        .expect("a float defaults to a float");
        let document = project.document(cx).clone().with_exposed_parameters(
            ExposedParameters::from_declarations([declaration]).expect("one name"),
        );
        project.commit_document(document, InvalidationHint::None, cx);
    });
    cx.run_until_parked();

    let opened = cx.add_window(|window, cx| {
        PropertiesGpuiPanel::new(ravel_ui::layout::PanelInstanceId(1), window, cx)
    });
    cx.run_until_parked();
    // Deliberately no `rebuild_widgets` call: the panel adopted the
    // standing selection in `new` *and* marked itself as owing a build, so
    // its first render already produced the sections. Building them here
    // would let the test pass with either half of the fix reverted.
    let rows = opened
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.target, PropertiesTarget::Project);
            panel
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find_map(|field| match field {
                    PropertyField::ExposedList { rows, .. } => Some(rows.clone()),
                    _ => None,
                })
        })
        .unwrap();
    let rows = rows.expect("the new panel opens on the declarations, not the empty state");
    assert_eq!(
        rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
        ["amount"]
    );
}

/// The toggle has to appear on the parameter rows of a selected node, or
/// there is no way to expose anything: this is what the on-device check
/// looks at, and what a missing one would show as a row with no □.
#[gpui::test]
fn every_declarable_parameter_row_offers_the_toggle(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    let states = properties
        .update(cx, |panel, _window, cx| {
            let sections = panel.sections.clone();
            panel.exposed_states(&sections, cx)
        })
        .unwrap();
    let mut keys: Vec<&str> = states.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["amount", "tint"],
        "the In node's two parameters are declarable; its read-only info fields are not"
    );
    assert!(
        states.values().all(|declared| !declared),
        "nothing is declared yet"
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let states = properties
        .update(cx, |panel, _window, cx| {
            let sections = panel.sections.clone();
            panel.exposed_states(&sections, cx)
        })
        .unwrap();
    assert_eq!(
        states.get("amount"),
        Some(&true),
        "the row shows it declared"
    );
    assert_eq!(states.get("tint"), Some(&false));
}

/// Exposing a keyframed parameter takes its value **at the playhead** —
/// the number the panel is showing — not a `0.0` chosen by nothing.
///
/// The default is what a caller gets when they omit `--param`, so seeding
/// it with a placeholder puts a value in the contract that no part of the
/// document ever chose. That the animated components will not take a
/// caller's value is a separate thing, reported on the row.
#[gpui::test]
fn exposing_an_animated_parameter_seeds_its_value_at_the_playhead(cx: &mut TestAppContext) {
    use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
    use ravel_core::animation::curve::KeyframeCurve;
    use ravel_core::animation::interpolation::Interpolation;

    let (properties, project, path, in_id) = setup_in_node_target(cx);

    // `tint`'s red channel runs 0.0 at frame 0 to 1.0 at frame 100.
    let mut curve = KeyframeCurve::new();
    curve.insert(0, 0.0, Interpolation::Linear);
    curve.insert(100, 1.0, Interpolation::Linear);
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(
            project.document(cx),
            path.comp,
            path.layer,
            |layer| {
                layer.network = layer
                    .network
                    .clone()
                    .set_params(
                        in_id,
                        &[ravel_core::graph::Parameter {
                            key: "tint".into(),
                            value: ParameterValue::Channel4([
                                AnimationChannel::new(ChannelSource::Keyframes(curve.clone())),
                                AnimationChannel::constant(1.0),
                                AnimationChannel::constant(1.0),
                                AnimationChannel::constant(1.0),
                            ]),
                        }],
                    )
                    .expect("the In node has a tint parameter");
            },
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    cx.update(|cx| {
        cx.set_global(crate::panels::PlaybackPosition {
            frame: 50,
            fps: ravel_core::types::FrameRate::new(30, 1),
        });
    });
    cx.run_until_parked();

    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "tint", cx);
        })
        .unwrap();
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        let declaration = project
            .document(cx)
            .exposed_parameters
            .get("tint")
            .expect("the declaration is in the document");
        let ravel_core::exposed::ExposedValue::Color(color) = declaration.default_value() else {
            panic!("a four-channel parameter declares a colour");
        };
        assert!(
            (color.r - 0.5).abs() < 1e-3,
            "the red channel is seeded at the playhead (expected 0.5, got {})",
            color.r
        );
        assert_eq!((color.g, color.b, color.a), (1.0, 1.0, 1.0));
    });
}

/// Exposing takes the parameter's own type and value, so the declaration
/// binds back to the parameter it came from with no further input.
#[gpui::test]
fn exposing_a_parameter_declares_it_with_the_parameters_own_value(cx: &mut TestAppContext) {
    let (properties, project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();

    let rows = declaration_rows(&properties, cx);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "amount");
    assert_eq!(rows[0].value_type, "float");
    assert_eq!(rows[0].default, "1");
    assert_eq!(rows[0].issue, None, "the declaration reaches its parameter");

    project.read_with(cx, |project, cx| {
        let declaration = project
            .document(cx)
            .exposed_parameters
            .get("amount")
            .expect("the declaration is in the document");
        assert_eq!(declaration.binding(), &ExposedBinding::new(in_id, "amount"));
    });
}

/// A parameter with no place in an external contract gets the core's
/// reason, not a declaration that would then report itself broken.
#[gpui::test]
fn a_parameter_that_cannot_be_a_contract_is_refused(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "not a parameter", cx);
            assert_eq!(
                panel.exposed.error.as_deref(),
                Some(ravel_i18n::translate("properties.exposed.error.not_exposable").as_str())
            );
        })
        .unwrap();
    assert!(declaration_names(&properties, cx).is_empty());
}

#[gpui::test]
fn exposing_an_already_exposed_parameter_says_so(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
            assert_eq!(
                panel.exposed.error.as_deref(),
                Some(ravel_i18n::translate("properties.exposed.error.already_exposed").as_str())
            );
        })
        .unwrap();
    assert_eq!(declaration_names(&properties, cx), ["amount"]);
}

/// `MED-APP-26`: the icon is drawn as a checkbox, so a second click has to
/// take the declaration back off rather than refuse.
#[gpui::test]
fn the_exposed_checkbox_declares_and_withdraws(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_names(&properties, cx), ["amount"]);

    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
            assert_eq!(
                panel.exposed.error, None,
                "withdrawing is the other half of the toggle, not a refusal"
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert!(declaration_names(&properties, cx).is_empty());
}

/// A hand-written `.ravprj` may bind one parameter twice — the core says
/// so in `bound_to`. The checkbox is per parameter, so unchecking it has
/// to clear both, or the click looks ignored.
#[gpui::test]
fn the_exposed_checkbox_withdraws_every_declaration_on_the_parameter(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    properties
        .update(cx, |panel, _window, cx| {
            panel.edit_declarations(cx, |declarations| {
                let twin = ravel_core::exposed::ExposedParameter::inferred(
                    "amount_again",
                    ravel_core::exposed::ExposedValue::Float(1.0),
                    ExposedBinding::new(in_id, "amount"),
                )?;
                declarations.insert(twin).map(|()| true)
            });
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        declaration_names(&properties, cx),
        ["amount", "amount_again"]
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(declaration_names(&properties, cx).is_empty());
}

/// The toggle follows the declaration a rename moved, not the parameter
/// key: withdrawing has to remove the row that is actually bound.
#[gpui::test]
fn the_exposed_checkbox_withdraws_a_renamed_declaration(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "opacity".to_string(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_names(&properties, cx), ["opacity"]);

    properties
        .update(cx, |panel, _window, cx| {
            panel.toggle_exposed_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(declaration_names(&properties, cx).is_empty());
}

/// EXPO-5's refusal case: the name is the contract, so two declarations may
/// not answer to one name, and the user has to see why.
#[gpui::test]
fn renaming_a_declaration_onto_an_existing_name_is_refused(cx: &mut TestAppContext) {
    let (properties, _project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
            panel.expose_parameter(in_id, "tint", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_names(&properties, cx), ["amount", "tint"]);

    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "tint".into(), cx);
            assert_eq!(
                panel.exposed.error.as_deref(),
                Some(ravel_i18n::translate("properties.exposed.error.duplicate").as_str())
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        declaration_names(&properties, cx),
        ["amount", "tint"],
        "a refused rename changes nothing"
    );

    // And the row can be retried under a free name straight away.
    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "gain".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_names(&properties, cx), ["gain", "tint"]);
}

/// The name Input reports Enter *and* the blur that follows it, carrying
/// the same pair; the second must not reach the document.
#[gpui::test]
fn a_declaration_renames_own_blur_does_not_commit_it_twice(cx: &mut TestAppContext) {
    let (properties, project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let revision = project.read_with(cx, |project, cx| project.document(cx).clone());

    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "gain".into(), cx);
            panel.rename_declaration("amount", "gain".into(), cx);
            assert_eq!(
                panel.exposed.error, None,
                "the repeat is dropped, not failed"
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_names(&properties, cx), ["gain"]);

    // One undo puts the old name back: the repeat recorded no second step.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(declaration_names(&properties, cx), ["amount"]);
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project.document(cx).exposed_parameters,
            revision.exposed_parameters
        );
    });
}

/// Every declaration edit is exactly one undo step, the same contract the
/// Ports section holds to.
#[gpui::test]
fn each_declaration_edit_is_one_undo_step(cx: &mut TestAppContext) {
    let (properties, project, _path, in_id) = setup_in_node_target(cx);
    let mut history = vec![declaration_rows(&properties, cx)];

    for key in ["amount", "tint"] {
        properties
            .update(cx, |panel, _window, cx| {
                panel.expose_parameter(in_id, key, cx);
            })
            .unwrap();
        cx.run_until_parked();
        history.push(declaration_rows(&properties, cx));
    }
    assert_eq!(
        history
            .last()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["amount", "tint"]
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "gain".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    history.push(declaration_rows(&properties, cx));

    properties
        .update(cx, |panel, _window, cx| {
            panel.describe_declaration("gain", "How much".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    history.push(declaration_rows(&properties, cx));
    assert_eq!(history.last().unwrap()[0].description, "How much");

    properties
        .update(cx, |panel, _window, cx| {
            panel.move_declaration("gain", 1, cx);
        })
        .unwrap();
    cx.run_until_parked();
    history.push(declaration_rows(&properties, cx));
    assert_eq!(
        history
            .last()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["tint", "gain"]
    );

    properties
        .update(cx, |panel, _window, cx| {
            panel.remove_declaration("gain", cx);
        })
        .unwrap();
    cx.run_until_parked();
    history.push(declaration_rows(&properties, cx));
    assert_eq!(
        history
            .last()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["tint"]
    );

    while history.len() > 1 {
        let expected = history[history.len() - 2].clone();
        project.update(cx, |project, cx| assert!(project.undo(cx)));
        assert_eq!(
            declaration_rows(&properties, cx),
            expected,
            "edit {} is a single undo step",
            history.len() - 1
        );
        history.pop();
    }
}

/// A no-op is not an edit: it must not leave an undo step that undoes to
/// an identical document.
#[gpui::test]
fn a_declaration_edit_that_changes_nothing_records_nothing(cx: &mut TestAppContext) {
    let (properties, project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let before = project.read_with(cx, |project, cx| project.document(cx).clone());

    properties
        .update(cx, |panel, _window, cx| {
            // Up on the only row, the description it already has, and a
            // removal of a declaration that is not there.
            panel.move_declaration("amount", -1, cx);
            panel.describe_declaration("amount", String::new(), cx);
            panel.remove_declaration("absent", cx);
        })
        .unwrap();
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        // The single step still on the stack is the expose.
        assert!(project.undo(cx));
    });
    project.read_with(cx, |project, cx| {
        assert!(
            project.document(cx).exposed_parameters.is_empty(),
            "the no-ops recorded nothing, so one undo removed the declaration"
        );
    });
    assert!(!before.exposed_parameters.is_empty());
}

/// The panel does not decide that a declaration is broken — it shows the
/// reason `resolve` gives, in the user's language.
#[gpui::test]
fn an_unresolved_declaration_shows_the_cores_reason(cx: &mut TestAppContext) {
    let (properties, project, _path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(declaration_rows(&properties, cx)[0].issue, None);

    // Rebind the declaration at a node that is not there. Doing it through
    // the document rather than the panel is the point: whatever leaves a
    // binding dangling, the row reports it.
    project.update(cx, |project, cx| {
        let declaration = project
            .document(cx)
            .exposed_parameters
            .get("amount")
            .expect("declared")
            .clone()
            .with_binding(ExposedBinding::new(NodeId::next(), "amount"));
        let declarations = ExposedParameters::from_declarations([declaration]).expect("one name");
        let document = project
            .document(cx)
            .clone()
            .with_exposed_parameters(declarations);
        project.commit_document(document, InvalidationHint::None, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        declaration_rows(&properties, cx)[0].issue,
        Some(ravel_ui::properties::exposed::ISSUE_NODE_MISSING)
    );
}

/// The contract the whole mechanism exists for: a declaration the UI made
/// is a declaration the headless CLI path reads and applies. If the panel
/// ever mints one its own way, this is what catches it.
#[gpui::test]
fn a_declaration_made_in_the_panel_is_one_the_headless_path_applies(cx: &mut TestAppContext) {
    use ravel_core::exposed::ExposedValue;
    use ravel_core::exposed::apply::{AssetContext, apply};
    use ravel_core::exposed::listing::ExposedListing;

    let (properties, project, path, in_id) = setup_in_node_target(cx);
    properties
        .update(cx, |panel, _window, cx| {
            panel.expose_parameter(in_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();
    properties
        .update(cx, |panel, _window, cx| {
            panel.rename_declaration("amount", "gain".into(), cx);
            panel.describe_declaration("gain", "How much".into(), cx);
        })
        .unwrap();
    cx.run_until_parked();

    let document = project.read_with(cx, |project, cx| project.document(cx).clone());

    // The listing a CLI reads: name, type, default, description, resolved.
    let listing = ExposedListing::of(&document);
    assert_eq!(listing.parameters.len(), 1);
    let entry = &listing.parameters[0];
    assert_eq!(entry.name, "gain");
    assert_eq!(entry.value_type, ravel_core::exposed::ExposedType::Float);
    assert_eq!(entry.default, ExposedValue::Float(1.0));
    assert_eq!(entry.description, "How much");
    assert!(
        entry.resolved,
        "the panel's declaration reaches its parameter"
    );

    // And the value a caller supplies reaches the parameter.
    let applied = apply(
        document,
        &[("gain".to_string(), ExposedValue::Float(4.0))]
            .into_iter()
            .collect(),
        AssetContext::default(),
    )
    .expect("the declared type accepts a float");
    assert!(applied.issues.is_empty());
    let graph = resolve_network(&applied.document, &path).expect("network");
    let value = graph
        .node(in_id)
        .expect("the In node")
        .parameters
        .iter()
        .find(|parameter| parameter.key == "amount")
        .expect("the bound parameter")
        .value
        .clone();
    assert_eq!(value, ParameterValue::Float(4.0));
}

fn ramp_curve() -> ravel_core::animation::curve::KeyframeCurve {
    use ravel_core::animation::interpolation::Interpolation;
    let mut curve = ravel_core::animation::curve::KeyframeCurve::with_default(0.0);
    curve.insert(0, 0.0, Interpolation::Linear);
    curve.insert(10, 10.0, Interpolation::Linear);
    curve
}

fn node_with_amount(source: ChannelSource) -> Node {
    Node::new(NodeId::next(), "test").with_param(
        "amount",
        ParameterValue::Channel(AnimationChannel::new(source)),
    )
}

/// A node parameter typed during playback is keyed at the frame that showed
/// when the field opened (the node editor resolves the layer-local frame at
/// commit time, so the panel has to hand it the earlier one).
#[gpui::test]
fn a_typed_node_value_keys_the_frame_the_edit_started_on(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) =
        setup_target_for_node(cx, node_with_amount(ChannelSource::Keyframes(ramp_curve())));
    set_playback_frame(5, cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "amount")
                .map(|(_, binding)| binding.state.clone())
                .expect("a scrub widget for the amount row")
        })
        .unwrap();

    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    set_playback_frame(8, cx);
    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| {
                let editor = state.editor().cloned().expect("editor open");
                editor.update(cx, |input, cx| input.set_value("777", window, cx));
                state.commit_edit(cx);
            });
        })
        .unwrap();
    cx.run_until_parked();

    let ParameterValue::Channel(channel) = node_param(&project, &path, node_id, "amount", cx)
    else {
        panic!("amount stays a channel");
    };
    let at = |frame: u64| {
        let eval = ravel_core::eval::EvalContext::new(
            frame,
            ravel_core::types::FrameRate::new(30, 1),
            (16, 16),
        );
        channel.evaluate(frame as f64, &eval)
    };
    assert_eq!(at(5), 777.0, "keyed at the frame the edit started on");
    assert_eq!(at(10), 10.0);
    let expected_at_8 = 777.0 + (10.0 - 777.0) * 3.0 / 5.0;
    assert!(
        (at(8) - expected_at_8).abs() < 1e-2,
        "no key at the frame playback moved to: {}",
        at(8)
    );
}

/// `Blend(Keyframes, Expression)` is a state the core supports (EXPR-2).
/// A badge that only matched the top of the source read it as undriven,
/// and the click that followed replaced the whole blend with a literal.
#[gpui::test]
fn a_blend_holding_an_expression_lights_the_badge(cx: &mut TestAppContext) {
    let blend = ChannelSource::Blend(
        Box::new(ChannelSource::Keyframes(ramp_curve())),
        Box::new(ChannelSource::Expression(ParameterExpression::new(
            "frame * 4",
        ))),
        ravel_core::animation::blend::BlendMode::Mix,
        0.5,
    );
    let (window, _editor, _project, _path, _node_id) =
        setup_target_for_node(cx, node_with_amount(blend));

    let row = expression_row(&window, "amount", cx);
    assert!(
        row.is_attached(),
        "the nested expression must light the badge"
    );
    assert_eq!(
        row.components[0].as_ref().map(|c| c.source.as_str()),
        Some("frame * 4"),
        "and the editor must show the nested source"
    );
    // Attaching would have to overwrite the blend, so the badge is dead in
    // that direction; the click detaches instead.
    assert!(!row.attachable);
}

/// The toggle on a blend detaches, and detaching freezes the expression
/// where it sits. Replacing the blend with a literal would delete the
/// curve the author blended with.
#[gpui::test]
fn toggling_a_blend_freezes_the_expression_and_keeps_the_blend(cx: &mut TestAppContext) {
    let blend = ChannelSource::Blend(
        Box::new(ChannelSource::Keyframes(ramp_curve())),
        Box::new(ChannelSource::Expression(ParameterExpression::new(
            "frame * 4",
        ))),
        ravel_core::animation::blend::BlendMode::Mix,
        0.5,
    );
    let (_window, editor, project, path, node_id) =
        setup_target_for_node(cx, node_with_amount(blend));

    editor
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_expression(node_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();

    let ParameterValue::Channel(channel) = node_param(&project, &path, node_id, "amount", cx)
    else {
        panic!("expected a channel");
    };
    let ChannelSource::Blend(a, b, mode, factor) = &channel.source else {
        panic!("the blend must survive the toggle, not be replaced wholesale");
    };
    assert!(
        matches!(**a, ChannelSource::Keyframes(_)),
        "the keyframes the author blended with must survive"
    );
    assert!(matches!(**b, ChannelSource::Constant(v) if v == 0.0));
    assert_eq!(*mode, ravel_core::animation::blend::BlendMode::Mix);
    assert_eq!(*factor, 0.5);
}

/// Attaching over a keyframe curve would destroy the animation and leave
/// the "return to a constant or keyframes" operation nothing to return to.
/// The badge is drawn dead and the click changes nothing.
#[gpui::test]
fn a_keyframed_parameter_refuses_to_attach_an_expression(cx: &mut TestAppContext) {
    let (window, editor, project, path, node_id) =
        setup_target_for_node(cx, node_with_amount(ChannelSource::Keyframes(ramp_curve())));

    let row = expression_row(&window, "amount", cx);
    assert!(!row.is_attached());
    assert!(
        !row.attachable,
        "the badge must be dead, not silently inert"
    );

    let before = node_param(&project, &path, node_id, "amount", cx);
    editor
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_expression(node_id, "amount", cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        node_param(&project, &path, node_id, "amount", cx),
        before,
        "the curve must be untouched"
    );
}

// ---- editing an expression --------------------------------------------

/// Type into one component's box the way the author does: the text lands
/// in the widget and the `Change` handler records it as a draft. Neither
/// touches the document.
fn type_expression(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    component: usize,
    text: &str,
    cx: &mut TestAppContext,
) {
    window
        .update(cx, |panel, window, cx| {
            let state = panel
                .expressions
                .inputs
                .iter()
                .find(|(k, index, _)| k == key && *index == component)
                .map(|(_, _, binding)| binding.state.clone())
                .expect("an input for the driven component");
            state.update(cx, |state, cx| state.set_value(text, window, cx));
            panel.note_expression_draft(key, component, text.to_string(), cx);
        })
        .unwrap();
}

fn input_text(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    component: usize,
    cx: &mut TestAppContext,
) -> String {
    window
        .read_with(cx, |panel, cx| {
            panel
                .expressions
                .inputs
                .iter()
                .find(|(k, index, _)| k == key && *index == component)
                .map(|(_, _, binding)| binding.state.read(cx).value().to_string())
                .expect("an input for the driven component")
        })
        .unwrap()
}

fn expression_node() -> Node {
    node_with_amount(ChannelSource::Expression(ParameterExpression::new("1")))
}

fn committed_source(
    project: &Entity<ProjectState>,
    path: &ravel_ui::document::NetworkPath,
    node_id: NodeId,
    cx: &mut TestAppContext,
) -> String {
    let value = node_param(project, path, node_id, "amount", cx);
    expression::component_expression(&value, 0)
        .expect("a driven component")
        .source()
        .to_string()
}

/// Replace the whole text the way typing does, which — unlike `set_value` —
/// emits `Change`.
fn edit_text(state: &Entity<EditorState>, text: &str, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        let len = state.value().encode_utf16().count();
        state.replace_text_in_range(Some(0..len), text, window, cx);
    });
}

/// How many underlined ranges the box carries.
fn underlines(state: &Entity<EditorState>, cx: &mut TestAppContext) -> usize {
    state.read_with(cx, |state, _cx| {
        state
            .diagnostics()
            .map_or(0, |set| set.range(0..state.text().len()).count())
    })
}

fn expression_box(
    window: &gpui::WindowHandle<PropertiesGpuiPanel>,
    key: &str,
    cx: &mut TestAppContext,
) -> Entity<EditorState> {
    window
        .read_with(cx, |panel, _cx| {
            panel
                .expressions
                .inputs
                .iter()
                .find(|(k, _, _)| k == key)
                .map(|(_, _, binding)| binding.state.clone())
                .or_else(|| {
                    panel
                        .fields
                        .field_expressions
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, binding)| binding.state.clone())
                })
                .expect("an expression box")
        })
        .unwrap()
}

/// The kit clears the underline on every edit, so the panel has to put the
/// new compile result back after each `Change`; this is the wiring, not the
/// widget.
#[gpui::test]
fn the_error_span_reaches_the_editor_after_each_change(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, expression_node());
    let state = expression_box(&window, "amount", cx);
    assert_eq!(underlines(&state, cx), 0);

    window
        .update(cx, |_, window, cx| edit_text(&state, "frame *", window, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(underlines(&state, cx), 1, "a broken source is underlined");

    window
        .update(cx, |_, window, cx| {
            edit_text(&state, "frame * 2", window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(underlines(&state, cx), 0, "fixing it clears the underline");
}

/// `set_value` drops the underline and emits no `Change`, so a box synced from
/// the document (undo, redo, external edit) must get it back for the new text.
#[gpui::test]
fn an_external_change_keeps_the_underline_matching_the_new_text(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) =
        setup_target_for_node(cx, field_expression_node("@P.x"));
    let state = expression_box(&window, "expression", cx);
    window
        .update(cx, |panel, window, cx| {
            for section in &mut panel.sections {
                for field in &mut section.fields {
                    if let PropertyField::String { key, value } = field
                        && key == "expression"
                    {
                        *value = "@P.x *".into();
                    }
                }
            }
            panel.sync_field_expression_widgets(window, cx);
        })
        .unwrap();
    assert_eq!(underlines(&state, cx), 1, "the synced broken source");
    window
        .read_with(cx, |panel, _cx| {
            assert!(panel.fields.field_expressions[0].1.error.is_some());
        })
        .unwrap();

    // The parameter expression box, synced from a broken document source.
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(
        cx,
        node_with_amount(ChannelSource::Expression(ParameterExpression::new(
            "frame *",
        ))),
    );
    let state = expression_box(&window, "amount", cx);
    window
        .update(cx, |panel, window, cx| {
            if let Some((_, row)) = panel
                .expressions
                .rows
                .iter_mut()
                .find(|(k, _)| k == "amount")
            {
                row.components[0] = Some(ExpressionComponent {
                    source: "frame + *".into(),
                    error: Some("bad".into()),
                    error_span: Some(Span { start: 8, end: 9 }),
                });
            }
            panel.sync_expression_widgets(window, cx);
        })
        .unwrap();
    let range = state.read_with(cx, |state, _cx| {
        state.diagnostics().and_then(|set| {
            set.range(0..state.text().len())
                .next()
                .map(|d| d.range.clone())
        })
    });
    assert_eq!(range, Some(8..9), "the underline follows the synced text");
}

fn field_expression_node(source: &str) -> Node {
    Node::new(NodeId::next(), "field.expression")
        .with_param("expression", ParameterValue::String(source.into()))
}

/// `field.expression` gets the expression editor in the field scope, and the
/// plain text box is not built for it.
#[gpui::test]
fn the_field_expression_source_is_an_expression_box_in_the_field_scope(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) =
        setup_target_for_node(cx, field_expression_node("@P.x"));
    window
        .read_with(cx, |panel, _cx| {
            assert!(
                panel
                    .fields
                    .field_expressions
                    .iter()
                    .any(|(k, _)| k == "expression")
            );
            assert!(!panel.fields.strings.iter().any(|(k, _)| k == "expression"));
        })
        .unwrap();
    let state = expression_box(&window, "expression", cx);
    assert_eq!(underlines(&state, cx), 0);
    // An idle box is overwritten by the document's text on the next render,
    // as for every text box; typing happens with the focus in it.
    window
        .update(cx, |_, window, cx| {
            let handle = state.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        })
        .unwrap();

    window
        .update(cx, |_, window, cx| edit_text(&state, "@P.x *", window, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(underlines(&state, cx), 1, "a broken source is underlined");
    window
        .update(cx, |_, window, cx| edit_text(&state, "@P.x", window, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(underlines(&state, cx), 0, "the field scope accepts @P");

    // Enter / blur commit it through the ordinary string path: one write.
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_string_change("expression", "@P.x * 2".into(), &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        node_param(&project, &path, node_id, "expression", cx),
        ParameterValue::String("@P.x * 2".into())
    );
}

/// The completion criterion EXPR-4 states: a syntax error is shown *while
/// editing*, and showing it does not block the edit. Waiting for blur is
/// not "while editing", and committing every keystroke to get there would
/// fill the undo history with half-typed sources.
#[gpui::test]
fn a_syntax_error_shows_while_typing_without_reaching_the_document(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());

    type_expression(&window, "amount", 0, "frame *", cx);

    let error = window
        .read_with(cx, |panel, _cx| {
            panel
                .expression_draft("amount", 0)
                .expect("the keystroke is held as a draft")
                .error
                .clone()
        })
        .unwrap();
    assert!(error.is_some(), "the error must be visible while typing");
    assert_eq!(
        committed_source(&project, &path, node_id, cx),
        "1",
        "and the document must not have moved"
    );
}

/// The draft keeps *where* the source fails, not only the message, so an
/// editor can underline it; a draft that compiles has none, and fixing the
/// text drops it again.
#[gpui::test]
fn the_draft_keeps_the_error_position(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, expression_node());
    let span_of = |window: &gpui::WindowHandle<PropertiesGpuiPanel>, cx: &mut TestAppContext| {
        window
            .read_with(cx, |panel, _cx| {
                panel
                    .expression_draft("amount", 0)
                    .map(|draft| (draft.error.clone(), draft.error_span))
            })
            .unwrap()
    };

    let source = "frame +\n  unknown_name";
    type_expression(&window, "amount", 0, source, cx);
    let (message, span) = span_of(&window, cx).expect("a draft");
    let span = span.expect("a broken draft keeps its position");
    assert!(message.is_some());
    assert_eq!(
        &source[span.start as usize..span.end as usize],
        "unknown_name"
    );
    assert_eq!(
        Some(span),
        expression::compile_diagnostic(source).map(|(_, span)| span)
    );

    type_expression(&window, "amount", 0, "frame * 2", cx);
    assert_eq!(
        span_of(&window, cx),
        Some((None, None)),
        "a draft that compiles has no error and no position"
    );
}

/// A broken source that was committed shows its position too, after a
/// reload or an undo, not only while it is being typed.
#[gpui::test]
fn a_stored_broken_expression_keeps_its_position(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(
        cx,
        node_with_amount(ChannelSource::Expression(ParameterExpression::new(
            "frame $",
        ))),
    );
    let row = expression_row(&window, "amount", cx);
    let component = row.components[0].as_ref().expect("a driven component");
    let span = component
        .error_span
        .expect("the stored error has a position");
    assert_eq!(
        &component.source[span.start as usize..span.end as usize],
        "$"
    );
    assert!(component.error.is_some());
}

/// Blur commits the draft — including one that does not compile, which is
/// stored rather than refused so the author can stop mid-expression.
#[gpui::test]
fn blur_commits_the_draft_and_clears_it(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());

    type_expression(&window, "amount", 0, "frame *", cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_expression_draft("amount", 0, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(committed_source(&project, &path, node_id, cx), "frame *");
    assert!(
        window
            .read_with(cx, |panel, _cx| panel
                .expression_draft("amount", 0)
                .is_none())
            .unwrap(),
        "the draft is spent once committed"
    );
}

/// The regression this mechanism exists for. An undo restores the previous
/// source, but the box still shows the text that was undone; a blur that
/// wrote it back would silently reverse the undo. The box is resynced and
/// the blur, having no draft, writes nothing.
#[gpui::test]
fn undo_resyncs_the_box_and_the_following_blur_does_not_recommit(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());

    type_expression(&window, "amount", 0, "frame * 2", cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_expression_draft("amount", 0, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(committed_source(&project, &path, node_id, cx), "frame * 2");

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(committed_source(&project, &path, node_id, cx), "1");

    // The render-time sync is what carries the undo into the widget.
    window
        .update(cx, |panel, window, cx| {
            panel.sync_expression_widgets(window, cx);
        })
        .unwrap();
    assert_eq!(input_text(&window, "amount", 0, cx), "1");

    // Blurring the box afterwards must not resurrect the undone source.
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_expression_draft("amount", 0, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(committed_source(&project, &path, node_id, cx), "1");
}

/// Commit is gated on there being a draft, not on what the box holds.
///
/// The resync normally keeps the two together, but the gate is what makes
/// a blur harmless in its own right: a box whose text disagrees with the
/// document — for any reason, including a refresh the widget has not
/// caught up with — writes nothing unless the author actually typed into
/// it. Committing the widget's text instead is what let a blur after an
/// undo put the undone source straight back.
#[gpui::test]
fn a_blur_commits_nothing_when_the_author_typed_nothing(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());

    // Text in the box, deliberately no draft: the author did not type it.
    window
        .update(cx, |panel, window, cx| {
            let state = panel
                .expressions
                .inputs
                .iter()
                .find(|(k, index, _)| k == "amount" && *index == 0)
                .map(|(_, _, binding)| binding.state.clone())
                .expect("an input");
            state.update(cx, |state, cx| state.set_value("frame * 2", window, cx));
        })
        .unwrap();
    assert_eq!(input_text(&window, "amount", 0, cx), "frame * 2");

    window
        .update(cx, |panel, _window, cx| {
            panel.commit_expression_draft("amount", 0, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        committed_source(&project, &path, node_id, cx),
        "1",
        "a blur with nothing typed must leave the document alone"
    );
}

/// A sync must never overwrite text the author is still typing, even
/// though an undo landed while they typed.
#[gpui::test]
fn a_draft_outranks_the_document_until_it_is_committed(cx: &mut TestAppContext) {
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, expression_node());

    type_expression(&window, "amount", 0, "sin(tim", cx);
    window
        .update(cx, |panel, window, cx| {
            panel.sync_expression_widgets(window, cx);
        })
        .unwrap();

    assert_eq!(input_text(&window, "amount", 0, cx), "sin(tim");
    assert_eq!(committed_source(&project, &path, node_id, cx), "1");
}

/// Widgets are rebuilt whenever the row shape changes. A rebuild that
/// dropped the draft would throw away the half-typed source.
#[gpui::test]
fn a_draft_survives_a_widget_rebuild(cx: &mut TestAppContext) {
    let (window, _editor, _project, _path, _node_id) = setup_target_for_node(cx, expression_node());

    type_expression(&window, "amount", 0, "frame *", cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();

    assert_eq!(input_text(&window, "amount", 0, cx), "frame *");
    assert!(
        window
            .read_with(cx, |panel, _cx| panel
                .expression_draft("amount", 0)
                .is_some())
            .unwrap()
    );
}

/// Editing one component of a vector must leave its neighbours' sources
/// exactly as they are.
#[gpui::test]
fn editing_one_component_of_a_vector_leaves_the_others(cx: &mut TestAppContext) {
    let source = |text: &str| {
        AnimationChannel::new(ChannelSource::Expression(ParameterExpression::new(text)))
    };
    let node = Node::new(NodeId::next(), "test").with_param(
        "offset",
        ParameterValue::Channel3([source("1"), source("2"), source("3")]),
    );
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, node);

    type_expression(&window, "offset", 1, "frame * 4", cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.commit_expression_draft("offset", 1, &[node_id], cx);
        })
        .unwrap();
    cx.run_until_parked();

    let value = node_param(&project, &path, node_id, "offset", cx);
    let source_of = |component: usize| {
        expression::component_expression(&value, component)
            .expect("driven")
            .source()
            .to_string()
    };
    assert_eq!(source_of(0), "1");
    assert_eq!(source_of(1), "frame * 4");
    assert_eq!(source_of(2), "3");
}

/// Typing one component during playback must not key its siblings with the
/// values of the frame playback has moved on to: they keep what they
/// showed when the edit started.
#[gpui::test]
fn a_typed_vector_component_keeps_its_siblings_at_the_edit_start_frame(cx: &mut TestAppContext) {
    let node = Node::new(NodeId::next(), "test").with_param(
        "offset",
        ParameterValue::Channel2([
            AnimationChannel::constant(0.0),
            AnimationChannel::keyframes(ramp_curve()),
        ]),
    );
    let (window, _editor, project, path, node_id) = setup_target_for_node(cx, node);
    set_playback_frame(5, cx);
    window
        .update(cx, |panel, window, cx| panel.rebuild_widgets(window, cx))
        .unwrap();
    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel
                .fields
                .scrubs
                .iter()
                .find(|(key, _)| key == "offset#x")
                .map(|(_, binding)| binding.state.clone())
                .expect("a scrub widget for the x component")
        })
        .unwrap();

    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    set_playback_frame(8, cx);
    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| {
                let editor = state.editor().cloned().expect("editor open");
                editor.update(cx, |input, cx| input.set_value("777", window, cx));
                state.commit_edit(cx);
            });
        })
        .unwrap();
    cx.run_until_parked();

    let ParameterValue::Channel2(channels) = node_param(&project, &path, node_id, "offset", cx)
    else {
        panic!("offset stays a channel pair");
    };
    let eval =
        ravel_core::eval::EvalContext::new(5, ravel_core::types::FrameRate::new(30, 1), (16, 16));
    assert_eq!(channels[0].evaluate(5.0, &eval), 777.0);
    assert_eq!(
        channels[1].evaluate(5.0, &eval),
        5.0,
        "the sibling keeps its edit-start value, not frame 8's"
    );
}

/// Per-component attach and detach on a vector: the neighbours keep what
/// they hold, driven or not.
#[gpui::test]
fn attaching_a_vector_leaves_a_keyframed_component_alone(cx: &mut TestAppContext) {
    let node = Node::new(NodeId::next(), "test").with_param(
        "offset",
        ParameterValue::Channel2([
            AnimationChannel::keyframes(ramp_curve()),
            AnimationChannel::constant(3.0),
        ]),
    );
    let (window, editor, project, path, node_id) = setup_target_for_node(cx, node);

    assert!(expression_row(&window, "offset", cx).attachable);
    editor
        .update(cx, |panel, _window, cx| {
            panel.toggle_param_expression(node_id, "offset", cx);
        })
        .unwrap();
    cx.run_until_parked();

    let ParameterValue::Channel2(channels) = node_param(&project, &path, node_id, "offset", cx)
    else {
        panic!("expected a channel pair");
    };
    assert!(
        matches!(channels[0].source, ChannelSource::Keyframes(_)),
        "the keyframed component keeps its curve"
    );
    let ChannelSource::Expression(expression) = &channels[1].source else {
        panic!("the constant component gains an expression");
    };
    assert_eq!(expression.source(), "3");
}

/// `PropertiesGpuiPanel` reads the `ProjectState` registry rather than
/// building its own builtins-only copy, so a template registered on the
/// project exposes its `param_range` through the panel.
#[gpui::test]
fn properties_panel_uses_project_registry_param_ranges(cx: &mut TestAppContext) {
    use ravel_core::registry::{NodeCategory, NodeTemplate, ParamRange};

    let _project = cx.update(|cx| {
        crate::project_state::disable_background_eval_for_tests();
        let mut custom = NodeRegistry::new();
        register_builtins(&mut custom);
        custom.register(
            NodeTemplate::new("test.project_only", "Project Only", NodeCategory::Utility)
                .with_param(ravel_core::graph::Parameter {
                    key: "gain".into(),
                    value: ParameterValue::Float(1.0),
                })
                .with_param_range("gain", 0.0..=10.0, 0.0..=5.0),
        );
        let project = cx.new(ProjectState::new);
        project.update(cx, |state, cx| state.set_registry(Arc::new(custom), cx));
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
        project
    });

    let window = cx.add_window(|window, cx| {
        PropertiesGpuiPanel::new(ravel_ui::layout::PanelInstanceId(900), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.registry.param_range("test.project_only", "gain"),
                Some(&ParamRange::new(0.0..=10.0, 0.0..=5.0)),
                "the panel must share ProjectState's registry"
            );
        })
        .unwrap();
}

/// Advancing playback updates `key_states` in place without reallocating its
/// map or rebuilding structural metadata (`param_group_keys`).
#[gpui::test]
fn playback_refresh_updates_key_states_in_place_without_rebuilding_structural_meta(
    cx: &mut TestAppContext,
) {
    use ravel_core::animation::{AnimationChannel, Interpolation, KeyframeCurve};
    use ravel_core::composition::{Composition, Document, Layer};
    use ravel_core::graph::{Graph, Node};
    use ravel_core::id::{CompId, LayerId};
    use ravel_core::types::FrameRate;

    let mut curve = KeyframeCurve::new();
    curve.insert(0, 10.0, Interpolation::Linear);
    curve.insert(10, 50.0, Interpolation::Linear);

    let mut registry = NodeRegistry::new();
    register_builtins(&mut registry);
    let mut node = Node::new(NodeId::next(), "shape.rect");
    node = node
        .with_param(
            "width",
            ParameterValue::Channel(AnimationChannel::keyframes(curve)),
        )
        .with_param("height", ParameterValue::Float(100.0));
    let node_id = node.id;

    let graph = Graph::new().add_node(node).unwrap();
    let layer_id = LayerId::next();
    let comp_id = CompId::next();
    let mut comp = Composition::new(comp_id, "Comp", (1920, 1080), FrameRate::new(30, 1), 300);
    comp.layers
        .push_back(Layer::new(layer_id, "Layer", graph).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp);
    let path = ravel_ui::document::NetworkPath::layer(comp_id, layer_id);

    let (project, instance) = cx.update(|cx| {
        gpui_component::init(cx);
        crate::project_state::disable_background_eval_for_tests();
        let project = cx.new(ProjectState::new);
        project.update(cx, |state, cx| {
            state.commit_document(doc, InvalidationHint::Structural, cx)
        });
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ));
        let instance = ravel_ui::layout::PanelInstanceId(901);
        cx.set_global(crate::panels::VisiblePanels(
            std::collections::HashSet::from([instance]),
        ));
        cx.set_global(crate::panels::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        });
        crate::panels::set_properties_target(
            PropertiesTarget::Nodes {
                network: path.clone(),
                ids: vec![node_id],
            },
            cx,
        );
        (project, instance)
    });
    let _ = project;

    let window = cx.add_window(|window, cx| PropertiesGpuiPanel::new(instance, window, cx));
    cx.run_until_parked();

    let (initial_cap, initial_groups, initial_keyed) = window
        .update(cx, |panel, window, cx| {
            panel.rebuild_widgets(window, cx);
            (
                panel.render_meta.key_states.capacity(),
                Arc::clone(&panel.render_meta.param_group_keys),
                panel.render_meta.key_states.get("width").copied(),
            )
        })
        .unwrap();
    assert_eq!(initial_keyed, Some(true), "frame 0 has a keyframe on width");

    // Advance playhead across frames without mutating the document.
    for frame in [5u64, 10, 15, 0] {
        cx.update(|cx| {
            cx.set_global(crate::panels::PlaybackPosition {
                frame,
                fps: FrameRate::new(30, 1),
            });
        });
        cx.run_until_parked();
        window
            .read_with(cx, |panel, _| {
                assert_eq!(
                    panel.render_meta.key_states.capacity(),
                    initial_cap,
                    "key_states must update in place without reallocating"
                );
                assert!(
                    Arc::ptr_eq(&panel.render_meta.param_group_keys, &initial_groups),
                    "structural metadata must not rebuild when only the frame moved"
                );
                assert_eq!(
                    panel.render_meta.key_states.get("width").copied(),
                    Some(frame == 0 || frame == 10),
                );
            })
            .unwrap();
    }
}
