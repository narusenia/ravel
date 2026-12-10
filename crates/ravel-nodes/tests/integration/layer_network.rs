// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Evaluation tests for the layer-network model: layer-local time
//! (REQ-LAYER-006), custom parameters on the In node (REQ-LAYER-002/004),
//! adjustment layers (REQ-LAYER-010), and null layers (REQ-LAYER-005).

use ravel_core::animation::channel::AnimationChannel;
use ravel_core::animation::curve::KeyframeCurve;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::composition::compile::compile_composition;
use ravel_core::composition::compile::{NodeRole, deterministic_node_id};
use ravel_core::composition::{Composition, Document, Layer};
use ravel_core::eval::{EvalContext, EvalScope, Evaluator, NodeProcessor, ResolvedParams};
use ravel_core::graph::{Graph, Node, ParameterValue};
use ravel_core::id::{
    AssetId, CompId, DataTypeId, EdgeId, InputPortIndex, LayerId, NodeId, OutputPortIndex,
};
use ravel_core::network as net;
use ravel_core::types::{FrameBuffer, FrameRate, NodeData, Scalar};
use ravel_gpu::{GpuContext, ShaderManager};
use ravel_media::frame_cache::MediaFrameCache;
use ravel_nodes::{register_all_processors, shared_texture_pool};
use std::sync::Arc;

const FPS: FrameRate = FrameRate { num: 30, den: 1 };

// ===========================================================================
// Helpers
// ===========================================================================

/// Emits a fixed FrameBuffer regardless of inputs (test source node).
struct FbSource(FrameBuffer);

impl NodeProcessor for FbSource {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        Ok(Arc::new(self.0.clone()))
    }
}

/// Emits a fixed Geometry regardless of inputs (test source node).
struct GeoSource(ravel_geometry::Geometry);

impl NodeProcessor for GeoSource {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        Ok(Arc::new(self.0.clone()))
    }
}

/// The chain's output frame in CPU memory.
///
/// The shell's transform and opacity processors leave their result resident in
/// VRAM, and a one-sided merge passes its input straight through, so which
/// representation a composition's output carries depends on how many layers it
/// has and which shell nodes short-circuited. Every assertion below is about
/// pixels, not about representation.
fn frame(out: &Arc<dyn NodeData>) -> FrameBuffer {
    ravel_nodes::ensure_cpu(out.as_ref())
        .expect("the chain output is a frame")
        .into_owned()
}

fn solid_fb(width: u32, height: u32, rgba: [f32; 4]) -> FrameBuffer {
    let n = (width * height) as usize;
    let mut data = Vec::with_capacity(n * 4);
    for _ in 0..n {
        data.extend_from_slice(&rgba);
    }
    FrameBuffer::from_f32(width, height, data)
}

fn in_node(id: u64) -> Node {
    Node::new(NodeId::new(id), net::NET_IN_TYPE_KEY)
        .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
        .with_output(net::PORT_TIME, DataTypeId::SCALAR)
        .with_output(net::PORT_SOURCE, DataTypeId::FRAME_BUFFER)
}

fn out_node(id: u64) -> Node {
    Node::new(NodeId::new(id), net::NET_OUT_TYPE_KEY)
        .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER])
}

fn setup(comp: &Composition, networks: &[&Graph]) -> (Evaluator, Graph, NodeId) {
    let result = compile_composition(comp, Graph::new()).expect("compile succeeds");
    let gpu = GpuContext::new_blocking().expect("GPU adapter required for registration");
    let mut shaders = ShaderManager::new(gpu.clone());
    let pool = shared_texture_pool(&gpu);
    let media_frames = MediaFrameCache::standalone();
    let mut evaluator = Evaluator::new();
    register_all_processors(
        &mut evaluator,
        &result.graph,
        &gpu,
        &mut shaders,
        &pool,
        &media_frames,
    );
    for network in networks {
        register_all_processors(
            &mut evaluator,
            network,
            &gpu,
            &mut shaders,
            &pool,
            &media_frames,
        );
    }
    (evaluator, result.graph, result.output_node)
}

// ===========================================================================
// Layer-local time (REQ-LAYER-006)
// ===========================================================================

/// `net.in(t) → net.out(frame)`: the boundary returns the layer-local time
/// in seconds, so tests can observe exactly which context the network saw.
fn time_probe_network() -> Graph {
    Graph::new()
        .add_node(in_node(600))
        .unwrap()
        .add_node(out_node(601))
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(600),
            OutputPortIndex(1), // `t`
            NodeId::new(601),
            InputPortIndex(0), // `frame`
        )
        .unwrap()
}

#[test]
fn network_evaluates_in_layer_local_time() {
    let network = time_probe_network();
    let comp = Composition::new(CompId::new(1), "Time", (16, 16), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Probe", network.clone()).with_time(10, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    // Comp frame 15 → local frame 5 → t = 5/30 s.
    let ctx = EvalContext::new(15, FPS, (16, 16));
    let out = evaluator.evaluate(&graph, output, &ctx).unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!((t.0 - 5.0 / 30.0).abs() < 1e-6, "t = {}", t.0);

    // Comp frame 25 → local frame 15 → t = 15/30 s. The boundary sees a new
    // local frame, so the network re-evaluates without any dirty marking.
    let ctx = EvalContext::new(25, FPS, (16, 16));
    let out = evaluator.evaluate(&graph, output, &ctx).unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!((t.0 - 15.0 / 30.0).abs() < 1e-6, "t = {}", t.0);
}

#[test]
fn outside_display_interval_is_transparent_without_evaluating() {
    let network = time_probe_network();
    let comp = Composition::new(CompId::new(1), "Time", (16, 16), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Probe", network.clone()).with_time(10, 0, 20));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    // Comp frame 5 < start_frame 10 → transparent frame, network not evaluated.
    let ctx = EvalContext::new(5, FPS, (16, 16));
    let out = evaluator.evaluate(&graph, output, &ctx).unwrap();
    let fb = frame(&out);
    assert!(fb.as_f32().iter().all(|v| v.abs() < 1e-6));
}

// ===========================================================================
// Shell time remap
// ===========================================================================

fn linear_keys(keys: &[(u64, f32)]) -> AnimationChannel {
    let mut curve = KeyframeCurve::new();
    for &(frame, value) in keys {
        curve.insert(frame, value, Interpolation::Linear);
    }
    AnimationChannel::keyframes(curve)
}

/// The network's `t` output (seconds) at `comp_frame`, for a layer placed at
/// comp frame 10 showing `[0, 100)` with the given remap.
fn probed_time(remap: Option<AnimationChannel>, comp_frame: u64) -> f32 {
    let network = time_probe_network();
    let mut layer = Layer::new(LayerId::new(1), "Probe", network.clone()).with_time(10, 0, 100);
    layer.time_remap = remap;
    let comp = Composition::new(CompId::new(1), "Remap", (16, 16), FPS, 300).add_layer(layer);
    let doc = Document::default().with_composition(comp.clone());
    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(comp_frame, FPS, (16, 16)))
        .unwrap();
    out.downcast_ref::<Scalar>().unwrap().0
}

#[test]
fn identity_time_remap_matches_no_remap() {
    let identity = linear_keys(&[(0, 0.0), (99, 99.0)]);
    for frame in [10, 15, 40, 109] {
        let plain = probed_time(None, frame);
        let remapped = probed_time(Some(identity.clone()), frame);
        assert!((plain - remapped).abs() < 1e-6, "frame {frame}");
    }
}

#[test]
fn double_speed_remap_reads_twice_as_far() {
    // Local 5 (comp 15) → source 10.
    let t = probed_time(Some(linear_keys(&[(0, 0.0), (49, 98.0)])), 15);
    assert!((t - 10.0 / 30.0).abs() < 1e-5, "t = {t}");
}

#[test]
fn half_speed_remap_reads_half_as_far() {
    // Local 5 (comp 15) → source 2.5: the fraction survives into `time`.
    let t = probed_time(Some(linear_keys(&[(0, 0.0), (99, 49.5)])), 15);
    assert!((t - 2.5 / 30.0).abs() < 1e-5, "t = {t}");
}

#[test]
fn remap_past_either_end_holds_the_first_and_last_visible_frame() {
    // Below `in_frame` and above `out_frame - 1` (= 99) both clamp.
    let below = probed_time(Some(AnimationChannel::constant(-20.0)), 15);
    assert!(below.abs() < 1e-6, "below = {below}");
    let above = probed_time(Some(AnimationChannel::constant(500.0)), 15);
    assert!((above - 99.0 / 30.0).abs() < 1e-5, "above = {above}");
}

#[test]
fn remap_does_not_change_the_display_interval() {
    // Comp frame 5 is before start_frame 10: hidden whatever the remap says.
    let network = time_probe_network();
    let mut layer = Layer::new(LayerId::new(1), "Probe", network.clone()).with_time(10, 0, 100);
    layer.time_remap = Some(AnimationChannel::constant(50.0));
    let comp = Composition::new(CompId::new(1), "Remap", (16, 16), FPS, 300).add_layer(layer);
    let doc = Document::default().with_composition(comp.clone());
    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(5, FPS, (16, 16)))
        .unwrap();
    assert!(frame(&out).as_f32().iter().all(|v| v.abs() < 1e-6));
}

