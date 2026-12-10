// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shape generation node processors.
//!
//! Each processor outputs a [`Geometry`] containing a single closed path
//! primitive built from the shape's point positions.

use std::f32::consts::PI;
use std::sync::Arc;

use ravel_core::eval::{EvalContext, EvalScope, NodeProcessor, ResolvedParams};
use ravel_core::graph::Node;
use ravel_core::registry::{SIZING_AUTO, SIZING_FIXED, SIZING_PARAM, comp_frame_rect, mode_param};
use ravel_core::types::{NodeData, Vec2};
use ravel_geometry::{AttributeArray, Geometry, Primitive, names};

// ---------------------------------------------------------------------------
// Rectangle
// ---------------------------------------------------------------------------

pub struct RectProcessor;

impl RectProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for RectProcessor {
    fn process(
        &self,
        node: &Node,
        ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        // The mode comes off the node through `mode_param`, the same mouth the
        // registry declaration reads, so the Properties row and this processor
        // can never disagree about which rows are inert. `SIZING_FIXED` is the
        // fallback, not merely the template's seed: a rectangle saved before
        // `sizing` existed arrives without the parameter, and reading that
        // absence as `auto` would turn every stored board into a full-frame
        // one.
        let ([center_x, center_y], width, height) =
            if mode_param(node, SIZING_PARAM).unwrap_or(SIZING_FIXED) == SIZING_AUTO {
                let rect = comp_frame_rect(ctx.comp_resolution);
                (rect.center, rect.width, rect.height)
            } else {
                (
                    params.vec2_or("center", [0.0, 0.0]),
                    params.f32_or("width", 100.0),
                    params.f32_or("height", 100.0),
                )
            };

        let hw = width / 2.0;
        let hh = height / 2.0;

        let points = vec![
            Vec2(center_x - hw, center_y - hh),
            Vec2(center_x + hw, center_y - hh),
            Vec2(center_x + hw, center_y + hh),
            Vec2(center_x - hw, center_y + hh),
        ];

        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2(center_x, center_y)]),
        )?;
        geo.push_primitive(Primitive::Path {
            verts: 0..4,
            closed: true,
        });
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Ellipse (polyline approximation)
// ---------------------------------------------------------------------------

const DEFAULT_ELLIPSE_SEGMENTS: i32 = 32;

pub struct EllipseProcessor;

impl EllipseProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for EllipseProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let [center_x, center_y] = params.vec2_or("center", [0.0, 0.0]);
        let [radius_x, radius_y] = params.vec2_or("radius", [50.0, 50.0]);
        let segments = params.i32_or("segments", DEFAULT_ELLIPSE_SEGMENTS);

        let n = segments.max(3) as usize;
        let mut points = Vec::with_capacity(n);

        for i in 0..n {
            let angle = 2.0 * PI * i as f32 / n as f32;
            points.push(Vec2(
                center_x + radius_x * angle.cos(),
                center_y + radius_y * angle.sin(),
            ));
        }

        let count = points.len();
        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2(center_x, center_y)]),
        )?;
        geo.push_primitive(Primitive::Path {
            verts: 0..count,
            closed: true,
        });
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Regular polygon
// ---------------------------------------------------------------------------

pub struct PolygonProcessor;

impl PolygonProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for PolygonProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let [center_x, center_y] = params.vec2_or("center", [0.0, 0.0]);
        let radius = params.f32_or("radius", 50.0);
        let sides = params.i32_or("sides", 6);

        let n = sides.max(3) as usize;
        let mut points = Vec::with_capacity(n);

        let offset = -PI / 2.0;
        for i in 0..n {
            let angle = offset + 2.0 * PI * i as f32 / n as f32;
            points.push(Vec2(
                center_x + radius * angle.cos(),
                center_y + radius * angle.sin(),
            ));
        }

        let count = points.len();
        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2(center_x, center_y)]),
        )?;
        geo.push_primitive(Primitive::Path {
            verts: 0..count,
            closed: true,
        });
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Star
// ---------------------------------------------------------------------------

pub struct StarProcessor;

