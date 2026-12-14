// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::interaction::*;
use super::paint::*;
use super::state::*;
use super::*;
use overlay::{BoxSelect, BoxSelectScope, DragModifiers, OverlayPainter, OverlayRegistry};
use ravel_core::composition::transform::world_matrix;
use ravel_core::composition::{Composition, Document, Guide, GuideAxis, Layer};
use ravel_core::eval::EvalContext;
use ravel_core::graph::{Graph, Node, Parameter, ParameterValue, PathPoint};
use ravel_core::id::{CompId, EdgeId, InputPortIndex, LayerId, OutputPortIndex};
use ravel_core::types::{FrameRate, Vec2};
use snap::SnapLines;
// `use gpui::*` pulls in gpui's `test` attribute macro; shadow it back
// to the built-in one for these plain unit tests.
use core::prelude::v1::test;
use std::collections::HashMap;

#[test]
fn checkerboard_cells_stay_screen_space_sized_across_zoomed_frames() {
    // Tile pixels encode fixed 12 px cells with alternating parity across the
    // whole tile and across tile boundaries (even cell count per tile edge).
    assert_eq!(CHECKER_TILE_CELLS % 2, 0);
    let (side, pixels) = build_checkerboard_tile_pixels();
    assert_eq!(side, CHECKER_TILE_PX as u32);
    let cell = CHECKER_CELL_PX as usize;
    let px_at = |x: usize, y: usize| -> [u8; 4] {
        let off = (y * side as usize + x) * 4;
        [
            pixels[off],
            pixels[off + 1],
            pixels[off + 2],
            pixels[off + 3],
        ]
    };
    let light = px_at(0, 0);
    let dark = px_at(cell, 0);
    assert_ne!(light, dark, "adjacent cells must alternate color");
    // Same color across the whole first 12 px cell, then flip at x = 12.
    assert_eq!(px_at(cell - 1, 0), light);
    assert_eq!(px_at(0, cell - 1), light);
    assert_eq!(px_at(0, cell), dark);
    assert_eq!(px_at(cell, cell), light);
    // Tile edge wraps back to opposite parity so tiling is seamless.
    assert_eq!(px_at(side as usize - 1, 0), dark);

    // Every emitted tile has the fixed screen-space tile extent regardless of
    // frame size.
    for (width, height) in [(320.0, 180.0), (1280.0, 720.0), (1920.0, 1080.0)] {
        let tiles = checkerboard_tiles(width, height, (0.0, 0.0, width, height));
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|(_, _, w, h)| {
            (*w - CHECKER_TILE_PX).abs() < f32::EPSILON
                && (*h - CHECKER_TILE_PX).abs() < f32::EPSILON
        }));
    }

    // 1080p per-cell painting used to emit 160 × 90 = 14,400 quads; tiled
    // rendering reduces that by more than two orders of magnitude.
    let fhd_tiles = checkerboard_tiles(1920.0, 1080.0, (0.0, 0.0, 1920.0, 1080.0));
    let per_cell_quads =
        (1920.0 / CHECKER_CELL_PX).ceil() as usize * (1080.0 / CHECKER_CELL_PX).ceil() as usize;
    assert_eq!(per_cell_quads, 14_400);
    assert!(
        fhd_tiles.len() * 100 < per_cell_quads,
        "1080p checkerboard should emit orders of magnitude fewer quads than 14,400 (got {})",
        fhd_tiles.len()
    );

    let visible = checkerboard_tiles(
        1920.0 * 32.0,
        1080.0 * 32.0,
        (30_000.0, 17_000.0, 31_000.0, 17_800.0),
    );
    assert!(
        visible.len() < 100,
        "painting work is bounded by the visible panel, not zoomed frame area (got {})",
        visible.len()
    );
}

#[test]
fn selection_overlay_cache_skips_recomputation_during_static_playback() {
    let rect = square_node((100.0, 200.0), 80.0);
    let node_id = rect.id;
    let graph = Graph::new().add_node(rect).unwrap();
    let (mut ctx, path) = geometry_context(graph.clone(), &[node_id]);

    let mut cache = overlay::SelectionOverlayCache::default();
    let first = cache.resolve(&ctx, 1, 1, 1);
    assert_eq!(cache.recomputations(), 1);
    assert_eq!(first.node_rects.len(), 1);

    // Advance playback across frames with a fresh EvalResults map holding the
    // same evaluated geometry Arc (static node + static layer shell).
    let shared_entries: HashMap<_, _> = ctx
        .results
        .values
        .iter()
        .map(|(k, v)| (k.clone(), Arc::clone(v)))
        .collect();
    for frame in 1..=10 {
        ctx.playback = Some(super::super::PlaybackPosition {
            frame,
            fps: FrameRate::new(30, 1),
        });
        ctx.results = overlay::EvalResults::new(shared_entries.clone());
        let cached = cache.resolve(&ctx, 1, 1, 1);
        assert!(Arc::ptr_eq(&first, &cached));
    }
    assert_eq!(
        cache.recomputations(),
        1,
        "bbox calculation must not re-run during playback when selection and geometry are unchanged"
    );

    // A document revision bump invalidates the cache.
    let _ = cache.resolve(&ctx, 2, 1, 1);
    assert_eq!(cache.recomputations(), 2);

    // A selection revision bump invalidates the cache.
    let _ = cache.resolve(&ctx, 2, 2, 1);
    assert_eq!(cache.recomputations(), 3);

    // A fresh geometry Arc at the same frame invalidates the cache.
    ctx.results = evaluated_results(&graph, &path);
    let _ = cache.resolve(&ctx, 2, 2, 1);
    assert_eq!(cache.recomputations(), 4);

    // A layer with keyframed transform position IS time-varying, so advancing
    // frames recomputes while repainting the same frame still hits the cache.
    let mut doc = ctx.document.clone().unwrap();
    let old_comp = doc.get_composition(path.comp).unwrap();
    let mut layer = old_comp.get_layer(path.layer).unwrap().clone();
    let mut curve = ravel_core::animation::KeyframeCurve::new();
    curve.insert(0, 0.0, ravel_core::animation::Interpolation::Linear);
    curve.insert(30, 300.0, ravel_core::animation::Interpolation::Linear);
    layer.transform.position[0] = ravel_core::animation::AnimationChannel::keyframes(curve);
    let mut comp = Composition::new(
        old_comp.id,
        old_comp.name.clone(),
        old_comp.resolution,
        old_comp.frame_rate,
        old_comp.duration_frames,
    );
    comp.layers.push_back(layer);
    doc = doc.with_composition(comp);
    ctx.document = Some(doc);

    let frame10 = cache.resolve(&ctx, 3, 2, 1);
    assert_eq!(cache.recomputations(), 5);
    let frame10_again = cache.resolve(&ctx, 3, 2, 1);
    assert!(Arc::ptr_eq(&frame10, &frame10_again));
    assert_eq!(cache.recomputations(), 5);

    ctx.playback = Some(super::super::PlaybackPosition {
        frame: 15,
        fps: FrameRate::new(30, 1),
    });
    let frame15 = cache.resolve(&ctx, 3, 2, 1);
    assert_eq!(cache.recomputations(), 6);
    assert_ne!(frame10.node_rects[0].x, frame15.node_rects[0].x);
}

fn shape_node(type_key: &str, params: &[(&str, ParameterValue)]) -> Node {
    let mut node = Node::new(ravel_core::id::NodeId::next(), type_key);
    for (key, value) in params {
        node = node.with_param(*key, value.clone());
    }
    node
}

/// `(x, y)` as the folded vector parameter `key` holds it.
fn v2(key: &str, x: f32, y: f32) -> (&str, ParameterValue) {
    (key, ParameterValue::vec2(x, y))
}

/// The position parameter a template declares, as `moved_shape_node`
/// receives it.
fn declared(key: &str, x: f32, y: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::vec2(x, y),
    }
}

/// A scalar parameter, as a `shape_node` entry.
fn f(key: &str, value: f32) -> (&str, ParameterValue) {
    (key, ParameterValue::Float(value))
}

fn eval_ctx() -> EvalContext {
    EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080))
}

// ---- evaluated geometry -------------------------------------------

/// A processor for a `type_key` this crate has never heard of. Emits a
/// square of side `2 * half` centred on `center`, so the bbox it produces
/// is knowable without the Viewer knowing anything about the node.
struct UnknownShape {
    center: (f32, f32),
    half: f32,
}

impl ravel_core::eval::NodeProcessor for UnknownShape {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
        _params: &ravel_core::eval::ResolvedParams,
        _scope: &mut dyn ravel_core::eval::EvalScope,
    ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
        let (x, y, h) = (self.center.0, self.center.1, self.half);
        Ok(Arc::new(ravel_core::geometry::Geometry::from_points(vec![
            ravel_core::types::Vec2(x - h, y - h),
            ravel_core::types::Vec2(x + h, y - h),
            ravel_core::types::Vec2(x + h, y + h),
            ravel_core::types::Vec2(x - h, y + h),
        ])))
    }
}

/// A frame buffer of a known resolution, so `geometry.from_image` has an
/// image to wrap and the rectangle it stamps is knowable.
struct FrameSource(u32, u32);

impl ravel_core::eval::NodeProcessor for FrameSource {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
        _params: &ravel_core::eval::ResolvedParams,
        _scope: &mut dyn ravel_core::eval::EvalScope,
    ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
        Ok(Arc::new(ravel_core::types::FrameBuffer::new_zeroed(
            self.0, self.1,
        )))
    }
}

/// Register the CPU processors these tests evaluate with.
///
/// Explicit rather than `ravel_nodes::register_all_processors`, which
/// wants a GPU context: everything the geometry overlay reads is produced
/// on the CPU, so a headless test can drive the real processors.
fn register_geometry_processors(evaluator: &mut ravel_core::eval::Evaluator, graph: &Graph) {
    for node in graph.nodes() {
        let processor: Arc<dyn ravel_core::eval::NodeProcessor> = match node.type_key.as_str() {
            "shape.rect" => Arc::new(ravel_nodes::shape::RectProcessor::from_node(node)),
            "shape.ellipse" => Arc::new(ravel_nodes::shape::EllipseProcessor::from_node(node)),
            "geometry.transform" => {
                Arc::new(ravel_nodes::geometry::GeometryTransformProcessor::from_node(node))
            }
            "scatter.grid" => Arc::new(ravel_nodes::scatter::GridProcessor::from_node(node)),
            "shape.custom_path" => {
                Arc::new(ravel_nodes::shape::CustomPathProcessor::from_node(node))
            }
            "text.layout" => Arc::new(ravel_nodes::text::LayoutProcessor::from_node(node)),
            "geometry.from_image" => {
                Arc::new(ravel_nodes::geometry::GeometryFromImageProcessor::from_node(node))
            }
            "test.frame" => Arc::new(FrameSource(IMAGE_SIZE.0, IMAGE_SIZE.1)),
            "test.unknown_shape" => Arc::new(UnknownShape {
                center: sample_vec2_param(node, "center", 0, &eval_ctx()).unwrap_or((0.0, 0.0)),
                half: sample_float_param(node, "half", 0, &eval_ctx()).unwrap_or(1.0),
            }),
            _ => continue,
        };
        // Through the same wrapper `processor_for_node` applies, so a
        // node's declared transform section reaches the bbox the overlay
        // measures exactly as it reaches a render.
        evaluator.register(
            node.id,
            ravel_nodes::transform_section::wrap(node, processor),
        );
    }
}

/// Evaluate every node of `graph` in `network`'s scope and index the
/// results the way the request → publish path does.
fn evaluated_results(graph: &Graph, network: &NetworkPath) -> overlay::EvalResults {
    let mut evaluator = ravel_core::eval::Evaluator::new();
    register_geometry_processors(&mut evaluator, graph);
    let ctx = eval_ctx();
    let path = network.segments();
    let mut values = HashMap::new();
    for node in graph.nodes() {
        if let Ok(value) = evaluator.evaluate_at(&path, graph, node.id, &ctx) {
            values.insert((path.clone(), node.id), value);
        }
    }
    overlay::EvalResults::new(values)
}

/// Publish the overlay snapshot a real evaluation would have produced for
/// every layer network of the project.
///
/// The panel tests run with the background worker disabled, so nothing
/// else fills it — and since unit 3 the bbox, the click test and the layer
/// drag all read it rather than the node parameters.
fn publish_geometry_results(project: &Entity<ProjectState>, cx: &mut TestAppContext) {
    let document = project.read_with(cx, |project, cx| project.document(cx).clone());
    let mut values = HashMap::new();
    for comp in document.compositions.values() {
        for layer in &comp.layers {
            let network = NetworkPath::layer(comp.id, layer.id);
            values.extend(
                evaluated_results(&layer.network, &network)
                    .values
                    .iter()
                    .map(|(k, v)| (k.clone(), Arc::clone(v))),
            );
        }
    }
    cx.update(|cx| cx.set_global(overlay::EvalResults::new(values)));
}

/// A one-layer document holding `network`, plus the overlay context an
/// overlay would see with `selected` selected inside it.
fn geometry_context(network: Graph, selected: &[NodeId]) -> (OverlayContext, NetworkPath) {
    use ravel_core::id::LayerId;
    let layer = Layer::new(LayerId::next(), "shapes", network.clone()).with_time(0, 0, 300);
    let comp = comp_with_layers(vec![layer.clone()]);
    let path = NetworkPath::layer(comp.id, layer.id);
    let document = Document::default().with_composition(comp);
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        document: Some(document),
        selection: Some(CanvasSelection {
            path: Some(path.clone()),
            nodes: selected.iter().copied().collect(),
        }),
        show_geometry_bounds: true,
        results: evaluated_results(&network, &path),
        ..OverlayContext::default()
    };
    (ctx, path)
}

/// Completion criterion: a shape node the Viewer knows nothing about
/// still gets a bbox, because the bbox comes from the value the evaluator
/// produced rather than from a `type_key` table.
#[test]
fn a_node_type_the_viewer_does_not_know_still_gets_a_bbox() {
    let node = shape_node(
        "test.unknown_shape",
        &[v2("center", 100.0, 50.0), f("half", 40.0)],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let id = node.id;
    let graph = Graph::new().add_node(node).unwrap();
    let (ctx, network) = geometry_context(graph, &[id]);

    let rect = node_comp_rect(&ctx, &network, id).expect("bbox from the evaluated geometry");
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (60.0, 10.0, 80.0, 80.0));
}

/// Completion criterion: a shape put through `geometry.transform`
/// outlines where the transform put it, not where its own parameters say.
#[test]
fn a_transformed_shape_outlines_after_the_transform() {
    use ravel_core::id::{EdgeId, InputPortIndex, OutputPortIndex};

    let rect = shape_node(
        "shape.rect",
        &[
            v2("center", 0.0, 0.0),
            f("width", 100.0),
            f("height", 100.0),
        ],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let rect_id = rect.id;
    let transform = shape_node(
        "geometry.transform",
        &[("translate", ParameterValue::vec3(200.0, 30.0, 0.0))],
    )
    .with_input("geometry", &[ravel_core::id::DataTypeId::GEOMETRY])
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let transform_id = transform.id;
    let graph = Graph::new()
        .add_node(rect)
        .unwrap()
        .add_node(transform)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            rect_id,
            OutputPortIndex(0),
            transform_id,
            InputPortIndex(0),
        )
        .unwrap();
    let (ctx, network) = geometry_context(graph, &[transform_id]);

    let source = node_comp_rect(&ctx, &network, rect_id).expect("the rect evaluated");
    let moved = node_comp_rect(&ctx, &network, transform_id).expect("the transform evaluated");
    assert_eq!((source.x, source.y), (-50.0, -50.0));
    assert_eq!(
        (moved.x, moved.y),
        (150.0, -20.0),
        "the bbox did not follow the transform"
    );
    assert_eq!((moved.w, moved.h), (source.w, source.h));
}

/// Completion criterion: every instance a `scatter.*` places is drawn as a
/// point, and the bbox spans all of them — the instance domain is where a
/// scatter's copies live, and a points-only reading would miss them.
#[test]
fn every_scatter_instance_is_drawn_as_a_point() {
    use ravel_core::id::{EdgeId, InputPortIndex, OutputPortIndex};

    let source = shape_node(
        "shape.rect",
        &[v2("center", 0.0, 0.0), f("width", 10.0), f("height", 10.0)],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let source_id = source.id;
    let scatter = shape_node(
        "scatter.grid",
        &[
            ("count_x", ParameterValue::Int(3)),
            ("count_y", ParameterValue::Int(2)),
            v2("spacing", 100.0, 50.0),
            v2("center", 0.0, 0.0),
            ("center_input", ParameterValue::Bool(true)),
        ],
    )
    .with_input("geometry", &[ravel_core::id::DataTypeId::GEOMETRY])
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let scatter_id = scatter.id;
    let graph = Graph::new()
        .add_node(source)
        .unwrap()
        .add_node(scatter)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            scatter_id,
            InputPortIndex(0),
        )
        .unwrap();
    let (ctx, network) = geometry_context(graph, &[scatter_id]);

    let value =
        geometry::evaluated_geometry(&ctx, &network, scatter_id).expect("scatter evaluated");
    let scattered = geometry::as_geometry(&value).expect("a geometry");
    assert_eq!(
        scattered.instance_count(),
        6,
        "the grid scatter placed a different number of instances than this test assumes"
    );
    let points: Vec<_> = geometry::geometry_marks(scattered)
        .into_iter()
        .map(|mark| mark.position)
        .collect();
    for instance in 0..scattered.instance_count() {
        let position = scattered
            .positions(ravel_core::geometry::Domain::Instance)
            .and_then(|p| p.ok())
            .and_then(|p| p.get3(instance))
            .expect("every instance carries P");
        assert!(
            points
                .iter()
                .any(|p| (p.0 - position.0).abs() < 1e-4 && (p.1 - position.1).abs() < 1e-4),
            "instance {instance} at {position:?} was not drawn"
        );
    }
    let rect = node_comp_rect(&ctx, &network, scatter_id).expect("bbox spans the placed instances");
    assert!(
        rect.w >= 200.0 && rect.h >= 50.0,
        "the bbox missed the instance domain: {rect:?}"
    );
}

/// The migration rule: no result, no drawing. A guessed rectangle that
/// jumps to the truth a frame later is worse than one that arrives late.
#[test]
fn nothing_is_outlined_before_the_result_arrives() {
    let node = shape_node(
        "shape.rect",
        &[v2("center", 0.0, 0.0), f("width", 10.0), f("height", 10.0)],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let id = node.id;
    let graph = Graph::new().add_node(node).unwrap();
    let (mut ctx, network) = geometry_context(graph, &[id]);
    assert!(node_comp_rect(&ctx, &network, id).is_some());

    ctx.results = overlay::EvalResults::default();
    assert_eq!(node_comp_rect(&ctx, &network, id), None);
    assert!(selection_comp_rects(&ctx).is_empty());
    assert_eq!(hit_test_shape_nodes(&ctx, &network, (0.0, 0.0)), None);
}

/// A shape node the tests can build without knowing a processor: a square
/// of side `size` at `center`, declaring a geometry output.
fn square_node(center: (f32, f32), size: f32) -> Node {
    shape_node(
        "shape.rect",
        &[
            v2("center", center.0, center.1),
            f("width", size),
            f("height", size),
        ],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY)
}

#[test]
fn hit_test_uses_frontmost_shape_and_reports_misses() {
    let mut back = square_node((50.0, 50.0), 40.0);
    back.metadata.z = 2;
    let back_id = back.id;
    let mut front = square_node((50.0, 50.0), 40.0);
    front.metadata.z = 8;
    let front_id = front.id;
    let graph = Graph::new()
        .add_node(back)
        .unwrap()
        .add_node(front)
        .unwrap();
    let (ctx, network) = geometry_context(graph, &[]);

    assert_eq!(
        hit_test_shape_nodes(&ctx, &network, (50.0, 50.0)),
        Some(front_id)
    );
    assert_eq!(hit_test_shape_nodes(&ctx, &network, (200.0, 200.0)), None);
    assert_ne!(front_id, back_id);
}

/// The click test reads the same evaluated bounds the outline is drawn
/// from, put through the same shell — so what the pointer picks is what
/// the outline promised.
#[test]
fn hit_test_applies_shell_transform() {
    use ravel_core::animation::channel::AnimationChannel;
    use ravel_core::id::LayerId;

    let node = square_node((20.0, 20.0), 20.0);
    let id = node.id;
    let network = Graph::new().add_node(node).unwrap();
    let mut layer = Layer::new(LayerId::next(), "shapes", network.clone()).with_time(0, 0, 300);
    layer.transform.position = [
        AnimationChannel::constant(100.0),
        AnimationChannel::constant(50.0),
    ];
    let comp = comp_with_layers(vec![layer.clone()]);
    let path = NetworkPath::layer(comp.id, layer.id);
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        results: evaluated_results(&network, &path),
        document: Some(Document::default().with_composition(comp)),
        ..OverlayContext::default()
    };

    assert_eq!(hit_test_shape_nodes(&ctx, &path, (120.0, 70.0)), Some(id));
    assert_eq!(hit_test_shape_nodes(&ctx, &path, (20.0, 20.0)), None);
}

#[test]
fn click_selection_replaces_keeps_toggles_and_clears() {
    let first = NodeId::next();
    let second = NodeId::next();
    let selected = HashSet::from([first]);

    assert_eq!(
        selection_after_click(&selected, Some(first), false),
        selected
    );
    assert_eq!(
        selection_after_click(&selected, Some(second), false),
        HashSet::from([second])
    );
    assert_eq!(
        selection_after_click(&selected, Some(second), true),
        HashSet::from([first, second])
    );
    assert!(selection_after_click(&selected, Some(first), true).is_empty());
    assert!(selection_after_click(&selected, None, false).is_empty());
    assert!(selection_after_click(&selected, None, true).is_empty());
}

#[test]
fn move_center_uses_origin_plus_delta() {
    let node = shape_node(
        "shape.rect",
        &[
            v2("center", 10.0, 20.0),
            f("width", 40.0),
            f("height", 30.0),
        ],
    );
    let moved = moved_shape_node(
        &node,
        Some(&declared("center", 0.0, 0.0)),
        (10.0, 20.0),
        None,
        (4.5, -2.0),
        7,
    )
    .unwrap();
    assert_eq!(
        sample_vec2_param(&moved, "center", 7, &eval_ctx()),
        Some((14.5, 18.0))
    );
}

/// A node that declares no `ParamRole::Position` and carries no path has
/// nothing a move can be written into, so the drag leaves it alone
/// instead of inventing a parameter.
#[test]
fn a_node_with_no_position_parameter_does_not_move() {
    // `geometry.connect` adds connectivity to what it is given and holds
    // no place of its own — unlike `geometry.merge`, which declares the
    // transform section and is therefore movable now.
    let node = shape_node("geometry.connect", &[]);
    assert!(
        moved_shape_node(&node, None, (0.0, 0.0), None, (5.0, -5.0), 0).is_none(),
        "a node with no position is not movable"
    );
}

/// **Carrying a `center` parameter is not the same as declaring one.**
/// `field.radial` and `field.falloff` both hold a `center` that is the
/// middle of a falloff rather than a place on the canvas, and neither
/// declares `ParamRole::Position` — so the drag must read the declaration
/// and not the spelling. Falling back to `"center"` when no role was
/// resolved would make a value a gesture has no business writing
/// drag-editable the moment such a node grew a geometry output.
#[test]
fn a_center_parameter_without_the_role_is_not_a_drag_target() {
    let node = shape_node("field.radial", &[v2("center", 10.0, 20.0)]);
    assert!(
        moved_shape_node(&node, None, (10.0, 20.0), None, (5.0, -5.0), 0).is_none(),
        "an undeclared `center` was written by a move"
    );
    assert_eq!(
        ravel_core::registry::position_param_key(&registry(), &node),
        None,
        "field.radial declares no position, and that is what the drag reads"
    );
}

#[test]
fn zero_delta_restores_the_origin() {
    let node = shape_node(
        "shape.rect",
        &[
            v2("center", 10.0, 20.0),
            f("width", 40.0),
            f("height", 30.0),
        ],
    );
    let moved = moved_shape_node(
        &node,
        Some(&declared("center", 0.0, 0.0)),
        (10.0, 20.0),
        None,
        (0.0, 0.0),
        0,
    )
    .unwrap();
    assert_eq!(
        sample_vec2_param(&moved, "center", 0, &eval_ctx()),
        Some((10.0, 20.0))
    );
}

fn comp_with_layers(layers: Vec<Layer>) -> Composition {
    use ravel_core::id::CompId;
    let mut comp = Composition::new(
        CompId::next(),
        "Comp",
        (1920, 1080),
        FrameRate::new(30, 1),
        300,
    );
    for layer in layers {
        comp.layers.push_back(layer);
    }
    comp
}

/// The overlay geometry and the rendered pixels come from the same matrix
/// (`ravel_core::composition::transform::world_matrix`), so a muted parent
/// — which still transforms its children (REQ-LAYER-001) — moves the
/// child's bbox exactly as far as it moves the child's image. Before this
/// was shared, the viewer stopped the chain at the muted parent and drew
/// the bbox at the wrong place.
#[test]
fn layer_bbox_follows_a_muted_parents_transform() {
    use ravel_core::animation::channel::AnimationChannel;
    use ravel_core::id::LayerId;

    let mut parent = Layer::new(LayerId::next(), "parent", Graph::new());
    parent.transform.position = [
        AnimationChannel::constant(100.0),
        AnimationChannel::constant(50.0),
    ];
    let network = Graph::new()
        .add_node(square_node((0.0, 0.0), 20.0))
        .unwrap();
    let child = Layer::new(LayerId::next(), "child", network.clone())
        .with_time(0, 0, 300)
        .with_parent(parent.id);

    for muted in [false, true] {
        parent.muted = muted;
        let comp = comp_with_layers(vec![parent.clone(), child.clone()]);
        let comp_id = comp.id;
        let path = NetworkPath::layer(comp_id, child.id);
        let m = world_matrix(&comp, &child, &eval_ctx());
        assert_eq!(
            (m.0[2], m.0[5]),
            (100.0, 50.0),
            "the parent transform applies regardless of mute (muted = {muted})"
        );
        let document = Document::default().with_composition(comp);
        let ctx = OverlayContext {
            resolution: Some((1920, 1080)),
            playback: Some(super::super::PlaybackPosition {
                frame: 0,
                fps: FrameRate::new(30, 1),
            }),
            results: evaluated_results(&network, &path),
            document: Some(document.clone()),
            ..OverlayContext::default()
        };
        let rect = layer_comp_rect(&ctx, &document, comp_id, child.id).unwrap();
        assert_eq!(
            (rect.x, rect.y, rect.w, rect.h),
            (90.0, 40.0, 20.0, 20.0),
            "the bbox lands where the render lands (muted = {muted})"
        );
    }
}

#[test]
fn parent_cycles_terminate() {
    use ravel_core::id::LayerId;

    let a_id = LayerId::next();
    let b_id = LayerId::next();
    let a = Layer::new(a_id, "a", Graph::new()).with_parent(b_id);
    let b = Layer::new(b_id, "b", Graph::new()).with_parent(a_id);
    let comp = comp_with_layers(vec![a.clone(), b]);
    let m = world_matrix(&comp, &a, &eval_ctx());
    assert!(m.is_identity());
}