#[test]
fn half_speed_remap_samples_network_animation_between_frames() {
    // `amount` animates 0 → 10 over frames 0..10 (value == frame). At half
    // speed, local frame 1 is source frame 0.5, so the parameter reads 0.5:
    // the fraction reaches the animation instead of being rounded to 0 or 1.
    let mut curve = KeyframeCurve::new();
    curve.insert(0, 0.0, Interpolation::Linear);
    curve.insert(10, 10.0, Interpolation::Linear);
    let in_n = in_node(620)
        .with_output("amount", DataTypeId::SCALAR)
        .with_param(
            "amount",
            ParameterValue::Channel(AnimationChannel::keyframes(curve)),
        );
    let network = Graph::new()
        .add_node(in_n)
        .unwrap()
        .add_node(out_node(621))
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(620),
            OutputPortIndex(3),
            NodeId::new(621),
            InputPortIndex(0),
        )
        .unwrap();
    let mut layer = Layer::new(LayerId::new(1), "Slow", network.clone()).with_time(0, 0, 100);
    layer.time_remap = Some(linear_keys(&[(0, 0.0), (99, 49.5)]));
    let comp = Composition::new(CompId::new(1), "Slow", (16, 16), FPS, 300).add_layer(layer);
    let doc = Document::default().with_composition(comp.clone());
    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    let v = evaluator
        .evaluate(&graph, output, &EvalContext::new(1, FPS, (16, 16)))
        .unwrap();
    let amount = v.downcast_ref::<Scalar>().unwrap().0;
    assert!((amount - 0.5).abs() < 1e-4, "amount = {amount}");
}

#[test]
fn remap_retimes_the_network_but_not_the_shell_channels() {
    // The remap holds source frame 0 for ever; opacity still fades on the
    // output timeline: comp frame 10 (local 10) reads opacity 0.5.
    let network = fb_source_network(740, 741);
    let mut layer = Layer::new(LayerId::new(1), "Held", network.clone()).with_time(0, 0, 100);
    layer.time_remap = Some(AnimationChannel::constant(0.0));
    layer.opacity = linear_keys(&[(0, 1.0), (20, 0.0)]);
    let mut comp = Composition::new(CompId::new(1), "Held", (8, 8), FPS, 300).add_layer(layer);
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());
    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        NodeId::new(740),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(10, FPS, (8, 8)))
        .unwrap();
    let alpha = frame(&out).as_f32()[3];
    assert!((alpha - 0.5).abs() < 1e-3, "alpha = {alpha}");
}

// ===========================================================================
// Track matte
// ===========================================================================

use ravel_core::composition::{TrackMatte, TrackMatteKind};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// An 8x8 frame whose left four columns hold `left` and right four `right`.
fn split_fb(left: [f32; 4], right: [f32; 4]) -> FrameBuffer {
    let mut data = Vec::new();
    for _y in 0..8 {
        for x in 0..8 {
            data.extend_from_slice(if x < 4 { &left } else { &right });
        }
    }
    FrameBuffer::from_f32(8, 8, data)
}

fn matte_to(source: u64, kind: TrackMatteKind) -> Option<TrackMatte> {
    Some(TrackMatte {
        layer: LayerId::new(source),
        kind,
    })
}

/// Renders layer 1 (solid red, bottom) with `matte` as its track matte; layer 2
/// (above it) is the source and paints `matte_pixels`. `edit` may change the
/// layers before the second document, which is evaluated at the same frame on
/// the same evaluator (so stale cache entries would show).
fn render_matte_scene(
    matte: Option<TrackMatte>,
    matte_pixels: FrameBuffer,
    layer_two_matte: Option<TrackMatte>,
) -> (Evaluator, Composition, Graph, NodeId) {
    let net_target = fb_source_network(750, 751);
    let net_source = fb_source_network(752, 753);
    let mut target = Layer::new(LayerId::new(1), "Target", net_target.clone()).with_time(0, 0, 300);
    target.track_matte = matte;
    let mut source = Layer::new(LayerId::new(2), "Matte", net_source.clone()).with_time(0, 0, 300);
    source.track_matte = layer_two_matte;
    let mut comp = Composition::new(CompId::new(1), "Matte", (8, 8), FPS, 300)
        .add_layer(target)
        .add_layer(source);
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());
    let (mut evaluator, graph, output) = setup(&comp, &[&net_target, &net_source]);
    evaluator.register(NodeId::new(750), Arc::new(FbSource(solid_fb(8, 8, RED))));
    evaluator.register(NodeId::new(752), Arc::new(FbSource(matte_pixels)));
    evaluator.set_document(Arc::new(doc));
    (evaluator, comp, graph, output)
}

fn eval_matte_scene(
    matte: Option<TrackMatte>,
    matte_pixels: FrameBuffer,
    layer_two_matte: Option<TrackMatte>,
) -> FrameBuffer {
    let (mut evaluator, _, graph, output) =
        render_matte_scene(matte, matte_pixels, layer_two_matte);
    frame(
        &evaluator
            .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
            .unwrap(),
    )
}

fn px(fb: &FrameBuffer, x: u32, y: u32) -> [f32; 4] {
    let i = ((y * 8 + x) * 4) as usize;
    fb.as_f32()[i..i + 4].try_into().unwrap()
}

const BLUE_OPAQUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
const BLUE_CLEAR: [f32; 4] = [0.0, 0.0, 1.0, 0.0];

#[test]
fn alpha_matte_cuts_the_target_by_the_sources_alpha() {
    let out = eval_matte_scene(
        matte_to(2, TrackMatteKind::Alpha),
        split_fb(BLUE_OPAQUE, BLUE_CLEAR),
        None,
    );
    let kept = px(&out, 1, 4);
    let cut = px(&out, 6, 4);
    assert!(kept[3] > 0.99, "kept alpha {kept:?}");
    assert!(cut[3] < 0.01, "cut alpha {cut:?}");
}

#[test]
fn the_matte_source_does_not_composite_on_its_own() {
    // The source is above the target and opaque blue on the left. Were it
    // composited, the left half would read blue instead of the target's red,
    // and the right half would not be transparent.
    let out = eval_matte_scene(
        matte_to(2, TrackMatteKind::Alpha),
        split_fb(BLUE_OPAQUE, BLUE_OPAQUE),
        None,
    );
    for x in 0..8 {
        let p = px(&out, x, 3);
        assert!(p[0] > 0.99 && p[2] < 0.01, "x={x}: source leaked: {p:?}");
    }
}

