// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shell compiler: expands a Composition's layer stack into the synthetic
//! DAG chain that composites the layers' networks (REQ-LAYER-007).
//!
//! Each layer with a `frame` output becomes a chain:
//!
//! ```text
//! composition background ───────────────────────────────────────┐
//! normal layer:     [Network boundary] → Transform → Opacity → Merge
//! adjustment layer: [Network boundary] → Transform → Merge(adjustment)
//!                        ▲ source                ▲ background
//! matted layer:     [Network boundary] → Transform → Opacity → Matte → Merge
//!                                                              ▲ matte: the source layer's Opacity
//! ```
//!
//! A layer used as a track matte ([`Composition::track_matte_of`]) keeps its
//! chain up to Opacity — the Matte stage reads it there — but gets no Merge,
//! so it does not also composite on its own.
//!
//! The boundary node evaluates the layer's owned network under a
//! layer-local [`crate::eval::EvalContext`]; `Transform` / `Opacity` /
//! `Merge` apply the shell's generic properties. Layers without a `frame`
//! output (frameless Null / Audio layers) only receive a `Transform` node so parenting
//! references keep working.
//!
//! All generated nodes use deterministic IDs derived from `(CompId, LayerId,
//! Role)` and are marked `synthetic = true` so they are excluded from
//! persistence and hidden in the node editor UI.

use crate::composition::{BlendMode, Composition, Layer, TrackMatteKind};
use crate::graph::{Graph, GraphError, InputPort, Node, NodeMetadata, OutputPort};
use crate::id::{CompId, DataTypeId, EdgeId, InputPortIndex, LayerId, NodeId, OutputPortIndex};
use thiserror::Error;

// ===========================================================================
// Role enum for deterministic ID computation
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeRole {
    /// Boundary between the shell chain and the layer's owned network.
    Network = 0,
    Transform = 1,
    Opacity = 2,
    Merge = 3,
    /// Composition-wide background source. Encoded with layer id zero.
    Background = 4,
    /// Track-matte stage: cuts the layer out by its matte source's alpha or
    /// luminance, between Opacity and Merge.
    Matte = 5,
}

// ===========================================================================
// Deterministic ID generation
// ===========================================================================

/// Highest composition ID that fits in [`deterministic_node_id`]'s 32-bit
/// composition slot (`LOW-CORE-01`).
pub const MAX_ENCODABLE_COMP_ID: u64 = u32::MAX as u64;

/// Highest layer ID that fits in [`deterministic_node_id`]'s 24-bit layer slot
/// (`LOW-CORE-01`).
pub const MAX_ENCODABLE_LAYER_ID: u64 = 0xFF_FFFF;

/// Validate that `(comp_id, layer_id)` fit inside [`deterministic_node_id`]'s
/// bit layout without truncation (`LOW-CORE-01`).
pub fn try_deterministic_node_id(
    comp_id: CompId,
    layer_id: LayerId,
    role: NodeRole,
) -> Result<NodeId, CompileError> {
    if comp_id.raw() > MAX_ENCODABLE_COMP_ID {
        return Err(CompileError::CompIdOutOfRange(comp_id));
    }
    if layer_id.raw() > MAX_ENCODABLE_LAYER_ID {
        return Err(CompileError::LayerIdOutOfRange(layer_id));
    }
    Ok(deterministic_node_id(comp_id, layer_id, role))
}

/// Derive a deterministic NodeId from composition, layer, and role.
///
/// Layout: `comp_id[31:0] << 32 | layer_id[23:0] << 8 | role[7:0]`.
/// Callers with untrusted or long-lived IDs should validate with
/// [`try_deterministic_node_id`] first.
pub fn deterministic_node_id(comp_id: CompId, layer_id: LayerId, role: NodeRole) -> NodeId {
    debug_assert!(
        comp_id.raw() <= MAX_ENCODABLE_COMP_ID,
        "comp_id {} exceeds 32-bit deterministic_node_id range",
        comp_id.raw()
    );
    debug_assert!(
        layer_id.raw() <= MAX_ENCODABLE_LAYER_ID,
        "layer_id {} exceeds 24-bit deterministic_node_id range",
        layer_id.raw()
    );
    let comp_bits = comp_id.raw() & MAX_ENCODABLE_COMP_ID;
    let layer_bits = layer_id.raw() & MAX_ENCODABLE_LAYER_ID;
    let id = (comp_bits << 32) | (layer_bits << 8) | (role as u64);
    NodeId::new(id)
}

/// Decode the `(comp, layer, role)` packed by [`deterministic_node_id`].
///
/// Synthetic shell processors use this to resolve the layer whose properties
/// they apply, without capturing anything at registration time.
pub fn decode_deterministic_node_id(id: NodeId) -> Option<(CompId, LayerId, NodeRole)> {
    let raw = id.raw();
    let role = match raw & 0xFF {
        0 => NodeRole::Network,
        1 => NodeRole::Transform,
        2 => NodeRole::Opacity,
        3 => NodeRole::Merge,
        4 => NodeRole::Background,
        5 => NodeRole::Matte,
        _ => return None,
    };
    Some((
        CompId::new(raw >> 32),
        LayerId::new((raw >> 8) & MAX_ENCODABLE_LAYER_ID),
        role,
    ))
}