/// A layer's bbox is the union of the extents its **terminal** geometry
/// nodes evaluated to, put through the layer's shell transform (REQ-UI-013
/// multi-selection).
#[test]
fn layer_bbox_unions_terminal_geometry_and_follows_the_shell() {
    use ravel_core::animation::channel::AnimationChannel;
    use ravel_core::id::LayerId;

    let left = square_node((0.0, 0.0), 100.0);
    let right = shape_node(
        "shape.ellipse",
        &[v2("center", 200.0, 0.0), v2("radius", 50.0, 10.0)],
    )
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let network = Graph::new()
        .add_node(left)
        .unwrap()
        .add_node(right)
        .unwrap();
    let mut layer = Layer::new(LayerId::next(), "shapes", network.clone()).with_time(0, 0, 300);

    let rect_of = |layer: &Layer| {
        let comp = comp_with_layers(vec![layer.clone()]);
        let comp_id = comp.id;
        let path = NetworkPath::layer(comp_id, layer.id);
        let document = Document::default().with_composition(comp);
        let ctx = OverlayContext {
            resolution: Some((1920, 1080)),
            playback: Some(super::super::PlaybackPosition {
                frame: 0,
                fps: FrameRate::new(30, 1),
            }),
            results: evaluated_results(&layer.network, &path),
            document: Some(document.clone()),
            ..OverlayContext::default()
        };
        layer_comp_rect(&ctx, &document, comp_id, layer.id)
    };

    let rect = rect_of(&layer).unwrap();
    assert_eq!(
        (rect.x, rect.y, rect.w, rect.h),
        (-50.0, -50.0, 300.0, 100.0),
        "the union spans both shapes"
    );

    // A shell translation moves the whole bbox with the layer.
    layer.transform.position = [
        AnimationChannel::constant(10.0),
        AnimationChannel::constant(20.0),
    ];
    let moved = rect_of(&layer).unwrap();
    assert_eq!((moved.x, moved.y), (-40.0, -30.0));
    assert_eq!((moved.w, moved.h), (rect.w, rect.h));
    assert_eq!(
        selected_body_pointer_hint(&[moved], (255.0, 25.0)),
        Some(ViewerPointerHint::MovableBody),
        "the pointer boundary follows the transformed bbox"
    );
    assert_eq!(selected_body_pointer_hint(&[moved], (-45.0, 25.0)), None);

    // A layer that places no geometry gets no bbox rather than a guessed
    // one — a media or effects-only network has nothing to measure.
    let empty = Layer::new(LayerId::next(), "null", Graph::new()).with_time(0, 0, 300);
    assert!(rect_of(&empty).is_none());
}

/// The resolution `FrameSource` emits, and therefore the size of the
/// rectangle a `geometry.from_image` stamps in composition units.
const IMAGE_SIZE: (u32, u32) = (320, 180);

/// Completion criterion of the `drawn_bounds` unit (`MED-APP-45`): a layer
/// whose network ends in `geometry.from_image` can be grabbed.
///
/// The geometry places **one point** — the instance's origin — and stamps
/// the picture around it, so a bbox that measured positions returned a
/// zero-sized rectangle and every hit test, drag and bbox handle missed
/// it. The size is the image's own resolution, centred on the instance
/// (`image-instancing-plan.md` decision 5), which is what makes the
/// numbers below a statement about the image rather than about the bbox.
#[test]
fn an_image_geometry_layer_has_a_grabbable_bbox() {
    use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, LayerId, OutputPortIndex};

    let frame = shape_node("test.frame", &[]).with_output("frame", DataTypeId::FRAME_BUFFER);
    let frame_id = frame.id;
    let image = shape_node("geometry.from_image", &[])
        .with_input("frame", &[DataTypeId::FRAME_BUFFER])
        .with_output("geometry", DataTypeId::GEOMETRY);
    let image_id = image.id;
    let network = Graph::new()
        .add_node(frame)
        .unwrap()
        .add_node(image)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            frame_id,
            OutputPortIndex(0),
            image_id,
            InputPortIndex(0),
        )
        .unwrap();

    let layer = Layer::new(LayerId::next(), "image", network.clone()).with_time(0, 0, 300);
    let comp = comp_with_layers(vec![layer.clone()]);
    let comp_id = comp.id;
    let path = NetworkPath::layer(comp_id, layer.id);
    let document = Document::default().with_composition(comp);
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        results: evaluated_results(&network, &path),
        document: Some(document.clone()),
        ..OverlayContext::default()
    };
    let rect = layer_comp_rect(&ctx, &document, comp_id, layer.id)
        .expect("an image layer has an extent to grab");
    let (width, height) = (IMAGE_SIZE.0 as f32, IMAGE_SIZE.1 as f32);
    assert_eq!(
        (rect.x, rect.y, rect.w, rect.h),
        (-width / 2.0, -height / 2.0, width, height),
        "the bbox is not the stamped image: {rect:?}"
    );
    assert_eq!(
        selected_body_pointer_hint(&[rect], (0.0, 0.0)),
        Some(ViewerPointerHint::MovableBody),
        "a rectangle this size has to be grabbable at its centre"
    );
}

/// A chain is measured at its end: unioning both the pre- and
/// post-transform extents would outline a rectangle the layer never shows.
#[test]
fn a_transform_chain_contributes_only_its_result_to_the_layer_bbox() {
    use ravel_core::id::{EdgeId, InputPortIndex, LayerId, OutputPortIndex};

    let rect = square_node((0.0, 0.0), 100.0);
    let rect_id = rect.id;
    let transform = shape_node(
        "geometry.transform",
        &[("translate", ParameterValue::vec3(400.0, 0.0, 0.0))],
    )
    .with_input("geometry", &[ravel_core::id::DataTypeId::GEOMETRY])
    .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
    let transform_id = transform.id;
    let network = Graph::new()
        .add_node(rect)
        .unwrap()
        .add_node(transform)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            rect_id,
            OutputPortIndex(0),
            transform_id,
            InputPortIndex(0),
        )
        .unwrap();
    assert_eq!(
        terminal_geometry_nodes(&network),
        vec![transform_id],
        "the source rect is consumed by another geometry node"
    );

    let layer = Layer::new(LayerId::next(), "chain", network.clone()).with_time(0, 0, 300);
    let comp = comp_with_layers(vec![layer.clone()]);
    let comp_id = comp.id;
    let path = NetworkPath::layer(comp_id, layer.id);
    let document = Document::default().with_composition(comp);
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        results: evaluated_results(&network, &path),
        document: Some(document.clone()),
        ..OverlayContext::default()
    };
    let rect = layer_comp_rect(&ctx, &document, comp_id, layer.id).unwrap();
    assert_eq!(
        (rect.x, rect.w),
        (350.0, 100.0),
        "the bbox spanned the chain instead of its result: {rect:?}"
    );
}

/// A multi-output node whose non-geometry port feeds a geometry operator
/// still places its own geometry: it is the *port* the edge leaves by that
/// says whether the geometry was consumed, not the node.
#[test]
fn a_multi_output_node_stays_terminal_when_only_its_other_port_is_wired() {
    use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, OutputPortIndex};

    // Port 0 geometry, port 1 a scalar that drives the transform.
    let source = shape_node("test.shape_and_scalar", &[])
        .with_output("geometry", DataTypeId::GEOMETRY)
        .with_output("amount", DataTypeId::SCALAR);
    let source_id = source.id;
    let transform = shape_node("geometry.transform", &[])
        .with_input("geometry", &[DataTypeId::GEOMETRY])
        .with_input("amount", &[DataTypeId::SCALAR])
        .with_output("geometry", DataTypeId::GEOMETRY);
    let transform_id = transform.id;
    let graph = Graph::new()
        .add_node(source)
        .unwrap()
        .add_node(transform)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            source_id,
            // The **scalar** port, not the geometry one.
            OutputPortIndex(1),
            transform_id,
            InputPortIndex(1),
        )
        .unwrap();

    let mut terminal = terminal_geometry_nodes(&graph);
    terminal.sort_by_key(|id| id.raw());
    let mut expected = vec![source_id, transform_id];
    expected.sort_by_key(|id| id.raw());
    assert_eq!(
        terminal, expected,
        "the source's geometry is unconsumed, so it is terminal too"
    );

    // Wiring the geometry port as well does drop it.
    let wired = graph
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            transform_id,
            InputPortIndex(0),
        )
        .unwrap();
    assert_eq!(terminal_geometry_nodes(&wired), vec![transform_id]);
}

/// The selection's rects come out in selection order, skipping layers with
/// nothing to measure.
#[test]
fn layer_selection_rects_skip_unmeasurable_layers() {
    use ravel_core::id::LayerId;

    let network = Graph::new()
        .add_node(square_node((10.0, 10.0), 20.0))
        .unwrap();
    let shapes = Layer::new(LayerId::next(), "shapes", network.clone()).with_time(0, 0, 300);
    let null = Layer::new(LayerId::next(), "null", Graph::new()).with_time(0, 0, 300);
    let comp = comp_with_layers(vec![shapes.clone(), null.clone()]);
    let comp_id = comp.id;
    let path = NetworkPath::layer(comp_id, shapes.id);
    let document = Document::default().with_composition(comp);
    let layer_selection = crate::panels::LayerSelection::of(comp_id, vec![null.id, shapes.id]);
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        results: evaluated_results(&network, &path),
        document: Some(document),
        layer_selection,
        ..OverlayContext::default()
    };

    let rects = layer_selection_comp_rects(&ctx);
    assert_eq!(rects.len(), 1, "only the measurable layer draws a bbox");
    assert_eq!((rects[0].x, rects[0].y), (0.0, 0.0));
}

#[test]
fn handle_centers_cover_corners_and_edge_midpoints() {
    let centers = overlay::selection_handle_centers(10.0, 20.0, 100.0, 50.0);
    let expected = [
        (10.0, 20.0),
        (60.0, 20.0),
        (110.0, 20.0),
        (10.0, 45.0),
        (110.0, 45.0),
        (10.0, 70.0),
        (60.0, 70.0),
        (110.0, 70.0),
    ];
    assert_eq!(centers, expected);
}

#[test]
fn screen_comp_conversion_round_trips() {
    let viewport = ViewerViewport::default();
    let resolution = (1920, 1080);
    let rect = viewport.rect((1000.0, 800.0), resolution);
    let comp = (731.25, 412.5);
    let screen = comp_to_screen(comp, rect, resolution.0);
    let round_trip = screen_to_comp(screen, rect, resolution).unwrap();
    assert!((round_trip.0 - comp.0).abs() < 1e-4);
    assert!((round_trip.1 - comp.1).abs() < 1e-4);
}

// -----------------------------------------------------------------------
// Shape drawing tools (REQ-UI-011 unit 5)
// -----------------------------------------------------------------------

fn registry() -> ravel_core::registry::NodeRegistry {
    let mut registry = ravel_core::registry::NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut registry);
    registry
}

fn doc_with_network(network: Graph) -> (Document, NetworkPath) {
    use ravel_core::id::{CompId, LayerId};
    let comp_id = CompId::next();
    let layer_id = LayerId::next();
    let comp = Composition::new(comp_id, "Comp", (1920, 1080), FrameRate::new(30, 1), 300)
        .add_layer(Layer::new(layer_id, "Layer", network).with_time(0, 0, 300));
    (
        Document::default().with_composition(comp),
        NetworkPath::layer(comp_id, layer_id),
    )
}

#[test]
fn drag_geometry_stretches_corner_to_corner() {
    let geo = drag_geometry((10.0, 20.0), (110.0, 70.0), false, false);
    assert_eq!(geo.center, (60.0, 45.0));
    assert_eq!(geo.half, (50.0, 25.0));
    // Reversed drag direction gives the same rect.
    let geo = drag_geometry((110.0, 70.0), (10.0, 20.0), false, false);
    assert_eq!(geo.center, (60.0, 45.0));
    assert_eq!(geo.half, (50.0, 25.0));
}

#[test]
fn drag_geometry_shift_constrains_to_square() {
    // The longer axis wins, keeping the drag direction's signs.
    let geo = drag_geometry((0.0, 0.0), (100.0, 40.0), true, false);
    assert_eq!(geo.center, (50.0, 50.0));
    assert_eq!(geo.half, (50.0, 50.0));

    let geo = drag_geometry((100.0, 100.0), (40.0, 70.0), true, false);
    assert_eq!(geo.center, (70.0, 70.0));
    assert_eq!(geo.half, (30.0, 30.0));
}

#[test]
fn drag_geometry_alt_draws_from_center() {
    let geo = drag_geometry((50.0, 50.0), (90.0, 70.0), false, true);
    assert_eq!(geo.center, (50.0, 50.0));
    assert_eq!(geo.half, (40.0, 20.0));
}

#[test]
fn drag_geometry_shift_alt_draws_circle_from_center() {
    let geo = drag_geometry((50.0, 50.0), (90.0, 70.0), true, true);
    assert_eq!(geo.center, (50.0, 50.0));
    assert_eq!(geo.half, (40.0, 40.0));
}

#[test]
fn drag_geometry_shift_axis_aligned_drag_stays_square() {
    // A perfectly horizontal/vertical Shift drag must not collapse the
    // zero-delta axis (stable direction instead of `0.0.signum()`).
    let geo = drag_geometry((10.0, 10.0), (50.0, 10.0), true, false);
    assert_eq!(geo.half, (20.0, 20.0));
    let geo = drag_geometry((10.0, 10.0), (10.0, 50.0), true, false);
    assert_eq!(geo.half, (20.0, 20.0));
}

#[test]
fn zero_extent_on_either_axis_is_degenerate() {
    assert!(drag_geometry_degenerate(drag_geometry(
        (10.0, 10.0),
        (10.0, 50.0),
        false,
        false
    )));
    assert!(drag_geometry_degenerate(drag_geometry(
        (10.0, 10.0),
        (50.0, 10.0),
        false,
        false
    )));
    assert!(drag_geometry_degenerate(drag_geometry(
        (10.0, 10.0),
        (10.0, 10.0),
        false,
        false
    )));
    assert!(!drag_geometry_degenerate(drag_geometry(
        (10.0, 10.0),
        (11.0, 11.0),
        false,
        false
    )));
    // Shift keeps an axis-aligned drag non-degenerate.
    assert!(!drag_geometry_degenerate(drag_geometry(
        (10.0, 10.0),
        (50.0, 10.0),
        true,
        false
    )));
}

/// A non-finite extent is degenerate too, on every path into the funnel.
///
/// `screen_to_comp` divides by the viewport width, so a collapsed panel or
/// a degenerate explicit zoom can hand a drag `NaN` / `Inf` coordinates —
/// and a committed `NaN` extent becomes a `NaN` bbox in the hit test.
#[test]
fn a_non_finite_or_negative_extent_is_degenerate() {
    let nan = f32::NAN;
    let inf = f32::INFINITY;

    // The box tools: a non-finite pointer on either axis.
    for current in [(nan, 60.0), (60.0, nan), (inf, 60.0), (60.0, -inf)] {
        assert!(
            drag_geometry_degenerate(drag_geometry((10.0, 10.0), current, false, false)),
            "a box drag to {current:?} was accepted"
        );
    }
    // And a non-finite press, which puts the centre out of range even when
    // the extents survive.
    assert!(drag_geometry_degenerate(drag_geometry(
        (nan, 10.0),
        (60.0, 60.0),
        false,
        false
    )));

    // The radial tools: `hypot` propagates a non-finite coordinate, and
    // overflows to `Inf` on a span no f32 can hold.
    assert!(drag_geometry_degenerate(radial_drag_geometry(
        (10.0, 10.0),
        (nan, 60.0)
    )));
    assert!(drag_geometry_degenerate(radial_drag_geometry(
        (nan, 10.0),
        (60.0, 60.0)
    )));
    assert!(drag_geometry_degenerate(radial_drag_geometry(
        (-f32::MAX, -f32::MAX),
        (f32::MAX, f32::MAX)
    )));

    // A negative extent, and a non-finite centre beside finite extents,
    // cannot come out of `drag_geometry` or `radial_drag_geometry` today:
    // both derive the extents from the same coordinates as the centre, so
    // a bad centre always poisons an extent as well. The guard does not
    // rely on that — a producer that keeps the extents from elsewhere
    // (a snapped centre, a numeric entry) would reach it — so the
    // constructed cases are pinned directly.
    assert!(drag_geometry_degenerate(DragGeometry {
        center: (0.0, 0.0),
        half: (-1.0, 1.0),
    }));
    assert!(drag_geometry_degenerate(DragGeometry {
        center: (0.0, 0.0),
        half: (1.0, -1.0),
    }));
    assert!(drag_geometry_degenerate(DragGeometry {
        center: (nan, 0.0),
        half: (10.0, 10.0),
    }));
    assert!(drag_geometry_degenerate(DragGeometry {
        center: (0.0, inf),
        half: (10.0, 10.0),
    }));
}

#[test]
fn drawn_rect_maps_drag_to_size_params() {
    let node = registry()
        .create_node("shape.rect", NodeId::next())
        .unwrap();
    let node = drawn_shape_node(
        node,
        ShapeDrawKind::Rect,
        DragGeometry {
            center: (60.0, 45.0),
            half: (50.0, 25.0),
        },
    );
    let ctx = eval_ctx();
    assert_eq!(
        sample_vec2_param(&node, "center", 0, &ctx),
        Some((60.0, 45.0))
    );
    assert_eq!(sample_float_param(&node, "width", 0, &ctx), Some(100.0));
    assert_eq!(sample_float_param(&node, "height", 0, &ctx), Some(50.0));
}

#[test]
fn drawn_ellipse_maps_drag_to_radii() {
    let node = registry()
        .create_node("shape.ellipse", NodeId::next())
        .unwrap();
    let node = drawn_shape_node(
        node,
        ShapeDrawKind::Ellipse,
        DragGeometry {
            center: (10.0, 20.0),
            half: (30.0, 15.0),
        },
    );
    let ctx = eval_ctx();
    assert_eq!(
        sample_vec2_param(&node, "center", 0, &ctx),
        Some((10.0, 20.0))
    );
    assert_eq!(
        sample_vec2_param(&node, "radius", 0, &ctx),
        Some((30.0, 15.0))
    );
}

/// A radial shape is drawn from its centre: the press point *is* the
/// centre and the drag distance is the outer radius, in every direction.
#[test]
fn radial_drag_geometry_puts_the_outer_radius_at_the_drag_distance() {
    // 3-4-5: a distance that is not either delta, so a stray `abs()` on
    // one axis cannot pass.
    for to in [
        (330.0, 240.0),
        (270.0, 240.0),
        (330.0, 160.0),
        (270.0, 160.0),
    ] {
        let geo = radial_drag_geometry((300.0, 200.0), to);
        assert_eq!(geo.center, (300.0, 200.0), "the press point is the centre");
        assert!(
            (geo.half.0 - 50.0).abs() < 1e-3 && (geo.half.1 - 50.0).abs() < 1e-3,
            "the drag distance is the outer radius: {geo:?}"
        );
    }

    // And it is *not* the corner-to-corner box the rect tools use, whose
    // centre drifts with the pointer.
    let corner = drag_geometry((300.0, 200.0), (330.0, 240.0), false, false);
    assert_ne!(corner.center, (300.0, 200.0));
    assert_ne!(corner.half, (50.0, 50.0));
}

/// Both components carry the same radius, so the existing degenerate check
/// answers "zero distance" without a rule of its own.
#[test]
fn a_radial_drag_is_degenerate_only_at_zero_distance() {
    assert!(drag_geometry_degenerate(radial_drag_geometry(
        (10.0, 10.0),
        (10.0, 10.0)
    )));
    // Along one axis only: a box drag would call this degenerate, a radial
    // one must not.
    assert!(!drag_geometry_degenerate(radial_drag_geometry(
        (10.0, 10.0),
        (50.0, 10.0)
    )));
    assert!(!drag_geometry_degenerate(radial_drag_geometry(
        (10.0, 10.0),
        (10.0, 11.0)
    )));
}

/// The polygon takes the radius and nothing else: the side count is the
/// registry default until Properties changes it (`TOOLX-4`).
#[test]
fn drawn_polygon_takes_the_radius_and_keeps_the_side_count() {
    let registry = registry();
    let fresh = registry
        .create_node("shape.polygon", NodeId::next())
        .unwrap();
    let node = drawn_shape_node(
        fresh.clone(),
        ShapeDrawKind::Polygon,
        radial_drag_geometry((300.0, 200.0), (600.0, 600.0)),
    );
    let ctx = eval_ctx();
    assert_eq!(
        sample_vec2_param(&node, "center", 0, &ctx),
        Some((300.0, 200.0))
    );
    assert_eq!(sample_float_param(&node, "radius", 0, &ctx), Some(500.0));
    assert_eq!(
        param_value(&node, "sides"),
        Some(registry_default(&fresh, "sides")),
        "the drag must not decide the side count"
    );
}

/// The star takes the *outer* radius only: the inner radius and the point
/// count stay at the registry defaults.
#[test]
fn drawn_star_takes_the_outer_radius_and_keeps_the_other_defaults() {
    let registry = registry();
    let fresh = registry.create_node("shape.star", NodeId::next()).unwrap();
    let node = drawn_shape_node(
        fresh.clone(),
        ShapeDrawKind::Star,
        // 500, not 50: a radius that is a small multiple of a registry
        // default lets a drag that overwrites that default pass unnoticed.
        radial_drag_geometry((300.0, 200.0), (600.0, 600.0)),
    );
    let ctx = eval_ctx();
    assert_eq!(
        sample_vec2_param(&node, "center", 0, &ctx),
        Some((300.0, 200.0))
    );
    assert_eq!(
        sample_float_param(&node, "outer_radius", 0, &ctx),
        Some(500.0)
    );
    for key in ["inner_radius", "points"] {
        assert_eq!(
            param_value(&node, key),
            Some(registry_default(&fresh, key)),
            "the drag must not decide {key}"
        );
    }
}

/// The stored value of one parameter, for "the drag left this alone"
/// assertions that must not hardcode the registry default.
fn param_value(node: &Node, key: &str) -> Option<ParameterValue> {
    node.parameters
        .iter()
        .find(|param| param.key == key)
        .map(|param| param.value.clone())
}

/// The same value, but from a node straight out of the registry — and it
/// has to be there.
///
/// Comparing two `Option`s would pass with both sides `None`, so a
/// misspelled key ("points" for the polygon's "sides", "radius" for the
/// star's "outer_radius" — both real mistakes made while writing this)
/// would assert nothing at all.
fn registry_default(fresh: &Node, key: &str) -> ParameterValue {
    param_value(fresh, key).unwrap_or_else(|| panic!("{} has no {key:?} parameter", fresh.type_key))
}

#[test]
fn wiring_target_prefers_free_rasterize_deterministically() {
    let registry = registry();
    let a = registry
        .create_node("image.rasterize", NodeId::next())
        .unwrap();
    let b = registry
        .create_node("image.rasterize", NodeId::next())
        .unwrap();
    let (first, second) = if a.id.raw() < b.id.raw() {
        (a.id, b.id)
    } else {
        (b.id, a.id)
    };
    let graph = Graph::new().add_node(a).unwrap().add_node(b).unwrap();

    // Both free: the lowest node id wins (hash-map iteration is unordered).
    assert_eq!(
        free_rasterize_geometry_input(&graph),
        Some((first, InputPortIndex(0)))
    );

    // Occupy the first rasterize: the second becomes the target.
    let source = registry.create_node("shape.rect", NodeId::next()).unwrap();
    let source_id = source.id;
    let graph = graph
        .add_node(source)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            first,
            InputPortIndex(0),
        )
        .unwrap();
    assert_eq!(
        free_rasterize_geometry_input(&graph),
        Some((second, InputPortIndex(0)))
    );

    // Both occupied: no target (REQ-UI-011: unwired, no merge insertion).
    let graph = graph
        .add_edge(
            EdgeId::next(),
            source_id,
            OutputPortIndex(0),
            second,
            InputPortIndex(0),
        )
        .unwrap();
    assert_eq!(free_rasterize_geometry_input(&graph), None);
}

#[test]
fn wiring_target_is_none_without_rasterize() {
    let graph = Graph::new()
        .add_node(
            registry()
                .create_node("shape.rect", NodeId::next())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(free_rasterize_geometry_input(&graph), None);
}

#[test]
fn created_shape_wires_into_free_rasterize_input() {
    let registry = registry();
    let rasterize = registry
        .create_node("image.rasterize", NodeId::next())
        .unwrap();
    let rasterize_id = rasterize.id;
    let network = Graph::new().add_node(rasterize).unwrap();
    let (doc, path) = doc_with_network(network);

    let geo = DragGeometry {
        center: (60.0, 45.0),
        half: (50.0, 25.0),
    };
    let (doc, node_id) =
        create_drawn_shape(&doc, &path, &registry, ShapeDrawKind::Rect, geo).unwrap();
    let graph = ravel_ui::document::resolve_network(&doc, &path).unwrap();

    let outgoing: Vec<_> = graph.edges().filter(|e| e.source == node_id).collect();
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].target, rasterize_id);
    assert_eq!(outgoing[0].target_port, InputPortIndex(0));

    let node = graph.node(node_id).unwrap();
    let ctx = eval_ctx();
    assert_eq!(sample_float_param(node, "width", 0, &ctx), Some(100.0));
    assert_eq!(sample_float_param(node, "height", 0, &ctx), Some(50.0));
    // bbox/hit-test integration: the drawn node evaluates to the extent
    // the gesture drew.
    let (overlay_ctx, network) = geometry_context(graph.clone(), &[node_id]);
    let bounds = node_comp_rect(&overlay_ctx, &network, node_id).expect("the drawn rect evaluated");
    assert_eq!(
        (bounds.x, bounds.y, bounds.w, bounds.h),
        (10.0, 20.0, 100.0, 50.0)
    );
}

/// In the auto-created Shape layer the drawn rect takes over the
/// template's placeholder generator (same type), so it stays wired and
/// displays immediately.
#[test]
fn drawn_rect_reuses_the_template_placeholder() {
    let registry = registry();
    let (doc, _path) = doc_with_network(Graph::new());
    let comp = doc.root_comp.unwrap();

    let geo = DragGeometry {
        center: (100.0, 100.0),
        half: (40.0, 20.0),
    };
    let (doc, path, node_id) =
        create_layer_with_drawn_shape(&doc, comp, &registry, ShapeDrawKind::Rect, geo).unwrap();
    let graph = ravel_ui::document::resolve_network(&doc, &path).unwrap();

    // No extra node: the four template nodes are all there is.
    assert_eq!(graph.nodes().count(), 4);
    let node = graph.node(node_id).unwrap();
    assert_eq!(node.type_key, "shape.rect");
    let ctx = eval_ctx();
    assert_eq!(sample_float_param(node, "width", 0, &ctx), Some(80.0));
    assert_eq!(sample_float_param(node, "height", 0, &ctx), Some(40.0));
    // The template wiring survived: the drawn rect feeds the rasterize.
    let rasterize_id = graph
        .nodes()
        .find(|n| n.type_key == "image.rasterize")
        .unwrap()
        .id;
    assert!(
        graph
            .edges()
            .any(|e| e.source == node_id && e.target == rasterize_id)
    );
    assert_eq!(doc.validate(), Ok(()));
}

/// The drawn ellipse cannot reuse the rect placeholder, so the
/// placeholder is removed and the new node takes the freed rasterize
/// geometry input.
#[test]
fn drawn_ellipse_replaces_the_template_placeholder() {
    let registry = registry();
    let (doc, _path) = doc_with_network(Graph::new());
    let comp = doc.root_comp.unwrap();

    let geo = DragGeometry {
        center: (100.0, 100.0),
        half: (40.0, 40.0),
    };
    let (doc, path, node_id) =
        create_layer_with_drawn_shape(&doc, comp, &registry, ShapeDrawKind::Ellipse, geo).unwrap();
    let graph = ravel_ui::document::resolve_network(&doc, &path).unwrap();

    assert!(graph.nodes().all(|n| n.type_key != "shape.rect"));
    assert_eq!(graph.nodes().count(), 4, "rect removed, ellipse added");
    let rasterize_id = graph
        .nodes()
        .find(|n| n.type_key == "image.rasterize")
        .unwrap()
        .id;
    let outgoing: Vec<_> = graph.edges().filter(|e| e.source == node_id).collect();
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].target, rasterize_id);
    assert_eq!(outgoing[0].target_port, InputPortIndex(0));
    let layer = doc
        .get_composition(comp)
        .unwrap()
        .get_layer(path.layer)
        .unwrap();
    assert!(layer.has_frame_output());
    assert_eq!(doc.validate(), Ok(()));
}