#[test]
fn without_a_matte_both_layers_composite() {
    // The control for the test above: with no matte the source covers the target.
    let out = eval_matte_scene(None, split_fb(BLUE_OPAQUE, BLUE_OPAQUE), None);
    let p = px(&out, 1, 1);
    assert!(p[2] > 0.99 && p[0] < 0.01, "{p:?}");
}

#[test]
fn luma_matte_cuts_the_target_by_the_sources_brightness() {
    let white = [1.0, 1.0, 1.0, 1.0];
    let black = [0.0, 0.0, 0.0, 1.0];
    let out = eval_matte_scene(
        matte_to(2, TrackMatteKind::Luma),
        split_fb(white, black),
        None,
    );
    // Both halves are opaque, so alpha alone would keep everything.
    assert!(px(&out, 1, 4)[3] > 0.99);
    assert!(px(&out, 6, 4)[3] < 0.01);
}

#[test]
fn inverted_mattes_keep_the_complement() {
    let out = eval_matte_scene(
        matte_to(2, TrackMatteKind::AlphaInverted),
        split_fb(BLUE_OPAQUE, BLUE_CLEAR),
        None,
    );
    assert!(px(&out, 1, 4)[3] < 0.01);
    assert!(px(&out, 6, 4)[3] > 0.99);

    let white = [1.0, 1.0, 1.0, 1.0];
    let black = [0.0, 0.0, 0.0, 1.0];
    let out = eval_matte_scene(
        matte_to(2, TrackMatteKind::LumaInverted),
        split_fb(white, black),
        None,
    );
    assert!(px(&out, 1, 4)[3] < 0.01);
    assert!(px(&out, 6, 4)[3] > 0.99);
}

#[test]
fn a_matte_that_cannot_work_is_no_matte_not_an_error() {
    // Missing source, the layer itself, and a two-layer cycle: the target is
    // not cut, and no error comes back.
    for (target_matte, source_matte, label) in [
        (matte_to(99, TrackMatteKind::Alpha), None, "missing"),
        (matte_to(1, TrackMatteKind::Alpha), None, "self"),
        (
            matte_to(2, TrackMatteKind::Alpha),
            matte_to(1, TrackMatteKind::Alpha),
            "cycle",
        ),
    ] {
        // The source is transparent where the target would be cut if it applied.
        let out = eval_matte_scene(target_matte, split_fb(BLUE_CLEAR, BLUE_CLEAR), source_matte);
        let p = px(&out, 6, 4);
        assert!(p[3] > 0.99, "{label}: target was cut: {p:?}");
    }
}

#[test]
fn matte_follows_an_edit_of_the_source_at_the_same_frame() {
    let (mut evaluator, comp, graph, output) = render_matte_scene(
        matte_to(2, TrackMatteKind::Alpha),
        split_fb(BLUE_OPAQUE, BLUE_OPAQUE),
        None,
    );
    let ctx = EvalContext::new(0, FPS, (8, 8));
    let before = frame(&evaluator.evaluate(&graph, output, &ctx).unwrap());
    assert!(px(&before, 1, 4)[3] > 0.99);

    let mut edited = comp.clone();
    edited
        .layers
        .update_at(1, |l| l.opacity = AnimationChannel::constant(0.5));
    evaluator.set_document(Arc::new(Document::default().with_composition(edited)));
    let after = frame(&evaluator.evaluate(&graph, output, &ctx).unwrap());
    let alpha = px(&after, 1, 4)[3];
    assert!((alpha - 0.5).abs() < 1e-3, "alpha {alpha}");
}

// ===========================================================================
// Custom parameters on the In node (REQ-LAYER-002/004)
// ===========================================================================

#[test]
fn in_custom_parameter_port_flows_and_animates() {
    // net.in(amount) → net.out(frame); `amount` is a keyframed custom param.
    let mut curve = KeyframeCurve::new();
    curve.insert(0, 0.0, Interpolation::Linear);
    curve.insert(10, 10.0, Interpolation::Linear);

    let in_n = in_node(610)
        .with_output("amount", DataTypeId::SCALAR)
        .with_param(
            "amount",
            ParameterValue::Channel(AnimationChannel::keyframes(curve)),
        );
    let network = Graph::new()
        .add_node(in_n)
        .unwrap()
        .add_node(out_node(611))
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(610),
            OutputPortIndex(3), // custom `amount` port
            NodeId::new(611),
            InputPortIndex(0),
        )
        .unwrap();

    let comp = Composition::new(CompId::new(1), "Params", (16, 16), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "ParamLayer", network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    let v0 = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (16, 16)))
        .unwrap();
    assert!((v0.downcast_ref::<Scalar>().unwrap().0 - 0.0).abs() < 1e-4);

    let v5 = evaluator
        .evaluate(&graph, output, &EvalContext::new(5, FPS, (16, 16)))
        .unwrap();
    assert!((v5.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < 1e-4);
}

// ===========================================================================
// Adjustment layers (REQ-LAYER-010)
// ===========================================================================