/// Derive a collision-free deterministic [`EdgeId`] for an edge between two
/// synthetic nodes in the same compiled composition (`LOW-CORE-01`).
///
/// Bit layout (64 bits, injective on all valid `(src, dst, dst_port)`):
/// - bit `63`: `1` (synthetic edge tag — disjoint from sequential user IDs)
/// - bits `36..63` (27 bits): `(src_layer[23:0] << 3) | src_role[2:0]`
/// - bits `9..36`  (27 bits): `(dst_layer[23:0] << 3) | dst_role[2:0]`
/// - bits `0..9`   (9 bits):  `dst_port[8:0]`
fn deterministic_edge_id(source: NodeId, target: NodeId, target_port: InputPortIndex) -> EdgeId {
    let pack_endpoint = |node: NodeId| -> u64 {
        let raw = node.raw();
        let layer_bits = (raw >> 8) & MAX_ENCODABLE_LAYER_ID;
        let role_bits = raw & 0x7;
        debug_assert!(
            (raw & 0xFF) <= 0x7,
            "NodeRole {} exceeds 3-bit packed edge endpoint slot",
            raw & 0xFF
        );
        (layer_bits << 3) | role_bits
    };
    debug_assert!(
        target_port.0 < (1 << 9),
        "target_port {} exceeds 9-bit packed edge port slot",
        target_port.0
    );
    let src = pack_endpoint(source);
    let dst = pack_endpoint(target);
    let port = (target_port.0 as u64) & 0x1FF;
    EdgeId::new((1u64 << 63) | (src << 36) | (dst << 9) | port)
}

// ===========================================================================
// Compilation result
// ===========================================================================

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("graph error during compilation: {0}")]
    GraphError(#[from] GraphError),

    #[error("composition {0:?} has no active layers")]
    NoActiveLayers(CompId),

    #[error(
        "composition id {} exceeds encodable 32-bit range (max {MAX_ENCODABLE_COMP_ID})",
        .0.raw()
    )]
    CompIdOutOfRange(CompId),

    #[error(
        "layer id {} exceeds encodable 24-bit range (max {MAX_ENCODABLE_LAYER_ID})",
        .0.raw()
    )]
    LayerIdOutOfRange(LayerId),

    #[error("synthetic edge id {0} already exists in target graph")]
    EdgeIdCollision(EdgeId),
}

fn add_synthetic_edge(
    graph: Graph,
    source: NodeId,
    source_port: OutputPortIndex,
    target: NodeId,
    target_port: InputPortIndex,
) -> Result<Graph, CompileError> {
    let edge_id = deterministic_edge_id(source, target, target_port);
    if graph.edge(edge_id).is_some() {
        return Err(CompileError::EdgeIdCollision(edge_id));
    }
    Ok(graph.add_edge(edge_id, source, source_port, target, target_port)?)
}

/// Result of compiling a single composition.
#[derive(Debug)]
pub struct CompilationResult {
    /// The graph with all synthetic nodes inserted.
    pub graph: Graph,
    /// The NodeId of the final output (last Merge node).
    pub output_node: NodeId,
    /// All synthetic NodeIds generated during compilation.
    pub synthetic_nodes: Vec<NodeId>,
}

// ===========================================================================
// Synthetic node builders
// ===========================================================================

fn synthetic_node(id: NodeId, type_key: &str, label: &str) -> Node {
    Node {
        id,
        type_key: type_key.to_string(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        parameters: Vec::new(),
        metadata: NodeMetadata {
            label: Some(label.to_string()),
            synthetic: true,
            ..NodeMetadata::default()
        },
        subnet: None,
        param_groups: std::collections::BTreeMap::new(),
    }
}

fn blend_mode_type_key(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "comp.merge.normal",
        BlendMode::Add => "comp.merge.add",
        BlendMode::Multiply => "comp.merge.multiply",
        BlendMode::Screen => "comp.merge.screen",
        BlendMode::Overlay => "comp.merge.overlay",
    }
}

fn fb_input(name: &str) -> InputPort {
    InputPort {
        name: name.to_string(),
        accepted_types: vec![DataTypeId::FRAME_BUFFER],
        is_param: false,
        is_variadic: false,
    }
}

fn fb_output() -> OutputPort {
    OutputPort {
        name: "output".to_string(),
        data_type: DataTypeId::FRAME_BUFFER,
    }
}

fn make_background_node(comp_id: CompId) -> Node {
    let id = deterministic_node_id(comp_id, LayerId::new(0), NodeRole::Background);
    let mut node = synthetic_node(id, "comp.background", "Composition [Background]");
    node.outputs.push(fb_output());
    node
}

/// Boundary node: evaluates the layer's network under layer-local time.
fn make_network_node(comp_id: CompId, layer: &Layer) -> Node {
    let id = deterministic_node_id(comp_id, layer.id, NodeRole::Network);
    let label = format!("{} [Network]", layer.name);
    let mut node = synthetic_node(id, "comp.network", &label);
    // Adjustment layers receive the composited lower stack here.
    node.inputs.push(fb_input("source"));
    node.outputs.push(fb_output());
    node
}

fn make_transform_node(comp_id: CompId, layer: &Layer) -> Node {
    let id = deterministic_node_id(comp_id, layer.id, NodeRole::Transform);
    let label = format!("{} [Transform]", layer.name);
    let mut node = synthetic_node(id, "comp.transform", &label);
    node.inputs.push(fb_input("input"));
    node.inputs.push(fb_input("parent_transform"));
    node.outputs.push(fb_output());
    node
}

