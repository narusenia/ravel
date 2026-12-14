// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::interaction::*;
use super::paint::*;
use super::rows::{LAYER_ROW_HEIGHT, PROPERTY_ROW_HEIGHT, iter_timeline_rows};
use super::toolbar::*;
use crate::panels::timeline_colors;
use ravel_core::animation::channel::ChannelSource;
use ravel_core::composition::Layer;
use ravel_core::types::Vec2;
use ravel_ui::keyframes::PropertyRowId;
use ravel_ui::panels::timeline::{MAX_PPF, MIN_PPF, TimelineViewMode};
use ravel_widgets::curve_view::{nice_value_step, value_grid_values};
use ravel_widgets::{CurvePoint, CurveTransform, HitPart, ScrubInputState};
use std::sync::Arc;

use super::*;
// `use gpui::*` pulls in gpui's `test` attribute macro; shadow it back
// to the built-in one so `#[gpui::test]` and `#[test]` resolve to the
// real ones.
use core::prelude::v1::test;
use gpui::TestAppContext;
use ravel_core::animation::channel::AnimationChannel;
use ravel_core::animation::curve::KeyframeCurve;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::graph::Graph;
use ravel_core::id::{DataTypeId, NodeId};
use ravel_core::network as net;
use ravel_ui::document::NetworkPath;

/// The only line between this panel's two row-height constants and the
/// design tokens they are meant to be: a layer bar is a list row, a
/// property row shows one value. They are local copies so the layout
/// arithmetic stays a pure function; moving a row token without moving
/// them has to fail somewhere, and this is that somewhere.
#[test]
fn the_two_row_heights_are_the_tokens() {
    let rows = ravel_widgets::tokens::Rows::default();
    assert_eq!(px(LAYER_ROW_HEIGHT), rows.default);
    assert_eq!(px(PROPERTY_ROW_HEIGHT), rows.compact);
}

#[test]
fn pointer_hint_changes_only_at_boundaries_and_never_during_drag() {
    assert_eq!(
        pointer_hint_transition(PointerHint::Arrow, PointerHint::BarBody, false),
        Some(PointerHint::BarBody)
    );
    assert_eq!(
        pointer_hint_transition(PointerHint::BarBody, PointerHint::BarBody, false),
        None
    );
    assert_eq!(
        pointer_hint_transition(PointerHint::BarBody, PointerHint::Trim, true),
        None
    );
}

#[test]
fn bar_zones_and_locked_bars_map_to_expected_cursors() {
    assert_eq!(
        bar_pointer_hint(Some(BarZone::Body), false),
        PointerHint::BarBody
    );
    assert_eq!(
        bar_pointer_hint(Some(BarZone::InEdge), false),
        PointerHint::Trim
    );
    assert_eq!(
        bar_pointer_hint(Some(BarZone::OutEdge), false),
        PointerHint::Trim
    );
    assert_eq!(
        bar_pointer_hint(Some(BarZone::Body), true),
        PointerHint::Locked
    );
    assert_eq!(
        PointerHint::Locked.cursor(),
        CursorStyle::OperationNotAllowed
    );
}

#[test]
fn drag_cursors_remain_bound_to_the_active_gesture() {
    assert_eq!(
        drag_cursor(&TimelineDrag::Scrub),
        Some(CursorStyle::ResizeLeftRight)
    );
    assert_eq!(
        drag_cursor(&TimelineDrag::RubberBand {
            start: (0.0, 0.0),
            current: (0.0, 0.0),
            initial_selection: HashSet::new(),
            additive: false,
            moved: false,
        }),
        Some(CursorStyle::Crosshair)
    );
}

/// Every way out of the ruler loop gesture settles the shared range, and
/// only one of them leaves it as the drag left it.
#[test]
fn every_exit_from_the_loop_gesture_settles_the_range() {
    let previous = Some(LoopRange::new(5, 50));
    let dragging = |moved| TimelineDrag::LoopRange {
        anchor: 10,
        before: previous,
        moved,
    };

    // Cancelled — a lost button, a dropped panel — puts back what the
    // gesture replaced, whether or not it had moved.
    assert_eq!(
        loop_range_after_gesture(&dragging(true), true),
        Some(previous)
    );
    assert_eq!(
        loop_range_after_gesture(&dragging(false), true),
        Some(previous)
    );

    // Released without moving: the Alt-click that clears the range. The
    // one-frame range the press wrote must not survive it.
    assert_eq!(
        loop_range_after_gesture(&dragging(false), false),
        Some(None)
    );

    // Released after a drag: the live updates stand.
    assert_eq!(loop_range_after_gesture(&dragging(true), false), None);

    // Any other gesture is none of this function's business.
    assert_eq!(loop_range_after_gesture(&TimelineDrag::Scrub, true), None);
}

/// The readouts seed the editors, so what they print has to parse back.
#[test]
fn bpm_readouts_round_trip_through_the_editor() {
    assert_eq!(format_bpm_number(120.0), "120");
    assert_eq!(format_bpm_number(128.5), "128.5");
    assert_eq!(format_beat_offset(0.0), "0f");
    assert_eq!(format_beat_offset(-12.5), "-12.5f");
    for value in [120.0_f64, 128.5, -12.5] {
        let text = format_bpm_number(value);
        assert_eq!(text.parse::<f64>().unwrap(), value, "seed text: {text}");
    }
    // The `f` on the offset readout is tolerated on the way back in.
    assert_eq!(
        format_beat_offset(7.0).trim_end_matches('f').parse::<f64>(),
        Ok(7.0)
    );
}

#[test]
fn timecode_is_fixed_layout_at_integer_rates() {
    let fr = FrameRate::new(30, 1);
    assert_eq!(format_timecode(0, fr), "00:00:00:00");
    assert_eq!(format_timecode(29, fr), "00:00:00:29");
    assert_eq!(format_timecode(90, fr), "00:00:03:00");
    assert_eq!(format_timecode(30 * 61 + 5, fr), "00:01:01:05");
    assert_eq!(format_timecode(30 * 3_661 + 5, fr), "01:01:01:05");
}

#[test]
fn timecode_stays_continuous_at_fractional_rates() {
    // 23.976 fps → nominal 24; the old wall-clock/ceil mix rendered
    // 0:59:22 → 1:00:23 → 1:00:00 across this boundary.
    let fr = FrameRate::new(24000, 1001);
    assert_eq!(format_timecode(1438, fr), "00:00:59:22");
    assert_eq!(format_timecode(1439, fr), "00:00:59:23");
    assert_eq!(format_timecode(1440, fr), "00:01:00:00");
}

#[test]
fn frame_entry_parses_frames_and_both_timecode_formats() {
    let fr = FrameRate::new(30, 1);
    assert_eq!(parse_frame_entry("42", fr, 10_000), Some(42));
    assert_eq!(parse_frame_entry("2:03:04", fr, 10_000), Some(3_694));
    assert_eq!(parse_frame_entry("1:02:03:04", fr, 200_000), Some(111_694));
    assert_eq!(parse_frame_entry("1:60:00:00", fr, 200_000), None);
    assert_eq!(parse_frame_entry("0:00:00:30", fr, 200_000), None);
    assert_eq!(
        parse_frame_entry("0:00:01:00", FrameRate::new(24_000, 1_001), 100),
        Some(24)
    );
}

#[test]
fn frame_entry_clamps_to_composition_bounds() {
    let fr = FrameRate::new(30, 1);
    assert_eq!(parse_frame_entry("-12", fr, 300), Some(0));
    assert_eq!(parse_frame_entry("999", fr, 300), Some(299));
    assert_eq!(parse_frame_entry("1:00:00", fr, 300), Some(299));
    assert_eq!(parse_frame_entry("12", fr, 0), Some(0));
}

#[test]
fn fit_pixels_per_frame_clamps_to_zoom_range() {
    assert_eq!(fit_pixels_per_frame(1_000.0, 100), 10.0);
    assert_eq!(fit_pixels_per_frame(1.0, 1_000), MIN_PPF);
    assert_eq!(fit_pixels_per_frame(10_000.0, 10), MAX_PPF);
    assert_eq!(fit_pixels_per_frame(500.0, 0), MAX_PPF);
}

#[test]
fn logarithmic_zoom_slider_mapping_roundtrips() {
    assert!((slider_to_ppf(0.0) - MIN_PPF).abs() < f64::EPSILON);
    assert!((slider_to_ppf(1.0) - MAX_PPF).abs() < 1e-9);
    for ppf in [MIN_PPF, 0.5, 4.0, 12.0, MAX_PPF] {
        assert!((slider_to_ppf(ppf_to_slider(ppf)) - ppf).abs() < 1e-5);
    }
}

/// A composition with `count` collapsed layers, the shape `MED-UI-03` is
/// about: every row is one `LAYER_ROW_HEIGHT` tall.
fn stack_of(count: usize) -> TimelinePanel {
    let mut composition = ravel_core::composition::Composition::new(
        CompId::new(1),
        "Comp",
        (1920, 1080),
        FrameRate::new(30, 1),
        120,
    );
    for i in 0..count {
        composition = composition.add_layer(
            Layer::new(LayerId::new(i as u64 + 1), format!("L{i}"), stub_network())
                .with_time(0, 0, 100),
        );
    }
    TimelinePanel::with_composition(composition)
}

/// `MED-UI-03`: the header column and the canvas painter both build from
/// the visible slice, so the work they do follows the viewport rather than
/// the layer count. 100 layers with ~11 rows on screen must yield ~11.
#[test]
fn a_deep_stack_builds_only_the_rows_in_the_viewport() {
    let state = stack_of(100);
    let blocks = TimelineGpuiPanel::layer_blocks(&state);
    assert_eq!(blocks.len(), 100, "every layer has a block");
    assert_eq!(blocks[0].y, 0.0);
    assert_eq!(blocks[1].y, LAYER_ROW_HEIGHT);

    let viewport = 300.0;
    let expected = (viewport / LAYER_ROW_HEIGHT).ceil() as usize;
    for top in [0.0, 14.0, 40.0 * LAYER_ROW_HEIGHT, 55.5 * LAYER_ROW_HEIGHT] {
        let visible = TimelineGpuiPanel::visible_blocks(&blocks, Some((top, top + viewport)));
        assert!(
            visible.len() <= expected + 1,
            "{top}: {} rows built for a {viewport}px viewport",
            visible.len()
        );
        assert!(visible.len() >= expected, "{top}: {} rows", visible.len());
    }
}

/// What the culling reaches, and what it does not (`MED-UI-03`).
///
/// The row layout walk runs over every layer — it has to, to know where the
/// visible ones begin — but it only builds a row model for an *expanded*
/// layer, because `visible_property_rows` sits behind the expansion check.
/// A collapsed layer's height is the bare row height, which is what this
/// asserts: 100 collapsed layers, 0 row models.
#[test]
fn the_row_layout_walk_builds_row_models_only_for_expanded_layers() {
    let mut state = stack_of(100);
    let blocks = TimelineGpuiPanel::layer_blocks(&state);
    assert_eq!(blocks.len(), 100);
    assert!(
        blocks.iter().all(|block| block.height == LAYER_ROW_HEIGHT),
        "a collapsed layer's height comes from arithmetic, not from a row model"
    );

    // Expanding one layer is what buys one row-model build.
    state.toggle_layer_expanded(LayerId::new(7));
    let blocks = TimelineGpuiPanel::layer_blocks(&state);
    let taller: Vec<LayerId> = blocks
        .iter()
        .filter(|block| block.height > LAYER_ROW_HEIGHT)
        .map(|block| block.id)
        .collect();
    assert_eq!(
        taller,
        vec![LayerId::new(7)],
        "only an expanded layer costs a row-model build"
    );
}

/// The scroll-edge regression the culling could introduce: a row that is
/// only half on screen still has to be built, and no row may be built
/// twice or skipped. Every content y in the window must fall inside
/// exactly one built block, and the built blocks must stay contiguous.
#[test]
fn culling_leaves_no_gap_or_duplicate_at_the_scroll_edges() {
    let state = stack_of(100);
    let blocks = TimelineGpuiPanel::layer_blocks(&state);
    let viewport = 300.0;

    for step in 0..40 {
        let top = step as f32 * 7.0;
        let bottom = top + viewport;
        let visible = TimelineGpuiPanel::visible_blocks(&blocks, Some((top, bottom)));
        let first = visible.first().expect("the window is over the stack");
        let last = visible.last().expect("the window is over the stack");
        assert!(
            first.y <= top,
            "{top}: a partially visible first row was culled"
        );
        assert!(
            last.y + last.height >= bottom,
            "{top}: a partially visible last row was culled"
        );
        for pair in visible.windows(2) {
            assert_eq!(
                pair[0].y + pair[0].height,
                pair[1].y,
                "{top}: built rows must stay contiguous"
            );
        }
    }

    // No measurement yet (the panel's first render): cull nothing rather
    // than blank the stack for a frame.
    assert_eq!(
        TimelineGpuiPanel::visible_blocks(&blocks, None).len(),
        blocks.len()
    );
}

/// The layout the culling reads must stay the layout the hit test and the
/// scroll extent use — one walk, not three that can drift apart.
#[test]
fn the_shared_row_layout_agrees_with_the_hit_test() {
    let mut state = stack_of(4);
    state.toggle_layer_expanded(LayerId::new(4));
    let blocks = TimelineGpuiPanel::layer_blocks(&state);
    for block in &blocks {
        assert_eq!(
            TimelineGpuiPanel::row_at_content_y_in(&state, block.y + 1.0),
            Some(RowHit::LayerBar(block.id)),
            "the first row of each block is its layer bar"
        );
    }
    let total = blocks.last().map_or(0.0, |b| b.y + b.height);
    assert!(
        TimelineGpuiPanel::row_at_content_y_in(&state, total).is_none(),
        "nothing is laid out past the end of the stack"
    );
}

#[test]
fn selected_curves_resolve_live_channels_with_signed_comp_offset() {
    let layer_id = LayerId::new(7);
    let mut curve = KeyframeCurve::new();
    curve.insert(5, 1.0, Interpolation::Linear);
    curve.insert(15, 3.0, Interpolation::Linear);
    let mut layer = Layer::new(layer_id, "Animated", Graph::new()).with_time(-5, 10, 100);
    layer.opacity = AnimationChannel::keyframes(curve.clone());
    let composition = ravel_core::composition::Composition::new(
        CompId::new(1),
        "Comp",
        (1920, 1080),
        FrameRate::new(30, 1),
        120,
    )
    .add_layer(layer);
    let mut state = TimelinePanel::with_composition(composition);
    state.select_channel(
        TimelineChannelRef {
            layer: layer_id,
            row: PropertyRowId::Shell(PropertyGroup::Rotation),
            component: 0,
        },
        false,
    );
    state.select_channel(
        TimelineChannelRef {
            layer: layer_id,
            row: PropertyRowId::Shell(PropertyGroup::Opacity),
            component: 0,
        },
        true,
    );

    let resolved = selected_timeline_curves(&state);
    assert_eq!(resolved.len(), 1, "constant selected channels are skipped");
    assert_eq!(resolved[0].frame_offset, -15);
    assert_eq!(resolved[0].curve.as_ref(), &curve);
    assert_eq!(resolved[0].color, timeline_colors::ramp(0));
}

/// The graph view plots the int row as a staircase and refuses the step
/// row outright: a held string has no float curve to plot, so selecting
/// its channel adds no series (`ParameterValue::channels` answers `None`
/// and this is where that lands).
#[test]
fn the_graph_view_takes_int_curves_and_refuses_step_rows() {
    let layer_id = LayerId::new(7);
    let mut curve = ravel_core::animation::IntKeyframeCurve::new();
    curve.insert(0, 0, Interpolation::Linear);
    curve.insert(4, 2, Interpolation::Linear);
    let mut steps = ravel_core::animation::step::StepCurve::new("a".to_string());
    steps.insert(2, "b".to_string());
    let node = ravel_core::graph::Node::new(NodeId::new(3), "repeat")
        .with_param(
            "count",
            ravel_core::graph::ParameterValue::IntChannel(
                ravel_core::animation::IntChannel::keyframes(curve.clone()),
            ),
        )
        .with_param(
            "text",
            ravel_core::graph::ParameterValue::StringSteps(steps),
        );
    let layer =
        Layer::new(layer_id, "Animated", Graph::new().add_node(node).unwrap()).with_time(0, 0, 100);
    let composition = ravel_core::composition::Composition::new(
        CompId::new(1),
        "Comp",
        (1920, 1080),
        FrameRate::new(30, 1),
        120,
    )
    .add_layer(layer);
    let mut state = TimelinePanel::with_composition(composition);
    let int_channel = TimelineChannelRef {
        layer: layer_id,
        row: PropertyRowId::Network {
            node: NodeId::new(3),
            key: "count".into(),
        },
        component: 0,
    };
    let step_channel = TimelineChannelRef {
        layer: layer_id,
        row: PropertyRowId::Network {
            node: NodeId::new(3),
            key: "text".into(),
        },
        component: 0,
    };
    state.select_channel(int_channel, false);
    state.select_channel(step_channel, true);

    let resolved = selected_timeline_curves(&state);
    assert_eq!(resolved.len(), 1, "the step row contributes no series");
    assert_eq!(resolved[0].curve.as_ref(), &curve.to_float_curve());
    assert!(
        resolved[0].integral,
        "an int row is drawn as the staircase evaluation resolves"
    );
}