#[test]
fn adjustment_layer_receives_composited_lower_stack() {
    // Layer 1: solid red source → out(frame).
    let l1_source =
        Node::new(NodeId::new(700), "test.fb").with_output("output", DataTypeId::FRAME_BUFFER);
    let l1_out = out_node(701);
    let l1_network = Graph::new()
        .add_node(l1_source)
        .unwrap()
        .add_node(l1_out)
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(700),
            OutputPortIndex(0),
            NodeId::new(701),
            InputPortIndex(0),
        )
        .unwrap();

    // Layer 2 (adjustment): net.in(source) → out(frame) — passes the lower
    // stack through untouched, which is observable at the final output.
    let l2_in = in_node(702);
    let l2_out = out_node(703);
    let l2_network = Graph::new()
        .add_node(l2_in)
        .unwrap()
        .add_node(l2_out)
        .unwrap()
        .add_edge(
            EdgeId::new(2),
            NodeId::new(702),
            OutputPortIndex(2), // `source`
            NodeId::new(703),
            InputPortIndex(0),
        )
        .unwrap();

    let mut layer2 = Layer::new(LayerId::new(2), "Adj", l2_network.clone()).with_time(0, 0, 300);
    layer2.adjustment = true;
    let comp = Composition::new(CompId::new(1), "Adj", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Red", l1_network.clone()).with_time(0, 0, 300))
        .add_layer(layer2);
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1_network, &l2_network]);
    evaluator.register(
        NodeId::new(700),
        Arc::new(FbSource(solid_fb(8, 8, [0.5, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 0.5).abs() < 1e-6 && p[1].abs() < 1e-6 && p[3] > 0.9),
        "adjustment passes the lower stack through"
    );
}

// ===========================================================================
// Null layers (REQ-LAYER-005)
// ===========================================================================

#[test]
fn null_layer_is_excluded_from_merge_chain() {
    // Layer 1: solid green source. Layer 2: null (empty network).
    let l1_source =
        Node::new(NodeId::new(710), "test.fb").with_output("output", DataTypeId::FRAME_BUFFER);
    let l1_network = Graph::new()
        .add_node(l1_source)
        .unwrap()
        .add_node(out_node(711))
        .unwrap()
        .add_edge(
            EdgeId::new(1),
            NodeId::new(710),
            OutputPortIndex(0),
            NodeId::new(711),
            InputPortIndex(0),
        )
        .unwrap();

    let comp = Composition::new(CompId::new(1), "Null", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Green", l1_network.clone()).with_time(0, 0, 300))
        .add_layer(Layer::new(LayerId::new(2), "Null", Graph::new()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1_network]);
    evaluator.register(
        NodeId::new(710),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.5, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| p[0].abs() < 1e-6 && (p[1] - 0.5).abs() < 1e-6 && p[3] > 0.9),
        "null layer does not affect the composite"
    );
}

// ===========================================================================
// Regression: adjustment bypass and binding staleness
// ===========================================================================

/// Layer 1 with a `test.fb` source of node id `source_id` feeding out(frame).
fn fb_source_network(source_id: u64, out_id: u64) -> Graph {
    let source = Node::new(NodeId::new(source_id), "test.fb")
        .with_output("output", DataTypeId::FRAME_BUFFER);
    Graph::new()
        .add_node(source)
        .unwrap()
        .add_node(out_node(out_id))
        .unwrap()
        .add_edge(
            EdgeId::new(source_id * 10),
            NodeId::new(source_id),
            OutputPortIndex(0),
            NodeId::new(out_id),
            InputPortIndex(0),
        )
        .unwrap()
}

/// Adjustment network: `net.in(source) → out(frame)` passthrough.
fn adjustment_passthrough_network(in_id: u64, out_id: u64) -> Graph {
    Graph::new()
        .add_node(in_node(in_id))
        .unwrap()
        .add_node(out_node(out_id))
        .unwrap()
        .add_edge(
            EdgeId::new(in_id * 10),
            NodeId::new(in_id),
            OutputPortIndex(2), // `source`
            NodeId::new(out_id),
            InputPortIndex(0),
        )
        .unwrap()
}

#[test]
fn adjustment_inactive_passes_background() {
    // Layer 2 is an adjustment layer starting at frame 10: at frame 5 it is
    // outside its interval and must not blank the composite.
    let l1_network = fb_source_network(700, 701);
    let l2_network = adjustment_passthrough_network(702, 703);

    let mut layer2 = Layer::new(LayerId::new(2), "Adj", l2_network.clone()).with_time(10, 0, 300);
    layer2.adjustment = true;
    let comp = Composition::new(CompId::new(1), "Adj", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Red", l1_network.clone()).with_time(0, 0, 300))
        .add_layer(layer2);
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1_network, &l2_network]);
    evaluator.register(
        NodeId::new(700),
        Arc::new(FbSource(solid_fb(8, 8, [0.5, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(5, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 0.5).abs() < 1e-6 && p[3] > 0.9),
        "inactive adjustment must pass the background through"
    );
}

#[test]
fn adjustment_tracks_lower_stack_edits_at_same_frame() {
    // doc1: layer 1 = red source (node 700); doc2: layer 1 = blue source
    // (node 720, structurally different network). Same frame re-evaluation
    // must observe the edit (scoped-cache invalidation on document swap).
    let l1_red = fb_source_network(700, 701);
    let l1_blue = fb_source_network(720, 721);
    let l2_network = adjustment_passthrough_network(702, 703);

    let mut layer2 = Layer::new(LayerId::new(2), "Adj", l2_network.clone()).with_time(0, 0, 300);
    layer2.adjustment = true;

    let make_doc = |l1_network: Graph| {
        Document::default().with_composition(
            Composition::new(CompId::new(1), "Adj", (8, 8), FPS, 300)
                .add_layer(Layer::new(LayerId::new(1), "Source", l1_network).with_time(0, 0, 300))
                .add_layer(layer2.clone()),
        )
    };
    let comp = make_doc(l1_red.clone())
        .get_composition(CompId::new(1))
        .unwrap()
        .as_ref()
        .clone();

    let (mut evaluator, graph, output) = setup(&comp, &[&l1_red, &l1_blue, &l2_network]);
    evaluator.register(
        NodeId::new(700),
        Arc::new(FbSource(solid_fb(8, 8, [0.5, 0.0, 0.0, 1.0]))),
    );
    evaluator.register(
        NodeId::new(720),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.0, 0.5, 1.0]))),
    );

    evaluator.set_document(Arc::new(make_doc(l1_red)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| p[0] > 0.4 && p[2] < 0.1)
    );

    // Swap to the edited document at the same frame: the adjustment layer's
    // bindings change, and the new lower stack must flow through.
    evaluator.set_document(Arc::new(make_doc(l1_blue)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| p[0] < 0.1 && (p[2] - 0.5).abs() < 1e-6),
        "edited lower stack must reach the adjustment layer at the same frame"
    );
}

// ===========================================================================
// Shell compositing: Transform / Opacity / Merge (REQ-LAYER-001/010)
// ===========================================================================

#[test]
fn shell_transform_translates_layer_pixels() {
    let network = fb_source_network(730, 731);
    let mut layer = Layer::new(LayerId::new(1), "Moved", network.clone()).with_time(0, 0, 300);
    layer.transform.position[0] = AnimationChannel::constant(3.0);
    let mut comp = Composition::new(CompId::new(1), "Xform", (8, 8), FPS, 300).add_layer(layer);
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        NodeId::new(730),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    let alpha = |x: u32, y: u32| fb.as_f32()[((y * 8 + x) * 4 + 3) as usize];
    // Shifted right by 3: the leftmost columns become transparent, the
    // interior stays opaque.
    assert!(alpha(1, 4) < 0.05, "vacated column transparent");
    assert!(alpha(6, 4) > 0.95, "shifted content opaque");
}

#[test]
fn shell_transform_inherits_parent_position() {
    // Parent is a null layer with a position offset; the child's own
    // transform is identity, so any shift comes from inheritance.
    let network = fb_source_network(740, 741);
    let mut parent = Layer::new(LayerId::new(1), "Null", Graph::new()).with_time(0, 0, 300);
    parent.transform.position[0] = AnimationChannel::constant(3.0);
    let child = Layer::new(LayerId::new(2), "Child", network.clone()).with_parent(LayerId::new(1));
    let child = child.with_time(0, 0, 300);
    let mut comp = Composition::new(CompId::new(1), "Parented", (8, 8), FPS, 300)
        .add_layer(parent)
        .add_layer(child);
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        NodeId::new(740),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 1.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    let alpha = |x: u32, y: u32| fb.as_f32()[((y * 8 + x) * 4 + 3) as usize];
    assert!(alpha(1, 4) < 0.05, "child inherits the parent offset");
    assert!(alpha(6, 4) > 0.95);
}

#[test]
fn shell_opacity_scales_alpha() {
    let network = fb_source_network(750, 751);
    let mut layer = Layer::new(LayerId::new(1), "Faded", network.clone()).with_time(0, 0, 300);
    layer.opacity = AnimationChannel::constant(0.5);
    let mut comp = Composition::new(CompId::new(1), "Opacity", (8, 8), FPS, 300).add_layer(layer);
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        NodeId::new(750),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[3] - 0.5).abs() < 1e-6 && (p[0] - 1.0).abs() < 1e-6),
        "alpha halves, color stays straight"
    );
}

#[test]
fn shell_merge_composites_stack_with_normal_over() {
    // Opaque red under half-transparent green → half red, half green.
    let l1 = fb_source_network(760, 761);
    let l2 = fb_source_network(762, 763);
    let comp = Composition::new(CompId::new(1), "Over", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Red", l1.clone()).with_time(0, 0, 300))
        .add_layer(Layer::new(LayerId::new(2), "Green", l2.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1, &l2]);
    evaluator.register(
        NodeId::new(760),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.register(
        NodeId::new(762),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 1.0, 0.0, 0.5]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 0.5).abs() < 1e-6
                && (p[1] - 0.5).abs() < 1e-6
                && (p[3] - 1.0).abs() < 1e-6),
        "normal over composite"
    );
}

