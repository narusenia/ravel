// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Allocation-count regression test for `PropertiesGpuiPanel::render`.
//!
//! Uses a thread-local counting global allocator isolated to this test binary
//! so we measure real heap allocations performed by a single steady-state
//! `PropertiesGpuiPanel::render` on a multi-section, parameter-heavy node.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, Window};
use gpui_component::Root;
use ravel_app::panels::properties::PropertiesGpuiPanel;
use ravel_app::panels::{PlaybackPosition, PropertiesTarget, VisiblePanels, set_properties_target};
use ravel_app::project_state::{
    ProjectState, ProjectStateHandle, disable_background_eval_for_tests,
};
use ravel_core::animation::{AnimationChannel, Interpolation, KeyframeCurve};
use ravel_core::composition::{Composition, Document, Layer};
use ravel_core::graph::{Graph, Node, Parameter, ParameterValue};
use ravel_core::id::{CompId, LayerId, NodeId};
use ravel_core::registry::{NodeCategory, NodeRegistry, NodeTemplate};
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameRate;
use ravel_nodes::builtin::register_builtins;
use ravel_ui::document::NetworkPath;
use ravel_ui::layout::PanelInstanceId;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: Delegates every allocation/deallocation directly to `std::alloc::System`
// while incrementing a thread-local counter when measurement is active.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCS.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCS.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn count_allocs<R>(f: impl FnOnce() -> R) -> (usize, R) {
    ALLOCS.with(|n| n.set(0));
    COUNTING.with(|active| active.set(true));
    let out = f();
    COUNTING.with(|active| active.set(false));
    let count = ALLOCS.with(|n| n.get());
    (count, out)
}

/// Wrapper view that measures heap allocations performed strictly inside
/// `PropertiesGpuiPanel::render` while handing the returned element tree back
/// to GPUI's normal draw lifecycle.
struct RenderAllocProbe {
    panel: Entity<PropertiesGpuiPanel>,
    last_allocs: Rc<Cell<usize>>,
}

impl Render for RenderAllocProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (allocs, element) = self.panel.update(cx, |panel, cx| {
            count_allocs(|| panel.render(window, cx).into_any_element())
        });
        self.last_allocs.set(allocs);
        element
    }
}

#[gpui::test]
fn properties_steady_state_render_allocations_are_bounded(cx: &mut TestAppContext) {
    // Build a realistic parameter-heavy node spread across 6 groups (24 params),
    // similar to shape / text / 3D / particle nodes where HIGH-46 hit hardest.
    let mut template = NodeTemplate::new("test.heavy_node", "Heavy Node", NodeCategory::Utility);
    let mut node = Node::new(NodeId::next(), "test.heavy_node");
    let mut curve = KeyframeCurve::new();
    curve.insert(0, 1.0, Interpolation::Linear);
    curve.insert(60, 100.0, Interpolation::Linear);

    for group_idx in 0..6 {
        let group = format!("group_{group_idx}");
        let mut group_keys = Vec::new();
        for param_idx in 0..4 {
            let key = format!("p_{group_idx}_{param_idx}");
            let value = if group_idx == 0 && param_idx == 0 {
                ParameterValue::Channel(AnimationChannel::keyframes(curve.clone()))
            } else {
                ParameterValue::Float((group_idx * 4 + param_idx) as f32)
            };
            template = template.with_param(Parameter {
                key: key.clone(),
                value: value.clone(),
            });
            node = node.with_param(key.clone(), value);
            group_keys.push(key);
        }
        template = template.with_param_group(group, group_keys);
    }
    let node_id = node.id;

    let mut registry = NodeRegistry::new();
    register_builtins(&mut registry);
    registry.register(template);

    let graph = Graph::new().add_node(node).unwrap();
    let layer_id = LayerId::next();
    let comp_id = CompId::next();
    let mut comp = Composition::new(comp_id, "Comp", (1920, 1080), FrameRate::new(30, 1), 300);
    comp.layers
        .push_back(Layer::new(layer_id, "Layer", graph).with_time(0, 0, 300));
    let doc = Document::default().with_composition(comp);
    let path = NetworkPath::layer(comp_id, layer_id);
    let instance = PanelInstanceId(950);

    let _project = cx.update(|cx| {
        gpui_component::init(cx);
        disable_background_eval_for_tests();
        let project = cx.new(ProjectState::new);
        project.update(cx, |state, cx| {
            state.set_registry(Arc::new(registry), cx);
            state.commit_document(doc, InvalidationHint::Structural, cx);
        });
        cx.set_global(ProjectStateHandle(project.downgrade()));
        cx.set_global(VisiblePanels(HashSet::from([instance])));
        cx.set_global(PlaybackPosition {
            frame: 0,
            fps: FrameRate::new(30, 1),
        });
        set_properties_target(
            PropertiesTarget::Nodes {
                network: path,
                ids: vec![node_id],
            },
            cx,
        );
        project
    });

    let last_allocs = Rc::new(Cell::new(0usize));
    let probe_allocs = Rc::clone(&last_allocs);
    let (_window, visual_cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| PropertiesGpuiPanel::new(instance, window, cx));
        let probe = cx.new(|_| RenderAllocProbe {
            panel,
            last_allocs: probe_allocs,
        });
        Root::new(probe, window, cx)
    });
    visual_cx.run_until_parked();

    // Advance playback across frames in steady state and measure a single
    // `PropertiesGpuiPanel::render` call.
    visual_cx.update(|window, cx| {
        cx.set_global(PlaybackPosition {
            frame: 5,
            fps: FrameRate::new(30, 1),
        });
        window.refresh();
    });
    visual_cx.run_until_parked();
    let allocs = last_allocs.get();

    // Steady-state render builds GPUI element trees for 7 sections + 24 rows
    // with zero per-render or per-section cloning of sections, binding Vecs,
    // or toggle HashMaps (`HIGH-46`). Pin a tight ceiling so reintroducing
    // those clones fails CI.
    assert!(
        allocs > 0 && allocs <= 1_800,
        "steady-state Properties render exceeded allocation ceiling: {allocs} allocs"
    );
}