#[test]
fn curve_value_fit_includes_bezier_controls_and_expands_flat_values() {
    let mut bezier = KeyframeCurve::new();
    bezier.insert_keyframe(
        ravel_core::animation::curve::Keyframe::new(0, 0.0, Interpolation::Bezier).with_tangents(
            ravel_core::types::Vec2(0.0, 0.0),
            ravel_core::types::Vec2(3.0, 10.0),
        ),
    );
    bezier.insert_keyframe(
        ravel_core::animation::curve::Keyframe::new(10, 2.0, Interpolation::Linear).with_tangents(
            ravel_core::types::Vec2(-3.0, -7.0),
            ravel_core::types::Vec2(0.0, 0.0),
        ),
    );
    let channel = TimelineChannelRef {
        layer: LayerId::new(1),
        row: PropertyRowId::Shell(PropertyGroup::Opacity),
        component: 0,
    };
    let fitted = curve_value_bounds(&[TimelineCurveData {
        channel: channel.clone(),
        curve: Arc::new(bezier),
        frame_offset: 0,
        color: timeline_colors::ramp(0),
        integral: false,
    }])
    .unwrap();
    assert!((fitted.0 - -6.2).abs() < 1e-9);
    assert!((fitted.1 - 11.2).abs() < 1e-9);

    let mut flat = KeyframeCurve::new();
    flat.insert(0, 2.0, Interpolation::Linear);
    let flat = curve_value_bounds(&[TimelineCurveData {
        channel,
        curve: Arc::new(flat),
        frame_offset: 0,
        color: timeline_colors::ramp(0),
        integral: false,
    }])
    .unwrap();
    assert!(flat.0 < 2.0 && flat.1 > 2.0);
    assert!(flat.1 - flat.0 >= CURVE_DEGENERATE_MARGIN * 2.0);
}

#[test]
fn value_grid_uses_nice_steps_and_includes_zero() {
    assert_eq!(value_grid_values(-1.0, 1.0, 96.0), vec![-1.0, 0.0, 1.0]);
    assert_eq!(nice_value_step(0.24), 0.5);
    assert_eq!(nice_value_step(24.0), 50.0);
    assert!(value_grid_values(1.0, 1.0, 100.0).is_empty());
}

#[test]
fn graph_hit_respects_series_frame_offset() {
    let channel = TimelineChannelRef {
        layer: LayerId::new(7),
        row: PropertyRowId::Shell(PropertyGroup::Opacity),
        component: 0,
    };
    let mut curve = KeyframeCurve::new();
    curve.insert(5, 1.0, Interpolation::Linear);
    let hit = graph_hit_at(
        &[TimelineCurveData {
            channel,
            curve: Arc::new(curve),
            frame_offset: 10,
            color: timeline_colors::ramp(0),
            integral: false,
        }],
        0.0,
        10.0,
        (0.0, 2.0),
        (200.0, 100.0),
        CurvePoint::new(150.0, 50.0),
    )
    .expect("offset keyframe should be hit");
    assert_eq!(hit.frame, 5);
}

// ----- document-driven behavior -----------------------------------------

fn stub_network() -> Graph {
    let out = ravel_core::graph::Node::new(NodeId::next(), net::NET_OUT_TYPE_KEY)
        .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
    Graph::new().add_node(out).unwrap()
}

/// Builds a ProjectState (eval disabled) with two layers in the root
/// comp and a timeline panel synced to it.
fn setup(
    cx: &mut TestAppContext,
) -> (
    gpui::WindowHandle<TimelineGpuiPanel>,
    Entity<ProjectState>,
    CompId,
    LayerId,
    LayerId,
) {
    crate::project_state::disable_background_eval_for_tests();
    cx.update(gpui_component::init);

    let project = cx.new(ProjectState::new);
    cx.update(|cx| {
        cx.set_global(crate::project_state::ProjectStateHandle(
            project.downgrade(),
        ))
    });

    let (comp_id, a, b) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.expect("root comp");
        let a = LayerId::next();
        let b = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(a, "A", stub_network()).with_time(0, 0, 100),
        )
        .unwrap();
        let doc = ravel_ui::document::add_layer(
            &doc,
            comp_id,
            Layer::new(b, "B", stub_network()).with_time(50, 0, 100),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        (comp_id, a, b)
    });

    let window = cx.add_window(|window, cx| {
        TimelineGpuiPanel::new(ravel_ui::layout::PanelInstanceId(0), window, cx)
    });
    (window, project, comp_id, a, b)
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

/// The cache band must not cost the Timeline a repaint it was not
/// already going to make (`HIGH-21`): the publish path writes the global
/// **only** when the ranges changed, so an evaluation that added nothing
/// to the frame cache wakes nobody. Nothing observes the global either —
/// the panel reads it while repainting for the playhead or the document.
#[gpui::test]
fn republishing_an_unchanged_cache_band_does_not_write_the_global(cx: &mut TestAppContext) {
    let (_window, _project, comp_id, ..) = setup(cx);
    cx.update(|cx| {
        assert!(
            crate::panels::cache_band(cx).is_empty(),
            "band before any evaluation"
        );
        assert!(
            crate::panels::set_cache_band(comp_id, vec![0..3, 8..9], cx),
            "the first band was not published"
        );
        assert!(
            !crate::panels::set_cache_band(comp_id, vec![0..3, 8..9], cx),
            "an unchanged band wrote the global"
        );
        // Playback extends it: a genuinely different band does publish.
        assert!(crate::panels::set_cache_band(comp_id, vec![0..4, 8..9], cx));
        assert_eq!(crate::panels::cache_band(cx), vec![0..4, 8..9]);
        // An edit empties it.
        assert!(crate::panels::set_cache_band(comp_id, Vec::new(), cx));
        assert!(crate::panels::cache_band(cx).is_empty());
        assert!(!crate::panels::set_cache_band(comp_id, Vec::new(), cx));
    });
}

/// `CACHE-6`: an edit must clear the band **at the edit**, not when the
/// next evaluation completes. The Timeline repaints from the document
/// notify long before then, and a band published before the edit claims
/// frames the frame cache has just dropped.
#[gpui::test]
fn a_document_edit_clears_the_cache_band_immediately(cx: &mut TestAppContext) {
    let (_window, project, comp_id, a, _b) = setup(cx);
    cx.update(|cx| {
        crate::panels::set_cache_band(comp_id, vec![0..10, 20..30], cx);
    });

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, a, |l| {
            l.start_frame = 42;
        })
        .unwrap();
        // The weakest hint there is, and background evaluation is off in
        // tests — so nothing but the edit itself can clear the band.
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    cx.update(|cx| {
        assert!(
            crate::panels::cache_band(cx).is_empty(),
            "the band survived the edit that dropped its frames"
        );
    });
}

/// A document change caused by someone else (e.g. a node parameter
/// edit) must not overwrite a node-properties target with this panel's
/// selected layer (regression: node scrub flipped Properties to the
/// layer view).
#[gpui::test]
fn document_sync_does_not_steal_the_node_properties_target(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    // Select a layer, then let the node editor take over the target.
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
        })
        .unwrap();
    let node_target = crate::panels::PropertiesTarget::Nodes {
        network: NetworkPath::layer(comp_id, a),
        ids: vec![NodeId::next()],
    };
    cx.update(|cx| {
        crate::panels::set_properties_target(node_target, cx);
    });

    // An unrelated document edit flows through the observer.
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, a, |l| {
            l.start_frame = 42;
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    cx.update(|cx| {
        let target = crate::panels::properties_target(cx);
        assert!(
            matches!(target, crate::panels::PropertiesTarget::Nodes { .. }),
            "node target must survive a timeline document sync"
        );
    });
}

/// Switching the active composition replaces what the panel shows. A
/// layer of the new composition that reuses the old selection's
/// `LayerId` is an unrelated layer: the selection must clear instead of
/// surviving with a Properties target stuck at the old composition id.
#[gpui::test]
fn composition_switch_clears_the_selection_even_when_the_layer_id_recurs(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let editor = cx.add_window(|window, cx| {
        crate::panels::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });

    window
        .update(cx, |panel, _window, cx| panel.select_layer(a, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let target = crate::panels::properties_target(cx);
        assert!(matches!(
            target,
            crate::panels::PropertiesTarget::Layer { comp_id: c, layer_id }
                if c == comp_id && layer_id == a
        ));
    });

    // Add a second composition that reuses LayerId `a` and make it the
    // document root. Rewriting `root_comp` is a document edit, not a UI
    // switch — the panel must stay on the active composition.
    let new_comp_id = project.update(cx, |project, cx| {
        let new_comp_id = CompId::next();
        let comp = ravel_core::composition::Composition::new(
            new_comp_id,
            "Other",
            (1920, 1080),
            FrameRate::new(30, 1),
            300,
        )
        .add_layer(Layer::new(a, "unrelated", stub_network()).with_time(0, 0, 100));
        let mut doc = project.document(cx).clone();
        doc.compositions
            .insert(new_comp_id, std::sync::Arc::new(comp));
        doc.root_comp = Some(new_comp_id);
        project.commit_document(doc, InvalidationHint::Structural, cx);
        new_comp_id
    });
    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(
                panel.state.comp_id(),
                Some(comp_id),
                "a root_comp edit must not move the UI"
            );
            assert_eq!(panel.selected_layer(cx), Some(a));
        })
        .unwrap();

    // The node editor is open on the previous composition's layer.
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), Some(&NetworkPath::layer(comp_id, a)));
        })
        .unwrap();

    project.update(cx, |project, cx| {
        project.set_active_composition(Some(new_comp_id), cx);
    });
    cx.run_until_parked();

    // The old network must not stay open: the Viewer tools and
    // `CanvasSelection` would keep targeting a composition the UI no
    // longer shows.
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), None);
        })
        .unwrap();
    cx.update(|cx| {
        assert!(
            crate::panels::canvas_selection(cx).nodes.is_empty(),
            "node selection must not survive a composition switch"
        );
    });

    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(panel.state.comp_id(), Some(new_comp_id));
            assert_eq!(
                panel.selected_layer(cx),
                None,
                "selection must not survive a composition switch"
            );
        })
        .unwrap();
    cx.update(|cx| {
        let selection = crate::panels::layer_selection(cx);
        assert_eq!(
            selection.comp(),
            Some(new_comp_id),
            "LayerSelection.comp must track ActiveComposition"
        );
        let target = crate::panels::properties_target(cx);
        assert!(
            matches!(target, crate::panels::PropertiesTarget::Empty),
            "the Properties target must clear instead of pointing at the old composition"
        );
    });
}

/// Composition 0: an active composition that no longer resolves empties
/// the panel instead of leaving stale layers on screen, and nothing
/// panics.
#[gpui::test]
fn no_active_composition_renders_an_empty_panel(cx: &mut TestAppContext) {
    let (window, project, _comp_id, a, _b) = setup(cx);
    window
        .update(cx, |panel, _window, cx| panel.select_layer(a, cx))
        .unwrap();

    project.update(cx, |project, cx| {
        project.set_active_composition(None, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(panel.state.comp_id(), None);
            assert_eq!(panel.state.layers().count(), 0);
            assert_eq!(panel.state.duration_frames(), 0);
            assert_eq!(panel.selected_layer(cx), None);
            assert_eq!(panel.composition_params(), None);
            // Transport and edit entry points stay inert instead of
            // targeting a composition that is not there.
            panel.scrub_playhead(10, cx);
            assert_eq!(panel.playhead(), 0);
            panel.delete_selected_layers(cx);
        })
        .unwrap();
    cx.update(|cx| {
        let selection = crate::panels::layer_selection(cx);
        assert_eq!(selection.comp(), None);
        assert!(selection.is_empty());
    });
}

/// The panel mirrors the active composition instead of a panel-local
/// demo composition.
#[gpui::test]
fn panel_displays_the_active_composition(cx: &mut TestAppContext) {
    let (window, _project, comp_id, a, b) = setup(cx);
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.state.comp_id(), Some(comp_id));
            let ids: Vec<LayerId> = panel.state.layers().map(|l| l.id).collect();
            assert_eq!(ids, vec![a, b]);
        })
        .unwrap();
}

#[gpui::test]
fn fit_timeline_resets_scroll_and_syncs_zoom_slider(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _a, _b) = setup(cx);

    window
        .update(cx, |panel, window, cx| {
            panel.ruler_width.set(600.0);
            panel.state.set_scroll_offset(42.0);
            panel.fit_timeline(window, cx);

            assert_eq!(panel.state.scroll_offset(), 0.0);
            assert!((panel.state.pixels_per_frame() - 2.0).abs() < f64::EPSILON);
            let slider = panel.zoom_slider.read(cx).value().start();
            assert!((slider - ppf_to_slider(2.0)).abs() < f32::EPSILON);
        })
        .unwrap();
}

/// A bar-drag gesture (live moves + mouse-up) lands in the document and
/// rolls back with one Document undo step.
#[gpui::test]
fn bar_move_commits_one_document_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::MoveBar {
                baselines: vec![BarBaseline {
                    layer: a,
                    start: 0,
                    in_frame: 0,
                    out_frame: 100,
                }],
                pressed: a,
                collapse_on_click: false,
                grab_x: 0.0,
                changed: false,
            };
            // Two live moves (4 px/frame default zoom): +5 then +10.
            panel.drag_moved(20.0, 0.0, false, false, cx);
            panel.drag_moved(40.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 10);

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 0);
    // The panel resynced through its observer.
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(panel.state.layer(a).unwrap().start_frame, 0);
        })
        .unwrap();
}