/// The radial tools travel the same creation path as the box ones: the
/// Shape template's rect placeholder is dropped and the drawn node takes
/// the freed rasterize geometry input.
#[test]
fn a_drawn_radial_shape_replaces_the_template_placeholder() {
    let registry = registry();
    for (kind, type_key, radius_key) in [
        (ShapeDrawKind::Polygon, "shape.polygon", "radius"),
        (ShapeDrawKind::Star, "shape.star", "outer_radius"),
    ] {
        let (doc, _path) = doc_with_network(Graph::new());
        let comp = doc.root_comp.unwrap();
        let geo = radial_drag_geometry((100.0, 100.0), (130.0, 140.0));
        let (doc, path, node_id) =
            create_layer_with_drawn_shape(&doc, comp, &registry, kind, geo).unwrap();
        let graph = ravel_ui::document::resolve_network(&doc, &path).unwrap();

        assert!(graph.nodes().all(|n| n.type_key != "shape.rect"));
        assert_eq!(graph.nodes().count(), 4, "{type_key}: rect out, shape in");
        let node = graph.node(node_id).unwrap();
        assert_eq!(node.type_key, type_key);
        assert_eq!(
            sample_float_param(node, radius_key, 0, &eval_ctx()),
            Some(50.0)
        );
        let rasterize_id = graph
            .nodes()
            .find(|n| n.type_key == "image.rasterize")
            .unwrap()
            .id;
        let outgoing: Vec<_> = graph.edges().filter(|e| e.source == node_id).collect();
        assert_eq!(outgoing.len(), 1, "{type_key}: one auto-wired edge");
        assert_eq!(outgoing[0].target, rasterize_id);
        assert_eq!(outgoing[0].target_port, InputPortIndex(0));
        assert_eq!(doc.validate(), Ok(()));
    }
}

/// And they collapse into one undo step the same way — template layer,
/// node and wiring all unwind together.
#[test]
fn radial_shape_creation_is_one_undo_step() {
    use ravel_ui::document::DocumentStore;
    let registry = registry();
    for kind in [ShapeDrawKind::Polygon, ShapeDrawKind::Star] {
        let (doc, _path) = doc_with_network(Graph::new());
        let original_layers = ravel_ui::document::root_composition(&doc)
            .unwrap()
            .layer_count();
        let mut store = DocumentStore::new(doc);
        let comp = store.document().root_comp.unwrap();
        let geo = radial_drag_geometry((100.0, 100.0), (130.0, 140.0));
        let (doc, _path, _node) =
            create_layer_with_drawn_shape(store.document(), comp, &registry, kind, geo).unwrap();
        store.apply(doc.clone());
        store.commit(doc);

        let layers = |store: &DocumentStore| {
            ravel_ui::document::root_composition(store.document())
                .unwrap()
                .layer_count()
        };
        assert_eq!(layers(&store), original_layers + 1);
        assert!(store.undo());
        assert_eq!(
            layers(&store),
            original_layers,
            "{kind:?}: one undo removes it all"
        );
        assert!(!store.can_undo(), "{kind:?}: no intermediate steps remain");
    }
}

/// The whole gesture — auto-created template layer, node, and wiring —
/// collapses into one Document undo step: intermediate states go through
/// `apply`, only the final document is committed.
#[test]
fn shape_creation_is_one_undo_step() {
    use ravel_ui::document::DocumentStore;
    let registry = registry();
    let (doc, _path) = doc_with_network(Graph::new());
    let original_layers = ravel_ui::document::root_composition(&doc)
        .unwrap()
        .layer_count();
    let mut store = DocumentStore::new(doc);

    // Mid-gesture: auto-create the Shape template layer with the drawn
    // shape as its content (no history).
    let comp = store.document().root_comp.unwrap();
    let geo = DragGeometry {
        center: (100.0, 100.0),
        half: (40.0, 40.0),
    };
    let (doc, _path, _node) =
        create_layer_with_drawn_shape(store.document(), comp, &registry, ShapeDrawKind::Rect, geo)
            .unwrap();
    store.apply(doc.clone());
    // Mouse-up: one commit for the whole creation.
    store.commit(doc);

    let layers = |store: &DocumentStore| {
        ravel_ui::document::root_composition(store.document())
            .unwrap()
            .layer_count()
    };
    assert_eq!(layers(&store), original_layers + 1);
    assert!(store.undo());
    assert_eq!(layers(&store), original_layers, "one undo removes it all");
    assert!(!store.can_undo(), "no intermediate steps remain");
}

// -----------------------------------------------------------------------
// Pen tool (REQ-UI-011 unit 7)
// -----------------------------------------------------------------------

#[test]
fn pen_points_cover_corner_and_smooth_symmetric_math() {
    let corner = corner_path_point((10.0, 20.0));
    assert_eq!(corner.p, Vec2(10.0, 20.0));
    assert_eq!(corner.in_tan, Vec2(0.0, 0.0));
    assert_eq!(corner.out_tan, Vec2(0.0, 0.0));

    let smooth = smooth_path_point((10.0, 20.0), (16.0, 12.0));
    assert_eq!(smooth.p, Vec2(10.0, 20.0));
    assert_eq!(smooth.out_tan, Vec2(6.0, -8.0));
    assert_eq!(smooth.in_tan, Vec2(-6.0, 8.0));
}

#[test]
fn pen_close_hit_requires_two_points_and_first_point_proximity() {
    let points = vec![
        corner_path_point((10.0, 10.0)),
        corner_path_point((50.0, 50.0)),
    ];
    assert!(pen_should_close(&points, (13.0, 14.0), 5.0));
    assert!(!pen_should_close(&points, (16.0, 10.0), 5.0));
    assert!(!pen_should_close(&points[..1], (10.0, 10.0), 5.0));
    assert_eq!(
        pen_close_pointer_hint(&points, (13.0, 14.0), 5.0),
        Some(ViewerPointerHint::PenClose)
    );
    assert_eq!(pen_close_pointer_hint(&points, (16.0, 10.0), 5.0), None);
}

/// A custom path outlines the curve the evaluator produced, tangents
/// included. The parameter-derived bbox this replaces used the control
/// points alone and therefore under-covered a curve that bulges past
/// them — the outline no longer contains the drawn shape only because it
/// no longer guesses at it.
#[test]
fn a_custom_path_outlines_the_evaluated_curve() {
    let node = custom_path_node(
        registry()
            .create_node("shape.custom_path", NodeId::next())
            .unwrap(),
        vec![
            PathPoint {
                p: Vec2(10.0, 20.0),
                in_tan: Vec2(-40.0, -40.0),
                out_tan: Vec2(40.0, 40.0),
            },
            corner_path_point((50.0, 80.0)),
        ],
        false,
    );
    let id = node.id;
    let graph = Graph::new().add_node(node).unwrap();
    let (ctx, network) = geometry_context(graph, &[id]);
    let bounds = node_comp_rect(&ctx, &network, id).expect("the path evaluated");
    assert!(
        bounds.x <= 10.0 && bounds.y <= 20.0,
        "the outline does not contain the first control point: {bounds:?}"
    );
    assert!(
        bounds.x + bounds.w >= 50.0 && bounds.y + bounds.h >= 80.0,
        "the outline does not contain the last control point: {bounds:?}"
    );
}

#[test]
fn moving_custom_path_preserves_tangent_offsets() {
    let node = custom_path_node(
        registry()
            .create_node("shape.custom_path", NodeId::next())
            .unwrap(),
        vec![PathPoint {
            p: Vec2(10.0, 20.0),
            in_tan: Vec2(-3.0, 4.0),
            out_tan: Vec2(5.0, -6.0),
        }],
        false,
    );
    let original = path_points(&node).unwrap().to_vec();
    let moved = moved_shape_node(
        &node,
        Some(&declared("center", 0.0, 0.0)),
        (10.0, 20.0),
        Some(&original),
        (7.0, -2.0),
        0,
    )
    .unwrap();
    let point = path_points(&moved).unwrap()[0];
    assert_eq!(point.p, Vec2(17.0, 18.0));
    assert_eq!(point.in_tan, Vec2(-3.0, 4.0));
    assert_eq!(point.out_tan, Vec2(5.0, -6.0));

    let repeated = moved_shape_node(
        &moved,
        Some(&declared("center", 0.0, 0.0)),
        (10.0, 20.0),
        Some(&original),
        (7.0, -2.0),
        0,
    )
    .unwrap();
    assert_eq!(
        path_points(&repeated),
        path_points(&moved),
        "repeated preview events must recompute from the drag origin"
    );
}

/// Completion criterion: a point whose arms are **already** not
/// reflections moves one arm alone, with no modifier — the behaviour that
/// was there before the smooth handle existed, kept for every point the
/// user has already split.
#[test]
fn path_handle_editing_moves_only_the_requested_vector() {
    let original = vec![PathPoint {
        p: Vec2(10.0, 20.0),
        in_tan: Vec2(-3.0, 4.0),
        out_tan: Vec2(5.0, -6.0),
    }];
    assert!(
        !tangents_are_symmetric(&original[0]),
        "the fixture is the already-split case"
    );
    let edited = edited_path_points(&original, 0, PathHandleKind::OutTangent, (2.0, 3.0), false);
    assert_eq!(edited[0].p, original[0].p);
    assert_eq!(edited[0].in_tan, original[0].in_tan);
    assert_eq!(edited[0].out_tan, Vec2(7.0, -3.0));

    let moved_point = edited_path_points(&original, 0, PathHandleKind::Point, (2.0, 3.0), false);
    assert_eq!(moved_point[0].p, Vec2(12.0, 23.0));
    assert_eq!(moved_point[0].in_tan, original[0].in_tan);
    assert_eq!(moved_point[0].out_tan, original[0].out_tan);
}

/// Completion criterion: dragging one tangent of a smooth point carries
/// the other one with it, mirrored — and `Alt` does not.
#[test]
fn a_smooth_points_tangents_move_together_until_alt_splits_them() {
    let smooth = vec![smooth_path_point((10.0, 20.0), (30.0, 20.0))];
    assert!(tangents_are_symmetric(&smooth[0]));

    for (handle, expected_in, expected_out) in [
        (
            PathHandleKind::OutTangent,
            Vec2(-22.0, -3.0),
            Vec2(22.0, 3.0),
        ),
        (
            PathHandleKind::InTangent,
            Vec2(-18.0, 3.0),
            Vec2(18.0, -3.0),
        ),
    ] {
        let mirrored = edited_path_points(&smooth, 0, handle, (2.0, 3.0), false);
        assert_eq!(
            (mirrored[0].in_tan, mirrored[0].out_tan),
            (expected_in, expected_out),
            "the opposite arm follows the grabbed one, reflected"
        );
        assert_eq!(mirrored[0].p, smooth[0].p, "the anchor stays put");
        assert!(
            tangents_are_symmetric(&mirrored[0]),
            "and the point is still smooth"
        );
    }

    // Completion criterion: after an Alt drag the opposite tangent has not
    // moved, and the point is split from then on.
    let split = edited_path_points(&smooth, 0, PathHandleKind::OutTangent, (2.0, 3.0), true);
    assert_eq!(
        split[0].in_tan, smooth[0].in_tan,
        "Alt leaves the opposite arm exactly where it was"
    );
    assert_eq!(split[0].out_tan, Vec2(22.0, 3.0));
    assert!(!tangents_are_symmetric(&split[0]));

    let again = edited_path_points(&split, 0, PathHandleKind::OutTangent, (1.0, 1.0), false);
    assert_eq!(
        again[0].in_tan, split[0].in_tan,
        "a split point stays split without the modifier: no flag was needed to remember"
    );

    // A drag back to the press point restores the arms bit for bit, which
    // is what lets a zero-delta release skip the commit and the revert.
    assert_eq!(
        edited_path_points(&smooth, 0, PathHandleKind::OutTangent, (0.0, 0.0), false),
        smooth
    );
}

/// The symmetry test tolerates the rounding f32 composition units carry,
/// and nothing more: a corner point has no arms to mirror, and a bend the
/// user can see is not "nearly symmetric".
#[test]
fn tangent_symmetry_is_read_off_the_values() {
    let point = |in_tan: (f32, f32), out_tan: (f32, f32)| PathPoint {
        p: Vec2(0.0, 0.0),
        in_tan: Vec2(in_tan.0, in_tan.1),
        out_tan: Vec2(out_tan.0, out_tan.1),
    };
    assert!(tangents_are_symmetric(&point((-10.0, -5.0), (10.0, 5.0))));
    assert!(
        tangents_are_symmetric(&point((-8000.0, 0.0), (7999.9995, 0.0))),
        "one ulp at 4K magnitudes is still one smooth handle"
    );
    assert!(
        !tangents_are_symmetric(&point((-10.0, 0.0), (10.0, 0.1))),
        "a visible bend is a split point"
    );
    assert!(
        !tangents_are_symmetric(&point((-10.0, 0.0), (5.0, 0.0))),
        "arms of different lengths are not reflections"
    );
    assert!(
        !tangents_are_symmetric(&corner_path_point((10.0, 20.0))),
        "a corner has no arms at all"
    );
}

#[test]
fn selected_body_hint_only_covers_selected_bounds() {
    let selected = [CompRect {
        x: 10.0,
        y: 20.0,
        w: 40.0,
        h: 30.0,
    }];
    assert_eq!(
        selected_body_pointer_hint(&selected, (25.0, 35.0)),
        Some(ViewerPointerHint::MovableBody)
    );
    assert_eq!(selected_body_pointer_hint(&selected, (60.0, 35.0)), None);
    assert_eq!(
        selected_body_pointer_hint(&[], (25.0, 35.0)),
        None,
        "an unselected shape contributes no hover target"
    );
}

#[test]
fn viewer_pointer_hint_notifies_only_on_idle_changes() {
    assert_eq!(
        viewer_pointer_hint_transition(ViewerPointerHint::Empty, ViewerPointerHint::Drawing, false,),
        Some(ViewerPointerHint::Drawing)
    );
    assert_eq!(
        viewer_pointer_hint_transition(
            ViewerPointerHint::Drawing,
            ViewerPointerHint::Drawing,
            false,
        ),
        None
    );
    assert_eq!(
        viewer_pointer_hint_transition(ViewerPointerHint::Empty, ViewerPointerHint::Drawing, true,),
        None
    );
    assert_eq!(ViewerPointerHint::Drawing.cursor(), CursorStyle::Crosshair);
    assert_eq!(
        ViewerPointerHint::MovableBody.cursor(),
        CursorStyle::OpenHand
    );
    assert_eq!(
        viewer_drag_cursor(false, true, false, false, None, None),
        Some(CursorStyle::ClosedHand)
    );
    assert_eq!(
        viewer_drag_cursor(
            false,
            false,
            false,
            false,
            Some(PathHandleKind::OutTangent),
            None
        ),
        Some(CursorStyle::Crosshair)
    );
}

#[test]
fn custom_path_replaces_template_placeholder_and_keeps_wiring() {
    let registry = registry();
    let (doc, _path) = doc_with_network(Graph::new());
    let comp = doc.root_comp.unwrap();
    let (doc, path, node) = create_layer_with_custom_path(
        &doc,
        comp,
        &registry,
        vec![
            corner_path_point((10.0, 10.0)),
            corner_path_point((100.0, 100.0)),
        ],
    )
    .unwrap();
    let graph = ravel_ui::document::resolve_network(&doc, &path).unwrap();
    assert!(
        graph
            .nodes()
            .all(|candidate| candidate.type_key != "shape.rect")
    );
    assert_eq!(graph.node(node).unwrap().type_key, "shape.custom_path");
    let rasterize = graph
        .nodes()
        .find(|candidate| candidate.type_key == "image.rasterize")
        .unwrap();
    assert!(
        graph
            .edges()
            .any(|edge| edge.source == node && edge.target == rasterize.id)
    );
    assert_eq!(doc.validate(), Ok(()));
}

#[test]
fn custom_path_creation_is_one_undo_step() {
    use ravel_ui::document::DocumentStore;
    let registry = registry();
    let (doc, path) = doc_with_network(
        Graph::new()
            .add_node(
                registry
                    .create_node("image.rasterize", NodeId::next())
                    .unwrap(),
            )
            .unwrap(),
    );
    let mut store = DocumentStore::new(doc);

    let (doc, node) = create_custom_path(
        store.document(),
        &path,
        &registry,
        vec![corner_path_point((10.0, 10.0))],
    )
    .unwrap();
    store.apply(doc);
    let graph = ravel_ui::document::resolve_network(store.document(), &path).unwrap();
    let updated = custom_path_node(
        graph.node(node).unwrap().as_ref().clone(),
        vec![
            corner_path_point((10.0, 10.0)),
            smooth_path_point((50.0, 50.0), (60.0, 50.0)),
        ],
        true,
    );
    let graph = graph.clone().replace_node(Arc::new(updated));
    let doc = ravel_ui::document::replace_network(store.document(), &path, graph).unwrap();
    store.apply(doc.clone());
    store.commit(doc);

    assert!(store.undo());
    assert!(
        ravel_ui::document::resolve_network(store.document(), &path)
            .unwrap()
            .node(node)
            .is_none(),
        "one undo removes the session node and wiring"
    );
    assert!(!store.can_undo(), "no point preview became an undo step");
}

#[test]
fn one_point_pen_session_reverts_without_a_node() {
    use ravel_ui::document::DocumentStore;
    let registry = registry();
    let (doc, path) = doc_with_network(Graph::new());
    let mut store = DocumentStore::new(doc);
    let (doc, node) = create_custom_path(
        store.document(),
        &path,
        &registry,
        vec![corner_path_point((10.0, 10.0))],
    )
    .unwrap();
    store.apply(doc);
    assert!(store.revert());
    assert!(
        ravel_ui::document::resolve_network(store.document(), &path)
            .unwrap()
            .node(node)
            .is_none()
    );
    assert!(!store.can_undo());
}

// -----------------------------------------------------------------------
// Multi-layer move (REQ-UI-013 unit 6)
// -----------------------------------------------------------------------

/// Two layers, each holding one rect node, selected together in the active
/// composition. The panel is given a 1:1 viewport, so comp coordinates and
/// pointer pixels are the same numbers.
fn multi_layer_setup(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    ravel_core::id::CompId,
    Vec<ravel_core::id::LayerId>,
) {
    use ravel_core::id::LayerId;

    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(ProjectStateHandle(project.downgrade()));
        cx.set_global(crate::panels::PlaybackPosition::default());
    });

    let rect = |center: (f32, f32)| Graph::new().add_node(square_node(center, 100.0)).unwrap();
    let (comp_id, layers) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let ids = vec![LayerId::next(), LayerId::next()];
        let mut doc = project.document(cx).clone();
        for (index, id) in ids.iter().enumerate() {
            doc = ravel_ui::document::add_layer(
                &doc,
                comp_id,
                Layer::new(*id, format!("L{index}"), rect((100.0 * index as f32, 0.0)))
                    .with_time(0, 0, 300),
            )
            .unwrap();
        }
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, ids)
    });
    cx.update(|cx| crate::panels::set_layer_selection(layers.clone(), cx));

    let window = cx.add_window(|window, cx| {
        ViewerPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            panel.composition_resolution = Some((1920, 1080));
            panel.viewport_origin.set((0.0, 0.0));
            panel.viewport_size.set((1920.0, 1080.0));
        })
        .unwrap();
    publish_geometry_results(&project, cx);
    (window, project, comp_id, layers)
}

fn rect_center(
    project: &Entity<ProjectState>,
    comp_id: ravel_core::id::CompId,
    layer: ravel_core::id::LayerId,
    cx: &mut TestAppContext,
) -> (f32, f32) {
    project.read_with(cx, |project, cx| {
        let layer = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer)
            .unwrap()
            .clone();
        let node = layer.network.nodes().next().unwrap().clone();
        sample_vec2_param(&node, "center", 0, &eval_ctx()).unwrap()
    })
}

/// Dragging inside one selected layer's bbox moves every selected layer by
/// the same comp-space delta, and the whole gesture is one undo step.
#[gpui::test]
fn a_multi_layer_drag_moves_the_selection_in_one_undo(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let before: Vec<(f32, f32)> = layers
        .iter()
        .map(|layer| rect_center(&project, comp_id, *layer, cx))
        .collect();

    window
        .update(cx, |panel, _window, cx| {
            // (0, 0) is inside the first layer's rect (centered there).
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            assert_eq!(
                panel.move_drag.as_ref().map(|drag| drag.targets.len()),
                Some(2),
                "every selected layer joins the gesture"
            );
            panel.move_dragged(point(px(40.0), px(25.0)), DragModifiers::default(), cx);
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    for (layer, origin) in layers.iter().zip(&before) {
        let moved = rect_center(&project, comp_id, *layer, cx);
        assert_eq!(
            moved,
            (origin.0 + 40.0, origin.1 + 25.0),
            "each selected layer moved by the drag delta"
        );
    }

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    for (layer, origin) in layers.iter().zip(&before) {
        assert_eq!(
            rect_center(&project, comp_id, *layer, cx),
            *origin,
            "one undo restores every layer"
        );
    }
    // One undo was enough for the whole gesture: the layers themselves are
    // still there (the next undo step is their creation).
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .len(),
            2
        );
    });
}

#[gpui::test]
fn cancelling_a_move_discards_a_foreign_commit_of_its_preview(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let snapshot = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            panel.move_dragged(point(px(40.0), px(25.0)), DragModifiers::default(), cx);
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let polluted =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layers[0], |layer| {
                layer.name = "foreign commit".into()
            })
            .unwrap();
        project.commit_document(polluted, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| panel.cancel_move(cx))
        .unwrap();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "Escape restores the gesture-begin document, not the foreign commit"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layer_count()
        }),
        0,
        "the polluted commit was removed rather than left in undo history"
    );
}

// -----------------------------------------------------------------------
// Drag snapping (SNAP-1)
// -----------------------------------------------------------------------

/// Two layers with measurable geometry, and the overlay context that sees
/// them: the fixture the snap candidates are enumerated from.
fn snap_context() -> (OverlayContext, CompId, Vec<LayerId>) {
    use ravel_core::id::LayerId;

    let layers: Vec<Layer> = [(0.0, 0.0), (400.0, 200.0)]
        .into_iter()
        .enumerate()
        .map(|(index, center)| {
            let graph = Graph::new().add_node(square_node(center, 100.0)).unwrap();
            Layer::new(LayerId::next(), format!("L{index}"), graph).with_time(0, 0, 300)
        })
        .collect();
    let comp = comp_with_layers(layers);
    let ids: Vec<LayerId> = comp.layers.iter().map(|layer| layer.id).collect();
    let mut values = HashMap::new();
    for layer in &comp.layers {
        let network = NetworkPath::layer(comp.id, layer.id);
        values.extend(
            evaluated_results(&layer.network, &network)
                .values
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v))),
        );
    }
    let comp_id = comp.id;
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        document: Some(Document::default().with_composition(comp)),
        results: overlay::EvalResults::new(values),
        ..OverlayContext::default()
    };
    (ctx, comp_id, ids)
}

/// The candidates: the composition frame first, then every layer's edges
/// and centre — except the ones the gesture is moving, whose own edges
/// travel with it.
#[test]
fn snap_candidates_cover_the_frame_and_the_other_layers() {
    let (ctx, comp, layers) = snap_context();

    let all = SnapLines::collect(&ctx, Some(comp), &[], None);
    assert_eq!(
        &all.x[..3],
        &[0.0, 960.0, 1920.0],
        "the composition frame is enumerated first, so it wins ties"
    );
    assert_eq!(&all.y[..3], &[0.0, 540.0, 1080.0]);
    // The first layer is a 100-square at the origin, the second at
    // (400, 200): both edges and the centre, per axis.
    assert!(all.x.contains(&-50.0) && all.x.contains(&50.0));
    assert!(all.x.contains(&350.0) && all.x.contains(&400.0) && all.x.contains(&450.0));
    assert!(all.y.contains(&150.0) && all.y.contains(&200.0) && all.y.contains(&250.0));

    let without_first = SnapLines::collect(&ctx, Some(comp), &layers[..1], None);
    assert!(
        !without_first.x.contains(&-50.0),
        "a moving layer contributes no candidate of its own"
    );
    assert!(
        without_first.x.contains(&350.0),
        "the layers it is aligned against are still there"
    );

    // No composition named: only what the frame itself provides.
    let frame_only = SnapLines::collect(&ctx, None, &[], None);
    assert_eq!(frame_only.x, vec![0.0, 960.0, 1920.0]);
}

/// The safe areas are candidates exactly while they are drawn, and from the
/// same fractions [`overlay::SafeAreaOverlay`] draws them with.
#[test]
fn safe_areas_are_candidates_only_while_they_are_shown() {
    let (mut ctx, comp, _) = snap_context();
    assert!(
        !SnapLines::collect(&ctx, Some(comp), &[], None)
            .x
            .contains(&96.0),
        "hidden safe areas pull nothing"
    );

    ctx.show_safe_areas = true;
    let shown = SnapLines::collect(&ctx, Some(comp), &[], None);
    for fraction in overlay::SAFE_AREA_FRACTIONS {
        let inset = 1920.0 * (1.0 - fraction) * 0.5;
        assert!(shown.x.contains(&inset) && shown.x.contains(&(1920.0 - inset)));
    }
}

// -----------------------------------------------------------------------
// Rulers and user guides (SNAP-2)
// -----------------------------------------------------------------------

/// The same context with these guides on its composition.
fn with_guides(ctx: &OverlayContext, comp: CompId, guides: Vec<Guide>) -> OverlayContext {
    let document = ravel_ui::document::update_composition(
        ctx.document.as_ref().expect("a document"),
        comp,
        |mut composition| {
            composition.guides = guides;
            composition
        },
    )
    .expect("the fixture composition");
    OverlayContext {
        document: Some(document),
        show_guides: true,
        ..ctx.clone()
    }
}

/// A guide is a candidate exactly while the guides are shown, on the axis it
/// runs along, and ahead of the layers so a deliberate mark beats an
/// accidental edge.
#[test]
fn guides_are_candidates_only_while_they_are_shown() {
    let (ctx, comp, _) = snap_context();
    let placed = vec![Guide::vertical(700.0), Guide::horizontal(300.0)];

    let hidden = OverlayContext {
        show_guides: false,
        ..with_guides(&ctx, comp, placed.clone())
    };
    let hidden = SnapLines::collect(&hidden, Some(comp), &[], None);
    assert!(
        !hidden.x.contains(&700.0) && !hidden.y.contains(&300.0),
        "a hidden guide pulls nothing"
    );

    let shown = SnapLines::collect(&with_guides(&ctx, comp, placed), Some(comp), &[], None);
    assert!(shown.x.contains(&700.0), "the vertical guide is on x");
    assert!(shown.y.contains(&300.0), "the horizontal guide is on y");
    assert!(
        shown.x.iter().position(|line| *line == 700.0)
            < shown.x.iter().position(|line| *line == 350.0),
        "guides are enumerated before the layer edges, so they win ties"
    );
}

/// The guide a gesture is moving is left out of its own candidates: a line
/// is always within zero of itself, so leaving it in would pin the drag to
/// its start.
#[test]
fn a_moving_guide_is_not_its_own_candidate() {
    let (ctx, comp, _) = snap_context();
    let ctx = with_guides(
        &ctx,
        comp,
        vec![Guide::vertical(700.0), Guide::vertical(710.0)],
    );

    let moving = SnapLines::collect(&ctx, Some(comp), &[], Some(0));
    assert!(!moving.x.contains(&700.0), "the dragged guide is left out");
    assert!(
        moving.x.contains(&710.0),
        "the guide it is aligned against is still there"
    );
    assert!(
        SnapLines::collect(&ctx, Some(comp), &[], None)
            .x
            .contains(&700.0)
    );
}

/// A guide pulls under exactly the rule every other candidate does: the
/// screen-pixel threshold converted through the zoom, and nothing at all
/// while the primary modifier is held.
#[test]
fn a_guide_pulls_under_the_same_threshold_as_every_other_candidate() {
    let (ctx, comp, _) = snap_context();
    let ctx = with_guides(&ctx, comp, vec![Guide::vertical(700.0)]);
    let lines = SnapLines::collect(&ctx, Some(comp), &[], None);
    let point = CompRect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let held = DragModifiers {
        primary: true,
        ..DragModifiers::default()
    };

    // 1:1 — six units is six pixels, inside the eight-pixel reach.
    let near = snap::snap_delta(
        point,
        (694.0, 0.0),
        &lines,
        snap::comp_threshold(1.0),
        Default::default(),
    );
    assert_eq!(near.delta, (700.0, 0.0));
    assert_eq!(near.guides.x, Some(700.0));
    // The same gap at 4x zoom is 24 pixels: out of reach.
    assert_eq!(
        snap::snap_delta(
            point,
            (694.0, 0.0),
            &lines,
            snap::comp_threshold(0.25),
            Default::default()
        )
        .delta,
        (694.0, 0.0)
    );
    // And the suppression key applies to a guide like to anything else.
    assert_eq!(
        snap::snap_delta(point, (694.0, 0.0), &lines, snap::comp_threshold(1.0), held).delta,
        (694.0, 0.0)
    );
}