fn make_opacity_node(comp_id: CompId, layer: &Layer) -> Node {
    let id = deterministic_node_id(comp_id, layer.id, NodeRole::Opacity);
    let label = format!("{} [Opacity]", layer.name);
    let mut node = synthetic_node(id, "comp.opacity", &label);
    node.inputs.push(fb_input("input"));
    node.outputs.push(fb_output());
    node
}

fn matte_type_key(kind: TrackMatteKind) -> &'static str {
    match kind {
        TrackMatteKind::Alpha => "comp.matte.alpha",
        TrackMatteKind::AlphaInverted => "comp.matte.alpha_inverted",
        TrackMatteKind::Luma => "comp.matte.luma",
        TrackMatteKind::LumaInverted => "comp.matte.luma_inverted",
    }
}

fn make_matte_node(comp_id: CompId, layer: &Layer, kind: TrackMatteKind) -> Node {
    let id = deterministic_node_id(comp_id, layer.id, NodeRole::Matte);
    let label = format!("{} [Matte]", layer.name);
    let mut node = synthetic_node(id, matte_type_key(kind), &label);
    node.inputs.push(fb_input("input"));
    node.inputs.push(fb_input("matte"));
    node.outputs.push(fb_output());
    node
}

fn make_merge_node(comp_id: CompId, layer: &Layer) -> Node {
    let id = deterministic_node_id(comp_id, layer.id, NodeRole::Merge);
    let label = format!("{} [Merge]", layer.name);
    let type_key = if layer.adjustment {
        "comp.merge.adjustment"
    } else {
        blend_mode_type_key(layer.blend_mode)
    };
    let mut node = synthetic_node(id, type_key, &label);
    node.inputs.push(fb_input("background"));
    node.inputs.push(fb_input("foreground"));
    node.outputs.push(fb_output());
    node
}

// ===========================================================================
// Solo/mute pre-pass
// ===========================================================================

/// Determine which layers are active after solo/mute filtering.
///
/// The rule itself lives on [`Composition::composites`], which is what the
/// Viewer's hit test reads too: what composites and what can be picked off the
/// screen have to be the same set.
///
/// A layer that serves as a track matte is kept even when muted or un-soloed:
/// its frame still feeds the matte stage, it just gets no Merge.
fn active_layers<'a>(
    comp: &'a Composition,
    matte_sources: &std::collections::HashSet<LayerId>,
) -> Vec<&'a Layer> {
    comp.layers
        .iter()
        .filter(|layer| comp.composites(layer) || matte_sources.contains(&layer.id))
        .collect()
}

// ===========================================================================
// Main compiler
// ===========================================================================