/// `RESP-3` (#193): a bar gesture is a shell edit. It posts `Shell`
/// naming the layers it moved — not `Structural`, which the drag would
/// pay once per mouse move, dropping every cache and recompiling every
/// GPU pipeline at that rate.
///
/// The hint is read back off `ProjectState` rather than written out by
/// the test: without a worker the request never leaves, so what stays
/// pending is exactly what the panel decided.
#[gpui::test]
fn a_bar_gesture_posts_a_shell_hint_for_the_layers_it_moved(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    // `setup` builds the composition, which is `Structural` — and
    // `Structural` absorbs everything, so the gesture's own hint would be
    // invisible behind it.
    project.update(cx, |project, cx| {
        project.take_pending_hint(cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::MoveBar {
                baselines: vec![
                    BarBaseline {
                        layer: a,
                        start: 0,
                        in_frame: 0,
                        out_frame: 100,
                    },
                    BarBaseline {
                        layer: b,
                        start: 0,
                        in_frame: 0,
                        out_frame: 100,
                    },
                ],
                pressed: a,
                collapse_on_click: false,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(20.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 5);

    project.update(cx, |project, cx| {
        assert_eq!(
            project.take_pending_hint(cx),
            ravel_ui::invalidation::shell_hint_for_layers(comp_id, [a, b]),
            "a bar drag did not post a Shell hint naming both dragged layers"
        );
    });
}

/// The three flag toggles classify through the shared decision, not by
/// writing `Structural` at the call site: `solo` and `muted` rebuild the
/// compiled merge chain (REQ-LAYER-007) and `locked` does not, and the
/// panel must not hold a second copy of that split.
///
/// Behaviour is unchanged by the refactor — this pins it so that it
/// stays that way.
#[gpui::test]
fn the_layer_flags_classify_through_the_shared_decision(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    for (toggle, expected) in [
        ("solo", InvalidationHint::Structural),
        ("muted", InvalidationHint::Structural),
        ("locked", InvalidationHint::shell(comp_id, Some(a))),
    ] {
        // Drop whatever the previous step left pending: `Structural`
        // absorbs everything, so a leftover would hide the next answer.
        project.update(cx, |project, cx| {
            project.take_pending_hint(cx);
        });
        window
            .update(cx, |panel, _window, cx| match toggle {
                "solo" => panel.toggle_solo(a, cx),
                "muted" => panel.toggle_mute(a, cx),
                _ => panel.toggle_lock(a, cx),
            })
            .unwrap();
        project.update(cx, |project, cx| {
            assert_eq!(
                project.take_pending_hint(cx),
                expected,
                "{toggle} posted the wrong invalidation"
            );
        });
    }
}

/// Trimming the in edge keeps the out edge fixed and clamps into the
/// display interval.
#[gpui::test]
fn trim_in_moves_start_with_in_frame(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::TrimIn {
                baselines: vec![BarBaseline {
                    layer: a,
                    start: 0,
                    in_frame: 0,
                    out_frame: 100,
                }],
                pressed: a,
                collapse_on_click: false,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(40.0, 0.0, false, false, cx); // +10 frames
            panel.drag_ended(cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert_eq!((l.start_frame, l.in_frame, l.out_frame), (10, 10, 100));
    // end_frame unchanged: 10 + (100 - 10) = 100.
    assert_eq!(l.end_frame(), 100);
}

/// `MED-APP-28`: a bar gesture broadcasts over the selection, the way
/// delete and duplicate already do (REQ-UI-013).
#[gpui::test]
fn bar_move_carries_the_whole_selection_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.drag = TimelineDrag::MoveBar {
                baselines: panel.bar_baselines(a, cx),
                pressed: a,
                collapse_on_click: true,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(40.0, 0.0, false, false, cx); // +10 frames
            panel.drag_ended(cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 10);
    assert_eq!(layer(&project, comp_id, b, cx).start_frame, 60);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 0);
    assert_eq!(
        layer(&project, comp_id, b, cx).start_frame,
        50,
        "both layers move back on the one undo step"
    );
}

/// Each layer clamps a trim against its own interval, so a drag past one
/// layer's limit does not stop the others.
#[gpui::test]
fn trimming_a_selection_clamps_each_layer_on_its_own_interval(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, b, |layer| {
            layer.out_frame = 20;
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.drag = TimelineDrag::TrimIn {
                baselines: panel.bar_baselines(a, cx),
                pressed: a,
                collapse_on_click: true,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(200.0, 0.0, false, false, cx); // +50 frames
            panel.drag_ended(cx);
        })
        .unwrap();

    let la = layer(&project, comp_id, a, cx);
    assert_eq!((la.in_frame, la.out_frame), (50, 100));
    let lb = layer(&project, comp_id, b, cx);
    assert_eq!(
        (lb.in_frame, lb.out_frame),
        (19, 20),
        "the shorter layer stops one frame inside its own out edge"
    );
}

/// A locked layer is no more movable by a gesture aimed at the selection
/// than it is deletable by one.
#[gpui::test]
fn a_locked_layer_in_the_selection_is_left_where_it_is(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, b, |layer| {
            layer.locked = true;
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            let baselines = panel.bar_baselines(a, cx);
            assert_eq!(
                baselines.iter().map(|base| base.layer).collect::<Vec<_>>(),
                vec![a]
            );
            panel.drag = TimelineDrag::MoveBar {
                baselines,
                pressed: a,
                collapse_on_click: true,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(40.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 10);
    assert_eq!(layer(&project, comp_id, b, cx).start_frame, 50);
}

/// A press that starts no gesture is an ordinary click: it narrows the
/// selection immediately, because no mouse-up will come along to do it.
/// A locked layer is the reachable case — it is selectable but not
/// draggable.
#[gpui::test]
fn a_press_that_starts_no_gesture_narrows_the_selection_at_once(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, b, |layer| {
            layer.locked = true;
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.press_layer_bar(b, LayerClickMode::Replace, 0.0, 0.0, 0.0, cx);
            assert!(
                matches!(panel.drag, TimelineDrag::None),
                "a locked layer starts no gesture"
            );
            assert_eq!(
                crate::panels::layer_selection(cx).layers(),
                [b],
                "so the press narrows the selection itself"
            );
        })
        .unwrap();
}

/// The press keeps a multi-selection so the gesture can move it; a press
/// that never moved anything still narrows the selection on mouse-up.
#[gpui::test]
fn a_bar_press_that_never_dragged_collapses_the_selection(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.drag = TimelineDrag::MoveBar {
                baselines: panel.bar_baselines(a, cx),
                pressed: a,
                collapse_on_click: true,
                grab_x: 0.0,
                changed: false,
            };
            assert_eq!(
                crate::panels::layer_selection(cx).layers(),
                [a, b],
                "the selection survives the press itself"
            );
            panel.drag_ended(cx);
            assert_eq!(crate::panels::layer_selection(cx).layers(), [a]);
        })
        .unwrap();
}

/// The other half of "a press that never moved is a click": a press that
/// *did* move and came home is **not** one. Taking a move back is how a
/// user changes their mind, and the press kept the multi-selection
/// precisely so the gesture could carry it — so narrowing it on the
/// mouse-up would charge the change of mind a selection.
///
/// **What this test drops**: `collapse_on_click: false` in the
/// `delta == 0` arm of `MoveBar` inside
/// [`TimelineGpuiPanel::drag_moved`]. Carry the flag through instead and
/// the returned drag collapses to the pressed layer, because the arm also
/// resets `changed` (invariant 3) and that is what `drag_ended` reads.
#[gpui::test]
fn a_bar_drag_that_returned_home_keeps_the_selection_it_carried(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.drag = TimelineDrag::MoveBar {
                baselines: panel.bar_baselines(a, cx),
                pressed: a,
                collapse_on_click: true,
                grab_x: 0.0,
                changed: false,
            };
            // Ten frames out, then home again.
            panel.drag_moved(40.0, 0.0, false, false, cx);
            panel.drag_moved(0.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
            assert_eq!(
                crate::panels::layer_selection(cx).layers(),
                [a, b],
                "the returned drag was read as a click and narrowed the selection"
            );
        })
        .unwrap();
}

/// The keyframe half of the same rule.
///
/// **What this test drops**: `collapse_on_click: false` in the
/// `delta == 0` arm of `MoveKeyframe`.
#[gpui::test]
fn a_keyframe_drag_that_returned_home_keeps_the_selection_it_carried(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            // Both keys picked, then a press on one of them: the press
            // keeps the pair so the gesture can move both.
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
            let (origin_x, origin_y) = panel.area_origin.get();
            panel.channel_row_mouse_down(
                a,
                row.clone(),
                0,
                40.0,
                1,
                origin_x + 40.0,
                origin_y,
                false,
                cx,
            );
            assert_eq!(
                panel.selected_keyframes.len(),
                2,
                "the press keeps the pair it may have to move"
            );
            panel.drag_moved(origin_x + 80.0, origin_y, false, false, cx);
            panel.drag_moved(origin_x + 40.0, origin_y, false, false, cx);
            panel.drag_ended(cx);
            assert_eq!(
                panel.selected_keyframes.len(),
                2,
                "the returned drag was read as a click and dropped one of the pair"
            );
        })
        .unwrap();
}

/// Deleting the selected layer removes it (and its network) from the
/// document; undo restores it (REQ-LAYER-009).
#[gpui::test]
fn delete_selected_layers_roundtrips_through_undo(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.delete_selected_layers(cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        assert!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(a)
                .is_none()
        );
    });

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    assert_eq!(layer(&project, comp_id, a, cx).name, "A");
}

/// Cmd+D reaches the Timeline: the `EditDuplicate` action duplicates the
/// selection, which before this was only reachable from the row's context
/// menu (the binding existed for the node editor only).
#[gpui::test]
fn the_duplicate_action_duplicates_the_selected_layer(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let before = project.read_with(cx, |project, cx| {
        project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .layers
            .len()
    });

    window
        .update(cx, |panel, window, cx| {
            panel.select_layer(a, cx);
            panel.on_duplicate(&EditDuplicate, window, cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let layers = &project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .layers;
        assert_eq!(layers.len(), before + 1);
        // The copy lands directly above its source, named after it.
        let source = layers.iter().position(|l| l.id == a).unwrap();
        assert_eq!(layers[source].name, "A");
        assert_eq!(layers[source + 1].name, "A copy");
        assert_ne!(layers[source + 1].id, a);
    });

    // One undo step, not one per layer touched.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .len(),
            before
        );
    });
}

/// The context-menu duplication handler inserts above the source,
/// selects the copy, and records one structural undo step.
#[gpui::test]
fn duplicate_layer_handler_selects_copy_and_undoes(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    let copy = window
        .update(cx, |panel, _window, cx| panel.duplicate_layer(a, cx))
        .unwrap()
        .expect("duplicate");
    project.read_with(cx, |project, cx| {
        let composition = project.document(cx).get_composition(comp_id).unwrap();
        let ids: Vec<_> = composition.layers.iter().map(|layer| layer.id).collect();
        assert_eq!(ids, vec![a, copy, b]);
        assert_eq!(composition.get_layer(copy).unwrap().name, "A copy");
    });
    window
        .update(cx, |panel, _window, cx| {
            assert_eq!(panel.selected_layer(cx), Some(copy));
        })
        .unwrap();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let composition = project.document(cx).get_composition(comp_id).unwrap();
        assert_eq!(composition.layers.len(), 2);
        assert!(composition.get_layer(copy).is_none());
    });
}

/// The direct layer deletion handler used by the context menu commits a
/// single structural undo step.
#[gpui::test]
fn delete_layer_handler_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| panel.delete_layer(a, cx))
        .unwrap();
    project.read_with(cx, |project, cx| {
        assert!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(a)
                .is_none()
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(layer(&project, comp_id, a, cx).name, "A");
}

/// The context-menu Solo handler toggles the shell flag and its one
/// document commit is reversible in one undo.
#[gpui::test]
fn solo_layer_handler_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| panel.toggle_solo(a, cx))
        .unwrap();
    assert!(layer(&project, comp_id, a, cx).solo);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(!layer(&project, comp_id, a, cx).solo);
}

/// Locked layers are protected from deletion and bar drags.
#[gpui::test]
fn locked_layer_is_not_deleted(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_lock(a, cx);
            panel.select_layer(a, cx);
            panel.delete_selected_layers(cx);
        })
        .unwrap();
    assert!(layer(&project, comp_id, a, cx).locked);
}

/// Invariant 3 (one action, one undo step): a bar gesture that leaves the
/// bar where it found it is not an edit. `UndoStack::push` does not
/// deduplicate, so a click with a 1px wobble — and a drag that wandered
/// and came back — used to push a step that Ctrl+Z spends without showing
/// anything, pushing the real history out of the 200-step window.
///
/// **What this test drops**: the `delta == 0` arm in `MoveBar`, `TrimIn`
/// or `TrimOut` inside [`TimelineGpuiPanel::drag_moved`]. Apply
/// unconditionally and mark `changed: true` the way they used to, and the
/// undo below spends itself on a no-op — either on the garbage step, or
/// (with the step gone but the preview left standing) on discarding a
/// preview identical to the committed document — instead of reaching the
/// solo toggle.
#[gpui::test]
fn a_bar_drag_that_ends_where_it_started_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);

    // The last real edit — what one Ctrl+Z has to reach.
    window
        .update(cx, |panel, _window, cx| panel.toggle_solo(a, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(layer(&project, comp_id, a, cx).solo);

    window
        .update(cx, |panel, _window, cx| {
            let baselines = panel.bar_baselines(a, cx);
            panel.drag = TimelineDrag::MoveBar {
                baselines: baselines.clone(),
                pressed: a,
                collapse_on_click: false,
                grab_x: 0.0,
                changed: false,
            };
            // A click with a wobble: 1px is less than a frame.
            panel.drag_moved(1.0, 0.0, false, false, cx);
            panel.drag_ended(cx);

            // And a real drag dropped back on its own start: 40px is ten
            // frames out, 0px is home again.
            panel.drag = TimelineDrag::MoveBar {
                baselines,
                pressed: a,
                collapse_on_click: false,
                grab_x: 0.0,
                changed: false,
            };
            panel.drag_moved(40.0, 0.0, false, false, cx);
            panel.drag_moved(0.0, 0.0, false, false, cx);
            panel.drag_ended(cx);

            // Both trim edges follow the same rule.
            for edge in ["in", "out"] {
                let baselines = panel.bar_baselines(a, cx);
                panel.drag = if edge == "in" {
                    TimelineDrag::TrimIn {
                        baselines,
                        pressed: a,
                        collapse_on_click: false,
                        grab_x: 0.0,
                        changed: false,
                    }
                } else {
                    TimelineDrag::TrimOut {
                        baselines,
                        pressed: a,
                        collapse_on_click: false,
                        grab_x: 0.0,
                        changed: false,
                    }
                };
                panel.drag_moved(40.0, 0.0, false, false, cx);
                panel.drag_moved(0.0, 0.0, false, false, cx);
                panel.drag_ended(cx);
            }
        })
        .unwrap();
    cx.run_until_parked();
    let placed = layer(&project, comp_id, a, cx);
    assert_eq!(
        (placed.start_frame, placed.in_frame, placed.out_frame),
        (0, 0, 100),
        "every gesture left the bar and both trim edges where they started"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        !layer(&project, comp_id, a, cx).solo,
        "one undo reached the last real edit, so the gestures recorded none"
    );
}

/// The reorder half of invariant 3: a header drag is judged by where the
/// layer ends up, not by whether a reorder ran on the way.
///
/// **What this test drops**: `changed: to_index != from_index` in the
/// `Reorder` arm of [`TimelineGpuiPanel::drag_moved`]. Set it to `true`
/// and the undo below spends itself on a stack that never changed.
#[gpui::test]
fn a_header_drag_that_returns_to_its_own_slot_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let order = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .iter()
                .map(|l| l.id)
                .collect::<Vec<LayerId>>()
        })
    };
    let start = order(cx);

    window
        .update(cx, |panel, _window, cx| panel.toggle_solo(a, cx))
        .unwrap();
    cx.run_until_parked();

    // Press on A's header, then drag onto the other row.
    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::Reorder {
                layer: a,
                from_index: panel.state.layers().position(|l| l.id == a).unwrap(),
                changed: false,
            };
            let origin_y = panel.area_origin.get().1;
            panel.drag_moved(0.0, origin_y + LAYER_ROW_HEIGHT / 2.0, false, false, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_ne!(order(cx), start, "the drag did move the layer");

    // And back onto its own slot: the row B now occupies.
    window
        .update(cx, |panel, _window, cx| {
            let origin_y = panel.area_origin.get().1;
            let rows: Vec<LayerId> = panel.state.layers().rev().map(|l| l.id).collect();
            let row = rows.iter().position(|id| *id == b).unwrap() as f32;
            panel.drag_moved(
                0.0,
                origin_y + LAYER_ROW_HEIGHT * row + LAYER_ROW_HEIGHT / 2.0,
                false,
                false,
                cx,
            );
            panel.drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(order(cx), start, "the stack is back as the press found it");

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        !layer(&project, comp_id, a, cx).solo,
        "one undo reached the last real edit, so the gesture recorded none"
    );
}

/// Reordering via header drag persists to the document.
#[gpui::test]
fn header_drag_reorders_the_stack(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::Reorder {
                layer: a,
                from_index: panel.state.layers().position(|l| l.id == a).unwrap(),
                changed: false,
            };
            // Row 0 (top) is layer B: dragging A onto it moves A to B's
            // stack index.
            let origin_y = panel.area_origin.get().1;
            panel.drag_moved(0.0, origin_y + LAYER_ROW_HEIGHT / 2.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    project.read_with(cx, |project, cx| {
        let ids: Vec<LayerId> = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .layers
            .iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(ids, vec![b, a]);
    });
}

/// Commit a keyframed position-X channel (keys at layer-local frames 0
/// and 10) to the layer.
fn add_position_x_keys(
    project: &Entity<ProjectState>,
    comp: CompId,
    lid: LayerId,
    cx: &mut TestAppContext,
) {
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp, lid, |l| {
            let mut curve = KeyframeCurve::new();
            curve.insert(0, 0.0, Interpolation::Linear);
            curve.insert(10, 100.0, Interpolation::Linear);
            l.transform.position[0] = AnimationChannel::keyframes(curve);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
}

#[gpui::test]
fn interpolation_action_commits_selection_as_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, layer_id, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.selected_keyframes = HashSet::from([
                keyframe_ref(layer_id, &row, 0, 0),
                keyframe_ref(layer_id, &row, 0, 10),
            ]);
            panel.set_selected_keyframe_interpolation(Interpolation::Bezier, cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let layer = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer_id)
            .unwrap();
        let channels = keyframes::row_channels(layer, &row).unwrap();
        let ChannelSource::Keyframes(curve) = &channels[0].source else {
            panic!("expected keyframes");
        };
        assert!(
            curve
                .keyframes()
                .iter()
                .all(|keyframe| keyframe.interpolation == Interpolation::Bezier)
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    project.read_with(cx, |project, cx| {
        let layer = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer_id)
            .unwrap();
        let channels = keyframes::row_channels(layer, &row).unwrap();
        let ChannelSource::Keyframes(curve) = &channels[0].source else {
            panic!("expected keyframes");
        };
        assert!(
            curve
                .keyframes()
                .iter()
                .all(|keyframe| keyframe.interpolation == Interpolation::Linear)
        );
    });
}

/// Commit a `StringSteps` parameter (keys at layer-local frames 10 and 20)
/// on a node of the layer's network, and return the row it produces.
fn add_string_step_keys(
    project: &Entity<ProjectState>,
    comp: CompId,
    lid: LayerId,
    cx: &mut TestAppContext,
) -> PropertyRowId {
    let node_id = NodeId::next();
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp, lid, |l| {
            let mut steps = ravel_core::animation::step::StepCurve::new("a".to_string());
            steps.insert(10, "b".to_string());
            steps.insert(20, "c".to_string());
            let node = ravel_core::graph::Node::new(node_id, "text").with_param(
                "body",
                ravel_core::graph::ParameterValue::StringSteps(steps),
            );
            l.network = l.network.clone().add_node(node).unwrap();
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    PropertyRowId::Network {
        node: node_id,
        key: "body".into(),
    }
}

/// The completion criterion for a step row: its diamonds are hit testable
/// and draggable like any other row's, but the interpolation controls are
/// closed — a held string has no midpoint to interpolate towards.
#[gpui::test]
fn string_step_row_is_editable_without_interpolation(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, layer_id, cx);
    let step_row = add_string_step_keys(&project, comp_id, layer_id, cx);
    let float_row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);

            // The row exists, and its keys are where the painter draws
            // them: a hit test at the key's x finds it.
            let ppf = panel.state.pixels_per_frame();
            assert_eq!(
                panel.keyframe_at_content_x(layer_id, &step_row, 0, 20.0 * ppf),
                Some(20)
            );

            panel.selected_keyframes = HashSet::from([keyframe_ref(layer_id, &step_row, 0, 20)]);
            assert!(
                !panel.can_edit_selected_interpolation(),
                "a step key offers no interpolation mode"
            );
            panel.selected_keyframes = HashSet::from([keyframe_ref(layer_id, &float_row, 0, 0)]);
            assert!(
                panel.can_edit_selected_interpolation(),
                "a float key still does"
            );
            // One step key in a mixed selection closes the controls rather
            // than applying a mode to half of it.
            panel.selected_keyframes = HashSet::from([
                keyframe_ref(layer_id, &float_row, 0, 0),
                keyframe_ref(layer_id, &step_row, 0, 20),
            ]);
            assert!(!panel.can_edit_selected_interpolation());

            // Dragging the step key moves it, as one document change.
            panel.selected_keyframes = HashSet::from([keyframe_ref(layer_id, &step_row, 0, 20)]);
            let baselines = panel.move_keyframe_baselines();
            assert_eq!(baselines.len(), 1, "the step lane produced a baseline");
            panel.apply_keyframe_move_preview(&baselines, 5, cx);
        })
        .unwrap();

    project.read_with(cx, |project, cx| {
        let layer = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer_id)
            .unwrap();
        assert_eq!(
            keyframes::row_key_frames(layer, &step_row, 0),
            vec![10, 25],
            "the dragged step key landed five frames later"
        );
    });
}