/// The composition's guides, in order.
fn guides_of(
    project: &Entity<ProjectState>,
    comp: ravel_core::id::CompId,
    cx: &mut TestAppContext,
) -> Vec<Guide> {
    project.read_with(cx, |project, cx| {
        project
            .document(cx)
            .get_composition(comp)
            .expect("the composition")
            .guides
            .clone()
    })
}

fn set_guides(
    project: &Entity<ProjectState>,
    comp: ravel_core::id::CompId,
    guides: Vec<Guide>,
    cx: &mut TestAppContext,
) {
    project.update(cx, |project, cx| {
        let document =
            ravel_ui::document::update_composition(project.document(cx), comp, |mut c| {
                c.guides = guides;
                c
            })
            .expect("the composition");
        project.commit_document(document, InvalidationHint::None, cx);
    });
}

/// Dragging out of a ruler creates a guide where the pointer let go, and the
/// whole gesture is one undo step.
#[gpui::test]
fn a_guide_dragged_out_of_the_ruler_is_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.show_rulers = true;
            // The top strip: composition y 8 is inside the 16px band.
            let press = press_at(panel, (600.0, 8.0));
            assert!(panel.guide_mouse_down(&press, cx), "the ruler took it");
            let release = window_point(panel, (600.0, 300.0));
            panel.guide_dragged(release, DragModifiers::default(), cx);
            panel.guide_drag_ended(release, cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::horizontal(300.0)],
        "the top ruler drags out a horizontal guide at the pointer"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "one undo took the whole gesture"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::horizontal(300.0)],
        "and one redo puts the created guide back"
    );
}

/// A guide moves across itself and nowhere else. The delta on the other
/// axis is discarded, and so is the guide line that would otherwise name an
/// alignment this gesture cannot make.
#[gpui::test]
fn a_guide_drag_writes_only_the_axis_it_runs_across(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(&project, comp_id, vec![Guide::vertical(500.0)], cx);

    window
        .update(cx, |panel, _window, cx| {
            let press = press_at(panel, (500.0, 400.0));
            assert!(panel.guide_mouse_down(&press, cx), "the guide took it");
            // y lands exactly on the composition's horizontal centre line,
            // which a vertical guide has no way of reaching.
            let to = window_point(panel, (620.0, 940.0));
            panel.guide_dragged(to, DragModifiers::default(), cx);
            assert!(
                panel.snap_guides.y.is_none(),
                "no guide on the axis the gesture cannot write"
            );
            panel.guide_drag_ended(to, cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(620.0)],
        "only the guide's own axis moved"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(500.0)],
        "one undo returns the guide to where the drag picked it up"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(620.0)],
        "and one redo replays the move"
    );
}

/// Dropping a guide back on the ruler deletes it, and a guide that never
/// left the ruler leaves no undo step behind.
#[gpui::test]
fn a_guide_dropped_back_on_the_ruler_is_deleted(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(&project, comp_id, vec![Guide::horizontal(300.0)], cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.show_rulers = true;
            // Created and released without leaving the strip.
            let press = press_at(panel, (600.0, 4.0));
            assert!(panel.guide_mouse_down(&press, cx));
            let release = window_point(panel, (600.0, 6.0));
            panel.guide_dragged(release, DragModifiers::default(), cx);
            panel.guide_drag_ended(release, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::horizontal(300.0)],
        "a guide put straight back leaves the document as it was"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "and adds no undo step: the next undo is the one before it"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));

    window
        .update(cx, |panel, _window, cx| {
            let press = press_at(panel, (600.0, 300.0));
            assert!(panel.guide_mouse_down(&press, cx));
            let release = window_point(panel, (600.0, 6.0));
            panel.guide_dragged(release, DragModifiers::default(), cx);
            panel.guide_drag_ended(release, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "an existing guide dropped on the ruler is deleted"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::horizontal(300.0)],
        "and the deletion is one undo step"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "and one redo deletes it again"
    );
}

/// A guide pressed and released where it stood costs nothing: the very next
/// undo is the step before the gesture, not a wasted press on an identical
/// document.
#[gpui::test]
fn a_guide_released_where_it_started_is_not_an_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(&project, comp_id, vec![Guide::vertical(500.0)], cx);

    window
        .update(cx, |panel, _window, cx| {
            let press = press_at(panel, (500.0, 400.0));
            assert!(panel.guide_mouse_down(&press, cx));
            let same = window_point(panel, (500.0, 400.0));
            panel.guide_dragged(same, DragModifiers::default(), cx);
            panel.guide_drag_ended(same, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(500.0)],
        "the guide stayed where it was"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "one undo reached the state before the guide was placed"
    );
}

/// Locking says "do not move these": the pointer is refused and promises
/// nothing, while the line stays drawn and stays a snap candidate.
#[gpui::test]
fn a_locked_guide_refuses_the_pointer_and_still_snaps(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(&project, comp_id, vec![Guide::vertical(500.0)], cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.show_rulers = true;
            panel.guides_locked = true;
            let press = press_at(panel, (500.0, 400.0));
            assert!(!panel.guide_mouse_down(&press, cx), "a locked guide holds");
            let ruler = press_at(panel, (600.0, 8.0));
            assert!(!panel.guide_mouse_down(&ruler, cx), "and so does the ruler");
            assert!(panel.guide_drag.is_none());
            assert_eq!(
                panel.pointer_hint_at(window_point(panel, (500.0, 400.0)), cx),
                Some(ViewerPointerHint::Empty),
                "a mark that cannot be grabbed promises no cursor"
            );

            // The line is still drawn and still pulls.
            let ctx = panel.overlay_context(cx);
            assert!(overlay::ViewerOverlay::is_active(
                &guides::GuideOverlay,
                &ctx
            ));
            assert!(
                SnapLines::collect(&ctx, Some(comp_id), &[], None)
                    .x
                    .contains(&500.0),
                "locking withdraws no candidate"
            );

            panel.guides_locked = false;
            assert_eq!(
                panel.pointer_hint_at(window_point(panel, (500.0, 400.0)), cx),
                Some(ViewerPointerHint::ResizeLeftRight),
                "unlocked, the cursor names the axis the drag writes"
            );
        })
        .unwrap();
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(500.0)]
    );
}

/// "Clear guides" is a deletion, and locking forbids deletions: it leaves
/// the guides alone and pushes no undo step.
#[gpui::test]
fn clearing_the_guides_is_refused_while_they_are_locked(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(
        &project,
        comp_id,
        vec![Guide::vertical(500.0), Guide::horizontal(300.0)],
        cx,
    );
    let placed = guides_of(&project, comp_id, cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.guides_locked = true;
            panel.clear_guides(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        guides_of(&project, comp_id, cx),
        placed,
        "a locked guide is not deleted"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "and no undo step was pushed: the next undo is the one that placed them"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.guides_locked = false;
            panel.clear_guides(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        guides_of(&project, comp_id, cx).is_empty(),
        "unlocked, clearing works"
    );
}

/// A guide is drawn across the composition frame only, so it is grabbable
/// there only: the letterbox around the picture holds no line to pick up.
#[gpui::test]
fn a_guide_is_not_grabbable_outside_the_composition_frame(cx: &mut TestAppContext) {
    let (window, project, comp_id, _layer) = shell_setup(cx);
    set_guides(&project, comp_id, vec![Guide::vertical(500.0)], cx);

    window
        .update(cx, |panel, _window, cx| {
            // On the line, inside the 1920x1080 frame.
            assert_eq!(
                panel.guide_axis_at((500.0, 400.0), cx),
                Some(GuideAxis::Vertical)
            );
            // On the same line, below the frame: nothing is drawn here.
            assert_eq!(panel.guide_axis_at((500.0, 1200.0), cx), None);
            assert_eq!(panel.guide_axis_at((500.0, -200.0), cx), None);

            let outside = press_at(panel, (500.0, 1200.0));
            assert!(
                !panel.guide_mouse_down(&outside, cx),
                "and the press is not taken there"
            );
            assert!(panel.guide_drag.is_none());
        })
        .unwrap();
    assert_eq!(
        guides_of(&project, comp_id, cx),
        vec![Guide::vertical(500.0)]
    );
}

/// The ruler is a `Select` gesture: a drawing tool's press over the strip
/// belongs to the drawing tool.
#[gpui::test]
fn another_tool_keeps_its_press_over_the_ruler(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _layer) = shell_setup(cx);
    cx.update(|cx| {
        cx.set_global(ToolState {
            active: ravel_ui::ToolKind::Rect,
            ..ToolState::default()
        })
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.show_rulers = true;
            let press = press_at(panel, (600.0, 8.0));
            assert!(!panel.guide_mouse_down(&press, cx));
            assert!(panel.guide_drag.is_none());
        })
        .unwrap();
}

/// The completion criterion, on the real gesture: a layer drag lands on the
/// composition centre, the guide reports which line it landed on, and the
/// whole gesture is still one undo step.
#[gpui::test]
fn a_snapped_layer_drag_stays_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let before: Vec<(f32, f32)> = layers
        .iter()
        .map(|layer| rect_center(&project, comp_id, *layer, cx))
        .collect();

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            // The two selected layers span x −50..150, so their centre sits
            // at 50; a 905 drag puts it 5 short of the composition centre.
            panel.move_dragged(point(px(905.0), px(0.0)), DragModifiers::default(), cx);
            assert_eq!(
                panel.snap_guides.x,
                Some(960.0),
                "the guide names the line the delta landed on"
            );
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    for (layer, origin) in layers.iter().zip(&before) {
        assert_eq!(
            rect_center(&project, comp_id, *layer, cx),
            (origin.0 + 910.0, origin.1),
            "the drag was pulled the last 5 units onto the composition centre"
        );
    }

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    for (layer, origin) in layers.iter().zip(&before) {
        assert_eq!(
            rect_center(&project, comp_id, *layer, cx),
            *origin,
            "one undo restores the snapped gesture"
        );
    }
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layer_count(),
            2,
            "the undo step above was the drag, not the layer creation"
        );
    });
}

/// The suppression key reaches the gesture: the drag lands where the
/// pointer put it, and reports no guide.
#[gpui::test]
fn the_primary_modifier_turns_snapping_off_for_a_layer_drag(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let before = rect_center(&project, comp_id, layers[0], cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            panel.move_dragged(
                point(px(905.0), px(0.0)),
                DragModifiers {
                    primary: true,
                    ..DragModifiers::default()
                },
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        rect_center(&project, comp_id, layers[0], cx),
        (before.0 + 905.0, before.1),
        "the primary modifier kept the pointer's own delta"
    );
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.snap_guides.is_empty(), "and drew no guide");
        })
        .unwrap();
}

/// Cmd / Ctrl is the suppression key, so the two modifiers that mean
/// something else to a gesture keep snapping alive. Shift means nothing to
/// a layer move, and Alt means nothing to it either.
#[gpui::test]
fn shift_and_alt_keep_snapping_on_for_a_layer_drag(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let before = rect_center(&project, comp_id, layers[0], cx);

    for modifiers in [
        DragModifiers {
            shift: true,
            ..DragModifiers::default()
        },
        DragModifiers {
            alt: true,
            ..DragModifiers::default()
        },
    ] {
        window
            .update(cx, |panel, _window, cx| {
                panel.layer_move_mouse_down((0.0, 0.0), cx);
                panel.move_dragged(point(px(905.0), px(0.0)), modifiers, cx);
                assert_eq!(
                    panel.snap_guides.x,
                    Some(960.0),
                    "{modifiers:?} constrains nothing here, so the pull stays"
                );
                panel.cancel_move(cx);
            })
            .unwrap();
        cx.run_until_parked();
        publish_geometry_results(&project, cx);
        assert_eq!(
            rect_center(&project, comp_id, layers[0], cx),
            before,
            "the cancel put the layer back for the next round"
        );
    }
}

/// The gestures that give Alt a meaning of their own keep snapping while it
/// is held: drawing from the centre still lands its corner on a candidate.
#[gpui::test]
fn alt_and_snapping_coexist_while_drawing_from_the_centre(cx: &mut TestAppContext) {
    let (window, _project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(Some(network), HashSet::new(), cx);
        cx.set_global(ToolState {
            active: ravel_ui::ToolKind::Rect,
            ..ToolState::default()
        });
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
            let event = MouseMoveEvent {
                position: window_point(panel, (955.0, 600.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
            };
            panel.shape_dragged(&event, cx);
            assert_eq!(panel.snap_guides.x, Some(960.0), "Alt does not suppress");
            let geo = panel
                .shape_drag
                .as_ref()
                .and_then(|drag| drag.created.as_ref())
                .expect("the drag created a shape")
                .geo;
            assert!(
                (geo.center.0 - 500.0).abs() < 1e-3,
                "and Alt still draws from the press point: {geo:?}"
            );
            assert!(
                (geo.half.0 - 460.0).abs() < 1e-3,
                "the half extent reaches the snapped 960, not the pointer's 955: {geo:?}"
            );
        })
        .unwrap();
}

/// The same for the shell: Alt scales about the anchor and the grabbed grip
/// is still pulled onto the candidate.
#[gpui::test]
fn alt_and_snapping_coexist_while_scaling_about_the_anchor(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
            let to = window_point(panel, (955.0, 210.0));
            panel.handle_dragged(
                to,
                DragModifiers {
                    alt: true,
                    ..DragModifiers::default()
                },
                cx,
            );
            assert_eq!(panel.snap_guides.x, Some(960.0), "Alt does not suppress");
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    // Alt pins the anchor at the layer's origin, so a grip landing on 960
    // is a factor of 960 / 120 rather than the 22 the opposite corner gives.
    let scaled = shell_scale(&project, comp_id, layer, cx);
    assert!(
        (scaled.0 - 8.0).abs() < 1e-3,
        "the anchor stayed the fixed point: {scaled:?}"
    );
}

/// The suppression key is the platform's primary modifier — Cmd on macOS,
/// Ctrl elsewhere — and Shift and Alt reach the gesture untouched.
#[test]
fn drag_modifiers_take_snapping_off_the_platform_primary_key() {
    let held = |modifiers: Modifiers| drag_modifiers(&modifiers);

    let platform = held(Modifiers {
        platform: true,
        ..Modifiers::default()
    });
    assert!(platform.primary, "Cmd suppresses the pull");
    assert!(!platform.shift && !platform.alt);

    assert!(
        held(Modifiers {
            control: true,
            ..Modifiers::default()
        })
        .primary,
        "and so does Ctrl, which is the same key off macOS"
    );

    // The two that already mean something to a gesture are not it.
    let alt = held(Modifiers {
        alt: true,
        ..Modifiers::default()
    });
    assert!(alt.alt && !alt.primary, "Alt draws from the centre");
    let shift = held(Modifiers {
        shift: true,
        ..Modifiers::default()
    });
    assert!(shift.shift && !shift.primary, "Shift constrains");
}

/// Shift squares a drawn shape off from the larger of the two deltas, which
/// would overwrite a snapped axis — so a constrained drawing drag snaps
/// nothing rather than drawing a guide it then misses.
#[gpui::test]
fn shift_turns_snapping_off_while_drawing(cx: &mut TestAppContext) {
    let (window, _project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(Some(network), HashSet::new(), cx);
        cx.set_global(ToolState {
            active: ravel_ui::ToolKind::Rect,
            ..ToolState::default()
        });
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
            let event = MouseMoveEvent {
                // Five units short of the composition centre: inside the
                // reach, and ignored because Shift is down.
                position: window_point(panel, (955.0, 600.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            };
            panel.shape_dragged(&event, cx);
            assert!(
                panel.snap_guides.is_empty(),
                "the constraint decides the corner, so nothing was aligned"
            );
            let geo = panel
                .shape_drag
                .as_ref()
                .and_then(|drag| drag.created.as_ref())
                .expect("the drag created a shape")
                .geo;
            // Squared off from the larger delta (455 across, 100 down).
            assert!(
                (geo.half.0 - geo.half.1).abs() < 1e-3,
                "Shift still squares the shape off: {geo:?}"
            );
        })
        .unwrap();
}

/// Shift applies one ratio to both axes of a shell scale, which would move
/// a snapped grip off the line it landed on. The move grip constrains
/// nothing, so it keeps snapping.
#[gpui::test]
fn shift_turns_snapping_off_for_a_scale_grip_only(cx: &mut TestAppContext) {
    let (window, project, _comp_id, _layer) = shell_setup(cx);
    let shift = DragModifiers {
        shift: true,
        ..DragModifiers::default()
    };

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
            let to = window_point(panel, (955.0, 210.0));
            panel.handle_dragged(to, shift, cx);
            assert!(
                panel.snap_guides.is_empty(),
                "a uniform scale overwrites whichever axis was pulled"
            );
            panel.cancel_handle_drag(cx);
        })
        .unwrap();
    cx.run_until_parked();
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            // The move grip, at the bbox centre: Shift does nothing there.
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 200.0)), cx));
            let to = window_point(panel, (955.0, 200.0));
            panel.handle_dragged(to, shift, cx);
            assert_eq!(
                panel.snap_guides.x,
                Some(960.0),
                "the move grip constrains nothing, so the pull stays"
            );
            panel.cancel_handle_drag(cx);
        })
        .unwrap();
}

/// The guide is a report of a correction in flight, so it reaches the
/// overlays only while the gesture is live.
#[gpui::test]
fn the_snap_guide_does_not_outlive_the_gesture(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _layers) = multi_layer_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            panel.move_dragged(point(px(905.0), px(0.0)), DragModifiers::default(), cx);
            assert_eq!(panel.overlay_context(cx).snap_guides.x, Some(960.0));
            panel.move_ended(cx);
            assert!(
                panel.overlay_context(cx).snap_guides.is_empty(),
                "the gesture ended, so nothing is holding the alignment"
            );
        })
        .unwrap();
}

/// With the playhead stopped and the document untouched, changing the
/// selection has to post a new viewer evaluation: the overlays declare
/// their targets while the request is assembled, so without this the new
/// selection's geometry or field is never evaluated and the overlay stays
/// blank until the next frame step.
///
/// The signal is the overlay snapshot. These tests run without an
/// evaluation worker, and the no-worker branch of `request_viewer_eval` is
/// the only thing on this path that replaces the snapshot — so a cleared
/// snapshot means a request went out, and a surviving one means none did.
#[gpui::test]
fn changing_the_selection_while_stopped_posts_a_viewer_evaluation(cx: &mut TestAppContext) {
    let (_window, project, comp_id, layers) = multi_layer_setup(cx);
    let network = NetworkPath::layer(comp_id, layers[0]);
    let node = project.read_with(cx, |project, cx| {
        ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the layer network")
            .nodes()
            .next()
            .expect("a node to select")
            .id
    });
    let snapshot_present = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.try_global::<overlay::EvalResults>()
                .is_some_and(|results| !results.values.is_empty())
        })
    };
    let select = |nodes: HashSet<NodeId>, cx: &mut TestAppContext| {
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), nodes, cx);
        });
        cx.run_until_parked();
    };

    publish_geometry_results(&project, cx);
    assert!(snapshot_present(cx), "the fixture publishes a snapshot");

    // A real change: the request goes out.
    select(HashSet::from([node]), cx);
    assert!(
        !snapshot_present(cx),
        "changing the selection posted no evaluation, so the overlay would \
         stay blank until the next frame step"
    );

    // Re-publishing the *same* selection — what a click on an already
    // selected node does — must not post another request.
    publish_geometry_results(&project, cx);
    select(HashSet::from([node]), cx);
    assert!(
        snapshot_present(cx),
        "an unchanged selection re-posted the evaluation"
    );

    // Clearing it is a change too: the overlay has to stop drawing the
    // node that is no longer selected.
    select(HashSet::new(), cx);
    assert!(!snapshot_present(cx));
}

/// The layer selection drives the layer-level bboxes, so it posts the
/// request on the same rule.
#[gpui::test]
fn changing_the_layer_selection_while_stopped_posts_a_viewer_evaluation(cx: &mut TestAppContext) {
    let (_window, project, _comp_id, layers) = multi_layer_setup(cx);
    publish_geometry_results(&project, cx);

    cx.update(|cx| crate::panels::set_layer_selection(vec![layers[1]], cx));
    cx.run_until_parked();

    let present = cx.update(|cx| {
        cx.try_global::<overlay::EvalResults>()
            .is_some_and(|results| !results.values.is_empty())
    });
    assert!(
        !present,
        "changing the layer selection posted no evaluation"
    );
}

/// A transformed layer cannot be moved by this gesture (the drag writes
/// comp-space deltas into layer-local parameters), so pressing inside *its*
/// bbox must not drag the rest of the selection either.
#[gpui::test]
fn a_press_on_a_transformed_layer_starts_no_drag(cx: &mut TestAppContext) {
    use ravel_core::animation::channel::AnimationChannel;

    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    // The second layer's rect is centered at (100, 0); rotating its shell
    // keeps the bbox but takes it out of the movable set.
    project.update(cx, |project, cx| {
        let doc =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layers[1], |layer| {
                layer.transform.rotation = AnimationChannel::constant(45.0)
            })
            .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();
    // The commit's re-request cleared the snapshot (no worker in tests).
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            // Inside the rotated layer's bbox only.
            panel.layer_move_mouse_down((140.0, 0.0), cx);
            assert!(
                panel.move_drag.is_none(),
                "pressing a layer this gesture cannot move starts nothing"
            );
            // Inside the untransformed layer: the gesture starts, and only
            // the movable layer takes part.
            panel.layer_move_mouse_down((-30.0, 0.0), cx);
            assert_eq!(
                panel.move_drag.as_ref().map(|drag| drag.targets.len()),
                Some(1),
                "the transformed layer keeps its bbox but does not move"
            );
        })
        .unwrap();
}

/// A press outside every selected layer starts nothing — the click belongs
/// to whoever owns deselection, not to a move.
#[gpui::test]
fn a_press_outside_the_selected_layers_starts_no_drag(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _layers) = multi_layer_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((900.0, 700.0), cx);
            assert!(panel.move_drag.is_none());
        })
        .unwrap();
}

/// Each target writes at its OWN layer-local frame (REQ-LAYER-006): two
/// layers with different `start_frame` and keyframed centers must key the
/// frames their own timing maps the playhead to, not one shared frame.
#[gpui::test]
fn a_multi_layer_drag_keys_each_layer_at_its_own_local_frame(cx: &mut TestAppContext) {
    use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
    use ravel_core::animation::curve::KeyframeCurve;
    use ravel_core::animation::interpolation::Interpolation;
    use ravel_core::id::LayerId;

    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);
    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(ProjectStateHandle(project.downgrade()));
        // The playhead sits at comp frame 10.
        cx.set_global(crate::panels::PlaybackPosition {
            frame: 10,
            fps: FrameRate::new(30, 1),
        });
    });

    // center_x is animated with a flat curve, so both layers read 100 at
    // every local frame and the drag has one obvious expected value.
    let animated_rect = || {
        let mut curve = KeyframeCurve::new();
        curve.insert(0, 100.0, Interpolation::Linear);
        curve.insert(60, 100.0, Interpolation::Linear);
        let node = Node::new(ravel_core::id::NodeId::next(), "shape.rect")
            .with_param(
                "center",
                ParameterValue::Channel2([
                    AnimationChannel::keyframes(curve),
                    AnimationChannel::constant(100.0),
                ]),
            )
            .with_param("width", ParameterValue::Float(100.0))
            .with_param("height", ParameterValue::Float(100.0))
            .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY);
        Graph::new().add_node(node).unwrap()
    };
    let (comp_id, early, late) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let (early, late) = (LayerId::next(), LayerId::next());
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            // local frame 10 under the playhead
            Layer::new(early, "early", animated_rect()).with_time(0, 0, 300),
        )
        .unwrap();
        let doc = ravel_ui::document::add_layer(
            &doc,
            comp_id,
            // start_frame 10 => local frame 0 under the playhead
            Layer::new(late, "late", animated_rect()).with_time(10, 0, 300),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, early, late)
    });
    cx.update(|cx| crate::panels::set_layer_selection(vec![early, late], cx));

    let window = cx.add_window(|window, cx| {
        ViewerPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    publish_geometry_results(&project, cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.composition_resolution = Some((1920, 1080));
            panel.viewport_origin.set((0.0, 0.0));
            panel.viewport_size.set((1920.0, 1080.0));
            // (100, 100) is the shared rect center.
            panel.layer_move_mouse_down((100.0, 100.0), cx);
            panel.move_dragged(point(px(150.0), px(100.0)), DragModifiers::default(), cx);
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let curve_of = |layer: ravel_core::id::LayerId, cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            let node = project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layer)
                .unwrap()
                .network
                .nodes()
                .next()
                .unwrap()
                .clone();
            let param = node
                .parameters
                .iter()
                .find(|param| param.key == "center")
                .unwrap()
                .clone();
            match param.value {
                // Only the X component was keyframed; the drag must key
                // that component and leave Y a constant.
                ParameterValue::Channel2(chs) => match chs[0].source.clone() {
                    ChannelSource::Keyframes(curve) => {
                        assert!(
                            matches!(chs[1].source, ChannelSource::Constant(_)),
                            "the constant component stays constant"
                        );
                        curve
                    }
                    other => panic!("center lost its keyframes: {other:?}"),
                },
                other => panic!("center lost its channels: {other:?}"),
            }
        })
    };

    let keys = |curve: &ravel_core::animation::curve::KeyframeCurve| {
        curve
            .keyframes()
            .iter()
            .map(|key| (key.frame, key.value))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        keys(&curve_of(early, cx)),
        vec![(0, 100.0), (10, 150.0), (60, 100.0)],
        "the layer starting at 0 is keyed at local frame 10, and only there"
    );
    assert_eq!(
        keys(&curve_of(late, cx)),
        vec![(0, 150.0), (60, 100.0)],
        "the layer starting at 10 is keyed at its own local frame 0"
    );
}

// -----------------------------------------------------------------------
// Shell manipulator gestures (REQ-UI-011 unit 7)
// -----------------------------------------------------------------------

/// One selected layer with a 40x20 rect centered at (100, 200), on a 1:1
/// viewport: the shell bbox is (80, 190, 40, 20) and its south-east grip
/// sits at window pixel (120, 210).
fn shell_setup(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    ravel_core::id::CompId,
    ravel_core::id::LayerId,
) {
    use ravel_core::id::LayerId;

    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(ProjectStateHandle(project.downgrade()));
        cx.set_global(crate::panels::PlaybackPosition::default());
        // The manipulator only answers the pointer under Select.
        cx.set_global(ToolState::default());
    });

    let (comp_id, layer) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let layer = LayerId::next();
        let network = Graph::new()
            .add_node(
                shape_node(
                    "shape.rect",
                    &[
                        v2("center", 100.0, 200.0),
                        f("width", 40.0),
                        f("height", 20.0),
                    ],
                )
                .with_output("geometry", ravel_core::id::DataTypeId::GEOMETRY),
            )
            .unwrap();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(layer, "L", network).with_time(0, 0, 300),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, layer)
    });
    cx.update(|cx| crate::panels::set_layer_selection(vec![layer], cx));

    let window = cx.add_window(|window, cx| {
        ViewerPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            panel.composition_resolution = Some((1920, 1080));
            panel.viewport_origin.set((0.0, 0.0));
            panel.viewport_size.set((1920.0, 1080.0));
        })
        .unwrap();
    publish_geometry_results(&project, cx);
    (window, project, comp_id, layer)
}