impl StarProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for StarProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let [center_x, center_y] = params.vec2_or("center", [0.0, 0.0]);
        let outer_radius = params.f32_or("outer_radius", 50.0);
        let inner_radius = params.f32_or("inner_radius", 25.0);
        let point_count = params.i32_or("points", 5);

        let n = point_count.max(3) as usize;
        let total = n * 2;
        let mut points = Vec::with_capacity(total);

        let offset = -PI / 2.0;
        for i in 0..total {
            let angle = offset + 2.0 * PI * i as f32 / total as f32;
            let radius = if i % 2 == 0 {
                outer_radius
            } else {
                inner_radius
            };
            points.push(Vec2(
                center_x + radius * angle.cos(),
                center_y + radius * angle.sin(),
            ));
        }

        let count = points.len();
        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2(center_x, center_y)]),
        )?;
        geo.push_primitive(Primitive::Path {
            verts: 0..count,
            closed: true,
        });
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Line
// ---------------------------------------------------------------------------

pub struct LineProcessor;

impl LineProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for LineProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let [start_x, start_y] = params.vec2_or("start", [-50.0, 0.0]);
        let [end_x, end_y] = params.vec2_or("end", [50.0, 0.0]);
        // Edges, not points: `segments` edges carry `segments + 1` points.
        let segments = params.i32_or("segments", 1).max(1) as usize;

        let points = (0..=segments)
            .map(|step| {
                let t = step as f32 / segments as f32;
                Vec2(
                    start_x + (end_x - start_x) * t,
                    start_y + (end_y - start_y) * t,
                )
            })
            .collect::<Vec<_>>();

        // A degenerate line (start == end) still emits its points and its
        // primitive: collapsing it to nothing would make an animated endpoint
        // pop in and out of existence at the crossing frame.
        let count = points.len();
        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2((start_x + end_x) * 0.5, (start_y + end_y) * 0.5)]),
        )?;
        geo.push_primitive(Primitive::Path {
            verts: 0..count,
            closed: false,
        });
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Grid lines
// ---------------------------------------------------------------------------

pub struct GridProcessor;

impl GridProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GridProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let [center_x, center_y] = params.vec2_or("center", [0.0, 0.0]);
        let [width, height] = params.vec2_or("size", [100.0, 100.0]);
        // Two is the smallest lattice that has an interior: one row and one
        // column would each be a single-point "line".
        let rows = params.i32_or("rows", 3).max(2) as usize;
        let columns = params.i32_or("columns", 3).max(2) as usize;

        let x_at =
            |column: usize| center_x - width * 0.5 + width * column as f32 / (columns - 1) as f32;
        let y_at = |row: usize| center_y - height * 0.5 + height * row as f32 / (rows - 1) as f32;

        // A path primitive spans a *contiguous* run of points, so the row and
        // column lines cannot share the lattice intersections: each line owns
        // its own points. `rows + columns` primitives, `2 * rows * columns`
        // points.
        let mut points = Vec::with_capacity(rows * columns * 2);
        let mut primitives = Vec::with_capacity(rows + columns);
        for row in 0..rows {
            let start = points.len();
            points.extend((0..columns).map(|column| Vec2(x_at(column), y_at(row))));
            primitives.push(start..points.len());
        }
        for column in 0..columns {
            let start = points.len();
            points.extend((0..rows).map(|row| Vec2(x_at(column), y_at(row))));
            primitives.push(start..points.len());
        }

        let mut geo = Geometry::from_points(points);
        geo.detail_mut().insert(
            names::ANCHOR,
            AttributeArray::Vec2(vec![Vec2(center_x, center_y)]),
        )?;
        for verts in primitives {
            geo.push_primitive(Primitive::Path {
                verts,
                closed: false,
            });
        }
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Custom path (pen tool, REQ-UI-011)
// ---------------------------------------------------------------------------

pub struct CustomPathProcessor;