#[gpui::test]
fn graph_keyframe_drag_moves_time_and_value_in_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, layer_id, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: layer_id,
        row: row.clone(),
        component: 0,
    };

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.state.select_channel(channel, false);
            panel.selected_keyframes = HashSet::from([keyframe_ref(layer_id, &row, 0, 0)]);
            let curves = selected_timeline_curves(&panel.state);
            let transform = CurveTransform::new(
                CurvePoint::new(0.0, 0.0),
                CurvePoint::new(20.0, 100.0),
                CurvePoint::new(200.0, 100.0),
            );
            panel.begin_graph_drag(
                &curves,
                CurveHit {
                    curve: 0,
                    frame: 0,
                    part: HitPart::Keyframe,
                },
                CurvePoint::new(0.0, 100.0),
                transform,
                (0.0, 0.0),
            );
            panel.drag_moved(50.0, 50.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();

    let moved = layer(&project, comp_id, layer_id, cx);
    let channels = keyframes::row_channels(&moved, &row).unwrap();
    let ChannelSource::Keyframes(curve) = &channels[0].source else {
        panic!("expected keyframes");
    };
    assert_eq!(curve.keyframes()[0].frame, 5);
    assert_eq!(curve.keyframes()[0].value, 50.0);

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let restored = layer(&project, comp_id, layer_id, cx);
    let channels = keyframes::row_channels(&restored, &row).unwrap();
    let ChannelSource::Keyframes(curve) = &channels[0].source else {
        panic!("expected keyframes");
    };
    assert_eq!(curve.keyframes()[0].frame, 0);
    assert_eq!(curve.keyframes()[0].value, 0.0);
}

/// Invariant 3, the keyframe arms: a keyframe dragged out and dropped back
/// on its own frame changed nothing, so it records nothing. `MED-APP-07`
/// named the bar arms, but `MoveKeyframe` guarded only "the pointer has
/// not moved since the last event" — a drag that wandered and came back
/// re-applied a delta-0 preview and kept `changed: true`, so `drag_ended`
/// committed a no-op step.
///
/// **What this test drops**: the `delta == 0` arm in `MoveKeyframe` inside
/// [`TimelineGpuiPanel::drag_moved`]. Without it the undo below is spent
/// on the gesture — on its garbage step, or (with only the step removed)
/// on discarding a preview identical to the committed document — instead
/// of reaching the solo toggle.
#[gpui::test]
fn a_keyframe_drag_that_ends_where_it_started_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    // The last real edit — what one Ctrl+Z has to reach.
    window
        .update(cx, |panel, _window, cx| panel.toggle_solo(a, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(layer(&project, comp_id, a, cx).solo);

    window
        .update(cx, |panel, _window, cx| {
            panel.selected_keyframes = HashSet::from([keyframe_ref(a, &row, 0, 10)]);
            let (origin_x, origin_y) = panel.area_origin.get();
            // Press the key at frame 10 (content x 40 at 4 px/frame).
            panel.channel_row_mouse_down(
                a,
                row.clone(),
                0,
                40.0,
                1,
                origin_x + 40.0,
                origin_y,
                false,
                cx,
            );
            assert!(matches!(panel.drag, TimelineDrag::MoveKeyframe { .. }));
            // Ten frames out, then home again.
            panel.drag_moved(origin_x + 80.0, origin_y, false, false, cx);
            panel.drag_moved(origin_x + 40.0, origin_y, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let placed = layer(&project, comp_id, a, cx);
    assert!(
        keyframes::has_keyframe_at(&placed, &row, 0, 0)
            && keyframes::has_keyframe_at(&placed, &row, 0, 10),
        "the gesture left both keys on their own frames"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        !layer(&project, comp_id, a, cx).solo,
        "one undo reached the last real edit, so the gesture recorded none"
    );
}

/// The curve-editor half of the same rule: `GraphKeyframes` kept a sticky
/// `changed` (`changed || frame_delta != 0 || value_delta != 0.0`), so a
/// key dragged in frame/value space and dropped back on itself committed
/// a step that changed nothing.
///
/// **What this test drops**: the `frame_delta == 0 && value_delta == 0.0`
/// arm in `GraphKeyframes` inside [`TimelineGpuiPanel::drag_moved`].
#[gpui::test]
fn a_graph_keyframe_drag_that_ends_where_it_started_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, layer_id, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: layer_id,
        row: row.clone(),
        component: 0,
    };

    window
        .update(cx, |panel, _window, cx| panel.toggle_solo(layer_id, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(layer(&project, comp_id, layer_id, cx).solo);

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.state.select_channel(channel, false);
            panel.selected_keyframes = HashSet::from([keyframe_ref(layer_id, &row, 0, 0)]);
            let curves = selected_timeline_curves(&panel.state);
            let transform = CurveTransform::new(
                CurvePoint::new(0.0, 0.0),
                CurvePoint::new(20.0, 100.0),
                CurvePoint::new(200.0, 100.0),
            );
            let press = CurvePoint::new(0.0, 100.0);
            panel.begin_graph_drag(
                &curves,
                CurveHit {
                    curve: 0,
                    frame: 0,
                    part: HitPart::Keyframe,
                },
                press,
                transform,
                (0.0, 0.0),
            );
            // Five frames and fifty units away, then back onto the press.
            panel.drag_moved(50.0, 50.0, false, false, cx);
            panel.drag_moved(press.x as f32, press.y as f32, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();

    let placed = layer(&project, comp_id, layer_id, cx);
    let channels = keyframes::row_channels(&placed, &row).unwrap();
    let ChannelSource::Keyframes(curve) = &channels[0].source else {
        panic!("expected keyframes");
    };
    assert_eq!(
        (curve.keyframes()[0].frame, curve.keyframes()[0].value),
        (0, 0.0),
        "the gesture left the key on its own frame and value"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert!(
        !layer(&project, comp_id, layer_id, cx).solo,
        "one undo reached the last real edit, so the gesture recorded none"
    );
}

#[gpui::test]
fn graph_rubber_band_replaces_and_shift_adds_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, layer_id, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let first = keyframe_ref(layer_id, &row, 0, 0);
    let second = keyframe_ref(layer_id, &row, 0, 10);

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.state.select_channel(
                TimelineChannelRef {
                    layer: layer_id,
                    row: row.clone(),
                    component: 0,
                },
                false,
            );
            let curves = selected_timeline_curves(&panel.state);
            let transform = CurveTransform::new(
                CurvePoint::new(0.0, 0.0),
                CurvePoint::new(20.0, 100.0),
                CurvePoint::new(200.0, 100.0),
            );
            let start = CurvePoint::new(-5.0, 90.0);
            panel.drag = TimelineDrag::GraphRubberBand {
                curves: curves.clone(),
                transform,
                graph_origin: (0.0, 0.0),
                start,
                current: start,
                initial_selection: HashSet::new(),
                additive: false,
                moved: false,
            };
            panel.drag_moved(5.0, 105.0, false, false, cx);
            assert_eq!(panel.selected_keyframes, HashSet::from([first.clone()]));
            panel.drag_ended(cx);

            panel.selected_keyframes = HashSet::from([second.clone()]);
            panel.drag = TimelineDrag::GraphRubberBand {
                curves,
                transform,
                graph_origin: (0.0, 0.0),
                start,
                current: start,
                initial_selection: HashSet::from([second.clone()]),
                additive: true,
                moved: false,
            };
            panel.drag_moved(5.0, 105.0, true, false, cx);
            assert_eq!(panel.selected_keyframes, HashSet::from([first, second]));
            panel.drag_ended(cx);
        })
        .unwrap();
}

#[gpui::test]
fn multi_graph_handle_drag_separates_and_undoes(cx: &mut TestAppContext) {
    let (window, project, comp_id, layer_id, _b) = setup(cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    project.update(cx, |project, cx| {
        let doc =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layer_id, |layer| {
                let mut curve = KeyframeCurve::new();
                curve.insert_keyframe(
                    ravel_core::animation::curve::Keyframe::new(0, 0.0, Interpolation::Bezier)
                        .with_tangents(Vec2(-2.0, -10.0), Vec2(4.0, 20.0)),
                );
                curve.insert_keyframe(
                    ravel_core::animation::curve::Keyframe::new(10, 50.0, Interpolation::Bezier)
                        .with_tangents(Vec2(-4.0, -20.0), Vec2(3.0, 10.0)),
                );
                curve.insert(20, 100.0, Interpolation::Linear);
                layer.transform.position[0] = AnimationChannel::keyframes(curve);
            })
            .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    let channel = TimelineChannelRef {
        layer: layer_id,
        row: row.clone(),
        component: 0,
    };

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.state.select_channel(channel, false);
            panel.selected_keyframes = HashSet::from([
                keyframe_ref(layer_id, &row, 0, 0),
                keyframe_ref(layer_id, &row, 0, 10),
            ]);
            let curves = selected_timeline_curves(&panel.state);
            let transform = CurveTransform::new(
                CurvePoint::new(0.0, 0.0),
                CurvePoint::new(20.0, 100.0),
                CurvePoint::new(200.0, 100.0),
            );
            panel.begin_graph_drag(
                &curves,
                CurveHit {
                    curve: 0,
                    frame: 0,
                    part: HitPart::TangentOut,
                },
                CurvePoint::new(40.0, 80.0),
                transform,
                (0.0, 0.0),
            );
            panel.drag_moved(50.0, 70.0, false, true, cx);
            panel.drag_ended(cx);
        })
        .unwrap();

    let edited = layer(&project, comp_id, layer_id, cx);
    let channels = keyframes::row_channels(&edited, &row).unwrap();
    let ChannelSource::Keyframes(curve) = &channels[0].source else {
        panic!("expected keyframes");
    };
    assert_eq!(curve.keyframes()[0].tangent_out, Vec2(5.0, 30.0));
    assert_eq!(curve.keyframes()[0].tangent_in, Vec2(-2.0, -10.0));
    assert_eq!(curve.keyframes()[1].tangent_out, Vec2(4.0, 20.0));
    assert_eq!(curve.keyframes()[1].tangent_in, Vec2(-4.0, -20.0));

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let restored = layer(&project, comp_id, layer_id, cx);
    let channels = keyframes::row_channels(&restored, &row).unwrap();
    let ChannelSource::Keyframes(curve) = &channels[0].source else {
        panic!("expected keyframes");
    };
    assert_eq!(curve.keyframes()[0].tangent_out, Vec2(4.0, 20.0));
    assert_eq!(curve.keyframes()[1].tangent_out, Vec2(3.0, 10.0));
}

fn keyframe_ref(layer: LayerId, row: &PropertyRowId, component: usize, frame: u64) -> KeyframeRef {
    KeyframeRef {
        layer,
        row: row.clone(),
        component,
        frame,
    }
}

#[test]
fn selection_after_move_preserves_overlapping_destinations() {
    let layer = LayerId::next();
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let origin_selection = HashSet::from([
        keyframe_ref(layer, &row, 0, 0),
        keyframe_ref(layer, &row, 0, 10),
    ]);
    let baselines = vec![KeyframeChannelBaseline {
        layer,
        row: row.clone(),
        component: 0,
        keys: keyframes::RowKeys::Curve(KeyframeCurve::new()),
        origin_frames: vec![0, 10],
    }];

    assert_eq!(
        TimelineGpuiPanel::selection_after_move(&origin_selection, &baselines, 10),
        HashSet::from([
            keyframe_ref(layer, &row, 0, 10),
            keyframe_ref(layer, &row, 0, 20),
        ])
    );
}

#[gpui::test]
fn shift_click_toggles_keyframe_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            let (origin_x, origin_y) = panel.area_origin.get();
            panel.channel_row_mouse_down(a, row.clone(), 0, 0.0, 1, origin_x, origin_y, false, cx);
            panel.drag_ended(cx);
            panel.channel_row_mouse_down(
                a,
                row.clone(),
                0,
                40.0,
                1,
                origin_x + 40.0,
                origin_y,
                true,
                cx,
            );
            panel.drag_ended(cx);
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10),])
            );

            panel.channel_row_mouse_down(a, row.clone(), 0, 0.0, 1, origin_x, origin_y, true, cx);
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 10)])
            );

            // A plain press on an unselected diamond still replaces the
            // selection immediately.
            panel.channel_row_mouse_down(a, row.clone(), 0, 0.0, 1, origin_x, origin_y, false, cx);
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 0)])
            );
            panel.drag_ended(cx);
        })
        .unwrap();
}

#[gpui::test]
fn rubber_band_selects_keyframe_centers(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.toggle_layer_expanded(a);
            panel.state.toggle_property_expanded(a, row.clone());
            let (origin_x, origin_y) = panel.area_origin.get();
            // Layer B's bar, then layer A's, then the Anchor Point row
            // (AE's first property) and Position, and then Position's
            // channel rows — so A's Position-X channel is half a property
            // row past two layer bars and two property rows. Derived from
            // the constants so the row heights can move without moving the
            // arithmetic. Start at empty frame 15 and drag left across the
            // keys at frames 0 and 10.
            let channel_center = 2.0 * LAYER_ROW_HEIGHT + 2.5 * PROPERTY_ROW_HEIGHT;
            panel.channel_row_mouse_down(
                a,
                row.clone(),
                0,
                60.0,
                1,
                origin_x + 60.0,
                origin_y + channel_center,
                false,
                cx,
            );
            panel.drag_moved(
                origin_x - 1.0,
                origin_y + channel_center + 4.0,
                false,
                false,
                cx,
            );
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10),])
            );
            panel.drag_ended(cx);
        })
        .unwrap();
}

/// A reveal filter reaches **every** derivation of the row layout at once:
/// the content height, hit testing and the rubber band all walk
/// `TimelinePanel::visible_property_rows`. They each re-derive the y
/// layout by hand (`MED-APP-13`), so a filter that reached only some of
/// them would silently shift hit testing against the picture below the
/// first hidden row. The painter reads the same list at the same place in
/// its own walk, which is what keeps it in step.
#[gpui::test]
fn a_reveal_filter_reaches_every_row_layout_derivation(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.toggle_layer_expanded(a);
            panel.state.toggle_property_expanded(a, row.clone());
            // Unfiltered, Anchor Point leads the tree and pushes the
            // Position channels down: the band over y 76..96 covers the
            // Position *group* row, which carries no diamonds.
            let band = ((0.0, 76.0), (200.0, 96.0));
            assert!(panel.keyframes_in_rect(band.0, band.1).is_empty());

            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Position), false);

            // Height: two layer bars, the Position row, its two channels.
            assert_eq!(
                panel.total_layer_height(),
                2.0 * LAYER_ROW_HEIGHT + 3.0 * PROPERTY_ROW_HEIGHT
            );
            // Hit testing follows the same layout…
            let at = |y| TimelineGpuiPanel::row_at_content_y_in(&panel.state, y);
            assert_eq!(
                at(2.0 * LAYER_ROW_HEIGHT + 1.0),
                Some(RowHit::PropertyGroup(a, row.clone())),
                "the filtered layer's first property row is Position"
            );
            assert_eq!(
                at(2.0 * LAYER_ROW_HEIGHT + PROPERTY_ROW_HEIGHT + 1.0),
                Some(RowHit::Channel(a, row.clone(), 0))
            );
            assert_eq!(
                at(2.0 * LAYER_ROW_HEIGHT + 3.0 * PROPERTY_ROW_HEIGHT + 1.0),
                None,
                "nothing is left below the filtered tree"
            );
            // …and so does the rubber band: the same band now sits over
            // the Position X channel and catches both of its keys.
            assert_eq!(
                panel.keyframes_in_rect(band.0, band.1),
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)])
            );

            // A filter with no matching row empties the layer instead of
            // erroring: only the two layer bars are left.
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::AudioGain), false);
            assert_eq!(panel.total_layer_height(), 2.0 * LAYER_ROW_HEIGHT);
            assert_eq!(
                TimelineGpuiPanel::row_at_content_y_in(&panel.state, 2.0 * LAYER_ROW_HEIGHT + 1.0),
                None
            );
            cx.notify();
        })
        .unwrap();
}