/// [`shell_setup`] with a `text.layout` in the layer instead of a rect, so
/// a drag test has a node whose position parameter is **not** spelled
/// `center`. Built through the registry, which is what puts the declared
/// `ParamRole::Position` in the test's path.
fn text_layout_setup(
    cx: &mut TestAppContext,
    legacy: bool,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    NetworkPath,
    NodeId,
) {
    let mut node = registry()
        .create_node("text.layout", NodeId::next())
        .expect("text.layout is registered");
    let text = node
        .parameters
        .iter_mut()
        .find(|param| param.key == "text")
        .expect("the template declares a text parameter");
    text.value = ParameterValue::String("Ravel".into());
    if legacy {
        // What a document authored before the template declared
        // `position` holds. Nothing backfills it at load, so this is
        // the node the drag has to cope with.
        node.parameters.retain(|param| param.key != "position");
    }
    let node_id = node.id;
    let (window, project, network) =
        network_setup(cx, Graph::new().add_node(node).unwrap(), cx_nodes(&[]));
    (window, project, network, node_id)
}

/// The canvas node selection a [`network_setup`] starts with.
fn cx_nodes(nodes: &[NodeId]) -> HashSet<NodeId> {
    nodes.iter().copied().collect()
}

/// A one-layer document holding `network`, open in a Viewer panel with
/// `selected` picked on the canvas and the overlay results published.
///
/// The generic half of [`text_layout_setup`]: everything a drag test needs
/// that is not the graph it drags.
fn network_setup(
    cx: &mut TestAppContext,
    network: Graph,
    selected: HashSet<NodeId>,
) -> (WindowHandle<ViewerPanel>, Entity<ProjectState>, NetworkPath) {
    use ravel_core::id::LayerId;

    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(ProjectStateHandle(project.downgrade()));
        cx.set_global(crate::panels::PlaybackPosition::default());
        cx.set_global(ToolState::default());
    });

    let (comp_id, layer) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let layer = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(layer, "T", network).with_time(0, 0, 300),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, layer)
    });
    let path = NetworkPath::layer(comp_id, layer);
    cx.update(|cx| {
        crate::panels::set_layer_selection(vec![layer], cx);
        crate::panels::set_canvas_selection(Some(path.clone()), selected, cx);
    });

    let window = cx.add_window(|window, cx| {
        ViewerPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            panel.composition_resolution = Some((1920, 1080));
            panel.viewport_origin.set((0.0, 0.0));
            panel.viewport_size.set((1920.0, 1080.0));
        })
        .unwrap();
    publish_geometry_results(&project, cx);
    (window, project, path)
}

/// The `key` vector parameter of `node` as the live document holds it, at
/// frame 0.
fn node_vec2(
    project: &Entity<ProjectState>,
    network: &NetworkPath,
    node: NodeId,
    key: &str,
    cx: &mut TestAppContext,
) -> Option<(f32, f32)> {
    project.read_with(cx, |project, cx| {
        let graph = ravel_ui::document::resolve_network(project.document(cx), network).unwrap();
        sample_vec2_param(graph.node(node).unwrap(), key, 0, &eval_ctx())
    })
}

/// The move path reads the node's position parameter from the
/// `ParamRole::Position` it declares, so a bbox drag moves **any** node
/// that declares one — `text.layout`'s `position` included (REQ-UI-011's
/// movement semantics). The old path spelled `"center"` into the drag and
/// silently refused to move a node that spelled it anything else.
#[gpui::test]
fn a_bbox_drag_writes_the_position_parameter_the_node_declares(cx: &mut TestAppContext) {
    let (window, project, network, node) = text_layout_setup(cx, false);
    assert_eq!(
        node_vec2(&project, &network, node, "position", cx),
        Some((0.0, 0.0)),
        "the fixture starts at the origin"
    );

    // Read off the measured ink rather than hard-coded: the bbox is
    // whatever the bundled face shapes. A quarter in, not the middle —
    // the layer shell's move grip sits on the centre and answers the
    // pointer before any tool does.
    let inside = window
        .update(cx, |panel, _window, cx| {
            let ctx = panel.overlay_context(cx);
            let rect = node_comp_rect(&ctx, &network, node).expect("the text has a bbox");
            (rect.x + rect.w * 0.25, rect.y + rect.h * 0.25)
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.left_mouse_down(&press_comp(panel, inside, Modifiers::default()), cx);
            assert!(panel.move_drag.is_some(), "the press grabbed the text");
            // The primary modifier suppresses snapping, so the assertion
            // below is about the parameter write and not about a guide.
            let to = window_point(panel, (inside.0 + 120.0, inside.1 - 40.0));
            panel.move_dragged(
                to,
                DragModifiers {
                    primary: true,
                    ..DragModifiers::default()
                },
                cx,
            );
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    // The press point is a quarter across a measured bbox, so the window
    // round-trip costs the delta its last bit; what is asserted is that
    // the offset arrived, not that it survived float arithmetic exactly.
    let moved = node_vec2(&project, &network, node, "position", cx).expect("position is set");
    assert!(
        (moved.0 - 120.0).abs() < 1e-3 && (moved.1 + 40.0).abs() < 1e-3,
        "the drag delta landed in the declared position parameter: {moved:?}"
    );
    assert_eq!(
        node_vec2(&project, &network, node, "center", cx),
        None,
        "and no `center` parameter was invented to hold it"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        node_vec2(&project, &network, node, "position", cx),
        Some((0.0, 0.0)),
        "one undo covers the whole drag"
    );
}

/// A `test.frame` feeding a `geometry.from_image`: the network that has
/// no place of its own, which is what the transform section gives it.
fn image_network() -> (Graph, NodeId) {
    use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, OutputPortIndex};

    let frame = shape_node("test.frame", &[]).with_output("frame", DataTypeId::FRAME_BUFFER);
    let frame_id = frame.id;
    let image = registry()
        .create_node("geometry.from_image", NodeId::next())
        .expect("geometry.from_image is registered");
    let image_id = image.id;
    let graph = Graph::new()
        .add_node(frame)
        .unwrap()
        .add_node(image)
        .unwrap()
        .add_edge(
            EdgeId::next(),
            frame_id,
            OutputPortIndex(0),
            image_id,
            InputPortIndex(0),
        )
        .unwrap();
    (graph, image_id)
}

/// The drag of `node`'s bbox by `delta`, pressed a quarter in from its
/// top-left corner — the middle belongs to the layer shell's move grip.
fn drag_node_bbox(
    window: &WindowHandle<ViewerPanel>,
    network: &NetworkPath,
    node: NodeId,
    delta: (f32, f32),
    cx: &mut TestAppContext,
) {
    let inside = window
        .update(cx, |panel, _window, cx| {
            let ctx = panel.overlay_context(cx);
            let rect = node_comp_rect(&ctx, network, node).expect("the node has a bbox");
            (rect.x + rect.w * 0.25, rect.y + rect.h * 0.25)
        })
        .unwrap();
    window
        .update(cx, |panel, _window, cx| {
            panel.left_mouse_down(&press_comp(panel, inside, Modifiers::default()), cx);
            assert!(panel.move_drag.is_some(), "the press grabbed nothing");
            let to = window_point(panel, (inside.0 + delta.0, inside.1 + delta.1));
            // The primary modifier suppresses snapping, so what is
            // asserted is the parameter write and not a guide.
            panel.move_dragged(
                to,
                DragModifiers {
                    primary: true,
                    ..DragModifiers::default()
                },
                cx,
            );
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();
}

/// A node whose **transform section** carries the position role is
/// dragged by the section's `translate` (REQ-UI-011's movement
/// semantics). `geometry.from_image` stamps its picture on the origin and
/// has no parameter saying otherwise, so before the section a drag had
/// nothing to write and the image could not be placed without inserting a
/// `geometry.transform` by hand.
#[gpui::test]
fn a_bbox_drag_writes_the_sections_translate(cx: &mut TestAppContext) {
    let (graph, image) = image_network();
    let (window, project, network) = network_setup(cx, graph, cx_nodes(&[]));
    assert_eq!(
        node_vec2(&project, &network, image, "translate", cx),
        Some((0.0, 0.0)),
        "the section starts at its default"
    );

    drag_node_bbox(&window, &network, image, (120.0, -40.0), cx);

    let moved = node_vec2(&project, &network, image, "translate", cx).expect("translate is set");
    assert!(
        (moved.0 - 120.0).abs() < 1e-3 && (moved.1 + 40.0).abs() < 1e-3,
        "the drag delta landed in the section's translate: {moved:?}"
    );
    assert_eq!(
        node_vec2(&project, &network, image, "center", cx),
        None,
        "and no `center` parameter was invented to hold it"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        node_vec2(&project, &network, image, "translate", cx),
        Some((0.0, 0.0)),
        "one undo covers the whole drag"
    );
}

/// The same gesture on a `shape.rect` still writes **`center`**. The
/// section it now declares is an extra move on top of an intrinsic place,
/// not a replacement for it, and the template says so by leaving the
/// section's `translate` without the role.
#[gpui::test]
fn a_bbox_drag_on_a_shape_still_writes_its_center(cx: &mut TestAppContext) {
    let mut rect = registry()
        .create_node("shape.rect", NodeId::next())
        .expect("shape.rect is registered");
    for (key, value) in [
        (
            "sizing",
            ParameterValue::String(ravel_core::registry::SIZING_FIXED.into()),
        ),
        ("width", ParameterValue::Float(200.0)),
        ("height", ParameterValue::Float(100.0)),
    ] {
        let slot = rect
            .parameters
            .iter_mut()
            .find(|param| param.key == key)
            .expect("shape.rect declares it");
        slot.value = value;
    }
    let rect_id = rect.id;
    let (window, project, network) =
        network_setup(cx, Graph::new().add_node(rect).unwrap(), cx_nodes(&[]));

    drag_node_bbox(&window, &network, rect_id, (60.0, 25.0), cx);

    let moved = node_vec2(&project, &network, rect_id, "center", cx).expect("center is set");
    assert!(
        (moved.0 - 60.0).abs() < 1e-3 && (moved.1 - 25.0).abs() < 1e-3,
        "the drag delta landed in `center`: {moved:?}"
    );
    assert_eq!(
        node_vec2(&project, &network, rect_id, "translate", cx),
        Some((0.0, 0.0)),
        "the section's translate is not what a shape drag writes"
    );
}

/// A `text.layout` **saved before the parameter existed** is draggable
/// too: the key comes from the template rather than from the node's own
/// list, and the write inserts the parameter the node is missing.
///
/// Two failures this pins at once. Resolving the key off `node.parameters`
/// answers `None` here, so the text would not move at all — no preview,
/// no undo step. And measuring the origin from the **bbox centre**, which
/// is where the old fallback landed for a node with no value, would put
/// the text at `bbox centre + delta` on the first drag: a jump of however
/// far the ink sits from the origin. The delta has to be measured from
/// the template default, because that is the value the evaluator has
/// been placing the geometry with.
#[gpui::test]
fn a_bbox_drag_grows_the_position_a_legacy_node_never_saved(cx: &mut TestAppContext) {
    let (window, project, network, node) = text_layout_setup(cx, true);
    assert_eq!(
        node_vec2(&project, &network, node, "position", cx),
        None,
        "the fixture is a node saved before the parameter existed"
    );

    let inside = window
        .update(cx, |panel, _window, cx| {
            let ctx = panel.overlay_context(cx);
            let rect = node_comp_rect(&ctx, &network, node).expect("the text has a bbox");
            (rect.x + rect.w * 0.25, rect.y + rect.h * 0.25)
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.left_mouse_down(&press_comp(panel, inside, Modifiers::default()), cx);
            assert!(
                panel.move_drag.is_some(),
                "the press has to grab a node whose position was never saved"
            );
            let to = window_point(panel, (inside.0 + 120.0, inside.1 - 40.0));
            panel.move_dragged(
                to,
                DragModifiers {
                    primary: true,
                    ..DragModifiers::default()
                },
                cx,
            );
            panel.move_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let moved =
        node_vec2(&project, &network, node, "position", cx).expect("the parameter was grown");
    assert!(
        (moved.0 - 120.0).abs() < 1e-3 && (moved.1 + 40.0).abs() < 1e-3,
        "the delta was measured from something other than the template default: {moved:?}"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        node_vec2(&project, &network, node, "position", cx),
        None,
        "one undo takes the grown parameter away with the rest of the drag"
    );
}

/// The window position of a composition point, read from the panel's
/// *current* viewport. The fixture's 1:1 viewport only survives until the
/// canvas lays out for real, so a test that hardcodes window pixels
/// silently starts pressing somewhere else.
fn window_point(panel: &ViewerPanel, comp: (f32, f32)) -> Point<Pixels> {
    let resolution = panel.composition_resolution.expect("no composition");
    let rect = panel.viewport.rect(panel.viewport_size.get(), resolution);
    let origin = panel.viewport_origin.get();
    let (x, y) = comp_to_screen(comp, rect, resolution.0);
    point(px(x + origin.0), px(y + origin.1))
}

/// A left press on the composition point `comp`.
fn press_at(panel: &ViewerPanel, comp: (f32, f32)) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: window_point(panel, comp),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }
}

/// The composition point of the south-east scale grip for the fixture's
/// (80, 190, 40, 20) bbox.
const SE_GRIP: (f32, f32) = (120.0, 210.0);

fn shell_scale(
    project: &Entity<ProjectState>,
    comp_id: ravel_core::id::CompId,
    layer: ravel_core::id::LayerId,
    cx: &mut TestAppContext,
) -> (f32, f32) {
    project.read_with(cx, |project, cx| {
        let transform = &project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer)
            .unwrap()
            .transform;
        (
            transform.scale[0].evaluate(0.0, &eval_ctx()),
            transform.scale[1].evaluate(0.0, &eval_ctx()),
        )
    })
}

/// A whole shell drag is one undo step, however many previews it published
/// on the way. Three moves and a single `undo` must land back at 100%.
#[gpui::test]
fn a_shell_handle_drag_is_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    assert_eq!(shell_scale(&project, comp_id, layer, cx), (1.0, 1.0));

    window
        .update(cx, |panel, _window, cx| {
            assert!(
                panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx),
                "the south-east grip took the press"
            );
            for x in [130.0, 150.0, 160.0] {
                let to = window_point(panel, (x, 215.0));
                panel.handle_dragged(to, DragModifiers::default(), cx);
            }
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let scaled = shell_scale(&project, comp_id, layer, cx);
    assert!(
        (scaled.0 - 2.0).abs() < 1e-3 && (scaled.1 - 1.25).abs() < 1e-3,
        "the last preview is what the gesture committed: {scaled:?}"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        shell_scale(&project, comp_id, layer, cx),
        (1.0, 1.0),
        "one undo covers the whole gesture, not just the last preview"
    );
    // That single undo did not eat the layer: the next step back is its
    // creation, so the gesture really was one step.
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layer_count(),
            1
        );
    });
}

/// End to end for the radial tools: the press fixes the centre and the
/// pointer's distance from it becomes the outer radius on the created
/// node — and no snap correction gets between the two.
#[gpui::test]
fn a_radial_drag_writes_the_drag_distance_as_the_outer_radius(cx: &mut TestAppContext) {
    for (tool, kind, radius_key) in [
        (
            ravel_ui::ToolKind::Polygon,
            ShapeDrawKind::Polygon,
            "radius",
        ),
        (
            ravel_ui::ToolKind::Star,
            ShapeDrawKind::Star,
            "outer_radius",
        ),
    ] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
            cx.set_global(ToolState {
                active: tool,
                ..ToolState::default()
            });
        });

        let node = window
            .update(cx, |panel, _window, cx| {
                panel.shape_mouse_down(&press_at(panel, (655.0, 500.0)), cx);
                let event = MouseMoveEvent {
                    // A 300 / 400 delta, so the distance (500) is neither
                    // delta nor their sum. The x also lands five units
                    // short of the composition centre at 960 — a candidate
                    // a box drag would be pulled onto, which would make
                    // the radius 503.2 instead.
                    position: window_point(panel, (955.0, 900.0)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                };
                panel.shape_dragged(&event, cx);
                assert_eq!(
                    panel.snap_guides.x, None,
                    "{tool:?}: a radial drag has no edge to snap"
                );
                let created = panel
                    .shape_drag
                    .as_ref()
                    .and_then(|drag| drag.created.as_ref())
                    .expect("the drag created a shape");
                let geo = created.geo;
                assert!(
                    (geo.center.0 - 655.0).abs() < 1e-3 && (geo.center.1 - 500.0).abs() < 1e-3,
                    "{tool:?}: the press point stayed the centre: {geo:?}"
                );
                assert!(
                    (geo.half.0 - 500.0).abs() < 1e-3,
                    "{tool:?}: the radius is the drag distance, not the delta: {geo:?}"
                );
                let node = created.node;
                panel.shape_ended(cx);
                assert!(panel.shape_drag.is_none(), "{tool:?}: the release ended it");
                node
            })
            .unwrap();

        // On the committed document, not just the drag state.
        project.read_with(cx, |project, cx| {
            let graph = ravel_ui::document::resolve_network(project.document(cx), &network)
                .expect("the layer network survived the commit");
            let node = graph.node(node).expect("the drawn node was committed");
            assert_eq!(node.type_key, kind.type_key());
            assert_eq!(
                sample_float_param(node, radius_key, 0, &eval_ctx()),
                Some(500.0),
                "{tool:?}: the committed radius is the drag distance"
            );
        });
    }
}

/// A press that never moves creates nothing: no node, no layer, and the
/// selection is the one the press found — the same rule the box tools keep.
#[gpui::test]
fn a_radial_press_without_a_move_leaves_the_document_alone(cx: &mut TestAppContext) {
    for tool in [ravel_ui::ToolKind::Polygon, ravel_ui::ToolKind::Star] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
            cx.set_global(ToolState {
                active: tool,
                ..ToolState::default()
            });
        });
        let before = project.read_with(cx, |project, cx| project.document(cx).clone());

        window
            .update(cx, |panel, _window, cx| {
                panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
                assert!(panel.shape_drag.is_some(), "{tool:?}: the press is pending");
                panel.shape_ended(cx);
            })
            .unwrap();

        // The whole document, not a node count: a click must not touch
        // *anything*, and counting two things leaves every other field of
        // the document unwatched.
        project.read_with(cx, |project, cx| {
            assert_eq!(
                project.document(cx),
                &before,
                "{tool:?}: a click changed the document"
            );
        });
        cx.update(|cx| {
            let selection = crate::panels::canvas_selection(cx);
            assert_eq!(
                selection.path.as_ref(),
                Some(&network),
                "{tool:?}: a click moved the open network"
            );
            assert!(
                selection.nodes.is_empty(),
                "{tool:?}: a click selected a node that was never created"
            );
        });
    }
}

/// A drag that returns to the press point releases at zero radius, which
/// commits nothing: the invisible shape and any layer created for it are
/// rolled back.
#[gpui::test]
fn a_zero_distance_radial_release_commits_nothing(cx: &mut TestAppContext) {
    for tool in [ravel_ui::ToolKind::Polygon, ravel_ui::ToolKind::Star] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
            cx.set_global(ToolState {
                active: tool,
                ..ToolState::default()
            });
        });
        let before = project.read_with(cx, |project, cx| project.document(cx).clone());

        window
            .update(cx, |panel, _window, cx| {
                panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
                // A real move, so the node is created …
                let moved = MouseMoveEvent {
                    position: window_point(panel, (600.0, 500.0)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                };
                panel.shape_dragged(&moved, cx);
                assert!(
                    panel
                        .shape_drag
                        .as_ref()
                        .is_some_and(|drag| drag.created.is_some()),
                    "{tool:?}: the first move creates the node"
                );
                // … then back onto the press point, so the radius is zero.
                let back = MouseMoveEvent {
                    position: window_point(panel, (500.0, 500.0)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                };
                panel.shape_dragged(&back, cx);
                panel.shape_ended(cx);
                assert!(panel.shape_drag.is_none(), "{tool:?}: the gesture is over");
            })
            .unwrap();

        project.read_with(cx, |project, cx| {
            assert_eq!(
                project.document(cx),
                &before,
                "{tool:?}: a zero-radius release left something behind"
            );
        });
    }
}

/// The real gesture is one undo step: press, drag, release, and a single
/// undo puts the document back exactly as it was.
///
/// Through `left_mouse_down` / `left_dragged` / `shape_ended` — the entry
/// points the pointer listeners call — and against a whole-document
/// snapshot. The `DocumentStore` test beside `create_layer_with_drawn_shape`
/// pins the same property on the creation helper, which is not the same
/// claim: the gesture applies intermediate documents on every move, and
/// only this path can show that none of them became history.
#[gpui::test]
fn a_radial_gesture_is_one_undo_step(cx: &mut TestAppContext) {
    for tool in [ravel_ui::ToolKind::Polygon, ravel_ui::ToolKind::Star] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
            cx.set_global(ToolState {
                active: tool,
                ..ToolState::default()
            });
        });
        let before = project.read_with(cx, |project, cx| project.document(cx).clone());

        let node = window
            .update(cx, |panel, _window, cx| {
                panel.left_mouse_down(&press_at(panel, (655.0, 500.0)), cx);
                // Several moves: each one applies a document of its own, so
                // a commit hiding in the live-preview path would show up as
                // extra history below.
                for to in [(700.0, 560.0), (850.0, 750.0), (955.0, 900.0)] {
                    panel.left_dragged(
                        &MouseMoveEvent {
                            position: window_point(panel, to),
                            pressed_button: Some(MouseButton::Left),
                            modifiers: Modifiers::default(),
                        },
                        cx,
                    );
                }
                let node = panel
                    .shape_drag
                    .as_ref()
                    .and_then(|drag| drag.created.as_ref())
                    .expect("the drag created a shape")
                    .node;
                panel.shape_ended(cx);
                node
            })
            .unwrap();

        // The gesture really did commit something …
        project.read_with(cx, |project, cx| {
            assert_ne!(
                project.document(cx),
                &before,
                "{tool:?}: nothing was created"
            );
            assert!(
                ravel_ui::document::resolve_network(project.document(cx), &network)
                    .is_some_and(|graph| graph.node(node).is_some()),
                "{tool:?}: the drawn node is not in the committed document"
            );
        });

        // … and *one* undo takes all of it away. Landing exactly on the
        // pre-gesture document is what rules out an extra step: had any
        // mid-drag document been committed, one undo would stop there
        // instead. (The fixture's own layer commit is the step below this
        // one, so "no undo remains" is not the assertion to make here.)
        project.update(cx, |project, cx| {
            assert!(project.undo(cx), "{tool:?}: the gesture left no undo step");
        });
        project.read_with(cx, |project, cx| {
            assert_eq!(
                project.document(cx),
                &before,
                "{tool:?}: one undo did not restore the pre-gesture document"
            );
        });
    }
}

/// A drag whose pointer goes non-finite commits nothing, under the box
/// tools as much as the radial ones.
///
/// The pointer travels through `screen_to_comp`, which divides by the
/// viewport width, so a collapsed panel is a real way to reach this. The
/// shape is created mid-gesture as usual — the guard is at the release,
/// where the whole creation is rolled back.
#[gpui::test]
fn a_non_finite_drag_commits_nothing_under_every_drawing_tool(cx: &mut TestAppContext) {
    for tool in [
        ravel_ui::ToolKind::Rect,
        ravel_ui::ToolKind::Ellipse,
        ravel_ui::ToolKind::Polygon,
        ravel_ui::ToolKind::Star,
    ] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
            cx.set_global(ToolState {
                active: tool,
                ..ToolState::default()
            });
        });
        let before = project.read_with(cx, |project, cx| project.document(cx).clone());

        window
            .update(cx, |panel, _window, cx| {
                panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
                // A finite move first, so the node really exists before the
                // pointer goes bad — otherwise the guard would never be
                // asked anything.
                panel.shape_dragged(
                    &MouseMoveEvent {
                        position: window_point(panel, (700.0, 700.0)),
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::default(),
                    },
                    cx,
                );
                assert!(
                    panel
                        .shape_drag
                        .as_ref()
                        .is_some_and(|drag| drag.created.is_some()),
                    "{tool:?}: the finite move should have created the node"
                );
                panel.shape_dragged(
                    &MouseMoveEvent {
                        position: point(px(f32::NAN), px(f32::NAN)),
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::default(),
                    },
                    cx,
                );
                panel.shape_ended(cx);
                assert!(panel.shape_drag.is_none(), "{tool:?}: the gesture is over");
            })
            .unwrap();

        project.read_with(cx, |project, cx| {
            assert_eq!(
                project.document(cx),
                &before,
                "{tool:?}: a non-finite drag left something behind"
            );
        });
    }
}

/// The drawing tools snap the corner they are dragging, so a shape drawn
/// near the composition centre lands on it exactly.
#[gpui::test]
fn a_drawn_shape_snaps_its_moving_corner(cx: &mut TestAppContext) {
    let (window, _project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(Some(network), HashSet::new(), cx);
        cx.set_global(ToolState {
            active: ravel_ui::ToolKind::Rect,
            ..ToolState::default()
        });
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.shape_mouse_down(&press_at(panel, (500.0, 500.0)), cx);
            let event = MouseMoveEvent {
                // Five units short of the composition's horizontal centre.
                position: window_point(panel, (955.0, 600.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            };
            panel.shape_dragged(&event, cx);
            assert_eq!(panel.snap_guides.x, Some(960.0));
            let geo = panel
                .shape_drag
                .as_ref()
                .and_then(|drag| drag.created.as_ref())
                .expect("the drag created a shape")
                .geo;
            // The corner is at 960, not at the pointer's 955: centre
            // (500 + 960) / 2 and half extent (960 − 500) / 2.
            assert!(
                (geo.center.0 - 730.0).abs() < 1e-3 && (geo.half.0 - 230.0).abs() < 1e-3,
                "the drawn corner was not pulled onto 960: {geo:?}"
            );
            assert!(
                (geo.center.1 - 550.0).abs() < 1e-3 && (geo.half.1 - 50.0).abs() < 1e-3,
                "the unsnapped axis kept the pointer's own extent: {geo:?}"
            );
        })
        .unwrap();
}

/// A shell scale grip snaps too: the grabbed grip is the point that lands
/// on the candidate, so the layer resizes to meet the line exactly.
#[gpui::test]
fn a_shell_scale_grip_snaps_the_grabbed_point(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
            // Five units short of the composition's horizontal centre.
            let to = window_point(panel, (955.0, 210.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            assert_eq!(panel.snap_guides.x, Some(960.0));
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    // The bbox's fixed corner is x = 80 and the grip started at 120, so a
    // grip landing on 960 is a factor of (960 − 80) / (120 − 80).
    let scaled = shell_scale(&project, comp_id, layer, cx);
    assert!(
        (scaled.0 - 22.0).abs() < 1e-3,
        "the grip was pulled onto the composition centre: {scaled:?}"
    );
}

/// The move grip carries the whole layer, so it is the layer's bounding box
/// — not the grabbed point — that lands on the candidate.
#[gpui::test]
fn the_shell_move_grip_snaps_the_layer_bbox(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            // The move grip sits at the bbox centre, (100, 200).
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 200.0)), cx));
            assert_eq!(
                panel
                    .handle_drag
                    .as_ref()
                    .and_then(|drag| drag.handle.id.shell()),
                Some(overlay::ShellHandle::Position)
            );
            // 855 puts the bbox centre at 955, five short of 960.
            let to = window_point(panel, (955.0, 200.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            assert_eq!(panel.snap_guides.x, Some(960.0));
            assert_eq!(panel.snap_guides.y, None, "the vertical axis is clear");
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let position = project.read_with(cx, |project, cx| {
        let transform = &project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer)
            .unwrap()
            .transform;
        (
            transform.position[0].evaluate(0.0, &eval_ctx()),
            transform.position[1].evaluate(0.0, &eval_ctx()),
        )
    });
    assert!(
        (position.0 - 860.0).abs() < 1e-3 && position.1.abs() < 1e-3,
        "the layer travelled the extra five units onto the centre: {position:?}"
    );
}