#[test]
fn shell_merge_applies_blend_mode() {
    use ravel_core::composition::BlendMode;
    let l1 = fb_source_network(770, 771);
    let l2 = fb_source_network(772, 773);
    let top = Layer::new(LayerId::new(2), "Add", l2.clone())
        .with_time(0, 0, 300)
        .with_blend_mode(BlendMode::Add);
    let comp = Composition::new(CompId::new(1), "Add", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Base", l1.clone()).with_time(0, 0, 300))
        .add_layer(top);
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1, &l2]);
    evaluator.register(
        NodeId::new(770),
        Arc::new(FbSource(solid_fb(8, 8, [0.25, 0.0, 0.0, 1.0]))),
    );
    evaluator.register(
        NodeId::new(772),
        Arc::new(FbSource(solid_fb(8, 8, [0.5, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 0.75).abs() < 1e-6),
        "additive blend sums the stack"
    );
}

#[test]
fn adjustment_opacity_mixes_effect_strength() {
    // Adjustment network replaces the stack with solid blue; at opacity 0.5
    // the result is half red (original), half blue (adjusted).
    let l1 = fb_source_network(780, 781);
    let adj_source =
        Node::new(NodeId::new(782), "test.fb").with_output("output", DataTypeId::FRAME_BUFFER);
    let adj_network = Graph::new()
        .add_node(adj_source)
        .unwrap()
        .add_node(out_node(783))
        .unwrap()
        .add_edge(
            EdgeId::new(7820),
            NodeId::new(782),
            OutputPortIndex(0),
            NodeId::new(783),
            InputPortIndex(0),
        )
        .unwrap();

    let mut adj = Layer::new(LayerId::new(2), "Adj", adj_network.clone()).with_time(0, 0, 300);
    adj.adjustment = true;
    adj.opacity = AnimationChannel::constant(0.5);
    let comp = Composition::new(CompId::new(1), "Strength", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Red", l1.clone()).with_time(0, 0, 300))
        .add_layer(adj);
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&l1, &adj_network]);
    evaluator.register(
        NodeId::new(780),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.register(
        NodeId::new(782),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.0, 1.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 0.5).abs() < 1e-6
                && (p[2] - 0.5).abs() < 1e-6
                && (p[3] - 1.0).abs() < 1e-6),
        "opacity acts as adjustment strength"
    );
}

// ===========================================================================
// Layer templates (REQ-LAYER-008)
// ===========================================================================

fn builtin_registry() -> ravel_core::registry::NodeRegistry {
    let mut reg = ravel_core::registry::NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut reg);
    reg
}

/// Pin the CPU reference rasterizer for an instantiated network so pixel
/// assertions are deterministic and adapter-independent.
fn pin_cpu_rasterize(evaluator: &mut Evaluator, network: &Graph) {
    for node in network.nodes() {
        if node.type_key == "image.rasterize" {
            evaluator.register(
                node.id,
                Arc::new(ravel_nodes::rasterize::RasterizeProcessor::from_node(node)),
            );
        }
    }
}

#[test]
fn solid_template_layer_fills_frame_with_color() {
    use ravel_core::composition::templates::builtin_layer_template;

    let reg = builtin_registry();
    let mut network = builtin_layer_template("solid")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    // Set the solid color to red on the color constant node.
    let color_node = network
        .nodes()
        .find(|n| n.type_key == "color.constant")
        .unwrap()
        .as_ref()
        .clone();
    let color_node = Node {
        parameters: vec![ravel_core::graph::Parameter {
            key: "color".into(),
            value: ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(1.0),
            ]),
        }],
        ..color_node
    };
    network = network.replace_node(Arc::new(color_node));

    let comp = Composition::new(CompId::new(1), "Solid", (16, 16), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Solid", network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    pin_cpu_rasterize(&mut evaluator, &network);
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (16, 16)))
        .unwrap();
    let fb = frame(&out);
    // Interior pixels are solid red (frame edges may be antialiased).
    let px = |x: u32, y: u32| {
        let i = ((y * 16 + x) * 4) as usize;
        [
            fb.as_f32()[i],
            fb.as_f32()[i + 1],
            fb.as_f32()[i + 2],
            fb.as_f32()[i + 3],
        ]
    };
    for (x, y) in [(4, 4), (8, 8), (12, 12)] {
        let p = px(x, y);
        assert!(
            p[0] > 0.9 && p[1] < 0.1 && p[3] > 0.9,
            "solid red at ({x},{y}): {p:?}"
        );
    }
}

#[test]
fn shape_template_layer_rasterizes_rect() {
    use ravel_core::composition::templates::builtin_layer_template;

    let reg = builtin_registry();
    let network = builtin_layer_template("shape")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let mut comp = Composition::new(CompId::new(1), "Shape", (64, 64), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Shape", network.clone()).with_time(0, 0, 300));
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    pin_cpu_rasterize(&mut evaluator, &network);
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (64, 64)))
        .unwrap();
    let fb = frame(&out);
    // Default rect: center (0,0), 100×100 → visible quadrant [0,50)².
    let alpha = |x: u32, y: u32| fb.as_f32()[((y * 64 + x) * 4 + 3) as usize];
    assert!(alpha(10, 10) > 0.9, "inside the default rect");
    assert!(alpha(60, 60) < 0.05, "outside the default rect");
}

/// The Solid layer's content is a rectangle it owns, so it has a size — the
/// thing `net.in`'s `base_geometry` could never give it. `auto` answers the
/// composition frame (what the layer always looked like), and `fixed` answers
/// whatever was written on the node, which is the rectangle the Viewer's bbox
/// then measures (`GeometricData::bounds`, the one `drawn_bounds` behind it).
#[test]
fn solid_template_rect_carries_the_layers_own_size() {
    use ravel_core::composition::templates::builtin_layer_template;
    use ravel_core::types::GeometricData;
    use ravel_geometry::Geometry;

    let reg = builtin_registry();
    let network = builtin_layer_template("solid")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let rect = network
        .nodes()
        .find(|n| n.type_key == "shape.rect")
        .expect("the solid layer is built on a rectangle")
        .as_ref()
        .clone();

    let bounds = |node: &Node, resolution: (u32, u32)| {
        let graph = Graph::new().add_node(node.clone()).unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            node.id,
            Arc::new(ravel_nodes::shape::RectProcessor::from_node(node)),
        );
        let out = ev
            .evaluate(&graph, node.id, &EvalContext::new(0, FPS, resolution))
            .unwrap();
        let geo = out.downcast_ref::<Geometry>().unwrap();
        let b = GeometricData::bounds(geo);
        (b.x, b.y, b.width, b.height)
    };

    assert_eq!(bounds(&rect, (1920, 1080)), (0.0, 0.0, 1920.0, 1080.0));

    let sized = Node {
        parameters: vec![
            ravel_core::graph::Parameter {
                key: "sizing".into(),
                value: ParameterValue::String("fixed".into()),
            },
            ravel_core::graph::Parameter {
                key: "center".into(),
                value: ParameterValue::vec2(200.0, 250.0),
            },
            ravel_core::graph::Parameter {
                key: "width".into(),
                value: ParameterValue::Float(200.0),
            },
            ravel_core::graph::Parameter {
                key: "height".into(),
                value: ParameterValue::Float(200.0),
            },
        ],
        ..rect
    };
    assert_eq!(bounds(&sized, (1920, 1080)), (100.0, 150.0, 200.0, 200.0));
}

#[test]
fn media_template_layer_decodes_in_local_time() {
    use ravel_core::composition::templates::builtin_layer_template;
    use ravel_nodes::media::MediaProcessor;

    let reg = builtin_registry();
    let mut network = builtin_layer_template("media")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let media_node = network
        .nodes()
        .find(|n| n.type_key == "image.media")
        .unwrap()
        .as_ref()
        .clone();
    let media_id = media_node.id;
    let clip = AssetId::new(1);
    let media_node = Node {
        parameters: vec![ravel_core::graph::Parameter {
            key: "asset_id".into(),
            value: ParameterValue::String(clip.to_param_value()),
        }],
        ..media_node
    };
    network = network.replace_node(Arc::new(media_node));

    // Layer starts at comp frame 10; media runs at 24 fps.
    let comp = Composition::new(CompId::new(1), "Media", (4, 4), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Media", network.clone()).with_time(10, 0, 300));
    let doc = Document::default()
        .with_composition(comp.clone())
        .with_media_asset(clip, "/fake/clip.mov");

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        media_id,
        Arc::new(MediaProcessor::with_reader_factory(fake_media_factory(
            FrameRate::new(24, 1),
        ))),
    );
    evaluator.set_document(Arc::new(doc));

    // Comp frame 25 → local frame 15 → t = 0.5 s → 24 fps media frame 12.
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(25, FPS, (4, 4)))
        .unwrap();
    let fb = frame(&out);
    let media_frame = fb.as_f32()[0] * 1000.0;
    assert!(
        (media_frame - 12.0).abs() < 0.5,
        "seconds-based fps mapping through the boundary: {media_frame}"
    );
}