/// The chord's action reaches the panel: the binding table and the handler
/// table are separate lists, so nothing but a dispatch proves they meet.
#[gpui::test]
fn a_reveal_action_reaches_the_panel(cx: &mut TestAppContext) {
    let (window, ..) = setup(cx);
    window
        .update(cx, |panel, window, cx| {
            panel.focus_handle.focus(window, cx);
        })
        .unwrap();
    cx.update(|cx| cx.refresh_windows());
    cx.run_until_parked();

    cx.dispatch_action(window.into(), crate::workspace::TimelineRevealPosition);
    window
        .read_with(cx, |panel, _cx| {
            assert_eq!(
                panel.state.reveal_filters(),
                &HashSet::from([RevealFilter::Group(PropertyGroup::Position)])
            );
        })
        .unwrap();

    // The same action again clears it, the way pressing the key twice does.
    cx.dispatch_action(window.into(), crate::workspace::TimelineRevealPosition);
    window
        .read_with(cx, |panel, _cx| {
            assert!(panel.state.reveal_filters().is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn shift_empty_channel_click_keeps_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.toggle_layer_expanded(a);
            panel.state.toggle_property_expanded(a, row.clone());
            let selected = keyframe_ref(a, &row, 0, 0);
            panel.selected_keyframes.insert(selected.clone());
            let (origin_x, origin_y) = panel.area_origin.get();
            panel.channel_row_mouse_down(
                a,
                row,
                0,
                60.0,
                1,
                origin_x + 60.0,
                origin_y + 86.0,
                true,
                cx,
            );
            assert_eq!(panel.selected_keyframes, HashSet::from([selected.clone()]));
            panel.drag_ended(cx);
            assert_eq!(panel.selected_keyframes, HashSet::from([selected]));
        })
        .unwrap();
}

#[gpui::test]
fn plain_click_single_select_regression(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
            let (origin_x, origin_y) = panel.area_origin.get();
            panel.channel_row_mouse_down(
                a,
                row.clone(),
                0,
                40.0,
                1,
                origin_x + 40.0,
                origin_y,
                false,
                cx,
            );
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10),])
            );
            assert!(matches!(panel.drag, TimelineDrag::MoveKeyframe { .. }));
            panel.drag_ended(cx);
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 10)])
            );
        })
        .unwrap();
}

#[gpui::test]
fn plain_drag_on_selected_member_moves_full_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
            let (origin_x, origin_y) = panel.area_origin.get();
            panel.channel_row_mouse_down(a, row.clone(), 0, 0.0, 1, origin_x, origin_y, false, cx);
            assert_eq!(panel.selected_keyframes.len(), 2);
            panel.drag_moved(origin_x + 20.0, origin_y, false, false, cx);
            panel.drag_ended(cx);
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 5), keyframe_ref(a, &row, 0, 15),])
            );
        })
        .unwrap();

    let layer = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&layer, &row, 0, 5));
    assert!(keyframes::has_keyframe_at(&layer, &row, 0, 15));
    assert!(!keyframes::has_keyframe_at(&layer, &row, 0, 0));
    assert!(!keyframes::has_keyframe_at(&layer, &row, 0, 10));
}

/// A keyframe move drag (live moves + mouse-up) moves the key in layer
/// time and rolls back with one Document undo step (REQ-LAYER-004).
#[gpui::test]
fn batch_move_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, a, |layer| {
            keyframes::insert_keyframe(layer, &row, 0, 20);
            keyframes::set_channel_value(layer, &row, 0, 20, 200.0);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });

    window
        .update(cx, |panel, _window, cx| {
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
            panel.drag = TimelineDrag::MoveKeyframe {
                baselines: panel.move_keyframe_baselines(),
                origin_selection: panel.selected_keyframes.clone(),
                pressed: keyframe_ref(a, &row, 0, 0),
                collapse_on_click: false,
                current_delta: 0,
                grab_x: 0.0,
                changed: false,
            };
            // The first preview collides with the unselected frame-20
            // key; the second must rebuild from the baseline and restore
            // it instead of preserving the transient merge.
            panel.drag_moved(40.0, 0.0, false, false, cx); // +10 frames
            panel.drag_moved(20.0, 0.0, false, false, cx); // +5 frames
            panel.drag_ended(cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 5));
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 15));
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 20));
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 0));
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 10));
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 5), keyframe_ref(a, &row, 0, 15),])
            );
        })
        .unwrap();

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 0));
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 10));
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 20));
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 5));
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 15));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.selected_keyframes.is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn document_sync_drops_only_stale_keyframe_refs(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, _cx| {
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
        })
        .unwrap();
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, a, |layer| {
            keyframes::remove_keyframe(layer, &row, 0, 0);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    window
        .update(cx, |panel, _window, _cx| {
            assert_eq!(
                panel.selected_keyframes,
                HashSet::from([keyframe_ref(a, &row, 0, 10)])
            );
        })
        .unwrap();
}

/// A keyframe added at a comp frame lands in the document as one undo
/// step; undo removes it.
#[gpui::test]
fn add_keyframe_at_commits_and_undoes(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.add_keyframe_at(a, row.clone(), 0, 12, cx);
        })
        .unwrap();
    // start 0 / in 0: comp frame 12 is layer-local frame 12.
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 12));

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    let l = layer(&project, comp_id, a, cx);
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 12));
}

// ----- inline value scrub ---------------------------------------------------

/// The pass every tree change runs: it creates, refreshes and prunes the
/// inline scrubs. The paths that change the tree call it themselves; a
/// test that pokes `panel.state` directly stands in for them here.
fn sync(window: &gpui::WindowHandle<TimelineGpuiPanel>, cx: &mut TestAppContext) {
    window
        .update(cx, |panel, _window, cx| panel.sync_channel_scrubs(cx))
        .unwrap();
}

/// Expands the tree down to `channel`'s row, syncs, and returns the
/// scrub widget bound to that channel.
fn channel_scrub_widget(
    window: &gpui::WindowHandle<TimelineGpuiPanel>,
    channel: &TimelineChannelRef,
    cx: &mut TestAppContext,
) -> Entity<ScrubInputState> {
    window
        .update(cx, |panel, _window, _cx| {
            if !panel.state.is_layer_expanded(channel.layer) {
                panel.state.toggle_layer_expanded(channel.layer);
            }
            if !panel
                .state
                .is_property_expanded(channel.layer, &channel.row)
            {
                panel
                    .state
                    .toggle_property_expanded(channel.layer, channel.row.clone());
            }
        })
        .unwrap();
    sync(window, cx);
    window
        .read_with(cx, |panel, _cx| {
            let comp_id = panel.state.comp_id().expect("an active composition");
            panel
                .scrubs
                .get(&(comp_id, channel.clone()))
                .map(|scrub| scrub.state.clone())
                .expect("a scrub widget for the visible channel row")
        })
        .unwrap()
}

fn drag(state: &Entity<ScrubInputState>, dx: f32, cx: &mut TestAppContext) {
    state.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(dx, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();
}

/// The value under the playhead, as the header row reads it.
fn channel_value(
    project: &Entity<ProjectState>,
    comp: CompId,
    channel: &TimelineChannelRef,
    cx: &mut TestAppContext,
) -> Option<f32> {
    let l = layer(project, comp, channel.layer, cx);
    keyframes::channel_value_at(&l, &channel.row, channel.component, 0)
}

/// Dragging a channel row's value edits the document live and records
/// exactly one undo step for the whole gesture.
#[gpui::test]
fn a_channel_row_scrub_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);

    // 5px over a 4000-unit UI span (200px sweeps it) is +100.
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());
    assert!(
        (live - 100.0).abs() < 1e-3,
        "the drag moved the value: {live}"
    );
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(live),
        "the live change is in the document before the gesture ends"
    );

    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "one undo returns the pre-scrub value"
    );
    // Only a committed step can be redone: undoing an uncommitted live
    // preview also returns true but leaves nothing behind it.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(channel_value(&project, comp_id, &channel, cx), Some(live));
}

/// On a keyed row the scrub edits the key under the playhead, leaving the
/// row's other keys alone.
#[gpui::test]
fn a_scrub_on_a_keyed_row_updates_the_key_under_the_playhead(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: a,
        row: row.clone(),
        component: 0,
    };
    // start 0 / in 0: comp frame 10 is layer-local frame 10, where the
    // second key sits.
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(10, cx))
        .unwrap();
    let scrub = channel_scrub_widget(&window, &channel, cx);

    drag(&scrub, 5.0, cx);
    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    let l = layer(&project, comp_id, a, cx);
    assert!(
        keyframes::has_keyframe_at(&l, &row, 0, 10),
        "the key at the playhead is updated, not replaced by a constant"
    );
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 10),
        Some(200.0),
        "the key under the playhead carries the scrubbed value"
    );
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 0),
        Some(0.0),
        "the row's other key is untouched"
    );
}

/// The `HIGH-28` hole, on the Timeline: every document change syncs the
/// widgets — including the changes the drag itself makes — and a sync that
/// dropped the binding would drop the subscription the gesture-ending
/// `Commit` travels on, leaving the live value in the document with no
/// undo step in front of it.
#[gpui::test]
fn a_scrub_survives_the_sync_its_own_change_causes(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);

    // The live change reaches the document, whose observer syncs the panel.
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());
    window
        .read_with(cx, |panel, cx| {
            let bound = panel
                .scrubs
                .get(&(comp_id, channel.clone()))
                .expect("the binding survives");
            assert_eq!(
                bound.state.entity_id(),
                scrub.entity_id(),
                "the widget carrying the pending commit is the same one"
            );
            assert!(bound.state.read(cx).is_dragging());
        })
        .unwrap();

    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "one undo returns the pre-scrub value"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(channel_value(&project, comp_id, &channel, cx), Some(live));
}

/// A row taken out of the tree mid-gesture leaves the widget with no
/// element to move or release on, so the pointer can never end the drag.
/// The sync that removes the row ends it instead — the pending commit is
/// recorded without anyone calling `end_drag`, and the binding does not
/// sit dragging forever (which would also make it immune to pruning).
#[gpui::test]
fn a_row_that_leaves_the_tree_mid_gesture_still_commits(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());

    // A reveal filter drops the row: this is the last sync the gesture
    // will ever see.
    window
        .update(cx, |panel, _window, cx| {
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Opacity), false);
            panel.sync_channel_scrubs(cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert!(
        !scrub.read_with(cx, |state, _cx| state.is_dragging()),
        "the stranded gesture is ended, not left dragging"
    );
    window
        .read_with(cx, |panel, _cx| {
            assert!(
                !panel.scrubs.contains_key(&(comp_id, channel.clone())),
                "and its binding is gone once the commit has landed"
            );
        })
        .unwrap();

    assert_eq!(channel_value(&project, comp_id, &channel, cx), Some(live));
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "one undo returns the pre-scrub value"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(channel_value(&project, comp_id, &channel, cx), Some(live));
}

/// One gesture edits one frame. The playhead moves under a drag during
/// playback, and a gesture that followed it would leave a trail of keys
/// across the frames it passed instead of editing the one it started on.
#[gpui::test]
fn a_scrub_keeps_writing_the_frame_it_started_on(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: a,
        row: row.clone(),
        component: 0,
    };
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(10, cx))
        .unwrap();
    let scrub = channel_scrub_widget(&window, &channel, cx);

    drag(&scrub, 5.0, cx);
    // The playhead moves under the gesture (playback, or a ruler scrub
    // from a second pointer path).
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(0, cx))
        .unwrap();
    cx.run_until_parked();
    scrub.update(cx, |state, cx| {
        state.drag_to(10.0, &gpui::Modifiers::default(), cx);
        state.end_drag(cx);
    });
    cx.run_until_parked();

    let l = layer(&project, comp_id, a, cx);
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 10),
        Some(300.0),
        "the whole gesture wrote the frame it started on"
    );
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 0),
        Some(0.0),
        "the frame the playhead moved to is untouched"
    );
}

/// A value typed into a channel row's text field belongs to the frame that
/// was under the playhead when the field opened, not the one playback has
/// reached by the time Enter is pressed.
#[gpui::test]
fn a_typed_scrub_value_keys_the_frame_the_edit_started_on(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: a,
        row: row.clone(),
        component: 0,
    };
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(10, cx))
        .unwrap();
    let scrub = channel_scrub_widget(&window, &channel, cx);
    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(0, cx))
        .unwrap();
    cx.run_until_parked();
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

    let l = layer(&project, comp_id, a, cx);
    assert_eq!(keyframes::channel_value_at(&l, &row, 0, 10), Some(777.0));
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 0),
        Some(0.0),
        "the frame the playhead moved to is untouched"
    );
}

/// Clicking into the field and leaving it changes nothing, even though the
/// playhead moved in between (the phantom key it used to write is a
/// document change, so an unchanged layer also means no undo step).
#[gpui::test]
fn leaving_a_scrub_field_untouched_during_playback_records_nothing(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: a,
        row: row.clone(),
        component: 0,
    };
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(10, cx))
        .unwrap();
    let scrub = channel_scrub_widget(&window, &channel, cx);
    let before = layer(&project, comp_id, a, cx);
    window
        .update(cx, |_panel, window, cx| {
            scrub.update(cx, |state, cx| state.begin_edit(window, cx));
        })
        .unwrap();
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(0, cx))
        .unwrap();
    cx.run_until_parked();
    scrub.update(cx, |state, cx| state.commit_edit(cx));
    cx.run_until_parked();

    assert_eq!(layer(&project, comp_id, a, cx), before);
}

/// `render` must build no widgets. Creating entities and subscriptions
/// there is the mutation `.agents/rules/gpui.md` forbids, and a
/// subscription per frame is the shape the rule exists to stop; the sync
/// runs on the paths that change the tree instead.
#[gpui::test]
fn a_render_pass_builds_no_scrub_widgets(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    // Open the rows, then throw away what the tree-change sync built: from
    // here on only drawing happens.
    let _ = channel_scrub_widget(&window, &channel, cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.scrubs.clear();
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();

    window
        .read_with(cx, |panel, _cx| {
            assert!(
                panel.scrubs.is_empty(),
                "drawing the panel created {} scrub widget(s)",
                panel.scrubs.len()
            );
        })
        .unwrap();
}

/// A gesture that changed nothing emits no `Commit`, so nothing that rides
/// on that event can be trusted to clean up after it: the binding and the
/// captured frame have to go on the same path that ends the gesture.
#[gpui::test]
fn a_stranded_gesture_that_changed_nothing_leaves_nothing_behind(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);

    // Out and back: live changes fire, the release will emit nothing.
    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(5.0, &gpui::Modifiers::default(), cx);
        state.drag_to(0.0, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();

    // The row leaves the tree with the gesture still in flight.
    window
        .update(cx, |panel, _window, cx| {
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Opacity), false);
            panel.sync_channel_scrubs(cx);
        })
        .unwrap();
    cx.run_until_parked();

    assert!(!scrub.read_with(cx, |state, _cx| state.is_dragging()));
    window
        .read_with(cx, |panel, _cx| {
            assert!(
                panel.scrubs.is_empty(),
                "the binding goes with the gesture, commit or no commit"
            );
            assert!(
                panel.active_scrub.is_none(),
                "and so does the frame it captured"
            );
        })
        .unwrap();
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "the value is where the gesture left it"
    );
}

/// The lock path with the same shape: nothing to record, but the bindings
/// and the captured frame still have to go, and the lock must still be one
/// undo step of its own.
#[gpui::test]
fn locking_during_a_gesture_that_changed_nothing_records_only_the_lock(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);
    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(5.0, &gpui::Modifiers::default(), cx);
        state.drag_to(0.0, &gpui::Modifiers::default(), cx);
    });
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, cx| panel.toggle_lock(a, cx))
        .unwrap();
    cx.run_until_parked();

    assert!(!scrub.read_with(cx, |state, _cx| state.is_dragging()));
    let ended = scrub.entity_id();
    window
        .read_with(cx, |panel, _cx| {
            // The row is still on screen, so the sync that follows the
            // lock builds it a fresh widget — but the one that carried the
            // gesture is gone, and so is the frame it captured.
            assert!(
                panel
                    .scrubs
                    .values()
                    .all(|scrub| scrub.state.entity_id() != ended)
            );
            assert!(panel.active_scrub.is_none());
        })
        .unwrap();
    assert!(layer(&project, comp_id, a, cx).locked);

    // One step, the lock's own: the gesture had nothing to add.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let l = layer(&project, comp_id, a, cx);
    assert!(!l.locked);
    assert_eq!(
        keyframes::channel_value_at(&l, &channel.row, 0, 0),
        Some(0.0)
    );
}

/// The panel is the thing that carries the pending commit, and panes do
/// close. A gesture in flight when the panel is dropped has already
/// written live values through `apply_document`; those are committed on
/// the way out, so the edit keeps an undo step instead of being folded
/// into whatever commits next (`HIGH-28`, with the panel as the carrier).
#[gpui::test]
fn dropping_the_panel_mid_gesture_commits_the_live_change(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());
    drop(scrub);

    // The pane goes away with the pointer still down.
    window
        .update(cx, |_panel, window, _cx| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(live),
        "the live value stays"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "one undo covers the abandoned gesture"
    );
    // Only a committed step can be redone.
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    assert_eq!(channel_value(&project, comp_id, &channel, cx), Some(live));
}