/// An edge grip drives one axis; `scale_edits` throws the other one away.
/// Snapping the discarded axis would draw a guide for an alignment the edit
/// cannot make, and mark the gesture changed for a document that did not
/// change — a no-op undo step.
#[gpui::test]
fn an_edge_grip_snaps_only_the_axis_it_writes(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            // The action-safe rectangle puts a candidate at x = 96, four
            // units from the grip below.
            panel.show_safe_areas = true;
            // The north edge grip, at the middle of the bbox's top edge.
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 190.0)), cx));
            assert_eq!(
                panel
                    .handle_drag
                    .as_ref()
                    .and_then(|drag| drag.handle.id.shell()),
                Some(overlay::ShellHandle::Scale(1)),
                "the press landed on the north edge grip"
            );
            // The pointer does not move at all.
            let held = window_point(panel, (100.0, 190.0));
            panel.handle_dragged(held, DragModifiers::default(), cx);
            assert!(
                panel.snap_guides.is_empty(),
                "this grip writes Y only, so an X candidate is not an alignment it can make"
            );
            assert!(
                !panel.handle_drag.as_ref().is_some_and(|drag| drag.changed),
                "nothing moved, so there is nothing to commit"
            );
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    // `changed` is what decides the commit, so the assertion above is the
    // undo step; this is the value it would have committed.
    assert_eq!(
        shell_scale(&project, comp_id, layer, cx),
        (1.0, 1.0),
        "the pull reached neither axis of the edit"
    );
}

/// The completion criterion, on the real gesture: the pull covers the same
/// screen distance at every zoom, which is a different composition distance
/// each time.
#[gpui::test]
fn the_snap_threshold_is_the_same_screen_distance_at_every_zoom(cx: &mut TestAppContext) {
    let (window, project, _comp_id, _layer) = shell_setup(cx);

    for (percent, comp_per_px) in [(50.0f32, 2.0f32), (200.0, 0.5)] {
        // The cancel below posts a fresh evaluation, so the bounds the
        // manipulator reads have to be republished for the next round.
        publish_geometry_results(&project, cx);
        window
            .update(cx, |panel, _window, cx| {
                panel.set_zoom_percent(percent);
                // The south-east grip: one point, so the distance measured
                // is the pointer's own rather than an edge of a bbox.
                assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
                // Six screen pixels short of the composition centre: inside
                // the eight-pixel reach at both zooms, and twelve or three
                // composition units depending on which one.
                let near = window_point(panel, (960.0 - 6.0 * comp_per_px, SE_GRIP.1));
                panel.handle_dragged(near, DragModifiers::default(), cx);
                assert_eq!(
                    panel.snap_guides.x,
                    Some(960.0),
                    "six screen pixels pull at {percent}%"
                );
                // Twelve screen pixels: out of reach at both zooms.
                let far = window_point(panel, (960.0 - 12.0 * comp_per_px, SE_GRIP.1));
                panel.handle_dragged(far, DragModifiers::default(), cx);
                assert_eq!(
                    panel.snap_guides.x, None,
                    "twelve screen pixels do not pull at {percent}%"
                );
                panel.cancel_handle_drag(cx);
            })
            .unwrap();
        cx.run_until_parked();
    }
}

/// A press starts a gesture that has corrected nothing yet, so the guide of
/// the previous one must not be on screen when the first frame renders.
#[gpui::test]
fn a_new_gesture_starts_with_no_guide(cx: &mut TestAppContext) {
    let (window, project, _comp_id, _layers) = multi_layer_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((0.0, 0.0), cx);
            panel.move_dragged(point(px(905.0), px(0.0)), DragModifiers::default(), cx);
            panel.move_ended(cx);
            assert_eq!(panel.snap_guides.x, Some(960.0), "the gesture did snap");
        })
        .unwrap();
    cx.run_until_parked();
    // The layers moved, so their bounds have to be republished before the
    // next press can land inside one of them.
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.layer_move_mouse_down((910.0, 0.0), cx);
            assert!(
                panel.move_drag.is_some(),
                "the press started a second gesture"
            );
            assert!(
                panel.overlay_context(cx).snap_guides.is_empty(),
                "a press before its first move has no correction to report"
            );
        })
        .unwrap();
}

/// Rotation has no edge to line up, so its grip snaps nothing — and says so
/// by reporting no guide.
#[gpui::test]
fn a_shell_rotation_drag_does_not_snap(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _layer) = shell_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            // Twelve units diagonally outside the corner grip: past the 8px
            // scale radius, inside the 18px rotation ring.
            let press = press_at(panel, (SE_GRIP.0 + 9.0, SE_GRIP.1 + 9.0));
            assert!(panel.overlay_handle_mouse_down(&press, cx));
            assert_eq!(
                panel
                    .handle_drag
                    .as_ref()
                    .and_then(|drag| drag.handle.id.shell()),
                Some(overlay::ShellHandle::Rotate(7)),
                "the press landed in the rotation ring"
            );
            // The press sits 9 units off the grip it grabbed, so this is
            // the sweep that puts the grip's own anchor exactly on the
            // composition centre — a zero distance any snapping candidate
            // would win.
            let to = window_point(panel, (969.0, 549.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            assert!(
                panel.snap_guides.is_empty(),
                "a sweep onto the composition centre is not an alignment"
            );
        })
        .unwrap();
}

/// Escape during a shell drag restores the document the gesture started
/// from and leaves no undo step behind.
#[gpui::test]
fn escape_reverts_a_shell_handle_drag(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let snapshot = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
            let to = window_point(panel, (160.0, 215.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            assert_ne!(shell_scale_of(panel, cx, comp_id, layer), (1.0, 1.0));
            panel.cancel_handle_drag(cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "Escape restores the document the press captured"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layer_count()
        }),
        0,
        "the cancelled gesture left no step of its own in the history"
    );
}

/// The overlay hit test runs before `select_mouse_down` and
/// `shape_mouse_down`, so a press on a shell grip under a drawing or
/// navigation tool has to fall through to that tool instead of starting a
/// transform.
#[gpui::test]
fn only_the_select_tool_grabs_a_shell_grip(cx: &mut TestAppContext) {
    // `_project` keeps the entity alive: `ProjectStateHandle` is weak, and
    // dropping it here would empty every overlay's document instead of
    // testing the tool gate.
    let (window, _project, ..) = shell_setup(cx);

    for tool in [
        ravel_ui::ToolKind::Rect,
        ravel_ui::ToolKind::Ellipse,
        ravel_ui::ToolKind::Polygon,
        ravel_ui::ToolKind::Star,
        ravel_ui::ToolKind::Pen,
        ravel_ui::ToolKind::Hand,
        ravel_ui::ToolKind::Zoom,
    ] {
        cx.update(|cx| {
            cx.set_global(ToolState {
                active: tool,
                ..Default::default()
            })
        });
        window
            .update(cx, |panel, _window, cx| {
                assert!(
                    !panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx),
                    "{tool:?} must keep the press it is waiting for"
                );
                assert!(panel.handle_drag.is_none(), "{tool:?} started a shell drag");
                // The cursor must not promise a transform either.
                assert_ne!(
                    panel.pointer_hint_at(window_point(panel, SE_GRIP), cx),
                    Some(ViewerPointerHint::ResizeUpLeftDownRight),
                    "{tool:?} still advertises the scale grip"
                );
            })
            .unwrap();
    }

    cx.update(|cx| cx.set_global(ToolState::default()));
    window
        .update(cx, |panel, _window, cx| {
            assert!(
                panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx),
                "Select owns the grip"
            );
            panel.cancel_handle_drag(cx);
        })
        .unwrap();
}

/// The manipulator exists only while its layer is the selected one, so a
/// selection that moves elsewhere mid-drag reverts the preview instead of
/// leaving it to be committed against a layer nobody is looking at.
#[gpui::test]
fn changing_the_layer_selection_reverts_a_shell_drag(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let snapshot = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, SE_GRIP), cx));
            let to = window_point(panel, (160.0, 215.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            assert_ne!(shell_scale_of(panel, cx, comp_id, layer), (1.0, 1.0));
        })
        .unwrap();

    // Another panel selects something else while the button is still down.
    cx.update(|cx| crate::panels::set_layer_selection(Vec::new(), cx));
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.handle_drag.is_none(), "the gesture was released");
        })
        .unwrap();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "the preview was reverted, not left in the document"
    );

    // A mouse-up after the selection moved must not commit anything.
    window
        .update(cx, |panel, _window, cx| panel.handle_drag_ended(cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "the release found nothing to commit"
    );
}

// -----------------------------------------------------------------------
// Motion path gestures (unit 9)
// -----------------------------------------------------------------------

/// The shell fixture with its `position` keyed from (100, 100) at frame 0 to
/// (400, 300) at frame 60, so the motion path has a trajectory and two
/// grabbable keys.
fn motion_setup(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    ravel_core::id::CompId,
    ravel_core::id::LayerId,
) {
    use ravel_core::animation::channel::AnimationChannel;

    let (window, project, comp_id, layer) = shell_setup(cx);
    project.update(cx, |project, cx| {
        let keyed = |from: f32, to: f32| {
            let mut curve = ravel_core::animation::KeyframeCurve::new();
            curve.insert(0, from, ravel_core::animation::Interpolation::Linear);
            curve.insert(60, to, ravel_core::animation::Interpolation::Linear);
            AnimationChannel::keyframes(curve)
        };
        let document =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layer, |layer| {
                layer.transform.position = [keyed(100.0, 400.0), keyed(100.0, 300.0)];
            })
            .unwrap();
        project.commit_document(document, InvalidationHint::None, cx);
    });
    (window, project, comp_id, layer)
}

/// The `position` keys of a layer, as `(frame, x, y)`.
fn position_keys(
    project: &Entity<ProjectState>,
    comp: ravel_core::id::CompId,
    layer: ravel_core::id::LayerId,
    cx: &mut TestAppContext,
) -> Vec<(u64, f32, f32)> {
    use ravel_core::animation::channel::ChannelSource;

    project.read_with(cx, |project, cx| {
        let position = &project
            .document(cx)
            .get_composition(comp)
            .unwrap()
            .get_layer(layer)
            .unwrap()
            .transform
            .position;
        let curve =
            |channel: &ravel_core::animation::channel::AnimationChannel| match &channel.source {
                ChannelSource::Keyframes(curve) => curve.clone(),
                other => panic!("the channel was flattened to {other:?}"),
            };
        let (x, y) = (curve(&position[0]), curve(&position[1]));
        assert_eq!(x.len(), y.len(), "the components hold different key counts");
        x.keyframes()
            .iter()
            .zip(y.keyframes())
            .map(|(x, y)| {
                assert_eq!(x.frame, y.frame, "the components keyed different frames");
                (x.frame, x.value, y.value)
            })
            .collect()
    })
}

/// A whole key drag is one undo step, it writes both components at the
/// grabbed key's own frame, and it leaves the other key alone.
#[gpui::test]
fn a_motion_key_drag_is_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = motion_setup(cx);
    assert_eq!(
        position_keys(&project, comp_id, layer, cx),
        vec![(0, 100.0, 100.0), (60, 400.0, 300.0)]
    );

    window
        .update(cx, |panel, _window, cx| {
            assert!(
                panel.overlay_handle_mouse_down(&press_at(panel, (400.0, 300.0)), cx),
                "the second key took the press"
            );
            assert_eq!(
                panel.handle_drag.as_ref().map(|drag| drag.handle.id),
                Some(overlay::OverlayHandleId::MotionKey(60)),
                "another overlay answered a press meant for the key"
            );
            for x in [410.0, 425.0, 430.0] {
                let to = window_point(panel, (x, 310.0));
                panel.handle_dragged(to, DragModifiers::default(), cx);
            }
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        position_keys(&project, comp_id, layer, cx),
        vec![(0, 100.0, 100.0), (60, 430.0, 310.0)],
        "the gesture committed its last preview onto the grabbed key only"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        position_keys(&project, comp_id, layer, cx),
        vec![(0, 100.0, 100.0), (60, 400.0, 300.0)],
        "one undo covers the whole gesture, not just the last preview"
    );
}

/// The gesture belongs to the selection: a selection that moves elsewhere
/// mid-drag reverts the preview rather than leaving it to be committed
/// against a layer nobody is looking at.
#[gpui::test]
fn changing_the_layer_selection_reverts_a_motion_key_drag(cx: &mut TestAppContext) {
    let (window, project, ..) = motion_setup(cx);
    let snapshot = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (400.0, 300.0)), cx));
            let to = window_point(panel, (430.0, 310.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
        })
        .unwrap();
    cx.update(|cx| crate::panels::set_layer_selection(Vec::new(), cx));
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.handle_drag.is_none(), "the gesture was released");
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "the preview was reverted, not left in the document"
    );
}

// -----------------------------------------------------------------------
// Parameter manipulator gestures (REQ-UI-011 unit 5)
// -----------------------------------------------------------------------

/// The shell fixture with its rect node selected in the node editor, so
/// the parameter manipulator has a node to put handles on. Its `center`
/// handle sits at composition (100, 200) — the same point as the shell's
/// move grip, which is what makes this also a test of the priority order.
fn param_setup(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    NetworkPath,
    NodeId,
) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    let node = project.read_with(cx, |project, cx| {
        ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the layer network")
            .node_ids()
            .next()
            .expect("the rect node")
    });
    cx.update(|cx| {
        crate::panels::set_canvas_selection(Some(network.clone()), HashSet::from([node]), cx)
    });
    (window, project, network, node)
}

/// The `center` of `node` as the live document holds it, at frame 0.
fn node_center(
    project: &Entity<ProjectState>,
    network: &NetworkPath,
    node: NodeId,
    cx: &mut TestAppContext,
) -> (f32, f32) {
    project.read_with(cx, |project, cx| {
        let graph = ravel_ui::document::resolve_network(project.document(cx), network).unwrap();
        sample_vec2_param(graph.node(node).unwrap(), "center", 0, &eval_ctx()).unwrap()
    })
}

/// The cursor and the hover label come from one resolution: the state a
/// pointer move reads names the handle a press there would grab, and the
/// hover is withdrawn for as long as that press holds it.
#[gpui::test]
fn the_pointer_state_names_the_handle_the_cursor_promises(cx: &mut TestAppContext) {
    // The project handle the panel reads is weak, so the fixture's entity
    // has to stay bound for the length of the test.
    let (window, _project, ..) = param_setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            let at = window_point(panel, (100.0, 200.0));
            let (hint, handle) = panel.pointer_state_at(at, cx).expect("the pointer is off");
            assert_eq!(handle, Some(overlay::OverlayHandleId::Param(0)));
            assert_eq!(
                hint,
                ViewerPointerHint::MovableBody,
                "the cursor the centre handle promises"
            );

            panel.resolve_hover(at, cx);
            assert_eq!(panel.overlay_context(cx).hovered_handle, handle);
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 200.0)), cx));
            assert_eq!(
                panel.overlay_context(cx).hovered_handle,
                None,
                "a gesture in flight reports itself through the HUD instead"
            );

            // The mark travels with the drag, so the release re-resolves
            // from where the pointer actually is rather than restoring
            // what it rested on before the press.
            let to = window_point(panel, (160.0, 215.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
            panel.handle_drag_ended(cx);
            panel.resolve_hover(at, cx);
            assert_eq!(
                panel.hovered_handle, None,
                "the mark moved away from the press point"
            );
            panel.resolve_hover(to, cx);
            assert_eq!(panel.hovered_handle, handle, "it moved under the release");

            // A pan edits nothing, so `dragging()` is false — but it drags
            // the picture out from under a pointer that sends no moves.
            panel.pan_mouse_down(&press_at(panel, (160.0, 215.0)), cx);
            assert_eq!(
                panel.overlay_context(cx).hovered_handle,
                None,
                "the picture is moving under the pointer"
            );
            panel.pan_ended(cx);
            assert_eq!(
                panel.overlay_context(cx).hovered_handle,
                handle,
                "and comes back when it stops"
            );

            // A zoom control jumps the picture from a click on the
            // toolbar, where there is no mark under the pointer to
            // re-resolve to.
            panel.zoom_to_fit();
            assert_eq!(panel.hovered_handle, None);
            // Re-read the point through the viewport the fit just set,
            // so the hover is genuinely back before the next control
            // takes it away again.
            panel.resolve_hover(window_point(panel, (160.0, 215.0)), cx);
            assert_eq!(panel.hovered_handle, handle);
            panel.set_zoom_percent(100.0);
            assert_eq!(panel.hovered_handle, None);
        })
        .unwrap();
}

/// The pointer does not move when the selection does, so nothing else
/// would re-resolve the hovered handle: another node's marks must not
/// inherit the label the old one earned.
#[gpui::test]
fn a_selection_change_drops_the_hovered_handle(cx: &mut TestAppContext) {
    let (window, _project, network, _node) = param_setup(cx);

    window
        .update(cx, |panel, _window, _cx| {
            panel.hovered_handle = Some(overlay::OverlayHandleId::Param(0));
        })
        .unwrap();
    cx.update(|cx| crate::panels::set_canvas_selection(Some(network), HashSet::new(), cx));
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.hovered_handle, None);
        })
        .unwrap();
}

/// A whole parameter drag is one undo step, and the press it starts from
/// is the node's handle rather than the shell grip drawn at the same point.
#[gpui::test]
fn a_param_handle_drag_is_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, network, node) = param_setup(cx);
    assert_eq!(node_center(&project, &network, node, cx), (100.0, 200.0));

    window
        .update(cx, |panel, _window, cx| {
            assert!(
                panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 200.0)), cx),
                "the centre handle took the press"
            );
            assert_eq!(
                panel.handle_drag.as_ref().map(|drag| drag.handle.id),
                Some(overlay::OverlayHandleId::Param(0)),
                "the shell's move grip answered a press meant for the node"
            );
            for x in [130.0, 150.0, 160.0] {
                let to = window_point(panel, (x, 215.0));
                panel.handle_dragged(to, DragModifiers::default(), cx);
            }
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        node_center(&project, &network, node, cx),
        (160.0, 215.0),
        "the last preview is what the gesture committed"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        node_center(&project, &network, node, cx),
        (100.0, 200.0),
        "one undo covers the whole gesture, not just the last preview"
    );
    // That single undo did not eat the layer: the next step back is its
    // creation, so the gesture really was one step.
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(network.comp)
                .unwrap()
                .layer_count(),
            1
        );
    });
}

/// The manipulator exists only while its node is the selected one, so a
/// selection that moves elsewhere mid-drag reverts the preview instead of
/// committing it against a node nobody is looking at.
#[gpui::test]
fn changing_the_node_selection_reverts_a_param_drag(cx: &mut TestAppContext) {
    let (window, project, network, node) = param_setup(cx);
    let snapshot = project.read_with(cx, |project, cx| project.document(cx).clone());

    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.overlay_handle_mouse_down(&press_at(panel, (100.0, 200.0)), cx));
            let to = window_point(panel, (160.0, 215.0));
            panel.handle_dragged(to, DragModifiers::default(), cx);
        })
        .unwrap();
    assert_ne!(node_center(&project, &network, node, cx), (100.0, 200.0));

    // Another panel selects something else while the button is still down.
    cx.update(|cx| crate::panels::set_canvas_selection(None, HashSet::new(), cx));
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.handle_drag.is_none(), "the gesture was released");
        })
        .unwrap();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "the preview was reverted, not left in the document"
    );

    // A mouse-up after the selection moved must not commit anything.
    window
        .update(cx, |panel, _window, cx| panel.handle_drag_ended(cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.document(cx).clone()),
        snapshot,
        "the release found nothing to commit"
    );
}

/// **Moving the pointer must not evaluate anything** (`INSP-3`).
///
/// The readout indexes the frame the panel already holds, so a pointer
/// move costs a lookup and a `format!`. The observation point is the one
/// `the_display_channel_never_changes_the_evaluation_request` uses — the
/// count of viewer evaluation requests — because that is what an overlay
/// declaring an evaluation target, or a readout implemented by asking the
/// worker, would move.
///
/// Switching the readout on is the one thing here that *does* cost an
/// evaluation, and exactly one: the finished frames already in the cache
/// carry no float source, so they have to be finalized again.
#[gpui::test]
fn moving_the_pointer_never_asks_for_an_evaluation(cx: &mut TestAppContext) {
    let (window, project, _comp, _layer) = shell_setup(cx);

    let before = project.update(cx, |project, cx| project.viewer_eval_requests(cx));
    project.update(cx, |project, cx| project.set_pixel_readout(true, cx));
    let after_switch = project.update(cx, |project, cx| project.viewer_eval_requests(cx));
    assert_eq!(
        after_switch,
        before + 1,
        "switching the readout on must cost exactly one re-finalize"
    );
    // Already on: nothing to redo.
    project.update(cx, |project, cx| project.set_pixel_readout(true, cx));
    assert_eq!(
        project.update(cx, |project, cx| project.viewer_eval_requests(cx)),
        after_switch,
        "switching the readout to the state it is already in re-evaluated"
    );

    window
        .update(cx, |panel, _window, cx| {
            // A frame arrived while the readout was on, so the panel holds
            // its float source.
            panel.linear = Some(Arc::new(FrameBuffer::from_f32(
                960,
                540,
                vec![0.5; 960 * 540 * 4],
            )));
            for x in 0..64 {
                let comp = (x as f32 * 30.0, x as f32 * 16.0);
                panel.track_readout_pointer(window_point(panel, comp), cx);
            }
            assert!(
                panel.readout_pointer.is_some(),
                "the pointer was never tracked, so this proves nothing"
            );
            // The overlay is being fed at the last position, i.e. the
            // moves above exercised the path that would have evaluated.
            assert!(
                panel.overlay_context(cx).pixel_readout.is_some(),
                "the readout was never fed, so this proves nothing"
            );
        })
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        project.update(cx, |project, cx| project.viewer_eval_requests(cx)),
        after_switch,
        "moving the pointer asked for an evaluation"
    );
}

/// With the readout off, a pointer move stores nothing — so it also
/// notifies nothing, and the panel does not re-render per mouse move for a
/// feature nobody switched on.
#[gpui::test]
fn the_pointer_is_not_tracked_while_the_readout_is_off(cx: &mut TestAppContext) {
    let (window, project, _comp, _layer) = shell_setup(cx);
    assert!(!project.update(cx, |project, cx| project.pixel_readout(cx)));

    window
        .update(cx, |panel, _window, cx| {
            panel.track_readout_pointer(window_point(panel, (100.0, 100.0)), cx);
            assert_eq!(panel.readout_pointer, None);
            assert!(
                panel.overlay_context(cx).pixel_readout.is_none(),
                "the readout overlay was fed with the readout switched off"
            );
        })
        .unwrap();
}

/// A pointer outside the canvas area has no readout, even when the
/// composition is zoomed far enough in to reach under the toolbar: the
/// panel is not drawing those pixels, so it must not report them.
#[gpui::test]
fn a_pointer_off_the_canvas_area_is_not_tracked(cx: &mut TestAppContext) {
    let (window, project, _comp, _layer) = shell_setup(cx);
    project.update(cx, |project, cx| project.set_pixel_readout(true, cx));

    window
        .update(cx, |panel, _window, cx| {
            panel.track_readout_pointer(window_point(panel, (100.0, 100.0)), cx);
            assert!(panel.readout_pointer.is_some());
            // Below the canvas: the fixture's canvas is 1920x1080 at the
            // window origin, so this is under it.
            panel.track_readout_pointer(point(px(100.0), px(2000.0)), cx);
            assert_eq!(panel.readout_pointer, None);
        })
        .unwrap();
}

/// The scale of `layer` as the panel currently sees it, for assertions
/// made from inside a `window.update`.
fn shell_scale_of(
    panel: &ViewerPanel,
    cx: &mut Context<ViewerPanel>,
    comp_id: ravel_core::id::CompId,
    layer: ravel_core::id::LayerId,
) -> (f32, f32) {
    let project = panel.project(cx).unwrap();
    let document = project.read(cx).document(cx).clone();
    let transform = &document
        .get_composition(comp_id)
        .unwrap()
        .get_layer(layer)
        .unwrap()
        .transform;
    (
        transform.scale[0].evaluate(0.0, &eval_ctx()),
        transform.scale[1].evaluate(0.0, &eval_ctx()),
    )
}

// -----------------------------------------------------------------------
// Hand / Zoom tools (`TOOLX-1`)
// -----------------------------------------------------------------------

const FIXTURE_RES: (u32, u32) = (1920, 1080);

/// The window position of a panel-local pixel, read from the panel's
/// *current* viewport origin. The fixture's canvas moves as soon as the
/// window lays out for real, so a hardcoded window pixel drifts.
fn local_point(panel: &ViewerPanel, local: (f32, f32)) -> Point<Pixels> {
    let origin = panel.viewport_origin.get();
    point(px(local.0 + origin.0), px(local.1 + origin.1))
}

fn press_local(panel: &ViewerPanel, local: (f32, f32), modifiers: Modifiers) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: local_point(panel, local),
        modifiers,
        click_count: 1,
        first_mouse: false,
    }
}

fn drag_local(panel: &ViewerPanel, local: (f32, f32)) -> MouseMoveEvent {
    MouseMoveEvent {
        position: local_point(panel, local),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    }
}

fn tool_state(active: ravel_ui::ToolKind) -> ToolState {
    ToolState {
        active,
        ..ToolState::default()
    }
}

/// Hand's left drag pans, and the temporary hand (`h` held) goes down the
/// same path as the toolbar hand — one `PanDrag`, one offset.
#[gpui::test]
fn the_hand_tool_pans_with_the_left_button(cx: &mut TestAppContext) {
    for hand_hold in [false, true] {
        // `_project` keeps the entity alive: `ProjectStateHandle` is weak.
        let (window, _project, ..) = shell_setup(cx);
        cx.update(|cx| {
            cx.set_global(ToolState {
                active: ravel_ui::ToolKind::Hand,
                hand_hold,
                previous: ravel_ui::ToolKind::Select,
            })
        });

        window
            .update(cx, |panel, _window, cx| {
                let panel_size = panel.viewport_size.get();
                let before = panel.viewport.rect(panel_size, FIXTURE_RES);
                let press = press_local(panel, (400.0, 300.0), Modifiers::default());
                panel.left_mouse_down(&press, cx);
                assert!(panel.pan_drag.is_some(), "hand_hold = {hand_hold}");
                let moved = drag_local(panel, (460.0, 280.0));
                panel.left_dragged(&moved, cx);

                let after = panel.viewport.rect(panel_size, FIXTURE_RES);
                assert_eq!(
                    (after.x - before.x, after.y - before.y),
                    (60.0, -20.0),
                    "the picture follows the pointer (hand_hold = {hand_hold})"
                );

                panel.pan_ended(cx);
                assert!(panel.pan_drag.is_none());
            })
            .unwrap();
    }
}

/// The middle button pans under *every* tool. `pan_mouse_down` is the one
/// entry point the middle-button listener calls unconditionally, so it
/// must not consult the active tool.
#[gpui::test]
fn the_middle_button_pans_under_every_tool(cx: &mut TestAppContext) {
    for tool in [
        ravel_ui::ToolKind::Select,
        ravel_ui::ToolKind::Pen,
        ravel_ui::ToolKind::Rect,
        ravel_ui::ToolKind::Ellipse,
        ravel_ui::ToolKind::Polygon,
        ravel_ui::ToolKind::Star,
        ravel_ui::ToolKind::Hand,
        ravel_ui::ToolKind::Zoom,
    ] {
        let (window, _project, ..) = shell_setup(cx);
        cx.update(|cx| cx.set_global(tool_state(tool)));

        window
            .update(cx, |panel, _window, cx| {
                let panel_size = panel.viewport_size.get();
                let before = panel.viewport.rect(panel_size, FIXTURE_RES);
                let press = MouseDownEvent {
                    button: MouseButton::Middle,
                    position: local_point(panel, (400.0, 300.0)),
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                };
                panel.pan_mouse_down(&press, cx);
                let moved = local_point(panel, (370.0, 310.0));
                assert!(panel.pan_dragged(moved, cx));

                let after = panel.viewport.rect(panel_size, FIXTURE_RES);
                assert_eq!(
                    (after.x - before.x, after.y - before.y),
                    (-30.0, 10.0),
                    "the middle button pans under {tool:?}"
                );
            })
            .unwrap();
    }
}