/// A [`ravel_nodes::media::ReaderFactory`] producing synthetic frames whose
/// red channel encodes the requested media frame index (`frame / 1000`).
fn fake_media_factory(fps: FrameRate) -> ravel_nodes::media::ReaderFactory {
    use ravel_core::media::{
        MediaError, MediaInfo, MediaReader, MediaResult, StreamInfo, VideoStreamInfo,
    };
    use ravel_core::types::AudioBuffer;

    struct FakeReader(MediaInfo);
    impl MediaReader for FakeReader {
        fn open(_path: &std::path::Path) -> MediaResult<Self> {
            Err(MediaError::Other("not used".into()))
        }
        fn info(&self) -> &MediaInfo {
            &self.0
        }
        fn decode_video_frame(
            &mut self,
            _stream_index: usize,
            frame_number: u64,
        ) -> MediaResult<FrameBuffer> {
            Ok(solid_fb(
                4,
                4,
                [frame_number as f32 / 1000.0, 0.0, 0.0, 1.0],
            ))
        }
        fn decode_audio_chunk(
            &mut self,
            _stream_index: usize,
            _start_sample: u64,
            _sample_count: usize,
        ) -> MediaResult<AudioBuffer> {
            Err(MediaError::Other("no audio".into()))
        }
    }

    Arc::new(move |_path, _color_space| {
        Ok(Box::new(FakeReader(MediaInfo {
            container: None,
            container_name: "fake".into(),
            streams: vec![StreamInfo::Video(VideoStreamInfo {
                stream_index: 0,
                codec: None,
                codec_name: "fake".into(),
                width: 4,
                height: 4,
                frame_rate: fps,
                frame_count: None,
                duration_secs: None,
                pixel_format: "rgba".into(),
                color_primaries: None,
                color_transfer: None,
                color_matrix: None,
            })],
            duration_secs: None,
        })) as Box<dyn MediaReader>)
    })
}

/// An offline media asset (`resolved == None`) must not fail the composite:
/// the media layer renders transparent and the layers below show through
/// (media-import-plan decision 7).
#[test]
fn offline_media_layer_composes_transparent_and_other_layers_continue() {
    use ravel_core::composition::templates::builtin_layer_template;
    use ravel_core::composition::{AssetKind, AssetMetadata, AssetPath, MediaAssetEntry};

    let reg = builtin_registry();
    let mut media_network = builtin_layer_template("media")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let media_node = media_network
        .nodes()
        .find(|n| n.type_key == "image.media")
        .unwrap()
        .as_ref()
        .clone();
    let clip = AssetId::new(1);
    let media_node = Node {
        parameters: vec![ravel_core::graph::Parameter {
            key: "asset_id".into(),
            value: ParameterValue::String(clip.to_param_value()),
        }],
        ..media_node
    };
    media_network = media_network.replace_node(Arc::new(media_node));

    // Green below, offline media on top.
    let green_network = fb_source_network(880, 881);
    let comp = Composition::new(CompId::new(1), "Offline", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Green", green_network.clone()).with_time(0, 0, 300))
        .add_layer(
            Layer::new(LayerId::new(2), "Media", media_network.clone()).with_time(0, 0, 300),
        );
    let doc = Document::default()
        .with_composition(comp.clone())
        .with_media_asset_entry(
            clip,
            MediaAssetEntry {
                name: "clip".into(),
                color_space: None,
                path: AssetPath::Relative("./footage/clip.mov".into()),
                kind: AssetKind::Container,
                metadata: AssetMetadata::default(),
                // Never resolved: the project has no root for this file.
                exposed_owner: None,
                resolved: None,
                content_revision: 0,
            },
        );

    let (mut evaluator, graph, output) = setup(&comp, &[&media_network, &green_network]);
    evaluator.register(
        NodeId::new(880),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.5, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| p[0].abs() < 1e-6 && (p[1] - 0.5).abs() < 1e-6 && p[3] > 0.9),
        "the offline media layer is transparent; green shows through"
    );
}