/// A gesture that ends where it started records nothing — and must leave
/// nothing behind either. The frame it captured has to go with it, or the
/// next gesture on the same row writes the frame the previous one held.
#[gpui::test]
fn a_gesture_that_committed_nothing_leaves_no_captured_frame(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    let channel = TimelineChannelRef {
        layer: a,
        row: row.clone(),
        component: 0,
    };
    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(10, cx))
        .unwrap();
    let scrub = channel_scrub_widget(&window, &channel, cx);

    // Out and back: live changes fire, no commit closes the gesture.
    scrub.update(cx, |state, cx| {
        state.begin_drag(0.0);
        state.drag_to(5.0, &gpui::Modifiers::default(), cx);
        state.drag_to(0.0, &gpui::Modifiers::default(), cx);
        state.end_drag(cx);
    });
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, cx| panel.scrub_playhead(0, cx))
        .unwrap();
    cx.run_until_parked();
    drag(&scrub, 10.0, cx);
    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    let l = layer(&project, comp_id, a, cx);
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 0),
        Some(200.0),
        "the new gesture writes the frame the playhead is on now"
    );
    assert_eq!(
        keyframes::channel_value_at(&l, &row, 0, 10),
        Some(100.0),
        "the frame the abandoned gesture had captured is untouched"
    );
}

/// Locking a layer mid-gesture must not swallow the scrub: the live values
/// are already in the document, so the lock's own commit would fold them
/// into its undo step and the rest of the gesture would be dropped in
/// silence. The gesture is finalized first and keeps its own step.
#[gpui::test]
fn locking_a_layer_mid_gesture_finalizes_the_scrub_first(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());

    window
        .update(cx, |panel, _window, cx| panel.toggle_lock(a, cx))
        .unwrap();
    cx.run_until_parked();

    assert!(
        !scrub.read_with(cx, |state, _cx| state.is_dragging()),
        "the gesture is ended, not left half-applied"
    );
    assert!(layer(&project, comp_id, a, cx).locked);

    // Two steps, in order: the lock, then the scrub.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let l = layer(&project, comp_id, a, cx);
    assert!(!l.locked);
    assert_eq!(
        keyframes::channel_value_at(&l, &channel.row, 0, 0),
        Some(live),
        "undoing the lock leaves the scrubbed value in place"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "the gesture kept an undo step of its own"
    );
}

/// Delete is keyboard-reachable, so it can land while a pointer drag is
/// still running. Like the lock, it must not swallow the live gesture into
/// its own undo step.
#[gpui::test]
fn deleting_a_layer_mid_gesture_finalizes_the_scrub_first(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: b,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let scrub = channel_scrub_widget(&window, &channel, cx);
    drag(&scrub, 5.0, cx);
    let live = scrub.read_with(cx, |state, _cx| state.value());

    // Delete the *other* layer, so the scrubbed one survives and its step
    // can be inspected.
    window
        .update(cx, |panel, _window, cx| panel.delete_layer(a, cx))
        .unwrap();
    cx.run_until_parked();

    assert!(
        !scrub.read_with(cx, |state, _cx| state.is_dragging()),
        "the gesture is ended, not left half-applied"
    );

    // Two steps, in order: the delete, then the scrub.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let l = layer(&project, comp_id, b, cx);
    assert_eq!(
        keyframes::channel_value_at(&l, &channel.row, 0, 0),
        Some(live),
        "undoing the delete leaves the scrubbed value in place"
    );
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "the gesture kept an undo step of its own"
    );
}

/// With a reveal filter on, the scrubs belong to the rows that are shown,
/// and one of them writes its own channel — in that row's display units
/// (Opacity is a percentage, as in the Properties panel).
#[gpui::test]
fn a_filtered_tree_scrubs_the_row_it_shows(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let opacity = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Opacity),
        component: 0,
    };
    let position = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    // Open both rows first, so the filter is what leaves one behind.
    let _ = channel_scrub_widget(&window, &position, cx);
    let _ = channel_scrub_widget(&window, &opacity, cx);
    window
        .update(cx, |panel, _window, _cx| {
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Opacity), false);
        })
        .unwrap();
    sync(&window, cx);

    window
        .read_with(cx, |panel, _cx| {
            assert_eq!(
                panel.scrubs.keys().collect::<Vec<_>>(),
                vec![&(comp_id, opacity.clone())],
                "only the rows the filter shows keep a scrub"
            );
        })
        .unwrap();

    let scrub = window
        .read_with(cx, |panel, _cx| {
            panel.scrubs[&(comp_id, opacity.clone())].state.clone()
        })
        .unwrap();
    assert_eq!(
        scrub.read_with(cx, |state, _cx| state.value()),
        100.0,
        "opacity reads as a percentage"
    );
    // 100-unit UI span: -40px is -20 percentage points.
    drag(&scrub, -40.0, cx);
    scrub.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();

    let value = channel_value(&project, comp_id, &opacity, cx).expect("opacity is editable");
    assert!(
        (value - 0.8).abs() < 1e-4,
        "the percentage is stored as a fraction: {value}"
    );
    assert_eq!(
        channel_value(&project, comp_id, &position, cx),
        Some(0.0),
        "the filtered-out row is untouched"
    );
}

/// `LayerId`s recur across compositions, and the property expansion the
/// tree is drawn from is keyed by layer alone — so a binding of the
/// composition being left must not be reused by the one being entered.
/// It writes to the composition it was built for, and reusing it would
/// edit a layer the user is no longer looking at.
#[gpui::test]
fn a_composition_switch_does_not_reuse_a_recurring_layer_s_scrub(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let channel = TimelineChannelRef {
        layer: a,
        row: PropertyRowId::Shell(PropertyGroup::Position),
        component: 0,
    };
    let old = channel_scrub_widget(&window, &channel, cx);

    // A second composition whose layer reuses `a` — an unrelated layer.
    let new_comp_id = project.update(cx, |project, cx| {
        let new_comp_id = CompId::next();
        let comp = ravel_core::composition::Composition::new(
            new_comp_id,
            "Other",
            (1920, 1080),
            FrameRate::new(30, 1),
            300,
        )
        .add_layer(Layer::new(a, "unrelated", stub_network()).with_time(0, 0, 100));
        let mut doc = project.document(cx).clone();
        doc.compositions
            .insert(new_comp_id, std::sync::Arc::new(comp));
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.set_active_composition(Some(new_comp_id), cx);
        new_comp_id
    });
    cx.run_until_parked();
    sync(&window, cx);

    let fresh = window
        .read_with(cx, |panel, _cx| {
            assert!(
                !panel.scrubs.contains_key(&(comp_id, channel.clone())),
                "the composition left behind keeps no binding"
            );
            panel.scrubs[&(new_comp_id, channel.clone())].state.clone()
        })
        .unwrap();
    assert_ne!(
        fresh.entity_id(),
        old.entity_id(),
        "the new composition's row gets its own widget"
    );

    drag(&fresh, 5.0, cx);
    fresh.update(cx, |state, cx| {
        state.end_drag(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        channel_value(&project, new_comp_id, &channel, cx),
        Some(100.0),
        "the scrub writes to the composition on screen"
    );
    assert_eq!(
        channel_value(&project, comp_id, &channel, cx),
        Some(0.0),
        "the same-numbered layer of the other composition is untouched"
    );
}

/// Invariant 2 (selection lifetime): a keyframe selection belongs to the
/// row it was made in, so clicking a layer header ends it. The bar row
/// already cleared it; the header row did not, and Delete then removed a
/// keyframe of the *previous* layer — one that may sit in a collapsed row
/// nobody can see — instead of the layer the click just selected.
///
/// **What this test drops**: the `selected_keyframes.clear()` in
/// [`TimelineGpuiPanel::select_layer_with_mode`], the header click's
/// selection path. Without it Delete deletes layer A's key at frame 10 and
/// leaves layer B in the composition.
#[gpui::test]
fn a_layer_header_click_ends_the_keyframe_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, window, cx| {
            panel.select_layer(a, cx);
            panel.selected_keyframes = HashSet::from([keyframe_ref(a, &row, 0, 10)]);
            // What a click on layer B's header runs.
            panel.select_layer_with_mode(b, LayerClickMode::Replace, cx);
            assert!(
                panel.selected_keyframes.is_empty(),
                "the keyframe selection outlived the row it belonged to"
            );
            panel.on_delete(&EditDelete, window, cx);
        })
        .unwrap();

    let l = layer(&project, comp_id, a, cx);
    assert!(
        keyframes::has_keyframe_at(&l, &row, 0, 10),
        "Delete was aimed at the clicked layer, not at a stale keyframe"
    );
    project.read_with(cx, |project, cx| {
        let comp = project.document(cx).get_composition(comp_id).unwrap();
        assert!(comp.get_layer(b).is_none(), "the clicked layer is deleted");
        assert!(comp.get_layer(a).is_some(), "and the other one stands");
    });
}

/// Batch Delete removes every selected keyframe while preserving the
/// layer, and one undo restores the entire selection's edit.
#[gpui::test]
fn batch_delete_commits_one_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, window, cx| {
            panel.select_layer(a, cx);
            panel.selected_keyframes =
                HashSet::from([keyframe_ref(a, &row, 0, 0), keyframe_ref(a, &row, 0, 10)]);
            panel.on_delete(&EditDelete, window, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 0));
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 10));
    window
        .update(cx, |panel, _window, _cx| {
            assert!(panel.selected_keyframes.is_empty());
        })
        .unwrap();

    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
    });
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 0));
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 10));
}

/// Diamonds and their hit test use the comp frame (`local - in + start`):
/// a layer trimmed to in=5 starting at 10 shows its local-0 key at comp
/// frame 5 — not at frame 10 (the old `key + start` bug).
#[gpui::test]
fn keyframe_hit_test_uses_comp_frame_with_in_offset(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_layer(project.document(cx), comp_id, a, |l| {
            l.start_frame = 10;
            l.in_frame = 5;
            l.out_frame = 105;
            let mut curve = KeyframeCurve::new();
            curve.insert(0, 0.0, Interpolation::Linear);
            l.transform.position[0] = AnimationChannel::keyframes(curve);
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    let row = PropertyRowId::Shell(PropertyGroup::Position);
    window
        .update(cx, |panel, _window, _cx| {
            // Default zoom (4 px/frame), no scroll: comp frame 5 → x 20.
            assert_eq!(panel.keyframe_at_content_x(a, &row, 0, 20.0), Some(0));
            // The buggy `local + start` placement (comp frame 10 → x 40)
            // must not hit.
            assert_eq!(panel.keyframe_at_content_x(a, &row, 0, 40.0), None);
        })
        .unwrap();
}

/// A scrub drag keeps tracking through `drag_moved` after the pointer
/// leaves the ruler (the ruler mousedown arms `TimelineDrag::Scrub`).
#[gpui::test]
fn scrub_drag_tracks_outside_the_ruler(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::Scrub;
            // Default zoom (4 px/frame); the ruler origin sits after the
            // 200 px header, so x 240 → frame 10. The y far below the
            // ruler must not matter.
            let origin = panel.ruler_origin_x.get();
            panel.drag_moved(origin + 40.0, 500.0, false, false, cx);
            assert_eq!(panel.playhead(), 10);
            panel.drag_moved(origin + 80.0, -50.0, false, false, cx);
            assert_eq!(panel.playhead(), 20);
            // Ending a scrub commits nothing and clears the drag.
            panel.drag_ended(cx);
            assert!(matches!(panel.drag, TimelineDrag::None));
        })
        .unwrap();
}

/// `Cmd`/`Ctrl` + wheel keeps the frame under the pointer in place when
/// the panel does not start at window x 0 — the Edit preset docks it
/// right of the node graph.
///
/// Breaks on: measuring the anchor from `HEADER_WIDTH` instead of the
/// painted ruler origin (the content slides sideways by the panel's
/// offset on every zoom).
#[gpui::test]
fn a_wheel_zoom_keeps_the_frame_under_the_pointer_in_a_docked_panel(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, _cx| {
            // As if the panel sat 600 px into the window.
            let origin = HEADER_WIDTH + 600.0;
            panel.ruler_origin_x.set(origin);
            let pointer = origin + 40.0;
            let frame_under = |panel: &TimelineGpuiPanel| -> f64 {
                40.0 / panel.state.pixels_per_frame() + panel.state.scroll_offset()
            };

            let before = frame_under(panel);
            panel.zoom_time_at(pointer, 1.2);
            let after = frame_under(panel);
            assert!(
                (before - after).abs() < 1.0e-9,
                "the frame under the pointer moved from {before} to {after}",
            );
        })
        .unwrap();
}

/// Clicking empty space below the layer rows clears the selection and
/// the Properties target that was showing it.
#[gpui::test]
fn empty_area_click_deselects_the_layer(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.deselect_layer(cx);
            assert_eq!(panel.selected_layer(cx), None);
        })
        .unwrap();
    cx.update(|cx| {
        let target = crate::panels::properties_target(cx);
        assert!(matches!(target, crate::panels::PropertiesTarget::Empty));
    });
}

/// Deselecting must not steal a node-properties target that replaced
/// the layer view after the selection was made.
#[gpui::test]
fn deselect_does_not_steal_the_node_properties_target(cx: &mut TestAppContext) {
    let (window, _project, comp_id, a, _b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| panel.select_layer(a, cx))
        .unwrap();
    let node_target = crate::panels::PropertiesTarget::Nodes {
        network: NetworkPath::layer(comp_id, a),
        ids: vec![NodeId::next()],
    };
    cx.update(|cx| {
        crate::panels::set_properties_target(node_target, cx);
    });

    window
        .update(cx, |panel, _window, cx| panel.deselect_layer(cx))
        .unwrap();
    cx.update(|cx| {
        let target = crate::panels::properties_target(cx);
        assert!(
            matches!(target, crate::panels::PropertiesTarget::Nodes { .. }),
            "a node target must survive an empty-area deselect"
        );
    });
}

/// Navigator ◀/▶ jump to the nearest keyframe before/after the
/// playhead, in comp frames (start/in offsets included).
#[gpui::test]
fn navigator_jumps_between_keyframes(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx); // local keys at 0, 10
    // Offset the layer: local 0 → comp 5, local 10 → comp 15.
    project.update(cx, |project, cx| {
        let doc = update_layer(project.document(cx), comp_id, a, |l| {
            l.start_frame = 10;
            l.in_frame = 5;
            l.out_frame = 105;
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::None, cx);
    });
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.set_playhead(9);
            panel.jump_to_prev_keyframe(a, &row, cx);
            assert_eq!(panel.playhead(), 5);
            // Strictly-before: another prev from 5 has nowhere to go.
            panel.jump_to_prev_keyframe(a, &row, cx);
            assert_eq!(panel.playhead(), 5);
            panel.jump_to_next_keyframe(a, &row, cx);
            assert_eq!(panel.playhead(), 15);
            panel.jump_to_next_keyframe(a, &row, cx);
            assert_eq!(panel.playhead(), 15);
        })
        .unwrap();
}

/// Navigator ◆ inserts keys on every channel of the row at the playhead
/// as one undo step; a second toggle removes them again.
#[gpui::test]
fn navigator_toggle_round_trips_all_channels(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.set_playhead(7);
            panel.toggle_row_keyframe(a, &row, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 7));
    assert!(keyframes::has_keyframe_at(&l, &row, 1, 7));

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_row_keyframe(a, &row, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 7));
    assert!(!keyframes::has_keyframe_at(&l, &row, 1, 7));

    // Each toggle was exactly one undo step.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let l = layer(&project, comp_id, a, cx);
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 7));
    assert!(keyframes::has_keyframe_at(&l, &row, 1, 7));
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    let l = layer(&project, comp_id, a, cx);
    assert!(!keyframes::has_keyframe_at(&l, &row, 0, 7));
}

/// A partially keyed row completes the missing channels instead of
/// removing the existing key; locked layers reject the toggle.
#[gpui::test]
fn navigator_toggle_completes_partial_rows_and_respects_lock(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx); // X keys at 0, 10
    let row = PropertyRowId::Shell(PropertyGroup::Position);

    window
        .update(cx, |panel, _window, cx| {
            panel.state.set_playhead(10);
            panel.toggle_row_keyframe(a, &row, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    // X already had a key at 10; Y gained one — nothing was removed.
    assert!(keyframes::has_keyframe_at(&l, &row, 0, 10));
    assert!(keyframes::has_keyframe_at(&l, &row, 1, 10));

    window
        .update(cx, |panel, _window, cx| {
            panel.toggle_lock(a, cx);
            panel.toggle_row_keyframe(a, &row, cx);
        })
        .unwrap();
    let l = layer(&project, comp_id, a, cx);
    assert!(
        keyframes::has_keyframe_at(&l, &row, 0, 10),
        "locked layers must reject the navigator toggle"
    );
}

/// Shift ranges over the stack and the platform modifier toggles, both
/// writing the one shared selection (REQ-UI-013). The anchor stays first,
/// which is what a following range extends from.
#[gpui::test]
fn modified_clicks_range_and_toggle_the_layer_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let c = project.update(cx, |project, cx| {
        let c = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(c, "C", stub_network()).with_time(0, 0, 100),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        c
    });
    cx.run_until_parked();

    let selection = |cx: &mut TestAppContext| cx.update(|cx| crate::panels::layer_selection(cx));

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.select_layer_with_mode(c, LayerClickMode::Range, cx);
        })
        .unwrap();
    assert_eq!(
        selection(cx).layers(),
        [a, b, c],
        "a range spans the stack from the anchor to the clicked layer"
    );

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
        })
        .unwrap();
    assert_eq!(selection(cx).layers(), [a, c], "the toggle drops the layer");

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
        })
        .unwrap();
    assert_eq!(
        selection(cx).layers(),
        [b, a, c],
        "re-adding makes the layer the anchor"
    );

    window
        .update(cx, |panel, _window, cx| panel.select_layer(b, cx))
        .unwrap();
    assert_eq!(
        selection(cx).layers(),
        [b],
        "a plain click replaces the whole selection"
    );
}