/// The temporary hand still hands the tool back. This unit adds the pan the
/// hold performs; the transition itself must be untouched.
#[gpui::test]
fn the_hand_hold_returns_the_previous_tool(cx: &mut TestAppContext) {
    let (window, _project, ..) = shell_setup(cx);
    cx.update(|cx| cx.set_global(tool_state(ravel_ui::ToolKind::Rect)));
    window
        .update(cx, |panel, window, cx| {
            panel.focus_handle.focus(window, cx);
        })
        .unwrap();

    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, _cx| window.refresh());
    visual.run_until_parked();

    let h = || Keystroke {
        modifiers: Modifiers::default(),
        key: "h".to_string(),
        key_char: Some("h".to_string()),
    };

    visual.simulate_event(KeyDownEvent {
        keystroke: h(),
        is_held: false,
        prefer_character_input: false,
    });
    let held = visual.update(|_window, cx| cx.global::<ToolState>().clone());
    assert_eq!(held.active, ravel_ui::ToolKind::Hand);
    assert!(held.hand_hold);
    assert_eq!(held.previous, ravel_ui::ToolKind::Rect);

    visual.simulate_event(KeyUpEvent { keystroke: h() });
    let released = visual.update(|_window, cx| cx.global::<ToolState>().clone());
    assert_eq!(
        released.active,
        ravel_ui::ToolKind::Rect,
        "releasing `h` gives the tool back"
    );
    assert!(!released.hand_hold);
}

/// A Zoom click magnifies around the pointer — the same anchor rule the
/// scroll wheel uses — by one step of the wheel's own multiplier ladder.
/// `Alt` on the press turns the same click into the reciprocal.
#[gpui::test]
fn the_zoom_tool_click_magnifies_around_the_pointer(cx: &mut TestAppContext) {
    for alt in [false, true] {
        let (window, _project, ..) = shell_setup(cx);
        cx.update(|cx| cx.set_global(tool_state(ravel_ui::ToolKind::Zoom)));

        window
            .update(cx, |panel, _window, cx| {
                let panel_size = panel.viewport_size.get();
                let pointer = local_point(panel, (400.0, 300.0));
                let before_comp = panel.comp_position(pointer).expect("inside the comp");
                let before_zoom = panel.viewport.zoom(panel_size, FIXTURE_RES);

                let press = press_local(
                    panel,
                    (400.0, 300.0),
                    Modifiers {
                        alt,
                        ..Modifiers::default()
                    },
                );
                panel.left_mouse_down(&press, cx);
                assert!(panel.zoom_drag.is_some(), "the press only records");
                assert_eq!(
                    panel.viewport.zoom(panel_size, FIXTURE_RES),
                    before_zoom,
                    "nothing zooms until the release"
                );
                panel.zoom_ended(cx);

                let after_zoom = panel.viewport.zoom(panel_size, FIXTURE_RES);
                let expected = if alt {
                    zoom_factor(ZOOM_CLICK_TRAVEL)
                } else {
                    zoom_factor(-ZOOM_CLICK_TRAVEL)
                };
                assert!(
                    (after_zoom / before_zoom - expected).abs() < 1e-4,
                    "alt = {alt}: {after_zoom} / {before_zoom} is not {expected}"
                );
                if alt {
                    assert!(after_zoom < before_zoom, "Alt zooms out");
                } else {
                    assert!(after_zoom > before_zoom, "a plain click zooms in");
                }

                let after_comp = panel.comp_position(pointer).expect("inside the comp");
                assert!(
                    (after_comp.0 - before_comp.0).abs() < 0.01
                        && (after_comp.1 - before_comp.1).abs() < 0.01,
                    "the same composition pixel stays under the pointer: \
                     {before_comp:?} became {after_comp:?}"
                );
            })
            .unwrap();
    }
}

/// A drag frames the rectangle it swept; a press that barely moved is a
/// click, not a rectangle two pixels tall blown up to fill the panel.
#[gpui::test]
fn a_zoom_drag_frames_the_rectangle_and_a_tremor_is_a_click(cx: &mut TestAppContext) {
    let (window, _project, ..) = shell_setup(cx);
    cx.update(|cx| cx.set_global(tool_state(ravel_ui::ToolKind::Zoom)));

    window
        .update(cx, |panel, _window, cx| {
            let panel_size = panel.viewport_size.get();
            let before = panel.viewport.rect(panel_size, FIXTURE_RES);
            let drag = (500.0, 300.0);
            let press = press_local(panel, (400.0, 300.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            let moved = drag_local(panel, (400.0 + drag.0, 300.0 + drag.1));
            panel.left_dragged(&moved, cx);
            panel.zoom_ended(cx);

            let after = panel.viewport.rect(panel_size, FIXTURE_RES);
            assert!(
                (after.width / after.height - before.width / before.height).abs() < 1e-3,
                "the rectangle zoom kept the composition's aspect ratio: \
                 {before:?} became {after:?}"
            );

            // One scale for both axes, so the framed rectangle grows by the
            // same factor the picture did. It has to end up inside the
            // panel and flush against it on the limiting axis: contained,
            // not cropped, and not left short of a fit either.
            let scale = after.width / before.width;
            let framed = (drag.0 * scale, drag.1 * scale);
            assert!(
                framed.0 <= panel_size.0 + 0.01 && framed.1 <= panel_size.1 + 0.01,
                "the rectangle is contained: {framed:?} in {panel_size:?}"
            );
            assert!(
                (framed.0 - panel_size.0).abs() < 0.01 || (framed.1 - panel_size.1).abs() < 0.01,
                "the rectangle fills the panel on one axis: \
                 {framed:?} in {panel_size:?}"
            );

            // And its centre is the panel's centre.
            let centre = (
                (after.x + (400.0 - before.x) / before.width * after.width) + framed.0 * 0.5,
                (after.y + (300.0 - before.y) / before.height * after.height) + framed.1 * 0.5,
            );
            assert!(
                (centre.0 - panel_size.0 * 0.5).abs() < 0.01
                    && (centre.1 - panel_size.1 * 0.5).abs() < 0.01,
                "the framed centre landed at {centre:?}, not the panel centre"
            );
        })
        .unwrap();

    let (window, _project, ..) = shell_setup(cx);
    cx.update(|cx| cx.set_global(tool_state(ravel_ui::ToolKind::Zoom)));
    window
        .update(cx, |panel, _window, cx| {
            let panel_size = panel.viewport_size.get();
            let before = panel.viewport.zoom(panel_size, FIXTURE_RES);
            let press = press_local(panel, (400.0, 300.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            let moved = drag_local(panel, (404.0, 302.0));
            panel.left_dragged(&moved, cx);
            panel.zoom_ended(cx);

            let after = panel.viewport.zoom(panel_size, FIXTURE_RES);
            assert!(
                (after / before - zoom_factor(-ZOOM_CLICK_TRAVEL)).abs() < 1e-4,
                "a four-pixel drag is a click zoom, got {after} from {before}"
            );
        })
        .unwrap();
}

/// Hand and Zoom own the press outright: it reaches no overlay handle, no
/// selection and no shape drag. The `Select` and `Rect` rows are the
/// control — they prove the same press does start those gestures.
#[gpui::test]
fn the_navigation_tools_take_the_press_from_every_editing_gesture(cx: &mut TestAppContext) {
    for tool in [
        ravel_ui::ToolKind::Select,
        ravel_ui::ToolKind::Rect,
        ravel_ui::ToolKind::Hand,
        ravel_ui::ToolKind::Zoom,
    ] {
        let (window, _project, ..) = shell_setup(cx);
        cx.update(|cx| cx.set_global(tool_state(tool)));

        window
            .update(cx, |panel, _window, cx| {
                let press = press_at(panel, SE_GRIP);
                panel.left_mouse_down(&press, cx);
                let navigating =
                    matches!(tool, ravel_ui::ToolKind::Hand | ravel_ui::ToolKind::Zoom);
                assert_eq!(
                    panel.handle_drag.is_some(),
                    tool == ravel_ui::ToolKind::Select,
                    "{tool:?} and the shell scale grip"
                );
                assert_eq!(
                    panel.shape_drag.is_some(),
                    tool == ravel_ui::ToolKind::Rect,
                    "{tool:?} and the shape drag"
                );
                assert!(panel.move_drag.is_none());
                assert!(panel.pen_session.is_none());
                assert!(panel.guide_drag.is_none());
                assert_eq!(
                    panel.pan_drag.is_some(),
                    tool == ravel_ui::ToolKind::Hand,
                    "{tool:?} and the pan"
                );
                assert_eq!(
                    panel.zoom_drag.is_some(),
                    tool == ravel_ui::ToolKind::Zoom,
                    "{tool:?} and the zoom"
                );
                assert!(
                    !navigating || panel.handle_drag.is_none(),
                    "a navigation tool never grabs a handle"
                );
                // And the cursor says so: every handle-bearing overlay
                // gates itself on `Select`, so the hint over the grip is
                // the tool's own — the press and the promise agree.
                if navigating {
                    assert_eq!(
                        panel.pointer_hint_at(window_point(panel, SE_GRIP), cx),
                        Some(tool_pointer_hint(tool)),
                        "{tool:?} must promise its own cursor over the shell grip"
                    );
                }
            })
            .unwrap();
    }
}

/// The cursor a tool promises. `M1-correctness/pointer-feedback.md` held these
/// two back until the gestures existed; they exist now.
#[test]
fn the_navigation_tools_promise_their_own_cursors() {
    assert_eq!(
        tool_pointer_hint(ravel_ui::ToolKind::Hand).cursor(),
        CursorStyle::OpenHand
    );
    assert_eq!(
        tool_pointer_hint(ravel_ui::ToolKind::Zoom).cursor(),
        CursorStyle::Crosshair
    );
    // A press closes the hand, whichever gesture opened the pan.
    assert_eq!(
        viewer_drag_cursor(true, false, false, false, None, None),
        Some(CursorStyle::ClosedHand)
    );
    // And the editing tools keep the cursors they had.
    assert_eq!(
        tool_pointer_hint(ravel_ui::ToolKind::Select).cursor(),
        CursorStyle::Arrow
    );
    assert_eq!(
        tool_pointer_hint(ravel_ui::ToolKind::Rect).cursor(),
        CursorStyle::Crosshair
    );
}

/// The click / rectangle split, and the rectangle normalized whichever way
/// the drag was swept.
#[test]
fn a_zoom_press_becomes_a_rectangle_only_once_both_axes_clear_the_floor() {
    let click = ZoomDrag {
        start: (10.0, 10.0),
        current: (14.0, 40.0),
        zoom_out: false,
    };
    assert!(
        click.rect().is_none(),
        "one axis under the floor is still a click"
    );

    let swept_up_left = ZoomDrag {
        start: (40.0, 40.0),
        current: (10.0, 10.0),
        zoom_out: false,
    };
    assert_eq!(
        swept_up_left.rect(),
        Some(viewport::Rect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 30.0,
        })
    );
}

// -----------------------------------------------------------------------
// Box selection (`TOOLX-2`)
// -----------------------------------------------------------------------

/// Completion criterion: the rectangle picks by **intersection**, and the
/// boundary is closed — rectangles that merely touch count as meeting.
#[test]
fn a_box_catches_what_it_touches_boundary_included() {
    let bbox = CompRect {
        x: 50.0,
        y: 50.0,
        w: 100.0,
        h: 100.0,
    };
    let sweep = |x: f32, y: f32, w: f32, h: f32| rects_overlap(&bbox, &CompRect { x, y, w, h });

    // Crossing, and fully inside — neither is containment of the bbox.
    assert!(sweep(100.0, 100.0, 200.0, 200.0));
    assert!(sweep(60.0, 60.0, 10.0, 10.0));
    // Larger than the bbox on every side.
    assert!(sweep(0.0, 0.0, 300.0, 300.0));
    // Edge-to-edge on each side: touching is meeting.
    assert!(sweep(0.0, 50.0, 50.0, 10.0), "left edge touches");
    assert!(sweep(150.0, 50.0, 50.0, 10.0), "right edge touches");
    assert!(sweep(50.0, 0.0, 10.0, 50.0), "top edge touches");
    assert!(sweep(50.0, 150.0, 10.0, 50.0), "bottom edge touches");
    // Corner-to-corner, the tightest touch there is.
    assert!(sweep(0.0, 0.0, 50.0, 50.0), "corners touch");
    // One unit past each edge: no longer meeting.
    assert!(!sweep(-50.0, 50.0, 99.0, 10.0));
    assert!(!sweep(151.0, 50.0, 50.0, 10.0));
    assert!(!sweep(50.0, -50.0, 10.0, 99.0));
    assert!(!sweep(50.0, 151.0, 10.0, 50.0));
    // A zero-extent sweep is still a rectangle, and a zero-extent bbox
    // (one placed point) is still catchable.
    assert!(sweep(100.0, 100.0, 0.0, 0.0));
    assert!(rects_overlap(
        &CompRect {
            x: 60.0,
            y: 60.0,
            w: 0.0,
            h: 0.0
        },
        &bbox
    ));
}

/// A swept rectangle is the same rectangle whichever way it was swept.
#[test]
fn a_box_is_normalized_in_both_directions() {
    let forward = box_rect((10.0, 20.0), (40.0, 60.0));
    let backward = box_rect((40.0, 60.0), (10.0, 20.0));
    assert_eq!(forward, backward);
    assert_eq!(
        (forward.x, forward.y, forward.w, forward.h),
        (10.0, 20.0, 30.0, 40.0)
    );
}

/// Completion criterion (`LOW-APP-03`): Shift keeps the selection the drag
/// started from and adds the sweep to it. Without Shift the sweep replaces.
#[test]
fn a_shift_box_publishes_the_union_and_a_plain_box_replaces() {
    let (first, second, third) = (NodeId::next(), NodeId::next(), NodeId::next());
    let initial = HashSet::from([first, second]);

    assert_eq!(
        nodes_after_box(&initial, HashSet::from([third]), true),
        HashSet::from([first, second, third]),
        "Shift adds the sweep to the press-time selection"
    );
    assert_eq!(
        nodes_after_box(&initial, HashSet::new(), true),
        initial,
        "a Shift sweep that caught nothing keeps everything"
    );
    assert_eq!(
        nodes_after_box(&initial, HashSet::from([third]), false),
        HashSet::from([third]),
        "without Shift the sweep is the whole selection"
    );
    assert!(nodes_after_box(&initial, HashSet::new(), false).is_empty());

    let layers = vec![LayerId::next(), LayerId::next()];
    let swept = vec![layers[1], LayerId::next()];
    assert_eq!(
        layers_after_box(&layers, &swept, true),
        vec![layers[0], layers[1], swept[1]],
        "Shift keeps click order and adds each layer once"
    );
    assert_eq!(layers_after_box(&layers, &swept, false), swept);
    assert_eq!(layers_after_box(&layers, &[], true), layers);
    assert!(layers_after_box(&layers, &[], false).is_empty());
}

/// Completion criterion: the candidate bboxes are declared **only while
/// the drag is live**. Nothing is selected in this context, so no other
/// overlay asks for anything — which is exactly the state a box drag has
/// to work from, and why declaring them permanently would evaluate every
/// network of the composition on every frame.
#[test]
fn candidate_targets_are_declared_only_while_the_box_drag_lives() {
    let node = square_node((50.0, 50.0), 40.0);
    let (mut ctx, network) = geometry_context(Graph::new().add_node(node).unwrap(), &[]);
    let registry = OverlayRegistry::builtin();
    assert!(
        registry.eval_targets(&ctx).is_empty(),
        "with nothing selected and no drag, nobody asks for geometry"
    );

    let sweep = Some(CompRect {
        x: 0.0,
        y: 0.0,
        w: 10.0,
        h: 10.0,
    });
    ctx.box_select = Some(BoxSelect {
        scope: BoxSelectScope::Nodes(network.clone()),
        rect: sweep,
    });
    assert_eq!(
        registry.eval_targets(&ctx),
        geometry::geometry_targets(ctx.document.as_ref().unwrap(), &network),
        "the open network's geometry nodes are the candidates"
    );

    // No network open: every layer of the composition is a candidate.
    ctx.box_select = Some(BoxSelect {
        scope: BoxSelectScope::Layers(network.comp),
        rect: sweep,
    });
    assert_eq!(
        registry.eval_targets(&ctx),
        geometry::geometry_targets(ctx.document.as_ref().unwrap(), &network),
        "the fixture's one layer is the whole candidate set"
    );

    ctx.box_select = None;
    assert!(
        registry.eval_targets(&ctx).is_empty(),
        "the release stops the declaration"
    );
}

/// Completion criterion: the marquee is drawn through the overlay
/// mechanism, so it is registered in the builtin registry and paints as
/// composition-space primitives.
#[test]
fn the_marquee_is_painted_by_the_registered_overlay() {
    let node = square_node((50.0, 50.0), 40.0);
    let (mut ctx, network) = geometry_context(Graph::new().add_node(node).unwrap(), &[]);
    let rect = CompRect {
        x: 100.0,
        y: 200.0,
        w: 300.0,
        h: 400.0,
    };
    ctx.box_select = Some(BoxSelect {
        scope: BoxSelectScope::Nodes(network),
        rect: Some(rect),
    });

    let frame = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(1920.0), px(1080.0)),
    };
    let mut painter = OverlayPainter::new(frame, (1920, 1080));
    OverlayRegistry::builtin().paint(&ctx, &mut painter);
    let outline: Vec<_> = painter
        .finish()
        .into_iter()
        .filter_map(|primitive| match primitive {
            overlay::OverlayPrimitive::Quad { bounds, .. } => Some(bounds),
            overlay::OverlayPrimitive::Stroke { .. } => None,
        })
        .collect();
    assert_eq!(outline.len(), 4, "a 1px outline is four quads: {outline:?}");
    assert!(
        outline
            .iter()
            .any(|bounds| bounds.origin == point(px(rect.x), px(rect.y))
                && bounds.size.width == px(rect.w)),
        "the top edge spans the swept rectangle: {outline:?}"
    );
}

/// A press at a composition point, with modifiers.
fn press_comp(panel: &ViewerPanel, comp: (f32, f32), modifiers: Modifiers) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: window_point(panel, comp),
        modifiers,
        click_count: 1,
        first_mouse: false,
    }
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

/// A left-button move to a composition point.
fn move_comp(panel: &ViewerPanel, comp: (f32, f32)) -> MouseMoveEvent {
    MouseMoveEvent {
        position: window_point(panel, comp),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    }
}

fn selected_nodes(cx: &mut TestAppContext) -> HashSet<NodeId> {
    cx.update(|cx| crate::panels::canvas_selection(cx).nodes)
}

/// With a network open, a drag from empty space sweeps its **nodes**: the
/// press declares the candidates, the release publishes what the rectangle
/// caught.
///
/// The fixture's one node is a 40x20 rect at (100, 200), so its bbox is
/// (80, 190)-(120, 210).
#[gpui::test]
fn a_box_over_an_open_network_selects_the_nodes_it_caught(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    cx.update(|cx| crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx));
    let node = project.read_with(cx, |project, cx| {
        project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer)
            .unwrap()
            .network
            .nodes()
            .next()
            .unwrap()
            .id
    });

    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (400.0, 400.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(
                panel.box_select.is_some(),
                "a press on empty space starts a sweep"
            );
            assert!(panel.move_drag.is_none(), "nothing was under the pointer");
            assert!(
                !OverlayRegistry::builtin()
                    .eval_targets(&panel.overlay_context(cx))
                    .is_empty(),
                "the live drag declares the candidate bboxes"
            );
            assert!(
                overlay::box_select_candidates(cx).is_some(),
                "and the request path can see the scope"
            );
        })
        .unwrap();
    // The press posted a request, and with no worker that clears the
    // snapshot: republish what an evaluation would have delivered.
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.left_dragged(&move_comp(panel, (60.0, 180.0)), cx);
            panel.box_select_ended(window_point(panel, (60.0, 180.0)), cx);
            assert!(panel.box_select.is_none(), "the release ends the gesture");
            assert!(
                panel.overlay_context(cx).box_select.is_none(),
                "the marquee stops being drawn"
            );
            assert!(
                overlay::box_select_candidates(cx).is_none(),
                "and the candidates stop being declared"
            );
        })
        .unwrap();
    assert_eq!(
        selected_nodes(cx),
        HashSet::from([node]),
        "the swept node is selected"
    );
}

/// A sweep that catches nothing selects nothing — and a Shift sweep that
/// catches nothing keeps what was selected when it started
/// (`LOW-APP-03`), even though the press itself published the deselection
/// a click on empty space means.
#[gpui::test]
fn a_shift_box_keeps_the_selection_the_press_cleared(cx: &mut TestAppContext) {
    for (modifiers, expect_kept) in [(Modifiers::default(), false), (shift(), true)] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let network = NetworkPath::layer(comp_id, layer);
        let node = project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layer)
                .unwrap()
                .network
                .nodes()
                .next()
                .unwrap()
                .id
        });
        cx.update(|cx| {
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::from([node]), cx)
        });

        window
            .update(cx, |panel, _window, cx| {
                let press = press_comp(panel, (400.0, 400.0), modifiers);
                panel.left_mouse_down(&press, cx);
                assert!(panel.box_select.is_some());
            })
            .unwrap();
        assert!(
            selected_nodes(cx).is_empty(),
            "the press published the click's deselection"
        );
        publish_geometry_results(&project, cx);

        window
            .update(cx, |panel, _window, cx| {
                // Nowhere near the fixture's (80, 190)-(120, 210) bbox.
                panel.left_dragged(&move_comp(panel, (600.0, 600.0)), cx);
                panel.box_select_ended(window_point(panel, (600.0, 600.0)), cx);
            })
            .unwrap();

        let expected = if expect_kept {
            HashSet::from([node])
        } else {
            HashSet::new()
        };
        assert_eq!(selected_nodes(cx), expected, "shift = {}", modifiers.shift);
    }
}

/// Completion criterion: a press that never travelled is a click, and the
/// click's deselection stands. Publishing the union on a zero-distance
/// Shift press would put the cleared selection straight back.
#[gpui::test]
fn a_zero_distance_box_leaves_the_click_deselection_alone(cx: &mut TestAppContext) {
    for modifiers in [Modifiers::default(), shift()] {
        let (window, project, comp_id, layer) = shell_setup(cx);
        let node = project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layer)
                .unwrap()
                .network
                .nodes()
                .next()
                .unwrap()
                .id
        });
        cx.update(|cx| {
            crate::panels::set_canvas_selection(
                Some(NetworkPath::layer(comp_id, layer)),
                HashSet::from([node]),
                cx,
            )
        });
        publish_geometry_results(&project, cx);

        window
            .update(cx, |panel, _window, cx| {
                let press = press_comp(panel, (400.0, 400.0), modifiers);
                panel.left_mouse_down(&press, cx);
                panel.box_select_ended(window_point(panel, (400.0, 400.0)), cx);
                assert!(panel.box_select.is_none());
            })
            .unwrap();
        assert!(
            selected_nodes(cx).is_empty(),
            "a click deselects, whatever Shift a drag would have meant (shift = {})",
            modifiers.shift
        );
    }
}

/// A press *on* a shape keeps the existing move gesture: the rectangle is
/// what empty space means, not what the Select tool always means.
#[gpui::test]
fn a_press_on_a_shape_moves_it_instead_of_sweeping(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    cx.update(|cx| {
        // The shell manipulator's move grip sits on the bbox centre, and it
        // answers the press before any tool does. This test is about the
        // node gesture, so the layer selection that summons the manipulator
        // is cleared and the network stays open.
        crate::panels::clear_layer_selection(cx);
        crate::panels::set_canvas_selection(
            Some(NetworkPath::layer(comp_id, layer)),
            HashSet::new(),
            cx,
        )
    });
    // Both selection writes above posted a request, and with no worker that
    // clears the snapshot the click test reads its bboxes from.
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            // The centre of the fixture's rect node.
            let press = press_comp(panel, (100.0, 200.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(
                panel.move_drag.is_some(),
                "a press on the shape starts the move gesture"
            );
            assert!(panel.box_select.is_none(), "and never a box selection");
        })
        .unwrap();
}

/// With no network open the sweep picks **layers**, and Shift adds them to
/// the selection the press started from.
///
/// `multi_layer_setup`'s two layers hold one 100x100 rect each, centred at
/// (0, 0) and (100, 0): bboxes (-50, -50)-(50, 50) and (50, -50)-(150, 50).
/// The sweep below starts past the first one's right edge, so it catches
/// the second layer only.
#[gpui::test]
fn a_box_with_no_network_open_selects_layers(cx: &mut TestAppContext) {
    for (modifiers, expected) in [(Modifiers::default(), 1), (shift(), 2)] {
        let (window, project, _comp_id, layers) = multi_layer_setup(cx);
        cx.update(|cx| {
            crate::panels::set_layer_selection(vec![layers[0]], cx);
            crate::panels::set_canvas_selection(None, HashSet::new(), cx);
        });

        window
            .update(cx, |panel, _window, cx| {
                let press = press_comp(panel, (60.0, -40.0), modifiers);
                panel.left_mouse_down(&press, cx);
                assert!(panel.box_select.is_some(), "no network is open");
            })
            .unwrap();
        publish_geometry_results(&project, cx);

        window
            .update(cx, |panel, _window, cx| {
                panel.left_dragged(&move_comp(panel, (140.0, 40.0)), cx);
                panel.box_select_ended(window_point(panel, (140.0, 40.0)), cx);
            })
            .unwrap();

        let selected = cx.update(|cx| crate::panels::layer_selection(cx).layers().to_vec());
        assert_eq!(
            selected.len(),
            expected,
            "shift = {}, selected = {selected:?}",
            modifiers.shift
        );
        assert!(selected.contains(&layers[1]), "the swept layer is selected");
        assert_eq!(
            selected.contains(&layers[0]),
            modifiers.shift,
            "the press-time selection survives exactly when Shift asked it to"
        );
    }
}

/// A second Viewer on the same project, with its own instance id — the
/// state REQ-UI-005 allows, and what the box-select Global has to survive.
fn extra_viewer(cx: &mut TestAppContext, instance: u64) -> WindowHandle<ViewerPanel> {
    let window = cx.add_window(|window, cx| {
        ViewerPanel::new(ravel_ui::layout::PanelInstanceId(instance), window, cx)
    });
    window
        .update(cx, |panel, _window, _cx| {
            panel.composition_resolution = Some(FIXTURE_RES);
            panel.viewport_origin.set((0.0, 0.0));
            panel.viewport_size.set((1920.0, 1080.0));
        })
        .unwrap();
    window
}

fn live_box_select_owner(cx: &mut TestAppContext) -> Option<ravel_ui::layout::PanelInstanceId> {
    cx.update(|cx| {
        cx.try_global::<overlay::BoxSelectDrag>()
            .and_then(|drag| drag.0.as_ref())
            .map(|live| live.panel)
    })
}

/// One Viewer ending its gesture must not withdraw another Viewer's
/// candidate declaration: the Global is shared, the panels are not.
///
/// The path is real — a release this window never received leaves a gesture
/// standing while the next press starts one in another Viewer — so the
/// second press takes the ownership and the first panel's release, arriving
/// late, has to be a no-op on the shared state.
#[gpui::test]
fn a_release_in_one_viewer_leaves_another_viewers_sweep_alone(cx: &mut TestAppContext) {
    let (first, _project, comp_id, layer) = shell_setup(cx);
    let second = extra_viewer(cx, 1);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(
            Some(NetworkPath::layer(comp_id, layer)),
            HashSet::new(),
            cx,
        )
    });

    first
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (400.0, 400.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_some());
        })
        .unwrap();
    assert_eq!(
        live_box_select_owner(cx),
        Some(ravel_ui::layout::PanelInstanceId(0))
    );

    second
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (500.0, 500.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_some());
        })
        .unwrap();
    assert_eq!(
        live_box_select_owner(cx),
        Some(ravel_ui::layout::PanelInstanceId(1)),
        "the new press takes the declaration over from the stale one"
    );

    // The first panel's release, arriving after the take-over.
    first
        .update(cx, |panel, _window, cx| {
            panel.box_select_ended(window_point(panel, (400.0, 400.0)), cx);
            assert!(panel.box_select.is_none());
        })
        .unwrap();
    assert_eq!(
        live_box_select_owner(cx),
        Some(ravel_ui::layout::PanelInstanceId(1)),
        "and does not withdraw the other Viewer's candidates"
    );
    second
        .update(cx, |panel, _window, cx| {
            assert!(panel.box_select.is_some(), "the live sweep is untouched");
            assert!(
                !OverlayRegistry::builtin()
                    .eval_targets(&panel.overlay_context(cx))
                    .is_empty()
            );
        })
        .unwrap();
}