#[test]
fn null_template_layer_stays_out_of_merge_chain() {
    use ravel_core::composition::templates::builtin_layer_template;

    let reg = builtin_registry();
    let null_network = builtin_layer_template("null")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let solid_network = fb_source_network(880, 881);
    let comp = Composition::new(CompId::new(1), "Null", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Green", solid_network.clone()).with_time(0, 0, 300))
        .add_layer(Layer::new(LayerId::new(2), "Null", null_network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    assert!(!comp.get_layer(LayerId::new(2)).unwrap().has_frame_output());

    let (mut evaluator, graph, output) = setup(&comp, &[&solid_network, &null_network]);
    evaluator.register(
        NodeId::new(880),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.5, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[1] - 0.5).abs() < 1e-6 && p[3] > 0.9),
        "null template layer does not affect the composite"
    );
}

#[test]
fn adjustment_template_layer_passes_the_lower_stack_through() {
    use ravel_core::composition::templates::builtin_layer_template;

    let reg = builtin_registry();
    let adjustment_network = builtin_layer_template("adjustment")
        .unwrap()
        .instantiate(&reg)
        .unwrap();
    let solid_network = fb_source_network(890, 891);
    // What `add_layer_from_template` does for this template.
    let mut adjustment =
        Layer::new(LayerId::new(2), "Adj", adjustment_network.clone()).with_time(0, 0, 300);
    adjustment.set_adjustment(true);
    let comp = Composition::new(CompId::new(1), "Adj", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Green", solid_network.clone()).with_time(0, 0, 300))
        .add_layer(adjustment);
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&solid_network, &adjustment_network]);
    evaluator.register(
        NodeId::new(890),
        Arc::new(FbSource(solid_fb(8, 8, [0.0, 0.5, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[1] - 0.5).abs() < 1e-6 && p[3] > 0.9),
        "the adjustment template keeps the lower stack visible"
    );
}

// ===========================================================================
// Subnets inside layer networks (REQ-LAYER-003)
// ===========================================================================

#[test]
fn subnet_inside_layer_network_sees_layer_local_time() {
    // Layer network: subnet(inner: net.in(t) → net.out(value)) → net.out.
    let inner = {
        let in_n = Node::new(NodeId::new(900), net::NET_IN_TYPE_KEY)
            .with_output(net::PORT_TIME, DataTypeId::SCALAR);
        let out_n = Node::new(NodeId::new(901), net::NET_OUT_TYPE_KEY)
            .with_input("value", &[DataTypeId::SCALAR]);
        Graph::new()
            .add_node(in_n)
            .unwrap()
            .add_node(out_n)
            .unwrap()
            .add_edge(
                EdgeId::new(9000),
                NodeId::new(900),
                OutputPortIndex(0),
                NodeId::new(901),
                InputPortIndex(0),
            )
            .unwrap()
    };
    let subnet_node = Node::new(NodeId::new(902), "graph.subnet")
        .with_output("value", DataTypeId::SCALAR)
        .with_subnet(inner.clone());
    let network = Graph::new()
        .add_node(subnet_node)
        .unwrap()
        .add_node(out_node(903))
        .unwrap()
        .add_edge(
            EdgeId::new(9020),
            NodeId::new(902),
            OutputPortIndex(0),
            NodeId::new(903),
            InputPortIndex(0),
        )
        .unwrap();

    let comp = Composition::new(CompId::new(1), "Subnet", (16, 16), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Sub", network.clone()).with_time(10, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&network, &inner]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    // Comp frame 25 → layer-local frame 15 → t = 0.5 s inside the subnet.
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(25, FPS, (16, 16)))
        .unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!((t.0 - 0.5).abs() < 1e-6, "t = {}", t.0);
}

// ===========================================================================
// Layer Ref (REQ-LAYER-005)
// ===========================================================================

/// Network `layer.ref(target, port) → net.out(frame)`.
///
/// The target is the decimal `LayerId` in a `String`, as `.ravprj` v13 stores
/// it and as the processor reads it.
fn layer_ref_network(ref_id: u64, out_id: u64, target: u64, port: &str) -> Graph {
    let ref_node = Node::new(NodeId::new(ref_id), "layer.ref")
        .with_output("output", DataTypeId::FRAME_BUFFER)
        .with_param("layer", ParameterValue::String(target.to_string()))
        .with_param("port", ParameterValue::String(port.into()));
    Graph::new()
        .add_node(ref_node)
        .unwrap()
        .add_node(out_node(out_id))
        .unwrap()
        .add_edge(
            EdgeId::new(ref_id * 10),
            NodeId::new(ref_id),
            OutputPortIndex(0),
            NodeId::new(out_id),
            InputPortIndex(0),
        )
        .unwrap()
}

#[test]
fn layer_ref_returns_pre_transform_output() {
    // Target layer has a transform offset and half opacity; the reference
    // must return the raw network output (no shift, full alpha). The target
    // is muted: mute removes it from the merge chain but Layer Ref still
    // resolves its network.
    let target_network = fb_source_network(800, 801);
    let mut target =
        Layer::new(LayerId::new(1), "Src", target_network.clone()).with_time(0, 0, 300);
    target.transform.position[0] = AnimationChannel::constant(4.0);
    target.opacity = AnimationChannel::constant(0.5);
    target.muted = true;

    let ref_network = layer_ref_network(810, 811, 1, "frame");
    let comp = Composition::new(CompId::new(1), "Ref", (8, 8), FPS, 300)
        .add_layer(target)
        .add_layer(Layer::new(LayerId::new(2), "Ref", ref_network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&target_network, &ref_network]);
    let output = deterministic_node_id(comp.id, LayerId::new(2), NodeRole::Network);
    evaluator.register(
        NodeId::new(800),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32()
            .chunks_exact(4)
            .all(|p| (p[0] - 1.0).abs() < 1e-6 && (p[3] - 1.0).abs() < 1e-6),
        "raw pre-transform output: no shift, no opacity"
    );
}

#[test]
fn layer_ref_applies_target_time_placement() {
    // Null target exposes `t` on a custom out port; it starts at frame 10,
    // so at comp frame 25 the reference sees target-local t = 15/30 s.
    let t_out = Node::new(NodeId::new(821), net::NET_OUT_TYPE_KEY)
        .with_input("value", &[DataTypeId::SCALAR]);
    let target_network = Graph::new()
        .add_node(in_node(820))
        .unwrap()
        .add_node(t_out)
        .unwrap()
        .add_edge(
            EdgeId::new(8200),
            NodeId::new(820),
            OutputPortIndex(1), // `t`
            NodeId::new(821),
            InputPortIndex(0),
        )
        .unwrap();

    // The ref output is retyped SCALAR to match the referenced port.
    let ref_node = Node::new(NodeId::new(832), "layer.ref")
        .with_output("output", DataTypeId::SCALAR)
        .with_param("layer", ParameterValue::String("1".into()))
        .with_param("port", ParameterValue::String("value".into()));
    let ref_network = Graph::new()
        .add_node(ref_node)
        .unwrap()
        .add_node(out_node(831))
        .unwrap()
        .add_edge(
            EdgeId::new(8320),
            NodeId::new(832),
            OutputPortIndex(0),
            NodeId::new(831),
            InputPortIndex(0),
        )
        .unwrap();

    let comp = Composition::new(CompId::new(1), "RefTime", (8, 8), FPS, 300)
        .add_layer(
            Layer::new(LayerId::new(1), "NullT", target_network.clone()).with_time(10, 0, 300),
        )
        .add_layer(Layer::new(LayerId::new(2), "Ref", ref_network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&target_network, &ref_network]);
    let output = deterministic_node_id(comp.id, LayerId::new(2), NodeRole::Network);
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(25, FPS, (8, 8)))
        .unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!((t.0 - 15.0 / 30.0).abs() < 1e-6, "t = {}", t.0);
}

#[test]
fn layer_ref_outside_target_interval_yields_typed_zero() {
    let target_network = fb_source_network(840, 841);
    let ref_network = layer_ref_network(850, 851, 1, "frame");
    let comp = Composition::new(CompId::new(1), "RefTrim", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Src", target_network.clone()).with_time(0, 0, 10))
        .add_layer(Layer::new(LayerId::new(2), "Ref", ref_network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, _) = setup(&comp, &[&target_network, &ref_network]);
    let output = deterministic_node_id(comp.id, LayerId::new(2), NodeRole::Network);
    evaluator.register(
        NodeId::new(840),
        Arc::new(FbSource(solid_fb(8, 8, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    // Comp frame 15 is outside the target's [0, 10) interval.
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(15, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32().iter().all(|v| v.abs() < 1e-6),
        "typed zero frame"
    );
}

#[test]
fn layer_ref_tracks_target_timing_edit_at_same_frame() {
    // The referenced layer's shell timing is a document-side dependency of
    // layer.ref: editing it must invalidate the referencing scope even at
    // the same comp frame.
    //
    // The invalidation runs off `validate::layer_ref_targets`, so this is one
    // of the three consumers that go quiet — with no error and no warning — if
    // that scan reads the target through the numeric mouth instead of the text
    // one: the referring scope would simply never be invalidated and the stale
    // frame would stand.
    let t_out = Node::new(NodeId::new(891), net::NET_OUT_TYPE_KEY)
        .with_input("value", &[DataTypeId::SCALAR]);
    let target_network = Graph::new()
        .add_node(in_node(890))
        .unwrap()
        .add_node(t_out)
        .unwrap()
        .add_edge(
            EdgeId::new(8900),
            NodeId::new(890),
            OutputPortIndex(1), // `t`
            NodeId::new(891),
            InputPortIndex(0),
        )
        .unwrap();
    let ref_node = Node::new(NodeId::new(892), "layer.ref")
        .with_output("output", DataTypeId::SCALAR)
        .with_param("layer", ParameterValue::String("1".into()))
        .with_param("port", ParameterValue::String("value".into()));
    let ref_network = Graph::new()
        .add_node(ref_node)
        .unwrap()
        .add_node(out_node(893))
        .unwrap()
        .add_edge(
            EdgeId::new(8920),
            NodeId::new(892),
            OutputPortIndex(0),
            NodeId::new(893),
            InputPortIndex(0),
        )
        .unwrap();

    let make_doc = |target_start: i64| {
        Document::default().with_composition(
            Composition::new(CompId::new(1), "RefEdit", (8, 8), FPS, 300)
                .add_layer(
                    Layer::new(LayerId::new(1), "NullT", target_network.clone()).with_time(
                        target_start,
                        0,
                        300,
                    ),
                )
                .add_layer(
                    Layer::new(LayerId::new(2), "Ref", ref_network.clone()).with_time(0, 0, 300),
                ),
        )
    };
    let comp = make_doc(10)
        .get_composition(CompId::new(1))
        .unwrap()
        .as_ref()
        .clone();

    let (mut evaluator, graph, _) = setup(&comp, &[&target_network, &ref_network]);
    let output = deterministic_node_id(comp.id, LayerId::new(2), NodeRole::Network);
    evaluator.set_document(Arc::new(make_doc(10)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(25, FPS, (8, 8)))
        .unwrap();
    assert!((out.downcast_ref::<Scalar>().unwrap().0 - 15.0 / 30.0).abs() < 1e-6);

    // Shell-only edit on the referenced layer, same comp frame.
    evaluator.set_document(Arc::new(make_doc(20)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(25, FPS, (8, 8)))
        .unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!(
        (t.0 - 5.0 / 30.0).abs() < 1e-6,
        "layer.ref must observe the target timing edit: t = {}",
        t.0
    );
}

#[test]
fn merge_normalizes_undersized_layer_to_comp_resolution() {
    // A lone layer emitting a 4×4 frame in an 8×8 comp must still produce
    // an 8×8 composite (content at the top-left, transparent elsewhere).
    let network = fb_source_network(895, 896);
    let mut comp = Composition::new(CompId::new(1), "Size", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Small", network.clone()).with_time(0, 0, 300));
    comp.background_color = ravel_core::types::Color::TRANSPARENT;
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&network]);
    evaluator.register(
        NodeId::new(895),
        Arc::new(FbSource(solid_fb(4, 4, [1.0, 0.0, 0.0, 1.0]))),
    );
    evaluator.set_document(Arc::new(doc));

    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .unwrap();
    let fb = frame(&out);
    assert_eq!((fb.width, fb.height), (8, 8));
    let alpha = |x: u32, y: u32| fb.as_f32()[((y * 8 + x) * 4 + 3) as usize];
    assert!(alpha(2, 2) > 0.9, "media content present");
    assert!(alpha(6, 6) < 1e-6, "padding transparent");
}

#[test]
fn layer_ref_cycle_fails_at_runtime() {
    // 1 → 2 → 1: the evaluator's scope re-entry guard must reject the pull
    // (static validation also rejects this graph; see composition::validate).
    let n1 = layer_ref_network(860, 861, 2, "frame");
    let n2 = layer_ref_network(870, 871, 1, "frame");
    let comp = Composition::new(CompId::new(1), "RefCycle", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "A", n1.clone()).with_time(0, 0, 300))
        .add_layer(Layer::new(LayerId::new(2), "B", n2.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let (mut evaluator, graph, output) = setup(&comp, &[&n1, &n2]);
    evaluator.set_document(Arc::new(doc));

    let result = evaluator.evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)));
    assert!(result.is_err(), "cyclic layer refs must not evaluate");
}

#[test]
fn shell_timing_edit_invalidates_boundary_at_same_frame() {
    // doc1: start_frame=10 → comp frame 15 sees local frame 5.
    // doc2: start_frame=20 → comp frame 15 is outside the interval.
    let network = time_probe_network();
    let make_doc = |start: i64| {
        Document::default().with_composition(
            Composition::new(CompId::new(1), "Time", (16, 16), FPS, 300).add_layer(
                Layer::new(LayerId::new(1), "Probe", network.clone()).with_time(start, 0, 300),
            ),
        )
    };
    let comp = make_doc(10)
        .get_composition(CompId::new(1))
        .unwrap()
        .as_ref()
        .clone();

    let (mut evaluator, graph, _) = setup(&comp, &[&network]);
    let output = deterministic_node_id(comp.id, LayerId::new(1), NodeRole::Network);
    evaluator.set_document(Arc::new(make_doc(10)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(15, FPS, (16, 16)))
        .unwrap();
    let t = out.downcast_ref::<Scalar>().unwrap();
    assert!((t.0 - 5.0 / 30.0).abs() < 1e-6);

    // Same frame, shell-only edit (start_frame): the boundary must recompute.
    evaluator.set_document(Arc::new(make_doc(20)));
    let out = evaluator
        .evaluate(&graph, output, &EvalContext::new(15, FPS, (16, 16)))
        .unwrap();
    let fb = frame(&out);
    assert!(
        fb.as_f32().iter().all(|v| v.abs() < 1e-6),
        "shell timing edit must re-evaluate the boundary"
    );
}

/// A reference to a **custom** Out port carries that port's value, not the
/// `frame` one (`REQ-LAYER-005`: "カスタムポート（Geometry 等）を参照できる").
///
/// Every other `layer_ref_*` test above reads the target's `frame`, so the
/// custom-port half of the requirement had no coverage. `CPO-3` / `CPO-4` made
/// the port pickable and made the declared output type follow it; this is what
/// says the **value** follows too. A reference whose declared type is geometry
/// while a frame arrives would be exactly the lie the retype exists to prevent.
///
/// The assertion is made by the consumer rather than by reading the chain
/// output: the geometry has to cross the layer boundary and land in a node
/// that asked for one, which is the whole path the requirement names.
#[test]
fn layer_ref_reads_a_custom_out_port() {
    use ravel_core::types::Vec2;
    use ravel_geometry::Geometry;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Records the point count of the geometry it receives, and answers a
    /// frame so the shell chain has something to composite.
    struct GeometrySink {
        points: Arc<AtomicUsize>,
        frame: FrameBuffer,
    }

    impl NodeProcessor for GeometrySink {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            let geo = inputs
                .first()
                .and_then(|input| input.as_ref())
                .and_then(|value| value.downcast_ref::<Geometry>())
                .ok_or_else(|| anyhow::anyhow!("the reference did not deliver a geometry"))?;
            self.points.store(geo.point_count(), Ordering::Relaxed);
            Ok(Arc::new(self.frame.clone()))
        }
    }

    // Target: its Out node declares a custom `geo` port and no `frame`, so it
    // contributes nothing to the merge chain and exists to be referenced.
    let geo = Geometry::from_points(vec![Vec2(3.0, 5.0), Vec2(-1.0, 2.0), Vec2(0.0, 0.0)]);
    let target_network = Graph::new()
        .add_node(
            Node::new(NodeId::new(900), "geo.src").with_output("output", DataTypeId::GEOMETRY),
        )
        .unwrap()
        .add_node(
            Node::new(NodeId::new(901), net::NET_OUT_TYPE_KEY)
                .with_input("geo", &[DataTypeId::GEOMETRY]),
        )
        .unwrap()
        .add_edge(
            EdgeId::new(9000),
            NodeId::new(900),
            OutputPortIndex(0),
            NodeId::new(901),
            InputPortIndex(0),
        )
        .unwrap();

    // Referrer: `layer.ref(1, "geo")` declaring the GEOMETRY output that
    // `dependent_port_updates` writes, into a node that accepts one.
    let ref_network = Graph::new()
        .add_node(
            Node::new(NodeId::new(910), "layer.ref")
                .with_output("output", DataTypeId::GEOMETRY)
                .with_param("layer", ParameterValue::String("1".into()))
                .with_param("port", ParameterValue::String("geo".into())),
        )
        .unwrap()
        .add_node(
            Node::new(NodeId::new(912), "geo.sink")
                .with_input("geometry", &[DataTypeId::GEOMETRY])
                .with_output("output", DataTypeId::FRAME_BUFFER),
        )
        .unwrap()
        .add_node(out_node(911))
        .unwrap()
        .add_edge(
            EdgeId::new(9100),
            NodeId::new(910),
            OutputPortIndex(0),
            NodeId::new(912),
            InputPortIndex(0),
        )
        .unwrap()
        .add_edge(
            EdgeId::new(9101),
            NodeId::new(912),
            OutputPortIndex(0),
            NodeId::new(911),
            InputPortIndex(0),
        )
        .unwrap();

    let comp = Composition::new(CompId::new(1), "Ref", (8, 8), FPS, 300)
        .add_layer(Layer::new(LayerId::new(1), "Null", target_network.clone()).with_time(0, 0, 300))
        .add_layer(Layer::new(LayerId::new(2), "Ref", ref_network.clone()).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp.clone());

    let seen = Arc::new(AtomicUsize::new(0));
    let (mut evaluator, graph, _) = setup(&comp, &[&target_network, &ref_network]);
    evaluator.register(NodeId::new(900), Arc::new(GeoSource(geo.clone())));
    evaluator.register(
        NodeId::new(912),
        Arc::new(GeometrySink {
            points: seen.clone(),
            frame: solid_fb(8, 8, [0.0, 0.0, 0.0, 1.0]),
        }),
    );
    evaluator.set_document(Arc::new(doc));

    let output = deterministic_node_id(comp.id, LayerId::new(2), NodeRole::Network);
    evaluator
        .evaluate(&graph, output, &EvalContext::new(0, FPS, (8, 8)))
        .expect("the reference resolves");
    assert_eq!(
        seen.load(Ordering::Relaxed),
        geo.point_count(),
        "the custom port's own geometry crossed the layer boundary"
    );
}