impl CustomPathProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for CustomPathProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let points = params.path_points(crate::keys::PARAM_POINTS).unwrap_or(&[]);
        let closed = params.bool_or(crate::keys::PARAM_CLOSED, false);

        let mut geo = Geometry::from_points(points.iter().map(|point| point.p).collect());
        if let Some((first, rest)) = points.split_first() {
            geo.points_mut().insert(
                names::IN_TAN,
                AttributeArray::Vec2(points.iter().map(|point| point.in_tan).collect()),
            )?;
            geo.points_mut().insert(
                names::OUT_TAN,
                AttributeArray::Vec2(points.iter().map(|point| point.out_tan).collect()),
            )?;
            // The detail anchor tracks the control points' bbox center,
            // matching the convention of the parametric shapes.
            let (mut min, mut max) = ((first.p.0, first.p.1), (first.p.0, first.p.1));
            for point in rest {
                min.0 = min.0.min(point.p.0);
                min.1 = min.1.min(point.p.1);
                max.0 = max.0.max(point.p.0);
                max.1 = max.1.max(point.p.1);
            }
            geo.detail_mut().insert(
                names::ANCHOR,
                AttributeArray::Vec2(vec![Vec2((min.0 + max.0) * 0.5, (min.1 + max.1) * 0.5)]),
            )?;
        }
        // A single loose point renders as a point sprite; a path needs two.
        if points.len() >= 2 {
            geo.push_primitive(Primitive::Path {
                verts: 0..points.len(),
                closed,
            });
        }
        Ok(Arc::new(geo))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::eval::Evaluator;
    use ravel_core::graph::{Graph, ParameterValue};
    use ravel_core::id::NodeId;
    use ravel_core::types::FrameRate;

    fn ctx() -> EvalContext {
        EvalContext::new(0, FrameRate::new(30, 1), (100, 100))
    }

    fn run(node: &Node, proc: Arc<dyn NodeProcessor>) -> Geometry {
        run_at(node, proc, &ctx())
    }

    fn run_at(node: &Node, proc: Arc<dyn NodeProcessor>, ctx: &EvalContext) -> Geometry {
        let graph = Graph::new().add_node(node.clone()).unwrap();
        let mut ev = Evaluator::new();
        ev.register(node.id, proc);
        let out = ev.evaluate(&graph, node.id, ctx).unwrap();
        out.downcast_ref::<Geometry>().unwrap().clone()
    }

    fn point_positions(geo: &Geometry) -> Vec<Vec2> {
        geo.positions(ravel_geometry::Domain::Point)
            .expect("a P column")
            .expect("a position column")
            .planar()
            .expect("2D positions")
            .to_vec()
    }

    fn bounds_of(geo: &Geometry) -> (f32, f32, f32, f32) {
        let b = <Geometry as ravel_core::types::GeometricData>::bounds(geo);
        (b.x, b.y, b.width, b.height)
    }

    fn make_node(type_key: &str, params: &[(&str, ParameterValue)]) -> Node {
        let mut node = Node::new(NodeId::new(1), type_key);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        node
    }

    // -- Rect ---------------------------------------------------------------

    #[test]
    fn rect_point_count_and_closed() {
        let node = make_node("shape.rect", &[]);
        let geo = run(&node, Arc::new(RectProcessor::from_node(&node)));
        assert_eq!(geo.point_count(), 4);
        assert_eq!(geo.primitive_count(), 1);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: true, .. }
        ));
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn rect_bounding_box() {
        let node = make_node(
            "shape.rect",
            &[
                ("center", ParameterValue::vec2(50.0, 50.0)),
                ("width", ParameterValue::Float(40.0)),
                ("height", ParameterValue::Float(20.0)),
            ],
        );
        let geo = run(&node, Arc::new(RectProcessor::from_node(&node)));
        let (x, y, w, h) = bounds_of(&geo);
        assert!((x - 30.0).abs() < 1e-5);
        assert!((y - 40.0).abs() < 1e-5);
        assert!((w - 40.0).abs() < 1e-5);
        assert!((h - 20.0).abs() < 1e-5);
    }

    /// `auto` has to reproduce `net.in`'s base quad **vertex for vertex**,
    /// not merely a rectangle of the same size: a Solid layer moves from
    /// that port onto this node, and a half-pixel difference in the centre
    /// would move every existing Solid.
    #[test]
    fn rect_auto_sizing_reproduces_the_base_quad() {
        let node = make_node(
            "shape.rect",
            &[(
                "sizing",
                ParameterValue::String(ravel_core::registry::SIZING_AUTO.into()),
            )],
        );
        let ctx = EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080));
        let geo = run_at(&node, Arc::new(RectProcessor::from_node(&node)), &ctx);
        assert_eq!(
            point_positions(&geo),
            point_positions(&crate::net::base_quad(ctx.comp_resolution)),
        );
    }

    /// The stored `center` / `width` / `height` are inert under `auto`: the
    /// row is read-only in the panel, and the processor has to agree.
    #[test]
    fn rect_auto_sizing_ignores_the_stored_rectangle_and_follows_the_resolution() {
        let node = make_node(
            "shape.rect",
            &[
                (
                    "sizing",
                    ParameterValue::String(ravel_core::registry::SIZING_AUTO.into()),
                ),
                ("center", ParameterValue::vec2(7.0, 9.0)),
                ("width", ParameterValue::Float(40.0)),
                ("height", ParameterValue::Float(20.0)),
            ],
        );
        let proc = Arc::new(RectProcessor::from_node(&node));
        let wide = run_at(
            &node,
            proc.clone(),
            &EvalContext::new(0, FrameRate::new(30, 1), (800, 600)),
        );
        assert_eq!(bounds_of(&wide), (0.0, 0.0, 800.0, 600.0));
        let tall = run_at(
            &node,
            proc,
            &EvalContext::new(0, FrameRate::new(30, 1), (400, 900)),
        );
        assert_eq!(bounds_of(&tall), (0.0, 0.0, 400.0, 900.0));
    }

    /// A rectangle stored before `sizing` existed loads without the
    /// parameter. It keeps its own board — reading the absence as `auto`
    /// would turn every saved shape into a full-frame one.
    #[test]
    fn rect_without_a_sizing_parameter_keeps_its_stored_rectangle() {
        let node = make_node(
            "shape.rect",
            &[
                ("center", ParameterValue::vec2(50.0, 50.0)),
                ("width", ParameterValue::Float(40.0)),
                ("height", ParameterValue::Float(20.0)),
            ],
        );
        assert!(node.parameters.iter().all(|p| p.key != "sizing"));
        let geo = run(&node, Arc::new(RectProcessor::from_node(&node)));
        assert_eq!(bounds_of(&geo), (30.0, 40.0, 40.0, 20.0));
    }

    /// An **animated** mode decides nothing. The Properties row cannot sample
    /// a step curve, so if this processor did, the three rows would look
    /// editable at a frame where the node was ignoring them (UX invariant 6).
    /// Both readers go through `mode_param`, so both read this as `fixed`.
    #[test]
    fn rect_ignores_an_animated_sizing_and_keeps_its_rectangle() {
        let mut steps =
            ravel_core::animation::StepCurve::new(ravel_core::registry::SIZING_AUTO.to_string());
        steps.insert(0, ravel_core::registry::SIZING_AUTO.to_string());
        let node = make_node(
            "shape.rect",
            &[
                ("sizing", ParameterValue::StringSteps(steps)),
                ("center", ParameterValue::vec2(50.0, 50.0)),
                ("width", ParameterValue::Float(40.0)),
                ("height", ParameterValue::Float(20.0)),
            ],
        );
        let geo = run_at(
            &node,
            Arc::new(RectProcessor::from_node(&node)),
            &EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080)),
        );
        assert_eq!(bounds_of(&geo), (30.0, 40.0, 40.0, 20.0));
    }

    /// And the explicit `fixed` spelling means the same thing as its
    /// absence.
    #[test]
    fn rect_fixed_sizing_uses_the_stored_rectangle() {
        let node = make_node(
            "shape.rect",
            &[
                (
                    "sizing",
                    ParameterValue::String(ravel_core::registry::SIZING_FIXED.into()),
                ),
                ("center", ParameterValue::vec2(50.0, 50.0)),
                ("width", ParameterValue::Float(40.0)),
                ("height", ParameterValue::Float(20.0)),
            ],
        );
        let geo = run_at(
            &node,
            Arc::new(RectProcessor::from_node(&node)),
            &EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080)),
        );
        assert_eq!(bounds_of(&geo), (30.0, 40.0, 40.0, 20.0));
    }

    // -- Ellipse ------------------------------------------------------------

    #[test]
    fn ellipse_point_count_and_closed() {
        let node = make_node("shape.ellipse", &[("segments", ParameterValue::Int(16))]);
        let geo = run(&node, Arc::new(EllipseProcessor::from_node(&node)));
        assert_eq!(geo.point_count(), 16);
        assert_eq!(geo.primitive_count(), 1);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: true, .. }
        ));
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn ellipse_bounding_box_approximation() {
        let node = make_node(
            "shape.ellipse",
            &[
                ("radius", ParameterValue::vec2(30.0, 20.0)),
                ("segments", ParameterValue::Int(64)),
            ],
        );
        let geo = run(&node, Arc::new(EllipseProcessor::from_node(&node)));
        let (x, y, w, h) = bounds_of(&geo);
        assert!((x + 30.0).abs() < 0.5);
        assert!((y + 20.0).abs() < 0.5);
        assert!((w - 60.0).abs() < 1.0);
        assert!((h - 40.0).abs() < 1.0);
    }

    #[test]
    fn ellipse_clamps_minimum_segments() {
        let node = make_node("shape.ellipse", &[("segments", ParameterValue::Int(1))]);
        let geo = run(&node, Arc::new(EllipseProcessor::from_node(&node)));
        assert!(geo.point_count() >= 3);
    }

    // -- Polygon ------------------------------------------------------------

    #[test]
    fn polygon_hexagon() {
        let node = make_node(
            "shape.polygon",
            &[
                ("radius", ParameterValue::Float(50.0)),
                ("sides", ParameterValue::Int(6)),
            ],
        );
        let geo = run(&node, Arc::new(PolygonProcessor::from_node(&node)));
        assert_eq!(geo.point_count(), 6);
        assert_eq!(geo.primitive_count(), 1);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: true, .. }
        ));
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn polygon_bounding_box() {
        let node = make_node(
            "shape.polygon",
            &[
                ("radius", ParameterValue::Float(40.0)),
                ("sides", ParameterValue::Int(4)),
            ],
        );
        let geo = run(&node, Arc::new(PolygonProcessor::from_node(&node)));
        let (x, y, w, h) = bounds_of(&geo);
        // 4-sided polygon starting at -PI/2: vertices at (0,-40),(40,0),(0,40),(-40,0)
        assert!((x + 40.0).abs() < 1e-4);
        assert!((y + 40.0).abs() < 1e-4);
        assert!((w - 80.0).abs() < 1e-3);
        assert!((h - 80.0).abs() < 1e-3);
    }

    // -- Star ---------------------------------------------------------------

    #[test]
    fn star_point_count() {
        let node = make_node("shape.star", &[("points", ParameterValue::Int(5))]);
        let geo = run(&node, Arc::new(StarProcessor::from_node(&node)));
        assert_eq!(geo.point_count(), 10);
        assert_eq!(geo.primitive_count(), 1);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: true, .. }
        ));
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn star_bounding_box_bounded_by_outer_radius() {
        let node = make_node(
            "shape.star",
            &[
                ("outer_radius", ParameterValue::Float(60.0)),
                ("inner_radius", ParameterValue::Float(30.0)),
                ("points", ParameterValue::Int(5)),
            ],
        );
        let geo = run(&node, Arc::new(StarProcessor::from_node(&node)));
        let (x, y, w, h) = bounds_of(&geo);
        assert!(x >= -60.0 - 1e-4 && y >= -60.0 - 1e-4);
        assert!(w <= 120.0 + 1e-3 && h <= 120.0 + 1e-3);
    }

    // -- Line ---------------------------------------------------------------

    fn line(params: &[(&str, ParameterValue)]) -> Geometry {
        let node = make_node("shape.line", params);
        run(&node, Arc::new(LineProcessor::from_node(&node)))
    }

    /// `segments` counts edges: one segment is the two endpoints, `n`
    /// segments add the `n - 1` intermediate points `field.apply` modulates.
    #[test]
    fn line_point_count_follows_segments() {
        for (segments, expected) in [(1, 2), (2, 3), (5, 6)] {
            let geo = line(&[("segments", ParameterValue::Int(segments))]);
            assert_eq!(geo.point_count(), expected, "segments = {segments}");
            assert_eq!(geo.primitive_count(), 1);
            assert!(matches!(
                geo.primitives()[0],
                Primitive::Path { closed: false, .. }
            ));
            assert!(geo.validate().is_ok());
        }
    }

    #[test]
    fn line_spaces_intermediate_points_evenly() {
        let geo = line(&[
            ("start", ParameterValue::vec2(0.0, 0.0)),
            ("end", ParameterValue::vec2(10.0, 20.0)),
            ("segments", ParameterValue::Int(2)),
        ]);
        let positions = geo
            .points()
            .get(names::P)
            .and_then(|c| c.as_vec2(names::P).ok())
            .unwrap();
        assert_eq!(
            positions,
            [Vec2(0.0, 0.0), Vec2(5.0, 10.0), Vec2(10.0, 20.0)]
        );
    }

    /// A zero-length line is a valid frame of an animated endpoint, not an
    /// error: it keeps its points and its primitive.
    #[test]
    fn line_accepts_a_degenerate_start_equal_to_end() {
        let geo = line(&[
            ("start", ParameterValue::vec2(7.0, -3.0)),
            ("end", ParameterValue::vec2(7.0, -3.0)),
            ("segments", ParameterValue::Int(3)),
        ]);
        assert_eq!(geo.point_count(), 4);
        assert_eq!(geo.primitive_count(), 1);
        assert!(geo.validate().is_ok());
        let positions = geo
            .points()
            .get(names::P)
            .and_then(|c| c.as_vec2(names::P).ok())
            .unwrap();
        assert!(positions.iter().all(|p| *p == Vec2(7.0, -3.0)));
    }

    #[test]
    fn line_clamps_segments_below_one() {
        let geo = line(&[("segments", ParameterValue::Int(0))]);
        assert_eq!(geo.point_count(), 2);
    }

    // -- Grid lines ---------------------------------------------------------

    fn grid(params: &[(&str, ParameterValue)]) -> Geometry {
        let node = make_node("shape.grid", params);
        run(&node, Arc::new(GridProcessor::from_node(&node)))
    }

    /// `rows` horizontal lines plus `columns` vertical ones. The lines cannot
    /// share the lattice intersections (a path spans a contiguous vertex
    /// run), so the point count is `2 * rows * columns`.
    #[test]
    fn grid_primitive_count_is_rows_plus_columns() {
        for (rows, columns) in [(2, 2), (3, 4), (5, 2)] {
            let geo = grid(&[
                ("rows", ParameterValue::Int(rows)),
                ("columns", ParameterValue::Int(columns)),
            ]);
            assert_eq!(
                geo.primitive_count(),
                (rows + columns) as usize,
                "{rows}x{columns}"
            );
            assert_eq!(
                geo.point_count(),
                2 * (rows * columns) as usize,
                "{rows}x{columns}"
            );
            assert!(
                geo.primitives()
                    .iter()
                    .all(|primitive| matches!(primitive, Primitive::Path { closed: false, .. }))
            );
            assert!(geo.validate().is_ok());
        }
    }

    #[test]
    fn grid_spans_its_size_around_its_center() {
        let geo = grid(&[
            ("center", ParameterValue::vec2(10.0, 20.0)),
            ("size", ParameterValue::vec2(40.0, 60.0)),
            ("rows", ParameterValue::Int(3)),
            ("columns", ParameterValue::Int(3)),
        ]);
        let (x, y, w, h) = bounds_of(&geo);
        assert!((x + 10.0).abs() < 1e-5);
        assert!((y + 10.0).abs() < 1e-5);
        assert!((w - 40.0).abs() < 1e-5);
        assert!((h - 60.0).abs() < 1e-5);
    }

    #[test]
    fn grid_clamps_counts_below_two() {
        let geo = grid(&[
            ("rows", ParameterValue::Int(1)),
            ("columns", ParameterValue::Int(0)),
        ]);
        assert_eq!(geo.primitive_count(), 4);
        assert_eq!(geo.point_count(), 8);
    }

    // -- Custom path --------------------------------------------------------

    use ravel_core::graph::PathPoint;

    fn path_point(p: (f32, f32), in_tan: (f32, f32), out_tan: (f32, f32)) -> PathPoint {
        PathPoint {
            p: Vec2(p.0, p.1),
            in_tan: Vec2(in_tan.0, in_tan.1),
            out_tan: Vec2(out_tan.0, out_tan.1),
        }
    }

    fn run_custom_path(points: Vec<PathPoint>, closed: bool) -> Geometry {
        let node = make_node(
            "shape.custom_path",
            &[
                ("points", ParameterValue::PathPoints(points)),
                ("closed", ParameterValue::Bool(closed)),
            ],
        );
        run(&node, Arc::new(CustomPathProcessor::from_node(&node)))
    }

    #[test]
    fn custom_path_is_empty_by_default() {
        let node = make_node("shape.custom_path", &[]);
        let geo = run(&node, Arc::new(CustomPathProcessor::from_node(&node)));
        assert_eq!(geo.point_count(), 0);
        assert_eq!(geo.primitive_count(), 0);
        assert!(geo.detail().get(names::ANCHOR).is_none());
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn custom_path_emits_positions_and_tangent_attributes() {
        let points = vec![
            path_point((0.0, 0.0), (0.0, 0.0), (10.0, 20.0)),
            path_point((50.0, 40.0), (-5.0, -10.0), (0.0, 0.0)),
        ];
        let geo = run_custom_path(points.clone(), false);
        assert_eq!(geo.point_count(), 2);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: false, .. }
        ));
        let column = |name: &str| {
            geo.points()
                .get(name)
                .and_then(|c| c.as_vec2(name).ok())
                .unwrap()
        };
        let positions = column(names::P);
        assert_eq!(positions, [Vec2(0.0, 0.0), Vec2(50.0, 40.0)]);
        let in_tans = column(names::IN_TAN);
        assert_eq!(in_tans, [Vec2(0.0, 0.0), Vec2(-5.0, -10.0)]);
        let out_tans = column(names::OUT_TAN);
        assert_eq!(out_tans, [Vec2(10.0, 20.0), Vec2(0.0, 0.0)]);
        // Anchor = control-point bbox center.
        let anchor = geo
            .detail()
            .get(names::ANCHOR)
            .and_then(|c| c.as_vec2(names::ANCHOR).ok())
            .unwrap();
        assert_eq!(anchor, [Vec2(25.0, 20.0)]);
        assert!(geo.validate().is_ok());
    }

    #[test]
    fn custom_path_closed_flag_reaches_the_primitive() {
        let points = vec![
            path_point((0.0, 0.0), (0.0, 0.0), (0.0, 0.0)),
            path_point((10.0, 0.0), (0.0, 0.0), (0.0, 0.0)),
            path_point((10.0, 10.0), (0.0, 0.0), (0.0, 0.0)),
        ];
        let geo = run_custom_path(points, true);
        assert!(matches!(
            geo.primitives()[0],
            Primitive::Path { closed: true, .. }
        ));
    }

    #[test]
    fn custom_path_single_point_stays_a_loose_point() {
        let geo = run_custom_path(vec![path_point((5.0, 5.0), (0.0, 0.0), (0.0, 0.0))], false);
        assert_eq!(geo.point_count(), 1);
        assert_eq!(geo.primitive_count(), 0);
    }

    #[test]
    fn generated_shapes_set_anchor_to_their_center() {
        let center = [("center", ParameterValue::vec2(12.0, -7.0))];
        let shapes: Vec<(Node, Arc<dyn NodeProcessor>)> = vec![
            (make_node("shape.rect", &center), Arc::new(RectProcessor)),
            (
                make_node("shape.ellipse", &center),
                Arc::new(EllipseProcessor),
            ),
            (
                make_node("shape.polygon", &center),
                Arc::new(PolygonProcessor),
            ),
            (make_node("shape.star", &center), Arc::new(StarProcessor)),
            (make_node("shape.grid", &center), Arc::new(GridProcessor)),
        ];

        for (node, processor) in &shapes {
            let geometry = run(node, processor.clone());
            let anchor = geometry
                .detail()
                .get(names::ANCHOR)
                .expect("generated shape must set anchor")
                .as_vec2(names::ANCHOR)
                .unwrap();
            assert_eq!(anchor, &[Vec2(12.0, -7.0)]);
        }
    }

    // -- P attribute present ------------------------------------------------

    #[test]
    fn all_shapes_have_p_attribute() {
        let shapes: Vec<(Node, Arc<dyn NodeProcessor>)> = vec![
            (make_node("shape.rect", &[]), Arc::new(RectProcessor)),
            (make_node("shape.ellipse", &[]), Arc::new(EllipseProcessor)),
            (make_node("shape.polygon", &[]), Arc::new(PolygonProcessor)),
            (make_node("shape.star", &[]), Arc::new(StarProcessor)),
            (make_node("shape.line", &[]), Arc::new(LineProcessor)),
            (make_node("shape.grid", &[]), Arc::new(GridProcessor)),
        ];

        for (node, proc) in &shapes {
            let geo = run(node, proc.clone());
            assert!(
                geo.points().get(names::P).is_some(),
                "shape must have P attribute"
            );
            assert!(
                geo.points().get(names::INDEX).is_some(),
                "shape must have index attribute"
            );
        }
    }
}