/// Compile a Composition's layers into the synthetic shell chain.
///
/// The resulting graph contains all existing nodes plus the synthetic nodes
/// generated from the composition's layers. Layer networks are **not**
/// flattened into the graph; the boundary node evaluates them at pull time
/// (REQ-LAYER-007).
pub fn compile_composition(
    comp: &Composition,
    graph: Graph,
) -> Result<CompilationResult, CompileError> {
    if comp.id.raw() > MAX_ENCODABLE_COMP_ID {
        return Err(CompileError::CompIdOutOfRange(comp.id));
    }
    let matte_sources = comp.matte_sources();
    let active = active_layers(comp, &matte_sources);
    for layer in &active {
        if layer.id.raw() > MAX_ENCODABLE_LAYER_ID {
            return Err(CompileError::LayerIdOutOfRange(layer.id));
        }
    }

    let mut g = graph;
    let background = make_background_node(comp.id);
    let background_id = background.id;
    let mut synthetic_nodes = vec![background_id];
    g = g.add_node(background)?;
    let mut prev_merge_id = background_id;
    let mut matte_edges: Vec<(NodeId, NodeId)> = Vec::new();

    // Process layers bottom-to-top (index 0 = bottom).
    for layer in &active {
        let has_frame = layer.has_frame_output();

        // 1. Network boundary (only for layers that produce a frame).
        let mut chain_tip: Option<NodeId> = None;
        if has_frame {
            let network = make_network_node(comp.id, layer);
            let network_id = network.id;
            synthetic_nodes.push(network_id);
            g = g.add_node(network)?;

            if layer.adjustment {
                // The composited lower stack feeds the adjustment network.
                g = add_synthetic_edge(
                    g,
                    prev_merge_id,
                    OutputPortIndex(0),
                    network_id,
                    InputPortIndex(0),
                )?;
            }
            chain_tip = Some(network_id);
        }

        // 2. Transform node (always: frameless layers follow the Null path).
        let transform = make_transform_node(comp.id, layer);
        let transform_id = transform.id;
        synthetic_nodes.push(transform_id);
        g = g.add_node(transform)?;

        if let Some(tip) = chain_tip {
            g = add_synthetic_edge(g, tip, OutputPortIndex(0), transform_id, InputPortIndex(0))?;
        }

        // 2b. Parent transform edge — a dependency edge only: the value is
        //     never read, `comp.transform` composes the parent chain from the
        //     document (composition::transform::world_matrix), and parenting
        //     applies whether or not the parent survives solo/mute filtering
        //     (REQ-LAYER-001). The edge exists so an edit to the parent's
        //     transform makes the child recompute, and it can only be wired
        //     when the parent has synthetic nodes at all — an inactive parent
        //     is not compiled, so there is no source to attach. Invalidation
        //     for that case is handled document-side in
        //     `Evaluator::set_document`, which drops the caches of every
        //     descendant of a shell-changed layer.
        if let Some(parent_id) = layer.parent
            && active.iter().any(|l| l.id == parent_id)
        {
            let parent_transform_id =
                deterministic_node_id(comp.id, parent_id, NodeRole::Transform);
            g = add_synthetic_edge(
                g,
                parent_transform_id,
                OutputPortIndex(0),
                transform_id,
                InputPortIndex(1),
            )?;
        }

        // Layers without a frame output stop here (frameless Null / Audio layers).
        if !has_frame {
            continue;
        }

        // 3. Opacity, then the Matte stage when the layer has a working
        //    matte, then Merge. Adjustment layers skip Opacity: their
        //    opacity acts as the effect strength inside the adjustment merge
        //    (REQ-LAYER-010).
        let mut foreground_tip = if layer.adjustment {
            transform_id
        } else {
            let opacity = make_opacity_node(comp.id, layer);
            let opacity_id = opacity.id;
            synthetic_nodes.push(opacity_id);
            g = g.add_node(opacity)?;

            g = add_synthetic_edge(
                g,
                transform_id,
                OutputPortIndex(0),
                opacity_id,
                InputPortIndex(0),
            )?;
            opacity_id
        };

        // A matte source stops at Opacity: the Matte stage of its target reads
        // it there, and it must not composite on its own.
        if matte_sources.contains(&layer.id) {
            continue;
        }

        if let Some((source, kind)) = comp.track_matte_of(layer) {
            let matte = make_matte_node(comp.id, layer, kind);
            let matte_id = matte.id;
            synthetic_nodes.push(matte_id);
            g = g.add_node(matte)?;
            g = add_synthetic_edge(
                g,
                foreground_tip,
                OutputPortIndex(0),
                matte_id,
                InputPortIndex(0),
            )?;
            // The source's chain may come later in the stack, so its edge is
            // wired once every node exists.
            matte_edges.push((
                deterministic_node_id(comp.id, source.id, NodeRole::Opacity),
                matte_id,
            ));
            foreground_tip = matte_id;
        }

        let merge = make_merge_node(comp.id, layer);
        let merge_id = merge.id;
        synthetic_nodes.push(merge_id);
        g = g.add_node(merge)?;

        // Background input: previous merge output (if any).
        g = add_synthetic_edge(
            g,
            prev_merge_id,
            OutputPortIndex(0),
            merge_id,
            InputPortIndex(0),
        )?;

        // Foreground input.
        g = add_synthetic_edge(
            g,
            foreground_tip,
            OutputPortIndex(0),
            merge_id,
            InputPortIndex(1),
        )?;

        prev_merge_id = merge_id;
    }

    for (source_tip, matte_id) in matte_edges {
        g = add_synthetic_edge(
            g,
            source_tip,
            OutputPortIndex(0),
            matte_id,
            InputPortIndex(1),
        )?;
    }

    Ok(CompilationResult {
        output_node: prev_merge_id,
        graph: g,
        synthetic_nodes,
    })
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Graph;
    use crate::id::{AssetId, CompId, LayerId};

    fn test_comp() -> Composition {
        Composition::new(
            CompId::new(1),
            "Test",
            (1920, 1080),
            crate::types::FrameRate::new(30, 1),
            300,
        )
    }

    /// Layer whose network has an Out node with a `frame` input.
    fn frame_layer(id: u64) -> Layer {
        let out = Node::new(NodeId::new(10_000 + id), crate::network::NET_OUT_TYPE_KEY)
            .with_input(crate::network::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
        let network = Graph::new().add_node(out).unwrap();
        Layer::new(LayerId::new(id), format!("Layer {id}"), network).with_time(0, 0, 300)
    }

    /// Null layer: network without a frame output.
    fn null_layer(id: u64) -> Layer {
        Layer::new(LayerId::new(id), format!("Null {id}"), Graph::new()).with_time(0, 0, 300)
    }

    fn audio_layer(id: u64) -> Layer {
        let mut layer = null_layer(id);
        layer.audio = Some(crate::composition::AudioSource::new(AssetId::next(), 0));
        layer
    }

    #[test]
    fn deterministic_id_is_stable() {
        let id1 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Network);
        let id2 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Network);
        assert_eq!(id1, id2);
    }

    #[test]
    fn deterministic_id_roundtrip() {
        let id = deterministic_node_id(CompId::new(7), LayerId::new(42), NodeRole::Merge);
        let (c, l, r) = decode_deterministic_node_id(id).unwrap();
        assert_eq!(c, CompId::new(7));
        assert_eq!(l, LayerId::new(42));
        assert_eq!(r, NodeRole::Merge);
    }

    #[test]
    fn compile_single_layer() {
        let comp = test_comp().add_layer(frame_layer(1));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        // Background + Network + Transform + Opacity + Merge = 5 nodes.
        assert_eq!(result.synthetic_nodes.len(), 5);
        assert_eq!(result.graph.node_count(), 5);

        for node in result.graph.nodes() {
            assert!(node.metadata.synthetic);
        }
    }

    #[test]
    fn compile_three_layers() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(frame_layer(2))
            .add_layer(frame_layer(3));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        assert_eq!(result.synthetic_nodes.len(), 13);

        let merge_3 = deterministic_node_id(CompId::new(1), LayerId::new(3), NodeRole::Merge);
        assert_eq!(result.output_node, merge_3);
    }

    #[test]
    fn null_layer_only_gets_transform() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(null_layer(2));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        // Background: 1 node; frame layer: 4 nodes; null layer: 1 Transform node.
        assert_eq!(result.synthetic_nodes.len(), 6);
        let null_transform =
            deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Transform);
        assert!(result.graph.node(null_transform).is_some());
        // Output stays the frame layer's merge.
        let merge_1 = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Merge);
        assert_eq!(result.output_node, merge_1);
    }

    #[test]
    fn audio_layer_does_not_add_to_the_merge_chain() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(audio_layer(2));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        assert_eq!(
            result
                .graph
                .nodes()
                .filter(|node| node.type_key.starts_with("comp.merge."))
                .count(),
            1,
            "the frameless audio layer must not add a Merge node"
        );
        assert!(
            result
                .graph
                .node(deterministic_node_id(
                    CompId::new(1),
                    LayerId::new(2),
                    NodeRole::Transform,
                ))
                .is_some(),
            "audio layers follow the existing null-layer transform path"
        );
    }

    #[test]
    fn all_null_layers_output_the_composition_background() {
        let comp = test_comp().add_layer(null_layer(1));
        let result = compile_composition(&comp, Graph::new()).unwrap();
        assert_eq!(
            result.output_node,
            deterministic_node_id(comp.id, LayerId::new(0), NodeRole::Background)
        );
    }

    #[test]
    fn solo_filters_non_solo_layers() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer({
                let mut l = frame_layer(2);
                l.solo = true;
                l
            })
            .add_layer(frame_layer(3));

        let result = compile_composition(&comp, Graph::new()).unwrap();
        assert_eq!(result.synthetic_nodes.len(), 5);
    }

    #[test]
    fn muted_layer_excluded() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer({
                let mut l = frame_layer(2);
                l.muted = true;
                l
            })
            .add_layer(frame_layer(3));

        let result = compile_composition(&comp, Graph::new()).unwrap();
        assert_eq!(result.synthetic_nodes.len(), 9);
    }

    #[test]
    fn parent_transform_edge() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(frame_layer(2).with_parent(LayerId::new(1)));

        let result = compile_composition(&comp, Graph::new()).unwrap();

        let parent_transform =
            deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Transform);
        let child_transform =
            deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Transform);

        let has_parent_edge = result.graph.edges().any(|e| {
            e.source == parent_transform
                && e.target == child_transform
                && e.target_port == InputPortIndex(1)
        });
        assert!(has_parent_edge);
    }

    #[test]
    fn null_parent_still_receives_transform_node_for_edge() {
        let comp = test_comp()
            .add_layer(null_layer(1))
            .add_layer(frame_layer(2).with_parent(LayerId::new(1)));

        let result = compile_composition(&comp, Graph::new()).unwrap();

        let parent_transform =
            deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Transform);
        assert!(result.graph.node(parent_transform).is_some());
    }

    #[test]
    fn merge_chain_connects_sequentially() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(frame_layer(2))
            .add_layer(frame_layer(3));

        let result = compile_composition(&comp, Graph::new()).unwrap();

        let merge_1 = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Merge);
        let merge_2 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Merge);
        let merge_3 = deterministic_node_id(CompId::new(1), LayerId::new(3), NodeRole::Merge);

        let has_1_to_2 = result.graph.edges().any(|e| {
            e.source == merge_1 && e.target == merge_2 && e.target_port == InputPortIndex(0)
        });
        assert!(has_1_to_2);

        let has_2_to_3 = result.graph.edges().any(|e| {
            e.source == merge_2 && e.target == merge_3 && e.target_port == InputPortIndex(0)
        });
        assert!(has_2_to_3);
    }

    #[test]
    fn layer_chain_topology() {
        let comp = test_comp().add_layer(frame_layer(1));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        let network = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Network);
        let transform = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Transform);
        let opacity = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Opacity);
        let merge = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Merge);

        let has_edge = |from: NodeId, to: NodeId| {
            result
                .graph
                .edges()
                .any(|e| e.source == from && e.target == to)
        };

        assert!(has_edge(network, transform));
        assert!(has_edge(transform, opacity));
        assert!(has_edge(opacity, merge));
    }

    #[test]
    fn adjustment_layer_topology() {
        let mut adj = frame_layer(2);
        adj.adjustment = true;
        let comp = test_comp().add_layer(frame_layer(1)).add_layer(adj);

        let result = compile_composition(&comp, Graph::new()).unwrap();

        let merge_1 = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Merge);
        let network_2 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Network);
        let transform_2 =
            deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Transform);
        let merge_2 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Merge);

        // Adjustment merge uses the dedicated type key.
        let merge_node = result.graph.node(merge_2).unwrap();
        assert_eq!(merge_node.type_key, "comp.merge.adjustment");

        let has_edge = |from: NodeId, to: NodeId, port: u32| {
            result.graph.edges().any(|e| {
                e.source == from && e.target == to && e.target_port == InputPortIndex(port)
            })
        };

        // Lower stack → boundary source; lower stack → adjustment merge bg;
        // boundary → transform → adjustment merge fg. No Opacity node.
        assert!(has_edge(merge_1, network_2, 0));
        assert!(has_edge(merge_1, merge_2, 0));
        assert!(has_edge(network_2, transform_2, 0));
        assert!(has_edge(transform_2, merge_2, 1));
        let opacity_2 = deterministic_node_id(CompId::new(1), LayerId::new(2), NodeRole::Opacity);
        assert!(result.graph.node(opacity_2).is_none());

        // 1 background + 4 (layer 1) + 3 (boundary + transform + merge) = 8.
        assert_eq!(result.synthetic_nodes.len(), 8);
    }

    /// Every node (id, type key) and edge (source, port, target, port) of a
    /// compilation as sorted text lines — the topology a snapshot pins.
    fn topology(result: &CompilationResult) -> Vec<String> {
        let mut lines: Vec<String> = result
            .graph
            .nodes()
            .map(|n| format!("node {} {}", n.id.raw(), n.type_key))
            .chain(result.graph.edges().map(|e| {
                format!(
                    "edge {}:{} -> {}:{}",
                    e.source.raw(),
                    e.source_port.0,
                    e.target.raw(),
                    e.target_port.0
                )
            }))
            .collect();
        lines.sort();
        lines
    }

    #[test]
    fn time_remap_does_not_change_the_compiled_topology() {
        // The remap only changes the time the boundary node evaluates the
        // layer's network at, so it needs no node of its own.
        let plain = test_comp().add_layer(frame_layer(1));
        let mut remapped_layer = frame_layer(1);
        remapped_layer.time_remap =
            Some(crate::animation::channel::AnimationChannel::constant(5.0));
        let remapped = test_comp().add_layer(remapped_layer);

        let plain = topology(&compile_composition(&plain, Graph::new()).unwrap());
        let remapped = topology(&compile_composition(&remapped, Graph::new()).unwrap());
        assert_eq!(plain, remapped);
        // Background + network/transform/opacity/merge, and four edges.
        assert_eq!(plain.len(), 5 + 4);
    }

    fn matted(mut layer: Layer, source: u64, kind: TrackMatteKind) -> Layer {
        layer.track_matte = Some(crate::composition::TrackMatte {
            layer: LayerId::new(source),
            kind,
        });
        layer
    }

    fn node_of(layer: u64, role: NodeRole) -> NodeId {
        deterministic_node_id(CompId::new(1), LayerId::new(layer), role)
    }

    fn merge_count(result: &CompilationResult) -> usize {
        result
            .graph
            .nodes()
            .filter(|n| n.type_key.starts_with("comp.merge."))
            .count()
    }

    #[test]
    fn track_matte_topology_has_no_merge_for_the_source() {
        // Layer 1 (target, bottom) is matted by layer 2 (source, above it).
        let comp = test_comp()
            .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Luma))
            .add_layer(frame_layer(2));
        let result = compile_composition(&comp, Graph::new()).unwrap();

        let edge = |from: NodeId, to: NodeId, port: u32| {
            result.graph.edges().any(|e| {
                e.source == from && e.target == to && e.target_port == InputPortIndex(port)
            })
        };
        let matte = node_of(1, NodeRole::Matte);
        assert_eq!(
            result.graph.node(matte).unwrap().type_key,
            "comp.matte.luma"
        );
        assert!(edge(node_of(1, NodeRole::Opacity), matte, 0));
        assert!(edge(node_of(2, NodeRole::Opacity), matte, 1));
        assert!(edge(matte, node_of(1, NodeRole::Merge), 1));

        // The source keeps its chain up to Opacity but never merges.
        assert!(result.graph.node(node_of(2, NodeRole::Opacity)).is_some());
        assert!(result.graph.node(node_of(2, NodeRole::Merge)).is_none());
        assert_eq!(merge_count(&result), 1);
        assert_eq!(result.output_node, node_of(1, NodeRole::Merge));
        // background + 4 (target) + matte + 3 (source: network/transform/opacity).
        assert_eq!(result.synthetic_nodes.len(), 1 + 4 + 1 + 3);
        assert_eq!(
            result.graph.topological_sort().unwrap().len(),
            result.graph.node_count()
        );
    }

    #[test]
    fn track_matte_source_below_the_target_compiles_too() {
        let comp = test_comp().add_layer(frame_layer(1)).add_layer(matted(
            frame_layer(2),
            1,
            TrackMatteKind::AlphaInverted,
        ));
        let result = compile_composition(&comp, Graph::new()).unwrap();
        let matte = node_of(2, NodeRole::Matte);
        assert_eq!(
            result.graph.node(matte).unwrap().type_key,
            "comp.matte.alpha_inverted"
        );
        assert!(result.graph.node(node_of(1, NodeRole::Merge)).is_none());
        assert_eq!(result.output_node, node_of(2, NodeRole::Merge));
        assert!(result.graph.topological_sort().is_ok());
    }

    #[test]
    fn a_track_matte_that_cannot_work_compiles_as_no_matte() {
        let mut adjustment = frame_layer(2);
        adjustment.adjustment = true;
        let cases: Vec<(&str, Composition)> = vec![
            (
                "missing source",
                test_comp().add_layer(matted(frame_layer(1), 9, TrackMatteKind::Alpha)),
            ),
            (
                "the layer itself",
                test_comp().add_layer(matted(frame_layer(1), 1, TrackMatteKind::Alpha)),
            ),
            (
                "no frame output",
                test_comp()
                    .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
                    .add_layer(null_layer(2)),
            ),
            (
                "cycle",
                test_comp()
                    .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
                    .add_layer(matted(frame_layer(2), 1, TrackMatteKind::Luma)),
            ),
            (
                "adjustment source",
                test_comp()
                    .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
                    .add_layer(adjustment),
            ),
        ];
        for (name, comp) in cases {
            let result =
                compile_composition(&comp, Graph::new()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(
                result
                    .graph
                    .nodes()
                    .all(|n| !n.type_key.starts_with("comp.matte.")),
                "{name}: a matte stage was compiled"
            );
            // Every composited layer still merges: nothing is dropped.
            let expected = comp.layers.iter().filter(|l| comp.composites(l)).count()
                - usize::from(name == "no frame output");
            assert_eq!(merge_count(&result), expected, "{name}");
        }
    }

    #[test]
    fn a_muted_source_still_mattes_without_merging() {
        let mut muted = frame_layer(2);
        muted.muted = true;
        let comp = test_comp()
            .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
            .add_layer(muted);
        let result = compile_composition(&comp, Graph::new()).unwrap();
        let matte = node_of(1, NodeRole::Matte);
        assert!(result.graph.node(matte).is_some());
        assert!(result.graph.node(node_of(2, NodeRole::Network)).is_some());
        assert!(
            result
                .graph
                .edges()
                .any(|e| e.source == node_of(2, NodeRole::Opacity)
                    && e.target == matte
                    && e.target_port == InputPortIndex(1))
        );
        assert!(result.graph.node(node_of(2, NodeRole::Merge)).is_none());
        assert_eq!(merge_count(&result), 1);
        assert!(result.graph.topological_sort().is_ok());
    }

    #[test]
    fn a_three_cycle_and_a_chain_never_swallow_the_composite() {
        // A→B→C→A: nobody can be a source, everyone composites.
        let cycle = test_comp()
            .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
            .add_layer(matted(frame_layer(2), 3, TrackMatteKind::Alpha))
            .add_layer(matted(frame_layer(3), 1, TrackMatteKind::Alpha));
        let result = compile_composition(&cycle, Graph::new()).unwrap();
        assert_eq!(merge_count(&result), 3);
        assert!(cycle.matte_sources().is_empty());

        // A→B→C: B has a matte so A's is unusable; B→C works, C is the source.
        let chain = test_comp()
            .add_layer(matted(frame_layer(1), 2, TrackMatteKind::Alpha))
            .add_layer(matted(frame_layer(2), 3, TrackMatteKind::Alpha))
            .add_layer(frame_layer(3));
        let result = compile_composition(&chain, Graph::new()).unwrap();
        assert!(result.graph.node(node_of(1, NodeRole::Matte)).is_none());
        assert!(result.graph.node(node_of(2, NodeRole::Matte)).is_some());
        assert!(result.graph.node(node_of(1, NodeRole::Merge)).is_some());
        assert!(result.graph.node(node_of(2, NodeRole::Merge)).is_some());
        assert!(result.graph.node(node_of(3, NodeRole::Merge)).is_none());
        assert!(!chain.can_be_matte_of(LayerId::new(1), LayerId::new(2)));
        assert!(chain.can_be_matte_of(LayerId::new(1), LayerId::new(3)));
    }

    /// The picker follows the target side of the rule too: a frameless or
    /// adjustment layer is offered no matte source.
    #[test]
    fn layers_that_cannot_be_matted_are_offered_no_source() {
        let mut adj = frame_layer(3);
        adj.adjustment = true;
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(null_layer(2))
            .add_layer(adj);
        assert!(!comp.can_be_matte_of(LayerId::new(2), LayerId::new(1)));
        assert!(!comp.can_be_matte_of(LayerId::new(3), LayerId::new(1)));
    }

    #[test]
    fn matte_kind_tracks_into_the_type_key() {
        for (kind, key) in [
            (TrackMatteKind::Alpha, "comp.matte.alpha"),
            (TrackMatteKind::AlphaInverted, "comp.matte.alpha_inverted"),
            (TrackMatteKind::Luma, "comp.matte.luma"),
            (TrackMatteKind::LumaInverted, "comp.matte.luma_inverted"),
        ] {
            let comp = test_comp()
                .add_layer(matted(frame_layer(1), 2, kind))
                .add_layer(frame_layer(2));
            let result = compile_composition(&comp, Graph::new()).unwrap();
            assert_eq!(
                result
                    .graph
                    .node(node_of(1, NodeRole::Matte))
                    .unwrap()
                    .type_key,
                key
            );
        }
    }

    #[test]
    fn matte_role_roundtrips_through_the_node_id() {
        let id = deterministic_node_id(CompId::new(3), LayerId::new(4), NodeRole::Matte);
        assert_eq!(
            decode_deterministic_node_id(id),
            Some((CompId::new(3), LayerId::new(4), NodeRole::Matte))
        );
    }

    #[test]
    fn blend_mode_produces_correct_type_key() {
        let mut layer = frame_layer(1);
        layer.blend_mode = BlendMode::Multiply;
        let comp = test_comp().add_layer(layer);

        let result = compile_composition(&comp, Graph::new()).unwrap();
        let merge_id = deterministic_node_id(CompId::new(1), LayerId::new(1), NodeRole::Merge);
        let merge_node = result.graph.node(merge_id).unwrap();
        assert_eq!(merge_node.type_key, "comp.merge.multiply");
    }

    #[test]
    fn recompile_produces_same_ids() {
        let comp = test_comp().add_layer(frame_layer(1));

        let r1 = compile_composition(&comp, Graph::new()).unwrap();
        let r2 = compile_composition(&comp, Graph::new()).unwrap();

        assert_eq!(r1.output_node, r2.output_node);
        assert_eq!(r1.synthetic_nodes, r2.synthetic_nodes);
    }

    #[test]
    fn topological_sort_succeeds_after_compile() {
        let comp = test_comp()
            .add_layer(frame_layer(1))
            .add_layer(frame_layer(2).with_parent(LayerId::new(1)))
            .add_layer(frame_layer(3));

        let result = compile_composition(&comp, Graph::new()).unwrap();
        let order = result.graph.topological_sort();
        assert!(order.is_ok());
        assert_eq!(order.unwrap().len(), result.graph.node_count());
    }

    /// Layer IDs at or above `2^24` and comp IDs at or above `2^32` must fail
    /// explicitly rather than silently truncating and aliasing another node
    /// (`SWEEP-5-07`, `LOW-CORE-01`).
    #[test]
    fn out_of_range_comp_and_layer_ids_fail_explicitly() {
        let too_large_layer = LayerId::new(1 << 24);
        let comp = test_comp().add_layer(frame_layer(too_large_layer.raw()));
        let err = compile_composition(&comp, Graph::new()).unwrap_err();
        assert!(
            matches!(err, CompileError::LayerIdOutOfRange(id) if id == too_large_layer),
            "expected LayerIdOutOfRange, got {err:?}"
        );

        let too_large_comp = CompId::new(1 << 32);
        let comp = Composition::new(
            too_large_comp,
            "Overflow Comp",
            (1920, 1080),
            crate::types::FrameRate::new(30, 1),
            100,
        )
        .add_layer(frame_layer(1));
        let err = compile_composition(&comp, Graph::new()).unwrap_err();
        assert!(
            matches!(err, CompileError::CompIdOutOfRange(id) if id == too_large_comp),
            "expected CompIdOutOfRange, got {err:?}"
        );

        // Maximum encodable boundary IDs succeed and decode back losslessly.
        let max_comp = CompId::new(MAX_ENCODABLE_COMP_ID);
        let max_layer = LayerId::new(MAX_ENCODABLE_LAYER_ID);
        let boundary = Composition::new(
            max_comp,
            "Boundary Comp",
            (1920, 1080),
            crate::types::FrameRate::new(30, 1),
            100,
        )
        .add_layer(frame_layer(max_layer.raw()));
        let result = compile_composition(&boundary, Graph::new()).expect("max boundary compiles");
        let merge_id = try_deterministic_node_id(max_comp, max_layer, NodeRole::Merge).unwrap();
        assert_eq!(
            decode_deterministic_node_id(merge_id),
            Some((max_comp, max_layer, NodeRole::Merge))
        );
        assert!(result.graph.node(merge_id).is_some());
    }

    /// Edge pairs that collided under the legacy `source * 0x9E3779B9 ^ target`
    /// hash must receive distinct `EdgeId`s under the packed encoder, and the
    /// packed layout must be injective over `(src_layer, src_role, dst_layer,
    /// dst_role, dst_port)` (`SWEEP-5-07`, `LOW-CORE-01`).
    #[test]
    fn packed_edge_id_separates_legacy_hash_collisions() {
        let legacy_hash = |s: NodeId, t: NodeId| s.raw().wrapping_mul(0x9E37_79B9) ^ t.raw();
        let comp = CompId::new(0);

        // Two distinct synthetic edge pairs with identical legacy hash:
        // s1 and s2 share role=Transform so `(s1 * C) ^ (s2 * C)` has zero
        // low 8 bits, yielding a valid synthetic `t2` with role=Opacity.
        let s1 = deterministic_node_id(comp, LayerId::new(1), NodeRole::Transform);
        let t1 = deterministic_node_id(comp, LayerId::new(1), NodeRole::Opacity);
        let s2 = deterministic_node_id(comp, LayerId::new(2), NodeRole::Transform);
        let t2 = NodeId::new(legacy_hash(s1, t1) ^ s2.raw().wrapping_mul(0x9E37_79B9));
        assert!(
            decode_deterministic_node_id(t2).is_some_and(|(_, _, r)| r == NodeRole::Opacity),
            "constructed t2 must be a valid synthetic node id"
        );
        assert_ne!((s1, t1), (s2, t2));
        assert_eq!(
            legacy_hash(s1, t1),
            legacy_hash(s2, t2),
            "sanity: legacy hash collides on this pair"
        );

        let e1 = deterministic_edge_id(s1, t1, InputPortIndex(0));
        let e2 = deterministic_edge_id(s2, t2, InputPortIndex(0));
        assert_ne!(e1, e2, "packed EdgeId must be collision-free");

        // Same endpoints on different target input ports must also be distinct,
        // and all synthetic EdgeIds carry the top tag bit.
        let e1_port1 = deterministic_edge_id(s1, t1, InputPortIndex(1));
        assert_ne!(e1, e1_port1);
        assert_ne!(e1.raw() & (1u64 << 63), 0);
    }

    #[test]
    fn compiling_second_composition_with_overlapping_layer_ids_into_same_graph_errors() {
        let comp_a = Composition::new(
            CompId::new(1),
            "Comp A",
            (64, 64),
            crate::types::FrameRate::new(24, 1),
            100,
        )
        .add_layer(frame_layer(1));
        let comp_b = Composition::new(
            CompId::new(2),
            "Comp B",
            (64, 64),
            crate::types::FrameRate::new(24, 1),
            100,
        )
        .add_layer(frame_layer(1));

        let first = compile_composition(&comp_a, Graph::new()).expect("first compile succeeds");
        let err = compile_composition(&comp_b, first.graph)
            .expect_err("overlapping synthetic edge IDs in non-empty graph must error");
        assert!(
            matches!(err, CompileError::EdgeIdCollision(_)),
            "expected EdgeIdCollision, got {err:?}"
        );
    }
}