/// The sweep follows the pen session's rule: a deliberate tool switch ends
/// it, and the `h` hold — transient navigation that gives the tool back —
/// keeps it.
#[gpui::test]
fn a_tool_switch_ends_the_sweep_but_the_hand_hold_keeps_it(cx: &mut TestAppContext) {
    let (window, _project, comp_id, layer) = shell_setup(cx);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(
            Some(NetworkPath::layer(comp_id, layer)),
            HashSet::new(),
            cx,
        )
    });
    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (400.0, 400.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_some());
        })
        .unwrap();

    cx.update(|cx| {
        cx.set_global(ToolState {
            active: ravel_ui::ToolKind::Hand,
            hand_hold: true,
            previous: ravel_ui::ToolKind::Select,
        })
    });
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(
                panel.box_select.is_some(),
                "the `h` hold is navigation, not a tool change"
            );
        })
        .unwrap();
    assert!(live_box_select_owner(cx).is_some());

    cx.update(|cx| cx.set_global(tool_state(ravel_ui::ToolKind::Pen)));
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.box_select.is_none(), "a real switch ends the sweep");
        })
        .unwrap();
    assert_eq!(
        live_box_select_owner(cx),
        None,
        "and withdraws the candidates"
    );
}

/// A composition switch ends the sweep. The release already refuses to
/// publish into a composition that left the screen, but the declaration
/// would keep evaluating a network nobody is looking at.
#[gpui::test]
fn a_composition_switch_ends_the_sweep(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    cx.update(|cx| {
        crate::panels::set_canvas_selection(
            Some(NetworkPath::layer(comp_id, layer)),
            HashSet::new(),
            cx,
        )
    });
    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (400.0, 400.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_some());
        })
        .unwrap();

    project.update(cx, |project, cx| project.set_active_composition(None, cx));
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.box_select.is_none());
        })
        .unwrap();
    assert_eq!(live_box_select_owner(cx), None);
}

/// Completion criterion, layer scope: a zero-distance drag is a click, and
/// a click on empty space deselects. The press publishes it, exactly as the
/// node path does through `selection_after_click`.
#[gpui::test]
fn a_zero_distance_layer_box_clears_the_layer_selection(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, layers) = multi_layer_setup(cx);
    assert_eq!(
        cx.update(|cx| crate::panels::layer_selection(cx).layers().len()),
        2
    );

    window
        .update(cx, |panel, _window, cx| {
            // Well outside both layer bboxes (-50..50 and 50..150 in x).
            let press = press_comp(panel, (600.0, 600.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_some(), "empty space sweeps");
            assert!(panel.move_drag.is_none());
        })
        .unwrap();
    assert!(
        cx.update(|cx| crate::panels::layer_selection(cx).is_empty()),
        "the press published the click's deselection"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.box_select_ended(window_point(panel, (600.0, 600.0)), cx);
        })
        .unwrap();
    assert!(
        cx.update(|cx| crate::panels::layer_selection(cx).is_empty()),
        "and the release leaves the deselection alone"
    );
    assert_eq!(layers.len(), 2, "both layers still exist");
}

// -----------------------------------------------------------------------
// TOOLX-3: the hit-target fallback
// -----------------------------------------------------------------------

/// A composition holding one 40x40 square per `centers` entry, one layer
/// each in the given order — which is bottom-to-top, the order
/// `Composition::layers` is stored in — with every layer's geometry
/// evaluated the way the request → publish path delivers it.
fn stacked_layers_context(centers: &[(f32, f32)]) -> (OverlayContext, CompId, Vec<Layer>) {
    use ravel_core::id::LayerId;

    let layers: Vec<Layer> = centers
        .iter()
        .enumerate()
        .map(|(index, center)| {
            let network = Graph::new().add_node(square_node(*center, 40.0)).unwrap();
            Layer::new(LayerId::next(), format!("L{index}"), network).with_time(0, 0, 300)
        })
        .collect();
    let comp = comp_with_layers(layers.clone());
    let mut values = HashMap::new();
    for layer in &layers {
        let path = NetworkPath::layer(comp.id, layer.id);
        values.extend(
            evaluated_results(&layer.network, &path)
                .values
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v))),
        );
    }
    let ctx = OverlayContext {
        resolution: Some((1920, 1080)),
        playback: Some(super::super::PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        }),
        results: overlay::EvalResults::new(values),
        document: Some(Document::default().with_composition(comp.clone())),
        ..OverlayContext::default()
    };
    (ctx, comp.id, layers)
}

fn only_node(layer: &Layer) -> NodeId {
    layer.network.nodes().next().expect("one node").id
}

/// The fallback searches the layers top-down and skips the one the press
/// already tested.
#[test]
fn the_fallback_picks_the_topmost_other_layer() {
    // Three stacked squares, all covering the origin.
    let (ctx, comp, layers) = stacked_layers_context(&[(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)]);

    assert_eq!(
        hit_test_other_layers(&ctx, comp, None, (0.0, 0.0)),
        Some((
            NetworkPath::layer(comp, layers[2].id),
            only_node(&layers[2])
        )),
        "the topmost layer is the one drawn over the others"
    );
    assert_eq!(
        hit_test_other_layers(&ctx, comp, Some(layers[2].id), (0.0, 0.0)),
        Some((
            NetworkPath::layer(comp, layers[1].id),
            only_node(&layers[1])
        )),
        "the layer the press already tested is skipped"
    );
    assert_eq!(
        hit_test_other_layers(&ctx, comp, None, (500.0, 500.0)),
        None,
        "nothing is under the pointer"
    );
}

/// Completion criterion: the fallback's candidates are declared by the
/// press that missed — so a node-scope sweep asks for every layer of the
/// composition, not only the open network's, and stops asking on release.
#[test]
fn a_node_scope_sweep_declares_every_layers_candidates() {
    let (mut ctx, comp, layers) = stacked_layers_context(&[(0.0, 0.0), (100.0, 0.0)]);
    let open = NetworkPath::layer(comp, layers[0].id);
    let other = NetworkPath::layer(comp, layers[1].id);
    ctx.box_select = Some(BoxSelect {
        scope: BoxSelectScope::Nodes(open.clone()),
        rect: None,
    });

    let targets = OverlayRegistry::builtin().eval_targets(&ctx);
    let document = ctx.document.clone().expect("a document");
    for (network, why) in [
        (&open, "the open network's own candidates"),
        (&other, "and the layer the release may fall back to"),
    ] {
        let expected = geometry::geometry_targets(&document, network);
        assert!(!expected.is_empty(), "{why}: the fixture measures nothing");
        for target in expected {
            assert!(targets.contains(&target), "{why}");
        }
    }

    ctx.box_select = None;
    assert!(
        OverlayRegistry::builtin().eval_targets(&ctx).is_empty(),
        "the declaration lives only as long as the gesture"
    );
}

/// Completion criterion: a press that hits something inside the open
/// network never looks at the other layers — no sweep starts, so nothing
/// declares their candidates and nothing can fall back to them.
///
/// `multi_layer_setup`'s bboxes are (-50, -50)-(50, 50) and
/// (50, -50)-(150, 50), so the column x = 50 is held by both: the pointer
/// is over the open network's node *and* over the layer above it.
#[gpui::test]
fn a_hit_in_the_open_network_never_looks_at_the_other_layers(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let network = NetworkPath::layer(comp_id, layers[0]);
    let node = project.read_with(cx, |project, cx| {
        only_node(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layers[0])
                .unwrap(),
        )
    });
    cx.update(|cx| {
        // The manipulator's grips answer the pointer before any tool does,
        // and one of them sits exactly on the shared column below.
        crate::panels::clear_layer_selection(cx);
        crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
    });
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (50.0, 0.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.box_select.is_none(), "a hit starts no sweep");
            assert!(panel.move_drag.is_some(), "it moves what it hit");
            assert!(
                overlay::box_select_candidates(cx).is_none(),
                "so nothing declares the other layers' bboxes"
            );
        })
        .unwrap();
    assert_eq!(
        selected_nodes(cx),
        HashSet::from([node]),
        "the open network's node wins over the layer stacked above it"
    );
    assert!(
        cx.update(|cx| crate::panels::layer_selection(cx).is_empty()),
        "and no other layer was selected"
    );
}

/// A click that grabbed nothing selects the shape it landed on in another
/// layer, and the layer selection follows it.
///
/// This is the `TOOLX-2` side effect: with several layers selected, a
/// press inside a layer whose shell is not the identity could move
/// nothing, so it counted as empty space and deselected everything. The
/// fallback turns it into a pick.
#[gpui::test]
fn a_click_inside_a_transformed_layer_selects_its_shape(cx: &mut TestAppContext) {
    use ravel_core::animation::channel::AnimationChannel;

    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    project.update(cx, |project, cx| {
        let doc =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layers[1], |layer| {
                layer.transform.rotation = AnimationChannel::constant(45.0)
            })
            .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();
    let node = project.read_with(cx, |project, cx| {
        only_node(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layers[1])
                .unwrap(),
        )
    });
    // The commit's re-request cleared the snapshot (no worker in tests).
    publish_geometry_results(&project, cx);

    // Inside the rotated layer's bbox and outside the other one's.
    let hit = (140.0, 0.0);
    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, hit, Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(
                panel.move_drag.is_none(),
                "a transformed layer is still not movable"
            );
            assert!(
                panel.box_select.is_some(),
                "the press found nothing to grab"
            );
        })
        .unwrap();
    assert!(
        cx.update(|cx| crate::panels::layer_selection(cx).is_empty()),
        "the press published the click's deselection"
    );
    publish_geometry_results(&project, cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.box_select_ended(window_point(panel, hit), cx);
        })
        .unwrap();

    assert_eq!(
        selected_nodes(cx),
        HashSet::from([node]),
        "the release fell back to the shape under the click"
    );
    assert_eq!(
        cx.update(|cx| crate::panels::layer_selection(cx).layers().to_vec()),
        vec![layers[1]],
        "and the layer selection followed it, so the next press picks inside it"
    );
    assert_eq!(
        cx.update(|cx| crate::panels::canvas_selection(cx).path),
        Some(NetworkPath::layer(comp_id, layers[1])),
        "the found layer's network is the one that opened"
    );
}

// -----------------------------------------------------------------------
// TOOLX-3: path point insertion and removal
// -----------------------------------------------------------------------

/// A curve with tangents on both ends: the shape a naive re-fit would
/// flatten, so it is the fixture the insertion has to preserve.
fn curved_path() -> Vec<PathPoint> {
    vec![
        PathPoint {
            p: Vec2(100.0, 100.0),
            in_tan: Vec2(-30.0, 0.0),
            out_tan: Vec2(60.0, -40.0),
        },
        PathPoint {
            p: Vec2(300.0, 200.0),
            in_tan: Vec2(-50.0, -70.0),
            out_tan: Vec2(20.0, 10.0),
        },
    ]
}

fn assert_on_curve(actual: (f32, f32), expected: (f32, f32), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-3 && (actual.1 - expected.1).abs() < 1e-3,
        "{what}: {actual:?} is not {expected:?}"
    );
}

/// Completion criterion: inserting a point does not change the shape of
/// the path.
///
/// Proved parametrically rather than by eye: splitting at `t` makes the
/// first new segment trace the original's `[0, t]` and the second its
/// `[t, 1]`, so every sample of the two halves has a matching sample on
/// the curve that was there before.
#[test]
fn inserting_a_point_does_not_move_the_curve() {
    let original = curved_path();
    let segment = path_segment(&original, 0, 1);
    // Exactly on the curve, half way along it — which is one of the hit
    // test's samples, so the split lands at t = 0.5.
    let split = 0.5;
    let pointer = cubic_at(&segment, split);

    let inserted =
        path_with_inserted_point(&original, false, pointer, 1.0).expect("a press on the curve");
    assert_eq!(inserted.len(), 3, "one point was added");
    assert_on_curve(
        (inserted[1].p.0, inserted[1].p.1),
        pointer,
        "the new anchor sits where the press landed",
    );
    assert_eq!(
        (inserted[0].p, inserted[2].p),
        (original[0].p, original[1].p),
        "the existing anchors did not move"
    );
    assert_eq!(
        (inserted[0].in_tan, inserted[2].out_tan),
        (original[0].in_tan, original[1].out_tan),
        "and neither did the tangents facing away from the split"
    );

    let halves = [
        (path_segment(&inserted, 0, 1), 0.0, split),
        (path_segment(&inserted, 1, 2), split, 1.0),
    ];
    for (half, start, end) in halves {
        for step in 0..=20 {
            let u = step as f32 / 20.0;
            assert_on_curve(
                cubic_at(&half, u),
                cubic_at(&segment, start + u * (end - start)),
                "the split traces the original curve",
            );
        }
    }
}

/// Completion criterion: removing a point leaves the tangents of the
/// points beside it alone, and a path that is only two points refuses.
#[test]
fn removing_a_point_keeps_the_neighbours_tangents() {
    let mut points = curved_path();
    points.insert(
        1,
        PathPoint {
            p: Vec2(200.0, 150.0),
            in_tan: Vec2(-11.0, -12.0),
            out_tan: Vec2(13.0, 14.0),
        },
    );

    let after = path_without_point(&points, 1).expect("a three-point path can spare one");
    assert_eq!(
        after,
        vec![points[0], points[2]],
        "the neighbours survive untouched, tangents included"
    );
    assert_eq!(
        path_without_point(&after, 0),
        None,
        "two points are the least a path can be"
    );
    assert_eq!(
        path_without_point(&points, 3),
        None,
        "and an index past the end removes nothing"
    );
}

/// The insertion goes where the closing segment is: between the last
/// anchor and the first, which is the end of the list.
#[test]
fn a_press_on_the_closing_segment_inserts_at_the_end() {
    let points = vec![
        corner_path_point((0.0, 0.0)),
        corner_path_point((100.0, 0.0)),
        corner_path_point((100.0, 100.0)),
    ];
    let pointer = (50.0, 50.0);

    assert_eq!(
        path_with_inserted_point(&points, false, pointer, 4.0),
        None,
        "an open path has no segment back to the start"
    );
    let inserted = path_with_inserted_point(&points, true, pointer, 4.0)
        .expect("the closing segment runs under the pointer");
    assert_eq!(inserted.len(), 4);
    assert_on_curve(
        (inserted[3].p.0, inserted[3].p.1),
        pointer,
        "the new point closes the path",
    );
}

/// A press within reach of both a point and the segment through it picks
/// the point: removal is what the pointer is over.
#[test]
fn a_press_picks_the_nearest_point_within_reach() {
    let points = vec![
        corner_path_point((0.0, 0.0)),
        corner_path_point((10.0, 0.0)),
        corner_path_point((100.0, 0.0)),
    ];
    assert_eq!(path_point_at(&points, (6.0, 0.0), 8.0), Some(1));
    assert_eq!(path_point_at(&points, (4.0, 0.0), 8.0), Some(0));
    assert_eq!(path_point_at(&points, (50.0, 0.0), 8.0), None);
}

/// `shell_setup` with the layer's network replaced by one
/// `shape.custom_path` node holding `points`, selected, under the Pen.
fn pen_path_setup(
    cx: &mut TestAppContext,
    points: Vec<PathPoint>,
) -> (
    WindowHandle<ViewerPanel>,
    Entity<ProjectState>,
    NetworkPath,
    NodeId,
) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    let node = custom_path_node(
        registry()
            .create_node("shape.custom_path", NodeId::next())
            .unwrap(),
        points,
        false,
    );
    let id = node.id;
    project.update(cx, |project, cx| {
        let graph = Graph::new().add_node(node).unwrap();
        let doc =
            ravel_ui::document::replace_network(project.document(cx), &network, graph).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    cx.update(|cx| {
        cx.set_global(tool_state(ravel_ui::ToolKind::Pen));
        crate::panels::set_canvas_selection(Some(network.clone()), HashSet::from([id]), cx);
    });
    (window, project, network, id)
}

fn committed_path(
    project: &Entity<ProjectState>,
    network: &NetworkPath,
    node: NodeId,
    cx: &mut TestAppContext,
) -> Vec<PathPoint> {
    project.read_with(cx, |project, cx| {
        let graph = ravel_ui::document::resolve_network(project.document(cx), network)
            .expect("the network");
        path_points(graph.node(node).expect("the path node"))
            .expect("a points parameter")
            .to_vec()
    })
}

fn network_node_count(
    project: &Entity<ProjectState>,
    network: &NetworkPath,
    cx: &mut TestAppContext,
) -> usize {
    project.read_with(cx, |project, cx| {
        ravel_ui::document::resolve_network(project.document(cx), network)
            .expect("the network")
            .nodes()
            .count()
    })
}

/// Completion criterion: the Pen inserts a point where it presses on the
/// path, and the whole edit is one undo step.
#[gpui::test]
fn the_pen_inserts_a_point_on_the_segment_in_one_undo_step(cx: &mut TestAppContext) {
    let original = curved_path();
    let (window, project, network, node) = pen_path_setup(cx, original.clone());
    let pointer = cubic_at(&path_segment(&original, 0, 1), 0.5);

    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, pointer, Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(
                panel.pen_session.is_none(),
                "a press on the path edits it instead of starting a new one"
            );
        })
        .unwrap();
    cx.run_until_parked();

    let inserted = committed_path(&project, &network, node, cx);
    assert_eq!(inserted.len(), 3, "the press inserted a point");
    assert_eq!(
        network_node_count(&project, &network, cx),
        1,
        "and created no second path node"
    );
    assert!(
        !project.update(cx, |project, cx| project.revert_document(cx)),
        "the click left no uncommitted preview behind — it is a committed \
         step, so a cancel belonging to some other gesture cannot throw it \
         away, and an unrelated commit cannot absorb it"
    );
    assert_eq!(
        committed_path(&project, &network, node, cx).len(),
        3,
        "the inserted point survives the cancel of nothing"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx),
        original,
        "one undo takes the whole insertion back"
    );
}

/// A tangent handle answers the press before the removal does.
///
/// `PathEditOverlay` draws a tangent's mark at `anchor + tangent`, so an
/// arm shorter than the 8px grab radius puts two marks inside one radius.
/// The press has to reach the arm — otherwise every attempt to bend the
/// curve at such a point would delete the point instead.
#[gpui::test]
fn a_press_on_a_tangent_bends_the_curve_instead_of_removing_the_point(cx: &mut TestAppContext) {
    let original = vec![
        // A 3-unit arm: its handle sits well inside the anchor's radius.
        PathPoint {
            p: Vec2(100.0, 100.0),
            in_tan: Vec2(-3.0, 0.0),
            out_tan: Vec2(3.0, 0.0),
        },
        corner_path_point((300.0, 100.0)),
        corner_path_point((300.0, 300.0)),
    ];
    let (window, project, network, node) = pen_path_setup(cx, original.clone());

    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (103.0, 100.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(
                panel.handle_drag.is_some(),
                "the tangent's own handle took the press"
            );
            // Which arm is a property of the registry's hit test (the
            // first handle in range wins, not the nearest), and both arms
            // of this point are in range. Either is a bend, which is what
            // this press must not turn into a removal.
            assert!(
                matches!(
                    panel
                        .handle_drag
                        .as_ref()
                        .and_then(|drag| drag.handle.id.path_handle_kind()),
                    Some(PathHandleKind::InTangent | PathHandleKind::OutTangent)
                ),
                "and what it grabbed is an arm, not the anchor"
            );
            panel.handle_drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx),
        original,
        "the point the arm belongs to is still there, untouched"
    );

    // The corner point has no arms, so it draws no tangent handle: the
    // press on it is the removal it has always been.
    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (300.0, 100.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx),
        vec![original[0], original[2]],
        "an anchor press still removes the point"
    );
}

/// The fallback picks out of what is **on screen**: a muted layer, and a
/// layer left out by another layer's solo, are not candidates.
///
/// The rule is the compositor's own (`Composition::composites`), so this
/// pins the agreement rather than a second copy of it.
#[gpui::test]
fn the_fallback_skips_layers_that_do_not_composite(cx: &mut TestAppContext) {
    let (window, project, comp_id, layers) = multi_layer_setup(cx);
    let node = project.read_with(cx, |project, cx| {
        only_node(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layers[1])
                .unwrap(),
        )
    });
    // No network open, so a press on empty space sweeps layers — and a
    // release without travel falls back. (140, 0) is inside the second
    // layer's bbox only.
    let hit = (140.0, 0.0);
    let click = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            crate::panels::clear_layer_selection(cx);
            crate::panels::set_canvas_selection(None, HashSet::new(), cx);
        });
        window
            .update(cx, |panel, _window, cx| {
                let press = press_comp(panel, hit, Modifiers::default());
                panel.left_mouse_down(&press, cx);
                assert!(panel.box_select.is_some(), "the press grabbed nothing");
            })
            .unwrap();
        // The press posted a request, and with no worker that clears the
        // snapshot the fallback reads its bboxes from.
        publish_geometry_results(&project, cx);
        window
            .update(cx, |panel, _window, cx| {
                panel.box_select_ended(window_point(panel, hit), cx);
            })
            .unwrap();
        selected_nodes(cx)
    };

    assert_eq!(
        click(cx),
        HashSet::from([node]),
        "the visible layer's shape is picked"
    );

    for (label, mutate) in [
        (
            "muted",
            (|layer: &mut Layer| layer.muted = true) as fn(&mut Layer),
        ),
        ("left out by another layer's solo", |layer: &mut Layer| {
            layer.solo = false
        }),
    ] {
        let (window_layer, other) = (layers[1], layers[0]);
        project.update(cx, |project, cx| {
            let mut doc = ravel_ui::document::update_layer(
                project.document(cx),
                comp_id,
                window_layer,
                |layer| {
                    layer.muted = false;
                    layer.solo = false;
                    mutate(layer);
                },
            )
            .unwrap();
            // The solo case needs someone else soloed; the mute case must
            // not have one.
            doc = ravel_ui::document::update_layer(&doc, comp_id, other, |layer| {
                layer.solo = label.starts_with("left out");
            })
            .unwrap();
            project.commit_document(doc, InvalidationHint::Structural, cx);
        });
        cx.run_until_parked();
        assert!(
            click(cx).is_empty(),
            "a layer {label} is not on screen, so it cannot be picked"
        );
    }
}

/// Completion criterion: the Pen removes the point it presses on, and the
/// press is still taken when the path cannot spare one — a refusal must
/// not fall through to "start a new path here".
#[gpui::test]
fn the_pen_removes_the_point_it_presses(cx: &mut TestAppContext) {
    let mut original = curved_path();
    original.insert(
        1,
        PathPoint {
            p: Vec2(200.0, 150.0),
            in_tan: Vec2(-11.0, -12.0),
            out_tan: Vec2(13.0, 14.0),
        },
    );
    let (window, project, network, node) = pen_path_setup(cx, original.clone());

    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (200.0, 150.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx),
        vec![original[0], original[2]],
        "the pressed point is gone and its neighbours are untouched"
    );

    // The path is down to two points: the next press on one of them is
    // refused, and swallowed.
    window
        .update(cx, |panel, _window, cx| {
            let press = press_comp(panel, (100.0, 100.0), Modifiers::default());
            panel.left_mouse_down(&press, cx);
            assert!(panel.pen_session.is_none(), "and starts no new path");
            assert!(
                panel.handle_drag.is_none(),
                "the refusal consumes the press: it must not fall through                      to the anchor's own handle drag"
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx).len(),
        2,
        "a two-point path keeps both"
    );
    assert_eq!(
        network_node_count(&project, &network, cx),
        1,
        "and the refused press created nothing"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        committed_path(&project, &network, node, cx),
        original,
        "one undo takes the whole removal back"
    );
}

// -----------------------------------------------------------------------
// Selection ownership (invariant 1, `MED-APP-05`)
// -----------------------------------------------------------------------

/// Invariant 1: the Viewer owns the canvas selection, not the Properties
/// subject.
///
/// **What this test drops**: the ownership guard in
/// [`crate::panels::publish_node_properties_target`]. Publish `Empty`
/// unconditionally — the way this panel used to — and a Select-tool click
/// on empty canvas blanks the Properties panel while the Timeline's layer
/// is still selected.
#[gpui::test]
fn an_empty_canvas_selection_leaves_a_foreign_properties_target(cx: &mut TestAppContext) {
    let (_window, _project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);

    // The Timeline's own publisher puts the layer on screen.
    cx.update(crate::panels::publish_layer_properties_target);
    cx.update(|cx| {
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Layer { layer_id, .. } if *layer_id == layer
            ),
            "the fixture starts with the layer as the Properties subject"
        );
    });

    // A click on empty canvas: the Viewer's selection empties.
    cx.update(|cx| ViewerPanel::publish_selection(network.clone(), HashSet::new(), cx));
    cx.update(|cx| {
        assert!(
            crate::panels::canvas_selection(cx).nodes.is_empty(),
            "the canvas selection — which this panel does own — is empty"
        );
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Layer { layer_id, .. } if *layer_id == layer
            ),
            "the layer target belongs to the layer selection and stands"
        );
    });
}

/// The other half of invariant 1: the guard withdraws what the node
/// selection *does* own, so emptying the selection after a node click
/// clears the panel instead of leaving a stale node on screen.
///
/// **What this test drops**: the `Empty` write in
/// [`crate::panels::publish_node_properties_target`]. Return early for
/// every empty selection and the withdrawn node stays the subject.
#[gpui::test]
fn an_empty_canvas_selection_withdraws_its_own_properties_target(cx: &mut TestAppContext) {
    let (_window, _project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    let node = ravel_core::id::NodeId::next();

    cx.update(|cx| {
        ViewerPanel::publish_selection(network.clone(), HashSet::from([node]), cx);
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Nodes { ids, .. } if ids == &[node]
            ),
            "a node click publishes this panel's own subject"
        );
        ViewerPanel::publish_selection(network.clone(), HashSet::new(), cx);
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Empty
            ),
            "and emptying the selection withdraws it"
        );
    });
}

#[gpui::test]
fn stale_shape_drag_clears_on_external_delete_and_skips_noop_commit(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer) = shell_setup(cx);
    let network = NetworkPath::layer(comp_id, layer);
    let phantom_node = ravel_core::id::NodeId::next();
    let doc_snap = project.read_with(cx, |project, cx| project.document(cx).clone());

    let rev_before = project.read_with(cx, |project, cx| {
        project.document_entity().read(cx).revision()
    });
    // Arm a `shape_drag` pointing at a node that has been deleted externally.
    window
        .update(cx, |panel, _window, cx| {
            panel.shape_drag = Some(ShapeDrag {
                kind: ShapeDrawKind::Rect,
                start: (0.0, 0.0),
                original_document: doc_snap.clone(),
                previous_selection: crate::panels::canvas_selection(cx),
                snap_lines: SnapLines::default(),
                created: Some(CreatedShape {
                    network: network.clone(),
                    node: phantom_node,
                    geo: DragGeometry {
                        center: (0.0, 0.0),
                        half: (50.0, 50.0),
                    },
                }),
            });
            // Ending the drag when the target node no longer exists must not
            // push a no-op undo step (`LOW-APP-10`).
            panel.shape_ended(cx);
        })
        .unwrap();
    let rev_after = project.read_with(cx, |project, cx| {
        project.document_entity().read(cx).revision()
    });
    assert_eq!(
        rev_after, rev_before,
        "shape_ended on an externally deleted node must not record an undo step"
    );

    // Selection change also clears stale `shape_drag` (`LOW-APP-10`).
    window
        .update(cx, |panel, _window, cx| {
            panel.shape_drag = Some(ShapeDrag {
                kind: ShapeDrawKind::Rect,
                start: (0.0, 0.0),
                original_document: doc_snap.clone(),
                previous_selection: crate::panels::canvas_selection(cx),
                snap_lines: SnapLines::default(),
                created: Some(CreatedShape {
                    network: network.clone(),
                    node: phantom_node,
                    geo: DragGeometry {
                        center: (0.0, 0.0),
                        half: (50.0, 50.0),
                    },
                }),
            });
            crate::panels::set_canvas_selection(Some(network.clone()), HashSet::new(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .read_with(cx, |panel, _| {
            assert!(
                panel.shape_drag.is_none(),
                "selection_sub must clear a stale shape_drag whose node disappeared"
            );
        })
        .unwrap();
}