/// Several selected layers publish the read-only multi-layer Properties
/// subject, and the node editor closes: a single-layer editor has no view of
/// a multi-layer selection (REQ-UI-013). Nothing may be left pointing into
/// the closed network — the Viewer bbox reads `CanvasSelection`.
#[gpui::test]
fn a_multi_layer_selection_closes_the_network_and_shows_the_layers_target(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let editor = cx.add_window(|window, cx| {
        crate::panels::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });
    let node = layer(&project, comp_id, a, cx)
        .network
        .nodes()
        .next()
        .expect("a node")
        .id;

    window
        .update(cx, |panel, _window, cx| panel.select_layer(a, cx))
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, cx| {
            assert_eq!(editor.context(), Some(&NetworkPath::layer(comp_id, a)));
            // A node of that network is selected, as after a canvas click.
            crate::panels::set_canvas_selection(
                Some(NetworkPath::layer(comp_id, a)),
                HashSet::from([node]),
                cx,
            );
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
        })
        .unwrap();
    cx.run_until_parked();

    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(
                editor.context(),
                None,
                "two selected layers close the network"
            );
        })
        .unwrap();
    cx.update(|cx| {
        let selection = crate::panels::canvas_selection(cx);
        assert!(
            selection.nodes.is_empty() && selection.path.is_none(),
            "no stale node selection may drive the Viewer bbox"
        );
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Layers { comp_id: c, layer_ids }
                    if *c == comp_id && layer_ids == &vec![b, a]
            ),
            "Properties inspects the whole selection, in selection order"
        );
    });

    // Back to one layer: the editor reopens that layer's network.
    window
        .update(cx, |panel, _window, cx| panel.select_layer(b, cx))
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), Some(&NetworkPath::layer(comp_id, b)));
        })
        .unwrap();
    cx.update(|cx| {
        assert!(matches!(
            crate::panels::properties_target(cx),
            crate::panels::PropertiesTarget::Layer { layer_id, .. } if layer_id == b
        ));
    });
}

/// A delete aimed at a row of the selection removes the whole selection in
/// one undo step; a row outside it takes only itself, leaving the selection
/// alone (REQ-UI-013 bulk editing).
#[gpui::test]
fn deleting_a_selected_row_deletes_the_whole_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let c = project.update(cx, |project, cx| {
        let c = LayerId::next();
        let doc = ravel_ui::document::add_layer(
            project.document(cx),
            comp_id,
            Layer::new(c, "C", stub_network()).with_time(0, 0, 100),
        )
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        c
    });
    cx.run_until_parked();
    let layers = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .iter()
                .map(|layer| layer.id)
                .collect::<Vec<_>>()
        })
    };

    // A row outside the selection: only that row goes.
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            assert!(panel.delete_layer(c, cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(layers(cx), vec![a, b]);
    cx.update(|cx| {
        assert_eq!(
            crate::panels::layer_selection(cx).layers(),
            [a],
            "deleting an unselected row leaves the selection alone"
        );
    });

    // A row inside the selection: the whole selection goes, in one step.
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
            assert!(panel.delete_layer(a, cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert!(layers(cx).is_empty());
    cx.update(|cx| assert!(crate::panels::layer_selection(cx).is_empty()));

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        layers(cx),
        vec![a, b],
        "one undo brings back every deleted layer"
    );
}

/// A locked layer survives a bulk delete and stays selected.
#[gpui::test]
fn a_bulk_delete_protects_locked_layers(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(b, cx);
            panel.toggle_lock(b, cx);
            panel.select_layer(a, cx);
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
            assert!(panel.delete_layer(a, cx));
        })
        .unwrap();
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        let layers: Vec<LayerId> = project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .layers
            .iter()
            .map(|layer| layer.id)
            .collect();
        assert_eq!(layers, vec![b], "the locked layer is protected");
    });
    cx.update(|cx| {
        assert_eq!(
            crate::panels::layer_selection(cx).layers(),
            [b],
            "what survived stays selected"
        );
    });
}

/// A flag toggle aimed at a row of the selection applies to every selected
/// layer, uniformly and in one undo step.
#[gpui::test]
fn toggling_a_flag_on_a_selected_row_applies_to_the_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    let muted = |cx: &mut TestAppContext, id: LayerId| layer(&project, comp_id, id, cx).muted;

    // `b` starts muted, so the clicked row decides: both end up muted.
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(b, cx);
            panel.toggle_mute(b, cx);
            panel.select_layer(a, cx);
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
            panel.toggle_mute(a, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        muted(cx, a) && muted(cx, b),
        "the clicked row sets the value"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert!(
        !muted(cx, a) && muted(cx, b),
        "one undo restores both layers to the pre-toggle state"
    );
}

/// Duplicating a row of the selection duplicates every selected layer in one
/// undo step and selects the copies.
#[gpui::test]
fn duplicating_a_selected_row_duplicates_the_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);

    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.select_layer_with_mode(b, LayerClickMode::Toggle, cx);
            panel.duplicate_layers_from_row(a, cx);
        })
        .unwrap();
    cx.run_until_parked();

    let layers: Vec<LayerId> = project.read_with(cx, |project, cx| {
        project
            .document(cx)
            .get_composition(comp_id)
            .unwrap()
            .layers
            .iter()
            .map(|layer| layer.id)
            .collect()
    });
    assert_eq!(layers.len(), 4, "each source gained a copy: {layers:?}");
    cx.update(|cx| {
        let selection = crate::panels::layer_selection(cx);
        assert_eq!(selection.layers().len(), 2);
        assert!(
            selection.layers().iter().all(|id| *id != a && *id != b),
            "the copies are selected, not the sources"
        );
    });

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .len(),
            2,
            "one undo removes every copy"
        );
    });
}

/// Selecting and deselecting a Timeline layer drives the Node Editor,
/// while Properties remains targeted at the layer after selection.
#[gpui::test]
fn layer_selection_drives_node_editor_and_properties(cx: &mut TestAppContext) {
    let (window, _project, comp_id, _a, b) = setup(cx);

    let editor = cx.add_window(|window, cx| {
        crate::panels::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(b, cx);
        })
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), Some(&NetworkPath::layer(comp_id, b)));
        })
        .unwrap();
    cx.update(|cx| {
        assert!(matches!(
            crate::panels::properties_target(cx),
            crate::panels::PropertiesTarget::Layer { comp_id: selected_comp, layer_id }
                if selected_comp == comp_id && layer_id == b
        ));
    });

    window
        .update(cx, |panel, _window, cx| panel.deselect_layer(cx))
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), None);
        })
        .unwrap();
}

#[gpui::test]
fn duplicate_and_delete_keep_node_editor_in_sync(cx: &mut TestAppContext) {
    let (window, _project, comp_id, a, _b) = setup(cx);
    let editor = cx.add_window(|window, cx| {
        crate::panels::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });

    let copy = window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.duplicate_layer(a, cx).expect("duplicate")
        })
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), Some(&NetworkPath::layer(comp_id, copy)));
        })
        .unwrap();

    window
        .update(cx, |panel, _window, cx| panel.delete_selected_layers(cx))
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(editor.context(), None)
        })
        .unwrap();
}

#[gpui::test]
fn added_template_layer_becomes_active_network(cx: &mut TestAppContext) {
    let (window, _project, comp_id, _a, _b) = setup(cx);
    let editor = cx.add_window(|window, cx| {
        crate::panels::node_editor::NodeEditorPanel::new(
            ravel_ui::layout::PanelInstanceId(0),
            window,
            cx,
        )
    });

    let selected = window
        .update(cx, |panel, _window, cx| {
            panel.add_layer_from_template("shape", cx);
            panel.selected_layer(cx).expect("selected new layer")
        })
        .unwrap();
    cx.run_until_parked();
    editor
        .update(cx, |editor, _window, _cx| {
            assert_eq!(
                editor.context(),
                Some(&NetworkPath::layer(comp_id, selected))
            );
        })
        .unwrap();
}

/// The live-edit UI inspection finds the timecode field clipped while it
/// is being edited: the 24pt `Input` sits in a 22pt frame and loses 2pt at
/// the bottom (`HIGH-47`). This pins the *detection*, on the real layout,
/// so the inspection stays usable as the regression check for that fix.
/// When the clip is fixed, flip the assertion to "nothing clipped".
///
/// Breaks on: dropping a `debug_selector` from the toolbar or the
/// timecode field, or `inspect::clipped` no longer comparing a selector
/// with its nearest named ancestor.
#[gpui::test]
fn the_ui_inspection_finds_the_editing_timecode_clipped(cx: &mut TestAppContext) {
    let (window, ..) = setup(cx);
    window
        .update(cx, |panel, window, cx| {
            panel.begin_timecode_edit(window, cx)
        })
        .unwrap();
    let _visual = gpui::VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let clipped = window
        .update(cx, |_, window, _| {
            crate::live_edit::inspect::clipped(&crate::live_edit::inspect::elements(window))
        })
        .unwrap();
    let timecode = clipped
        .iter()
        .find(|c| c.selector == "timeline/toolbar/timecode/input")
        .unwrap_or_else(|| panic!("the editing timecode is not reported: {clipped:?}"));
    assert_eq!(timecode.ancestor, "timeline/toolbar/timecode");
    assert!(
        (timecode.overflow.bottom - 2.0).abs() < 0.5,
        "{:?}",
        timecode.overflow
    );
}

/// Rule 6, "a visible control does something": the graph editor's Fit
/// button can only put the value axis back on the data if something can
/// take it off. `Cmd`/`Ctrl` + `Shift` + wheel is that something
/// (`MED-APP-17`), and it is deliberately the *only* wheel chord that
/// changed — the plain wheel still scrolls and `Cmd`/`Ctrl` + wheel still
/// zooms time, both asserted here so the value zoom cannot be added by
/// stealing one of them.
///
/// Breaks on: dropping the `shift` branch from the wheel handler (Fit goes
/// inert again), routing the chord to `zoom_at` instead (time zoom moves),
/// dropping the graph-view guard in `zoom_curve_values` (the bar view pins
/// a range nobody can see), or inverting the reciprocal (the range widens
/// where the time axis zooms in).
#[gpui::test]
fn a_platform_shift_wheel_zooms_the_value_axis_and_fit_undoes_it(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.select_layer(a, cx);
            panel.state.set_view_mode(TimelineViewMode::Graph);
            cx.notify();
        })
        .unwrap();
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();

    let (graph_origin, graph_size) = window
        .read_with(cx, |panel, _cx| {
            (panel.area_origin.get(), panel.graph_area_size.get())
        })
        .unwrap();
    assert!(
        graph_size.1 > 0.0,
        "the graph area must be laid out for the pointer to sit inside it",
    );
    // A quarter down the graph: off-centre, so a zoom that ignored the
    // focus would land somewhere else.
    let pointer = point(
        px(graph_origin.0 + graph_size.0 / 2.0),
        px(graph_origin.1 + graph_size.1 / 4.0),
    );
    let wheel = |modifiers: Modifiers| gpui::ScrollWheelEvent {
        position: pointer,
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(40.0))),
        modifiers,
        ..Default::default()
    };
    let platform = Modifiers {
        platform: true,
        ..Default::default()
    };
    let platform_shift = Modifiers {
        platform: true,
        shift: true,
        ..Default::default()
    };

    // What the axis follows while it is auto, which is where the zoom
    // starts from.
    let auto = window
        .read_with(cx, |panel, _cx| {
            curve_value_bounds(&selected_timeline_curves(&panel.state))
                .unwrap_or((-CURVE_DEGENERATE_MARGIN, CURVE_DEGENERATE_MARGIN))
        })
        .unwrap();
    let range = |cx: &mut TestAppContext| {
        window
            .read_with(cx, |panel, _cx| panel.curve_value_range)
            .unwrap()
    };
    let pixels_per_frame = |cx: &mut TestAppContext| {
        window
            .read_with(cx, |panel, _cx| panel.state.pixels_per_frame())
            .unwrap()
    };
    assert!(range(cx).is_auto(), "the axis starts on the data");
    let time_zoom_before = pixels_per_frame(cx);

    visual.simulate_event(wheel(platform_shift));
    cx.run_until_parked();

    let zoomed = range(cx);
    assert!(
        !zoomed.is_auto(),
        "Cmd+Shift+wheel must pin the value range, or Fit has nothing to \
         put back",
    );
    let (min, max) = zoomed.bounds().expect("pinned bounds");
    assert!(
        max - min < auto.1 - auto.0,
        "scrolling up must zoom in: {min}..{max} is not narrower than \
         {auto:?}",
    );
    assert_eq!(
        pixels_per_frame(cx),
        time_zoom_before,
        "the value zoom must leave the time axis alone",
    );
    // The pointer sat a quarter down the area, so the value that was
    // under it has to still be under it — that is what makes the gesture
    // feel anchored, and it is the only thing that proves the focus came
    // from the pointer rather than from the middle of the graph.
    let focus = 0.25;
    let anchored = auto.1 - (auto.1 - auto.0) * focus;
    let after = max - (max - min) * focus;
    assert!(
        (anchored - after).abs() < 1.0e-6,
        "the value under the pointer moved from {anchored} to {after}",
    );

    window
        .update(cx, |panel, _window, cx| panel.fit_curve_values(cx))
        .unwrap();
    assert!(
        range(cx).is_auto(),
        "Fit must drop the pinned range — that is the whole button",
    );

    // The chord it was added beside is unchanged.
    visual.simulate_event(wheel(platform));
    cx.run_until_parked();
    assert!(
        pixels_per_frame(cx) > time_zoom_before,
        "Cmd+wheel must still zoom time",
    );
    assert!(range(cx).is_auto(), "and must not touch the value axis",);

    // Bar view has no value axis, so the chord does nothing at all there.
    let time_zoom_in_bars = pixels_per_frame(cx);
    window
        .update(cx, |panel, _window, cx| {
            panel.state.set_view_mode(TimelineViewMode::Bars);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    visual.simulate_event(wheel(platform_shift));
    cx.run_until_parked();
    assert!(
        range(cx).is_auto(),
        "bar view must not pin a range the user cannot see",
    );
    assert_eq!(
        pixels_per_frame(cx),
        time_zoom_in_bars,
        "and must not fall through to the time zoom either",
    );
}

/// The graph editor's value range is the shared `widgets::curve_view`
/// mechanism, not a Timeline-local one: pinning holds, and Fit puts the
/// axis back on the data. The Properties curve editor drives the same
/// type, so both panels zoom and fit identically.
#[gpui::test]
fn the_graph_value_range_is_the_shared_view_state(cx: &mut TestAppContext) {
    let (window, _project, _comp, _a, _b) = setup(cx);
    window
        .update(cx, |panel, _window, cx| {
            assert!(panel.curve_value_range.is_auto());
            assert_eq!(panel.curve_value_range.resolved((-2.0, 2.0)), (-2.0, 2.0));

            assert!(panel.curve_value_range.zoom((-2.0, 2.0), 0.5, 0.5));
            assert!(!panel.curve_value_range.is_auto());
            assert_eq!(panel.curve_value_range.resolved((-2.0, 2.0)), (-1.0, 1.0));

            panel.fit_curve_values(cx);
            assert!(
                panel.curve_value_range.is_auto(),
                "Fit follows the data again"
            );
            assert_eq!(panel.curve_value_range.resolved((-9.0, 9.0)), (-9.0, 9.0));
        })
        .unwrap();
}
// ----- playhead snapping and the AE timing chords -----------------------

/// `Shift` during a ruler scrub pulls the playhead onto a keyframe the
/// panel is showing — and onto nothing at all once the row is off screen,
/// which is the unit's completion criterion.
#[gpui::test]
fn a_shift_scrub_snaps_only_to_keyframes_on_screen(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    add_position_x_keys(&project, comp_id, a, cx); // local frames 0 and 10
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, cx| {
            panel.drag = TimelineDrag::Scrub;
            // 4 px/frame past the header: frame 10 sits 40 px into the
            // ruler, so +42 px is two pixels off the key and rounds to
            // frame 11 unaided.
            assert_eq!(panel.state.pixels_per_frame(), 4.0);
            let origin = panel.ruler_origin_x.get();
            panel.drag_moved(origin + 42.0, 0.0, false, false, cx);
            assert_eq!(panel.playhead(), 11, "without Shift the pointer decides");

            panel.state.toggle_layer_expanded(a);
            panel.drag_moved(origin + 42.0, 0.0, true, false, cx);
            assert_eq!(
                panel.playhead(),
                11,
                "an expanded layer whose property rows are collapsed still \
                 draws no diamonds, so there is nothing to snap to"
            );

            panel.state.toggle_property_expanded(
                a,
                ravel_ui::keyframes::PropertyRowId::Shell(PropertyGroup::Position),
            );
            panel.drag_moved(origin + 42.0, 0.0, true, false, cx);
            assert_eq!(panel.playhead(), 10, "Shift pulls onto the visible key");

            // Far enough away and the key has no claim on the pointer.
            panel.drag_moved(origin + 60.0, 0.0, true, false, cx);
            assert_eq!(panel.playhead(), 15);

            // A collapsed layer draws no keyframes, so there is nothing to
            // snap to even though the document still holds the keys.
            panel.state.toggle_layer_expanded(a);
            panel.drag_moved(origin + 42.0, 0.0, true, false, cx);
            assert_eq!(panel.playhead(), 11, "a collapsed row cannot pull");

            // Nor does a row the reveal filter is hiding (`UX-5`).
            panel.state.toggle_layer_expanded(a);
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Scale), false);
            panel.drag_moved(origin + 42.0, 0.0, true, false, cx);
            assert_eq!(panel.playhead(), 11, "a filtered-out row cannot pull");
        })
        .unwrap();
}

/// The split's completion criterion: one undo step, and the two halves
/// cover exactly the range the source layer covered.
#[gpui::test]
fn splitting_at_the_playhead_is_one_undo_over_the_selection(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    // A spans 0..100 and B spans 50..150, so frame 60 is inside both.
    window
        .update(cx, |panel, window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.set_playhead(60, cx);
            panel.on_split_layer(&TimelineSplitLayer, window, cx);
        })
        .unwrap();
    cx.run_until_parked();

    let ranges = |cx: &mut TestAppContext| -> Vec<(i64, i64)> {
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .iter()
                .map(|l| (l.start_frame, l.end_frame()))
                .collect()
        })
    };
    assert_eq!(
        ranges(cx),
        vec![(0, 60), (60, 100), (50, 60), (60, 150)],
        "each half sits directly above its source and the pair covers the source"
    );

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    assert_eq!(
        ranges(cx),
        vec![(0, 100), (50, 150)],
        "one undo, both layers"
    );
}

/// A playhead outside a layer has no cut to make, and a locked layer is
/// protected the way it is from a delete.
#[gpui::test]
fn a_split_outside_the_layer_or_on_a_locked_one_does_nothing(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    let layer_count = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .layers
                .len()
        })
    };

    window
        .update(cx, |panel, window, cx| {
            panel.select_layer(a, cx);
            panel.set_playhead(120, cx); // past A's end
            panel.on_split_layer(&TimelineSplitLayer, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(layer_count(cx), 2);

    window
        .update(cx, |panel, window, cx| {
            panel.toggle_lock(a, cx);
            panel.set_playhead(50, cx);
            panel.on_split_layer(&TimelineSplitLayer, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(layer_count(cx), 2, "a locked layer is not cut");
}

/// `[` and `]` slide the selection onto the playhead without retiming it,
/// and `]` leaves the layer's half-open end exactly on the playhead so the
/// next `[` butts against it.
#[gpui::test]
fn the_align_chords_move_the_selection_without_changing_its_duration(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, b) = setup(cx);
    window
        .update(cx, |panel, window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.set_playhead(70, cx);
            panel.on_align_layer_start(&TimelineAlignLayerStart, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        (
            layer(&project, comp_id, a, cx).start_frame,
            layer(&project, comp_id, a, cx).duration()
        ),
        (70, 100)
    );
    assert_eq!(layer(&project, comp_id, b, cx).start_frame, 70);

    window
        .update(cx, |panel, window, cx| {
            panel.on_align_layer_end(&TimelineAlignLayerEnd, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let aligned = layer(&project, comp_id, a, cx);
    assert_eq!(
        aligned.end_frame(),
        70,
        "the half-open end lands on the playhead"
    );
    assert_eq!(aligned.duration(), 100, "the trim is untouched");

    // Locked layers are protected here too.
    window
        .update(cx, |panel, window, cx| {
            // `toggle_lock` is itself a selection-wide operation, so the
            // lock is aimed at A alone before the selection is restored.
            crate::panels::set_layer_selection(vec![a], cx);
            panel.toggle_lock(a, cx);
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.set_playhead(10, cx);
            panel.on_align_layer_start(&TimelineAlignLayerStart, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, -30);
    assert_eq!(layer(&project, comp_id, b, cx).start_frame, 10);
}

/// Aligning what is already aligned records nothing: an undo step that
/// undoes to an identical document is one the user has to press twice to
/// get anywhere.
#[gpui::test]
fn a_repeat_align_records_no_undo_step(cx: &mut TestAppContext) {
    let (window, project, comp_id, a, _b) = setup(cx);
    window
        .update(cx, |panel, window, cx| {
            crate::panels::set_layer_selection(vec![a], cx);
            panel.set_playhead(70, cx);
            panel.on_align_layer_start(&TimelineAlignLayerStart, window, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(layer(&project, comp_id, a, cx).start_frame, 70);

    window
        .update(cx, |panel, window, cx| {
            panel.on_align_layer_start(&TimelineAlignLayerStart, window, cx);
        })
        .unwrap();
    cx.run_until_parked();

    project.update(cx, |project, cx| assert!(project.undo(cx)));
    assert_eq!(
        layer(&project, comp_id, a, cx).start_frame,
        0,
        "one undo reaches the position before the first align"
    );
}

/// `I` / `O` span the whole selection: its earliest start and its latest
/// end, not whichever layer happens to be first in the stack.
#[gpui::test]
fn the_go_to_chords_span_the_whole_selection(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, a, b) = setup(cx);
    window
        .update(cx, |panel, window, cx| {
            crate::panels::set_layer_selection(vec![a, b], cx);
            panel.set_playhead(80, cx);

            panel.on_go_to_layer_in(&TimelineGoToLayerIn, window, cx);
            assert_eq!(panel.playhead(), 0, "A starts first");

            panel.on_go_to_layer_out(&TimelineGoToLayerOut, window, cx);
            assert_eq!(panel.playhead(), 150, "B ends last");
        })
        .unwrap();
}

/// Changing which layers and property rows are expanded — or filtering the
/// rows with a reveal mode — keeps height calculation, hit testing, and
/// rubber-band keyframe selection aligned through `iter_timeline_rows`
/// (`MED-APP-13`).
#[gpui::test]
fn row_layout_iterator_keeps_height_hit_test_and_rubber_band_in_sync_across_row_changes(
    cx: &mut TestAppContext,
) {
    let (window, project, comp_id, a, b) = setup(cx);
    // Add keyframes to both a 2-channel shell property (Position) and a
    // 1-channel shell property (Opacity) on layer A, and a 3-channel Scale
    // property on layer B so expanding/collapsing changes row heights asymmetrically.
    let pos_row = PropertyRowId::Shell(PropertyGroup::Position);
    let opacity_row = PropertyRowId::Shell(PropertyGroup::Opacity);
    let scale_row = PropertyRowId::Shell(PropertyGroup::Scale);
    window
        .update(cx, |panel, _window, cx| {
            panel.add_keyframe_at(a, pos_row.clone(), 0, 10, cx);
            panel.add_keyframe_at(a, pos_row.clone(), 1, 10, cx);
            panel.add_keyframe_at(a, opacity_row.clone(), 0, 20, cx);
            panel.add_keyframe_at(b, scale_row.clone(), 0, 30, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let _ = (&project, comp_id);

    let assert_all_walks_match = |panel: &TimelineGpuiPanel, label: &str| {
        let rows: Vec<_> = iter_timeline_rows(&panel.state).collect();
        assert!(!rows.is_empty(), "{label}: stack is not empty");
        // Contiguity across every row yielded by the iterator.
        assert_eq!(rows[0].1.start, 0.0, "{label}: starts at y=0");
        for pair in rows.windows(2) {
            assert_eq!(
                pair[0].1.end, pair[1].1.start,
                "{label}: row ranges must remain contiguous"
            );
        }
        // Total height matches the final range end and the block sum.
        let expected_height = rows.last().map_or(0.0, |(_, r)| r.end);
        assert_eq!(
            panel.total_layer_height(),
            expected_height,
            "{label}: total_layer_height matches iterator end"
        );
        let blocks = TimelineGpuiPanel::layer_blocks(&panel.state);
        assert_eq!(
            blocks.last().map_or(0.0, |b| b.y + b.height),
            expected_height,
            "{label}: layer_blocks matches iterator end"
        );
        // Hit test matches every yielded `(RowHit, y_range)` midpoint.
        for (hit, range) in &rows {
            let mid = (range.start + range.end) * 0.5;
            assert_eq!(
                TimelineGpuiPanel::row_at_content_y_in(&panel.state, mid),
                Some(hit.clone()),
                "{label}: hit test disagrees at y={mid}"
            );
            // Rubber band covering this exact row's y-span catches only
            // keyframes belonging to that channel row.
            if let RowHit::Channel(layer_id, ref row_id, component) = *hit {
                let x_start = (panel.state.frame_to_x(0) as f32) - 5.0;
                let x_end = (panel.state.frame_to_x(200) as f32) + 5.0;
                let caught =
                    panel.keyframes_in_rect((x_start, range.start + 1.0), (x_end, range.end - 1.0));
                if let Some(layer_ref) = panel.state.layer(layer_id)
                    && !keyframes::row_key_frames(layer_ref, row_id, component).is_empty()
                {
                    assert!(
                        !caught.is_empty(),
                        "{label}: expected keyframe on {layer_id:?} {row_id:?}[{component}]"
                    );
                }
                for kf in caught {
                    assert_eq!(kf.layer, layer_id);
                    assert_eq!(kf.row, *row_id);
                    assert_eq!(kf.component, component);
                }
            }
        }
        assert!(
            TimelineGpuiPanel::row_at_content_y_in(&panel.state, expected_height).is_none(),
            "{label}: past end must return None"
        );
    };

    window
        .update(cx, |panel, _window, _cx| {
            // Configuration 1: both layers collapsed.
            assert_all_walks_match(panel, "collapsed");

            // Configuration 2: expand top layer B and Scale (3 channels).
            panel.state.toggle_layer_expanded(b);
            panel.state.toggle_property_expanded(b, scale_row.clone());
            assert_all_walks_match(panel, "B expanded with Scale");

            // Configuration 3: expand bottom layer A, Position (2 channels) and Opacity (1 channel).
            panel.state.toggle_layer_expanded(a);
            panel.state.toggle_property_expanded(a, pos_row.clone());
            panel.state.toggle_property_expanded(a, opacity_row.clone());
            assert_all_walks_match(panel, "both expanded");

            // Configuration 4: switch reveal filter to Position only, changing row count.
            panel
                .state
                .apply_reveal(RevealFilter::Group(PropertyGroup::Position), false);
            assert_all_walks_match(panel, "revealed Position only");
        })
        .unwrap();
}

/// One full timeline render computes `layer_blocks` exactly once and shares
/// the result across headers and the layer/curve canvas (`MED-UI-09`).
#[gpui::test]
fn render_calls_layer_blocks_once_per_frame(cx: &mut TestAppContext) {
    let (window, _project, _comp_id, _a, _b) = setup(cx);
    cx.run_until_parked();

    // Bars mode: one full render + paint must call `layer_blocks` exactly once.
    rows::reset_layer_blocks_calls();
    window
        .update(cx, |panel, window, cx| {
            panel.state.set_view_mode(TimelineViewMode::Bars);
            window.refresh();
            let _ = cx;
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        rows::layer_blocks_calls(),
        1,
        "Bars mode render must compute layer_blocks exactly once"
    );

    // Graph mode: one full render + paint must also call `layer_blocks` once.
    rows::reset_layer_blocks_calls();
    window
        .update(cx, |panel, window, cx| {
            panel.state.set_view_mode(TimelineViewMode::Graph);
            window.refresh();
            let _ = cx;
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        rows::layer_blocks_calls(),
        1,
        "Graph mode render must compute layer_blocks exactly once"
    );
}

#[test]
fn tick_intervals_major_is_always_a_multiple_of_minor_for_23976_and_24_fps() {
    let rates = [
        FrameRate::new(24_000, 1001),
        FrameRate::new(24, 1),
        FrameRate::new(30_000, 1001),
        FrameRate::new(30, 1),
        FrameRate::new(60, 1),
    ];
    let zooms = [0.25, 0.5, 1.0, 2.0, 4.0, 5.0, 10.0, 20.0];
    for rate in rates {
        for ppf in zooms {
            let (minor, major) = paint::tick_intervals(ppf, rate);
            assert!(minor > 0 && major > 0, "rate={rate:?} ppf={ppf}");
            assert_eq!(
                major % minor,
                0,
                "major ({major}) must be divisible by minor ({minor}) at rate={rate:?} ppf={ppf}"
            );
        }
    }
}

#[gpui::test]
fn clamped_trim_at_zero_records_no_undo_step_and_zero_out_frame_does_not_panic(
    cx: &mut TestAppContext,
) {
    let (window, project, comp_id, _a, _b) = setup(cx);
    let layer_id = project.update(cx, |project, cx| {
        let mut layer = Layer::new(LayerId::next(), "L", Graph::new()).with_time(0, 0, 50);
        layer.in_frame = 0;
        let id = layer.id;
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        id
    });
    cx.run_until_parked();

    // Drag TrimIn left past 0: delta != 0, but clamped `new_in == 0`, so document
    // does not change and `drag_ended` must push NO undo step (`LOW-APP-29`).
    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            let layer = panel.state.layer(layer_id).unwrap();
            panel.drag = TimelineDrag::TrimIn {
                baselines: vec![BarBaseline {
                    layer: layer_id,
                    start: layer.start_frame,
                    in_frame: layer.in_frame,
                    out_frame: layer.out_frame,
                }],
                pressed: layer_id,
                collapse_on_click: false,
                grab_x: 100.0,
                changed: false,
            };
            panel.drag_moved(40.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
    cx.run_until_parked();
    // Undoing once must undo the add_layer commit, NOT a no-op trim commit.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
        assert!(
            project
                .document(cx)
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layer_id)
                .is_none(),
            "clamped trim at 0 must not have pushed a no-op undo step"
        );
    });

    // `out_frame == 0` in TrimIn must not panic (`LOW-APP-16`).
    let zero_out = project.update(cx, |project, cx| {
        let layer = Layer::new(LayerId::next(), "ZeroOut", Graph::new()).with_time(0, 0, 0);
        let id = layer.id;
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        id
    });
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.drag = TimelineDrag::TrimIn {
                baselines: vec![BarBaseline {
                    layer: zero_out,
                    start: 0,
                    in_frame: 0,
                    out_frame: 0,
                }],
                pressed: zero_out,
                collapse_on_click: false,
                grab_x: 100.0,
                changed: false,
            };
            panel.drag_moved(120.0, 0.0, false, false, cx);
            panel.drag_ended(cx);
        })
        .unwrap();
}

#[gpui::test]
fn rubber_band_ignores_negative_comp_frame_keyframes_and_sync_clamps_playhead(
    cx: &mut TestAppContext,
) {
    let (window, project, comp_id, _a, _b) = setup(cx);
    let layer_id = project.update(cx, |project, cx| {
        // Layer starts at comp frame -20 so a keyframe at local frame 5 lives
        // at comp frame -15 (culled by painter) and a keyframe at local frame 30
        // lives at comp frame +10 (visible).
        let mut layer = Layer::new(LayerId::next(), "Offset", Graph::new()).with_time(-20, 0, 100);
        let mut curve = ravel_core::animation::curve::KeyframeCurve::new();
        curve.insert(
            5,
            0.2,
            ravel_core::animation::interpolation::Interpolation::Linear,
        );
        curve.insert(
            30,
            0.8,
            ravel_core::animation::interpolation::Interpolation::Linear,
        );
        layer.opacity = ravel_core::animation::channel::AnimationChannel::keyframes(curve);
        let id = layer.id;
        let doc = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
        id
    });
    cx.run_until_parked();

    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            panel.state.toggle_layer_expanded(layer_id);
            panel
                .state
                .toggle_property_expanded(layer_id, PropertyRowId::Shell(PropertyGroup::Opacity));
            // Wide rubber band extending into negative x must catch only the
            // visible keyframe (local frame 30 -> comp frame +10), never the
            // invisible keyframe at comp frame -15 (`LOW-APP-04`).
            let hits = panel.keyframes_in_rect((-500.0, 0.0), (500.0, 500.0));
            assert!(
                hits.iter().all(|k| k.frame != 5),
                "negative comp-frame keyframe must not be rubber-band selected: {hits:?}"
            );
            assert!(
                hits.iter().any(|k| k.frame == 30),
                "visible keyframe must still be selected: {hits:?}"
            );

            // Set playhead near the end, then shorten the composition and sync:
            // mirrored playhead must clamp to `duration_frames - 1` (`LOW-APP-06`).
            panel.state.set_playhead(250);
        })
        .unwrap();

    project.update(cx, |project, cx| {
        let doc = ravel_ui::document::update_composition(project.document(cx), comp_id, |mut c| {
            c.duration_frames = 40;
            c
        })
        .unwrap();
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();
    window
        .update(cx, |panel, _window, cx| {
            panel.sync_from_project(cx);
            assert_eq!(
                panel.playhead(),
                39,
                "sync_from_project must clamp mirrored playhead when composition shortens"
            );
        })
        .unwrap();
}
