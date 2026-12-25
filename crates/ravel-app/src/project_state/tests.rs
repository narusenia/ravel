// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::eval_session::{
    BandKey, VIEWER_SIM_JUMP_FRAMES, ViewerOutput, document_node_ids, scoped_eval_targets,
    viewer_eval_config,
};
use super::*;
use crate::panels::viewer::overlay::{
    EvalTarget, OverlayContext, OverlayId, OverlayRegistry, ViewerOverlay,
};
use gpui::{Entity, TestAppContext};
use ravel_core::animation::channel::AnimationChannel;
use ravel_core::animation::curve::KeyframeCurve;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::composition::{BlendMode, Layer};
use ravel_core::eval::{EvalContext, PathSegment, ProcessorRegistry as _, Quality};
use ravel_core::graph::{Graph, Node, ParameterValue};
use ravel_core::id::{DataTypeId, LayerId, OutputPortIndex};
use ravel_core::network as net;
use ravel_core::runtime::{EvalRequest, EvalServiceConfig, EvalUpdate};
use ravel_core::types::FrameBuffer;
use ravel_ui::document::NetworkPath;
use std::sync::atomic::AtomicBool;

struct TargetOverlay {
    target: EvalTarget,
}

impl ViewerOverlay for TargetOverlay {
    fn id(&self) -> OverlayId {
        OverlayId("test.request-target")
    }

    fn priority(&self) -> i32 {
        0
    }

    fn is_active(&self, _ctx: &OverlayContext) -> bool {
        true
    }

    fn eval_targets(&self, _ctx: &OverlayContext) -> Vec<EvalTarget> {
        vec![self.target.clone()]
    }
}

/// The default is what Ravel has always launched with — one composition,
/// which is also the root — and turning the setting off launches with none
/// rather than with an empty one.
#[gpui::test]
fn a_fresh_document_follows_the_startup_composition_setting(cx: &mut TestAppContext) {
    cx.update(|cx| {
        app_settings::install(app_settings::GlobalSettingsFile::default(), cx);
        let default = fresh_document(cx);
        assert_eq!(default.compositions.len(), 1);
        assert!(default.root_comp.is_some());

        app_settings::update(
            app_settings::SettingsScope::Global,
            |layer| layer.startup.create_composition = Some(false),
            cx,
        );
        let empty = fresh_document(cx);
        assert!(empty.compositions.is_empty());
        assert_eq!(empty.root_comp, None);
    });
}

#[derive(Default)]
struct ProjectEventRecorder(Vec<ProjectEvent>);

fn record_events(
    project: &gpui::Entity<ProjectState>,
    cx: &mut TestAppContext,
) -> gpui::Entity<ProjectEventRecorder> {
    let recorder = cx.new(|_| ProjectEventRecorder::default());
    recorder.update(cx, |_, cx| {
        cx.subscribe(project, |recorder, _project, event: &ProjectEvent, _cx| {
            recorder.0.push(event.clone());
        })
        .detach();
    });
    recorder
}

/// A frame as the worker now delivers it: display bytes, not linear
/// light (`CM-7`). The colour is irrelevant to these tests — what matters
/// is that a viewer result is a `DisplayFrame`.
fn blank_display_frame(width: u32, height: u32) -> Arc<dyn ravel_core::types::NodeData> {
    Arc::new(ravel_nodes::DisplayFrame::new(
        width,
        height,
        Arc::from(vec![0u8; (width as usize) * (height as usize) * 4]),
    ))
}

/// Emits a fixed frame, so an evaluation produces something the viewer
/// path has to convert.
struct FrameSource;

impl ravel_core::eval::NodeProcessor for FrameSource {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
        _params: &ravel_core::eval::ResolvedParams,
        _scope: &mut dyn ravel_core::eval::EvalScope,
    ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
        Ok(Arc::new(FrameBuffer::from_f32(
            2,
            2,
            [1.0, 0.5, 0.0, 1.0].repeat(4),
        )))
    }
}

/// Hooks that need no GPU: every node emits a frame, and `finalize`
/// stands in for what `GpuEvalHooks` does on the GPU — hand the viewer
/// display bytes rather than linear light.
struct FrameHooks;

impl EvalWorkerHooks for FrameHooks {
    fn finalize(
        &mut self,
        value: &Arc<dyn ravel_core::types::NodeData>,
        _ctx: &EvalContext,
    ) -> Option<Arc<dyn ravel_core::types::NodeData>> {
        let Some(fb) = value.downcast_ref::<FrameBuffer>() else {
            return Some(value.clone());
        };
        let mut bgra = Vec::with_capacity(fb.as_f32().len());
        for pixel in fb.as_f32().chunks_exact(4) {
            let display =
                ravel_core::color::to_display_rgba8([pixel[0], pixel[1], pixel[2], pixel[3]]);
            bgra.extend_from_slice(&[display[2], display[1], display[0], display[3]]);
        }
        Some(Arc::new(ravel_nodes::DisplayFrame::new(
            fb.width,
            fb.height,
            Arc::from(bgra),
        )))
    }

    fn sync(
        &mut self,
        evaluator: &mut ravel_core::runtime::ProcessorSync<'_>,
        graph: &Graph,
        _document: Option<&Document>,
        _hint: &InvalidationHint,
    ) {
        for node in graph.nodes() {
            evaluator.register(node.id, Arc::new(FrameSource));
        }
    }
}

/// HIGH-08: the f32→BGRA conversion must not run on the UI thread. The
/// wiring under test is the production one — `spawn_viewer_eval_service`
/// is what `ProjectState::new` calls — so what this pins is *where* the
/// conversion happens, not merely that a helper can be called off-thread.
#[test]
fn the_display_conversion_runs_on_the_evaluation_worker() {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());
    let mut service = spawn_viewer_eval_service(FrameHooks, budget, 0, tx);

    let node = NodeId::new(1);
    let graph = Graph::new()
        .add_node(Node::new(node, "test.frame").with_output("out", DataTypeId::FRAME_BUFFER))
        .expect("graph");
    service.request(EvalRequest {
        comp: None,
        graph,
        nodes: vec![node],
        scoped: Vec::new(),
        path: Vec::new(),
        ctx: EvalContext::new(0, FrameRate::new(30, 1), (2, 2)),
        document: None,
        hint: InvalidationHint::Structural,
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let update = loop {
        if let Ok(update) = rx.try_recv() {
            break update;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the evaluation worker sent no result"
        );
        std::thread::yield_now();
    };

    let ViewerOutput::Image(image) = &update.output else {
        panic!("expected a converted frame");
    };
    // The conversion really ran: BGRA of the working-space pixel
    // (1.0, 0.5, 0.0, 1.0) displayed through sRGB. Green was 128 before
    // `CM-3` inserted the display transform; 0.5 linear is 188.
    assert_eq!(
        &image.image().as_bytes(0).expect("frame 0")[..4],
        &[0, 188, 255, 255]
    );
    // ... and it ran on the worker, not on this (UI-role) thread.
    let converted_on = image.converted_on();
    assert_ne!(
        converted_on.id,
        std::thread::current().id(),
        "the conversion ran on the thread that publishes to the UI"
    );
    assert_eq!(
        converted_on.name.as_deref(),
        Some("ravel-eval-service"),
        "the conversion must run on the evaluation worker"
    );
}

/// Holds a worker inside `process()` until the test lets it out.
///
/// A swap whose retired worker is already idle proves nothing: a `join()`
/// on the UI thread would return immediately and the test would still be
/// green. With this held, the retired worker is genuinely mid-evaluation
/// while the swap runs, so a UI-thread join would hang instead.
#[derive(Clone, Default)]
struct EvalGate {
    entered: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}

impl EvalGate {
    /// Block until the worker has reached `process()`.
    fn await_entry(&self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !self.entered.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "the worker never reached process()"
            );
            std::thread::yield_now();
        }
    }

    fn release(&self) {
        self.released.store(true, Ordering::Release);
    }
}

/// [`FrameSource`] that waits on a gate before producing its frame.
struct GatedFrameSource(Option<EvalGate>);

impl ravel_core::eval::NodeProcessor for GatedFrameSource {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
        _params: &ravel_core::eval::ResolvedParams,
        _scope: &mut dyn ravel_core::eval::EvalScope,
    ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
        if let Some(gate) = &self.0 {
            gate.entered.store(true, Ordering::Release);
            // Bounded so a broken test fails rather than hangs the suite.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !gate.released.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
        }
        Ok(Arc::new(FrameBuffer::from_f32(
            2,
            2,
            [1.0, 0.5, 0.0, 1.0].repeat(4),
        )))
    }
}

/// [`FrameHooks`] that announce being built and being dropped, record the
/// hints they were synced with, and optionally hold their evaluation open.
///
/// The worker owns its hooks, so "dropped" is the moment its thread
/// returned and gave the evaluator, the caches and — in production — the
/// texture pool back. That moment is what a device epoch swap has to
/// observe *before* it builds the replacement, and an order is the only
/// thing an outcome assertion cannot see.
struct EpochHooks {
    inner: FrameHooks,
    log: Arc<std::sync::Mutex<Vec<String>>>,
    tag: &'static str,
    hints: Arc<std::sync::Mutex<Vec<InvalidationHint>>>,
    gate: Option<EvalGate>,
    drop_delay: Option<Duration>,
}

impl EpochHooks {
    fn new(tag: &'static str, log: &Arc<std::sync::Mutex<Vec<String>>>) -> Self {
        log.lock().unwrap().push(format!("{tag} built"));
        Self {
            inner: FrameHooks,
            log: log.clone(),
            tag,
            hints: Arc::new(std::sync::Mutex::new(Vec::new())),
            gate: None,
            drop_delay: None,
        }
    }

    /// Take a visible moment to go away.
    ///
    /// This is what tells a **join** apart from a bare drop. Closing a
    /// worker's channel and joining it are observationally identical while
    /// the worker is idle — it exits before anything else is scheduled
    /// either way. With the drop held open, a caller that joined has to
    /// wait for it and a caller that only dropped runs straight on, so the
    /// order the log records answers which one happened.
    fn slow_drop(mut self) -> Self {
        self.drop_delay = Some(Duration::from_millis(200));
        self
    }

    /// Hold this worker's evaluation open until the gate is released.
    fn gated(mut self, gate: EvalGate) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Report every hint this worker is synced with into `hints`.
    fn reporting_hints(mut self, hints: &Arc<std::sync::Mutex<Vec<InvalidationHint>>>) -> Self {
        self.hints = hints.clone();
        self
    }
}

impl Drop for EpochHooks {
    fn drop(&mut self) {
        if let Some(delay) = self.drop_delay {
            std::thread::sleep(delay);
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("{} dropped", self.tag));
    }
}

impl EvalWorkerHooks for EpochHooks {
    fn sync(
        &mut self,
        evaluator: &mut ravel_core::runtime::ProcessorSync<'_>,
        graph: &Graph,
        _document: Option<&Document>,
        hint: &InvalidationHint,
    ) {
        self.hints.lock().unwrap().push(hint.clone());
        if matches!(hint, InvalidationHint::Structural) {
            for node in graph.nodes() {
                evaluator.register(node.id, Arc::new(GatedFrameSource(self.gate.clone())));
            }
        }
    }

    fn finalize(
        &mut self,
        value: &Arc<dyn ravel_core::types::NodeData>,
        ctx: &EvalContext,
    ) -> Option<Arc<dyn ravel_core::types::NodeData>> {
        self.inner.finalize(value, ctx)
    }
}

/// `GPULOSS-2`: the whole epoch swap, on the production path, with stub
/// hooks standing in for the GPU ones so it runs on a machine with no
/// adapter.
///
/// Three things at once, because they are one sequence:
///
/// * the replacement is built only after the retired worker's thread has
///   returned — the ordering that keeps two GPU caches off one budget;
/// * the new worker inherits the retired one's generation, and the fence
///   moves with it, so the old epoch's leftovers stay stale;
/// * one request follows for the same document and playhead, and its
///   frame is published rather than dropped on the inherited fence.
#[gpui::test]
fn a_device_epoch_swap_waits_for_the_old_worker_then_publishes_a_new_frame(
    cx: &mut TestAppContext,
) {
    disable_background_eval_for_tests();
    // Two real worker threads take part, and their results reach the UI
    // through the production channel — so the update that ends the swap
    // wakes the scheduler from a thread it does not own. That is what the
    // determinism check forbids and what this test is *about*; the wait
    // below is bounded by a deadline instead.
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    // A render queue on the outgoing device, so the export side's own
    // hooks are part of the order under test. Built with stub hooks: what
    // matters is *when* it is stopped, not what it renders.
    let budget = project.read_with(cx, |project, cx| project.cache_budget(cx).clone());
    let render = cx.new(crate::export::RenderService::new);
    render.update(cx, |render, _cx| {
        render.install_queue_for_test(ravel_core::runtime::RenderQueue::spawn_with_budget(
            EpochHooks::new("render", &log).slow_drop(),
            budget,
            |_| {},
        ));
    });
    cx.update(|cx| cx.set_global(crate::export::RenderServiceHandle(render.downgrade())));

    // The old epoch: a worker held inside `process()`, something
    // evaluable, and a generation that is deliberately not zero — a
    // replacement starting at zero is one of the failures this is about.
    let gate = EvalGate::default();
    let retired_generation = project.update(cx, |project, cx| {
        let hooks = EpochHooks::new("old", &log).gated(gate.clone());
        project.install_eval_worker(None, hooks, 0, cx);
        let comp = project.document(cx).root_comp.expect("root comp");
        let document = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(document, InvalidationHint::Structural, cx);
        project.request_viewer_eval(InvalidationHint::None, cx);
        project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .expect("worker")
            .latest_generation()
    });
    assert!(
        retired_generation > 0,
        "the fixture never advanced the old worker's generation"
    );
    // The retired worker is now *inside* its evaluation, and stays there
    // until this test lets it out. Everything below therefore runs while
    // there is a real in-flight evaluation to stop: a swap that joined on
    // this thread would never get past the call.
    gate.await_entry();

    let swap_log = log.clone();
    let new_hints = project.update(cx, |project, cx| {
        let hints = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reported = hints.clone();
        let started = project.restart_eval_worker(
            None,
            move |_, _| EpochHooks::new("new", &swap_log).reporting_hints(&reported),
            cx,
        );
        assert!(started, "the swap was refused");
        // Synchronously, before anything is awaited: the fence is what
        // stops the retired worker's in-flight results from landing on
        // the new epoch's viewer.
        assert_eq!(
            project.eval_session.read(cx).published_generation,
            retired_generation,
            "the fence did not move to the retired worker's generation"
        );
        assert!(
            project.eval_session.read(cx).eval.is_none(),
            "the retired worker is still installed"
        );
        hints
    });

    // Let the retired evaluation finish so its worker can notice the
    // closed channel and return.
    gate.release();

    // The join runs off the UI thread, so the rest arrives later.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            project.eval_session.read(cx).published_generation
        }) > retired_generation
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the new epoch published no frame; log: {:?}",
            log.lock().unwrap()
        );
        std::thread::yield_now();
    }

    project.read_with(cx, |project, cx| {
        assert_eq!(
            project.eval_session.read(cx).published_generation,
            retired_generation + 1,
            "the frame published was not the new epoch's first request"
        );
        assert_eq!(
            project
                .eval_session
                .read(cx)
                .eval
                .as_ref()
                .expect("new worker")
                .latest_generation(),
            retired_generation + 1,
            "the new worker did not inherit the generation"
        );
        // The session's budget is still the authority the new worker
        // answers to. A replacement handed a budget of its own would
        // leave this one at zero while a frame is on screen — two
        // authorities, which is exactly what the plan forbids.
        assert!(
            project
                .cache_budget(cx)
                .stats()
                .used(ravel_core::cache_budget::Tier::Ram)
                > 0,
            "the new epoch's caches are not charged to the session's budget"
        );
    });
    // Both retired workers are gone *before* the replacement exists. The
    // two drops race each other — they run on their own threads — so the
    // invariant is "last", not a fixed sequence: nothing of the old epoch
    // may still be charged to the budget when the new hooks build their
    // texture pool on it.
    let entries = log.lock().unwrap();
    assert_eq!(
        entries.last().map(String::as_str),
        Some("new built"),
        "the replacement worker was built before the retired ones were gone: {entries:?}"
    );
    for retired in ["render dropped", "old dropped"] {
        assert!(
            entries.iter().any(|entry| entry == retired),
            "{retired} never happened: {entries:?}"
        );
    }
    drop(entries);
    // One request reached the new worker, and it was the Structural one
    // the swap posts. More than one entry means something else asked too;
    // none means the new epoch was never given anything to evaluate.
    let hints = new_hints.lock().unwrap();
    assert_eq!(
        hints.len(),
        1,
        "the new epoch was synced {} times, not once: {hints:?}",
        hints.len()
    );
    assert!(
        matches!(hints[0], InvalidationHint::Structural),
        "the swap's request was not Structural: {hints:?}"
    );
}

/// `GPULOSS-2`: a second swap request arriving while one is running is
/// refused, not honoured.
///
/// The swap gives up the UI thread to join the retired worker, so a second
/// request in that window finds `eval` already `None`. Without a guard it
/// reads the generation off the fence rather than the retiring worker and
/// builds a **second** replacement — and whichever landed last decides
/// which device produced the frame on screen. `GPULOSS-3` reaches this by
/// polling, so the second request is a certainty rather than a race.
#[gpui::test]
fn a_second_swap_request_while_one_is_running_is_refused(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    project.update(cx, |project, cx| {
        project.install_eval_worker(None, EpochHooks::new("old", &log), 0, cx);
    });

    let (first_log, second_log) = (log.clone(), log.clone());
    project.update(cx, |project, cx| {
        assert!(
            project.restart_eval_worker(None, move |_, _| EpochHooks::new("new", &first_log), cx),
            "the first swap was refused"
        );
        // Same turn, so the first swap has not reached its await yet —
        // exactly the window a polling detector lands in.
        assert!(
            !project.restart_eval_worker(
                None,
                move |_, _| EpochHooks::new("extra", &second_log),
                cx
            ),
            "a second swap started while the first was still running"
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            !project.gpu_device.read(cx).eval_restart_in_progress
        }) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the swap never finished; log: {:?}",
            log.lock().unwrap()
        );
        std::thread::yield_now();
    }

    let log = log.lock().unwrap();
    assert_eq!(
        log.iter().filter(|entry| *entry == "new built").count(),
        1,
        "the swap built more than one replacement worker: {log:?}"
    );
    assert!(
        !log.iter().any(|entry| entry.starts_with("extra")),
        "the refused request built a worker anyway: {log:?}"
    );
    project.read_with(cx, |project, cx| {
        assert!(
            project.eval_session.read(cx).eval.is_some(),
            "the session has no worker left"
        );
    });
}

/// `GPULOSS-2`: the comparison at the fence is `<=`, not `<`.
///
/// A swap hands the new worker the retired one's `latest_generation()`, so
/// the retired worker's last in-flight result carries **exactly** that
/// number. With a strict comparison it would pass the fence and overwrite
/// the frame the new device just produced — the one case the epoch
/// boundary creates and ordinary latest-wins never does.
#[gpui::test]
fn an_old_epoch_result_at_the_inherited_generation_is_dropped(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let published =
        |project: &mut ProjectState, cx: &mut Context<ProjectState>, generation: u64, size: u32| {
            project.on_eval_update(
                ViewerUpdate::from_eval(EvalUpdate {
                    generation,
                    frame: 0,
                    results: vec![(NodeId::next(), Ok(blank_display_frame(size, size)))],
                    scoped: Vec::new(),
                    timings: Vec::new(),
                    provisional: false,
                }),
                cx,
            );
        };
    let frame_width = |cx: &mut TestAppContext| {
        cx.update(|cx| match cx.try_global::<crate::panels::ViewerFrame>() {
            Some(crate::panels::ViewerFrame::Frame { image, .. }) => Some(image.width()),
            _ => None,
        })
    };

    // The state the swap leaves behind: the fence is the retired worker's
    // generation, and nothing of the new epoch has arrived yet.
    project.update(cx, |project, cx| {
        project
            .eval_session
            .update(cx, |eval, _| eval.published_generation = 5);
        // What the retired worker had already sent — carrying **exactly**
        // the number the swap inherited from it. This is the comparison
        // the boundary creates: `<` would let it through, and ordinary
        // latest-wins never produces the equality case.
        published(project, cx, 5, 4);
    });
    assert_eq!(
        frame_width(cx),
        None,
        "an old-epoch result at the inherited generation reached the viewer"
    );

    // And the new epoch's own first request, one past the fence, is not
    // caught by it.
    project.update(cx, |project, cx| published(project, cx, 6, 8));
    assert_eq!(
        frame_width(cx),
        Some(8),
        "the new epoch's first frame was dropped on the inherited fence"
    );

    // The direct form of the same guarantee: with the new epoch's frame
    // already on screen, a straggler carrying that generation must not
    // overwrite it.
    project.update(cx, |project, cx| published(project, cx, 6, 4));
    assert_eq!(
        frame_width(cx),
        Some(8),
        "a straggler overwrote the frame the new device produced"
    );
}

/// `EvalUpdate::provisional` against the generation fence: the same
/// generation's final answer replaces its provisional one, and nothing
/// replaces a final one — with a fence clearing the provisional state so
/// a fenced request's confirmation cannot follow.
#[gpui::test]
fn a_final_update_supersedes_the_provisional_one_of_its_generation(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let publish = |project: &mut ProjectState,
                   cx: &mut Context<ProjectState>,
                   generation: u64,
                   provisional: bool,
                   size: u32| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation,
                frame: 0,
                results: vec![(NodeId::next(), Ok(blank_display_frame(size, size)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional,
            }),
            cx,
        );
    };
    let width = |cx: &mut TestAppContext| {
        cx.update(|cx| match cx.try_global::<crate::panels::ViewerFrame>() {
            Some(crate::panels::ViewerFrame::Frame { image, .. }) => Some(image.width()),
            _ => None,
        })
    };

    project.update(cx, |project, cx| publish(project, cx, 7, true, 4));
    assert_eq!(width(cx), Some(4), "a provisional frame is shown");
    project.update(cx, |project, cx| publish(project, cx, 7, true, 5));
    assert_eq!(
        width(cx),
        Some(4),
        "a second provisional of one generation is stale"
    );

    project.update(cx, |project, cx| publish(project, cx, 7, false, 8));
    assert_eq!(
        width(cx),
        Some(8),
        "the final answer must replace the provisional one"
    );

    project.update(cx, |project, cx| publish(project, cx, 7, true, 2));
    assert_eq!(
        width(cx),
        Some(8),
        "a provisional frame replaced its own final answer"
    );
    project.update(cx, |project, cx| publish(project, cx, 7, false, 3));
    assert_eq!(
        width(cx),
        Some(8),
        "a second final answer of one generation is stale"
    );

    // A fence at the provisional frame's generation takes its final
    // answer with it.
    project.update(cx, |project, cx| publish(project, cx, 9, true, 6));
    assert_eq!(width(cx), Some(6));
    project.update(cx, |project, cx| project.fence_at(9, cx));
    project.update(cx, |project, cx| publish(project, cx, 9, false, 10));
    assert_eq!(
        width(cx),
        Some(6),
        "the final answer of a fenced request got through"
    );
}

/// A stateful node: `state(f) = f`, output a `Scalar`.
#[derive(Clone)]
struct FrameCounter;

impl ravel_core::eval::StatefulProcessor for FrameCounter {
    type State = u64;

    fn initial(&self, _: &EvalContext, _: &ravel_core::eval::SimInputs<'_>) -> u64 {
        0
    }

    fn step(&self, prev: &u64, _: &EvalContext, _: &ravel_core::eval::SimInputs<'_>) -> u64 {
        prev + 1
    }

    fn output(&self, state: &u64) -> Arc<dyn ravel_core::types::NodeData> {
        Arc::new(ravel_core::types::Scalar(*state as f32))
    }
}

struct FrameCounterHooks;

impl EvalWorkerHooks for FrameCounterHooks {
    fn sync(
        &mut self,
        evaluator: &mut ravel_core::runtime::ProcessorSync<'_>,
        graph: &ravel_core::graph::Graph,
        _document: Option<&ravel_core::composition::Document>,
        hint: &InvalidationHint,
    ) {
        if matches!(hint, InvalidationHint::Structural) {
            for node in graph.nodes() {
                evaluator.register(node.id, ravel_core::eval::stateful_processor(FrameCounter));
            }
        }
    }
}

/// The viewer's own service configuration, a stateful node, and the
/// fence together: a long jump arrives provisional, its confirmation
/// arrives under the same generation, and `on_eval_update` publishes both.
#[gpui::test]
fn a_jump_through_a_stateful_node_publishes_provisionally_then_finally(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());
    let config = viewer_eval_config(budget, 0);
    assert_eq!(config.sim_jump_frames, Some(VIEWER_SIM_JUMP_FRAMES));

    let project = cx.new(ProjectState::new);
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let mut service = EvalService::spawn_with_config(FrameCounterHooks, config, move |update| {
        let _ = tx.unbounded_send(ViewerUpdate::from_eval(update));
    });
    let node = NodeId::new(1);
    let graph = ravel_core::graph::Graph::new()
        .add_node(Node::new(node, "test.counter").with_output("out", DataTypeId::SCALAR))
        .unwrap();
    let request = |frame: u64| ravel_core::runtime::EvalRequest {
        graph: graph.clone(),
        nodes: vec![node],
        scoped: Vec::new(),
        comp: None,
        path: Vec::new(),
        ctx: EvalContext::new(frame, FrameRate::new(30, 1), (16, 16)),
        document: None,
        hint: InvalidationHint::None,
    };
    let next = |rx: &mut futures::channel::mpsc::UnboundedReceiver<ViewerUpdate>,
                cx: &mut TestAppContext| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(update) = rx.try_recv() {
                return update;
            }
            assert!(std::time::Instant::now() < deadline, "no update arrived");
            cx.run_until_parked();
            std::thread::yield_now();
        }
    };

    service.request(request(0));
    let first = next(&mut rx, cx);
    assert!(!first.provisional);
    project.update(cx, |project, cx| project.on_eval_update(first, cx));

    let generation = service.request(request(VIEWER_SIM_JUMP_FRAMES * 10));
    let provisional = next(&mut rx, cx);
    assert!(provisional.provisional, "the jump was not provisional");
    assert_eq!(provisional.generation, generation);
    project.update(cx, |project, cx| project.on_eval_update(provisional, cx));
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project.eval_session.read(cx).published_generation,
            generation
        );
        assert!(project.eval_session.read(cx).published_provisional);
    });

    let confirmed = next(&mut rx, cx);
    assert!(!confirmed.provisional);
    assert_eq!(confirmed.generation, generation);
    project.update(cx, |project, cx| project.on_eval_update(confirmed, cx));
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project.eval_session.read(cx).published_generation,
            generation
        );
        assert!(
            !project.eval_session.read(cx).published_provisional,
            "the confirmation was dropped as stale"
        );
    });
}

/// Wait for a device epoch swap to finish, or fail the test.
///
/// The replacement is installed behind an await on a background join, so
/// nothing after a swap request is observable until the executor has run.
fn await_swap(project: &Entity<ProjectState>, cx: &mut TestAppContext) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            !project.gpu_device.read(cx).eval_restart_in_progress
        }) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the device epoch swap never finished"
        );
        std::thread::yield_now();
    }
}

/// `GPULOSS-5`: the swap gives up the frame on screen, and with it what the
/// retiring device lent it.
///
/// [`crate::panels::ViewerFrame`] is a durable global, and a
/// [`crate::panels::ViewerFrame::GpuFrame`] in it is a live lease on the
/// retiring epoch's texture pool — held by the global and by every Viewer
/// panel that mirrored it. Keeping it across the swap does two kinds of
/// damage: the pool it leases from cannot be torn down cleanly, and the
/// panel goes on **painting** it, past a guard that compares the
/// renderer's device with the one the coordinator has already replaced and
/// therefore answers "unchanged".
///
/// The lease under test is the `Arc` the same update carries beside the
/// picture, because a real `GpuFrameBuffer` needs an adapter to build.
/// It is released by the very same write to the global, which is the thing
/// the swap either does or does not do.
#[gpui::test]
fn a_device_swap_releases_the_viewers_frame_lease(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    let lease = Arc::new(FrameBuffer::from_f32(1, 1, vec![0.0; 4]));
    let watched = Arc::downgrade(&lease);
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(lease)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    assert!(
        watched.upgrade().is_some(),
        "the fixture never put the lease in the published frame"
    );

    let swap_log = log.clone();
    project.update(cx, |project, cx| {
        assert!(
            project.restart_eval_worker(None, move |_, _| EpochHooks::new("new", &swap_log), cx),
            "the swap was refused"
        );
    });

    // Synchronously with the request, not after the replacement lands: the
    // retiring pool is dropped while the join is still running, so a lease
    // released any later than this is one the teardown had to work around.
    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "the swap left the retiring epoch's frame on screen"
        );
    });
    assert!(
        watched.upgrade().is_none(),
        "the retiring epoch's lease is still held after the swap started"
    );
    await_swap(&project, cx);
}

/// `GPULOSS-5`: the blank a swap publishes is fenced exactly like a frame.
///
/// The blank is a direct write to the global rather than an evaluation
/// result, so nothing about it is ordered by itself. What protects it is
/// the fence the swap raises to the retiring worker's generation: the
/// retiring worker's last in-flight update carries **exactly** that
/// number, and if it landed the viewer would be showing a frame from the
/// device the session has just left — the one thing blanking was for.
#[gpui::test]
fn an_old_epoch_update_cannot_overwrite_the_recovery_blank(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let publish =
        |project: &mut ProjectState, cx: &mut Context<ProjectState>, generation: u64, size: u32| {
            project.on_eval_update(
                ViewerUpdate::from_eval(EvalUpdate {
                    generation,
                    frame: 0,
                    results: vec![(NodeId::next(), Ok(blank_display_frame(size, size)))],
                    scoped: Vec::new(),
                    timings: Vec::new(),
                    provisional: false,
                }),
                cx,
            );
        };
    let frame_width = |cx: &mut TestAppContext| {
        cx.update(|cx| match cx.try_global::<ViewerFrame>() {
            Some(ViewerFrame::Frame { image, .. }) => Some(image.width()),
            _ => None,
        })
    };

    // A frame from the epoch about to be retired. With no worker installed
    // the swap inherits the fence from the last published frame, which is
    // the same number the retiring worker's own `latest_generation()` would
    // have given it.
    project.update(cx, |project, cx| publish(project, cx, 6, 4));
    assert_eq!(frame_width(cx), Some(4), "the fixture published nothing");

    let swap_log = log.clone();
    project.update(cx, |project, cx| {
        assert!(
            project.restart_eval_worker(None, move |_, _| EpochHooks::new("new", &swap_log), cx),
            "the swap was refused"
        );
        // Same turn as the request, so the replacement — which is behind an
        // await — cannot be what publishes anything below.
        publish(project, cx, 6, 8);
    });
    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "an old-epoch update at the inherited generation overwrote the \
             blank the swap published"
        );
    });

    // And the new epoch's own first frame, one past the fence, replaces it.
    project.update(cx, |project, cx| publish(project, cx, 7, 8));
    assert_eq!(
        frame_width(cx),
        Some(8),
        "the new epoch's frame was dropped on the inherited fence"
    );
    await_swap(&project, cx);
}

/// A published display frame that carries `lease` beside its picture.
///
/// The `Arc` stands in for the GPU lease a
/// [`crate::panels::ViewerFrame::GpuFrame`] holds: a real
/// `GpuFrameBuffer` needs an adapter to build, and both are released by
/// the same write to the global.
fn display_frame_leasing(lease: Arc<FrameBuffer>) -> Arc<dyn ravel_core::types::NodeData> {
    Arc::new(
        ravel_nodes::DisplayFrame::new(2, 2, Arc::from(vec![0u8; 16])).with_linear(Some(lease)),
    )
}

/// `GPULOSS-5`, window lifecycle c): a session that goes away takes its
/// published frame with it.
///
/// Closing the main window drops the workspace and with it the session,
/// but [`crate::panels::ViewerFrame`] is an application-wide global that
/// outlives every window. Left alone it would hold the retired session's
/// texture — a lease on a pool that is being torn down — for the *next*
/// session's Viewer to mirror and paint, and the paint guard would not
/// object: it compares the renderer's device against the device the new
/// session adopted, which is neither the old texture's nor a mismatch.
#[gpui::test]
fn a_released_session_takes_its_published_frame_with_it(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let lease = Arc::new(FrameBuffer::from_f32(1, 1, vec![0.0; 4]));
    let watched = Arc::downgrade(&lease);
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(lease)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    assert!(
        watched.upgrade().is_some(),
        "the fixture never put the lease in the published frame"
    );

    // The window closed: nothing holds the session any more. The release
    // listener runs when the app next flushes its effects, which is what
    // the empty update below is for.
    drop(project);
    cx.update(|_| {});
    cx.run_until_parked();

    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "the retired session's frame is still the one a new window would show"
        );
    });
    assert!(
        watched.upgrade().is_none(),
        "the retired session's lease outlived the session"
    );
}

/// `GPULOSS-5`: a second window's capability check goes through the
/// session's one device and asks for nothing else.
///
/// A detached window builds no session of its own — `window_host::open`
/// constructs a `WindowHost` with `session: None`, and the GPU context is
/// obtained exactly once, in `RavelWorkspace::new` — so all a second
/// window can do is answer the capability question for itself. What it
/// must **not** do is look like a device loss: a window on another GPU
/// mismatches from its first frame and its device never died, which is why
/// `workspace::host_device_loss_detected` refuses to call a mismatch a
/// loss. Three readings in the order a session meets them:
///
/// * the second window's paint cannot sample, so it lowers the shared
///   capability — and starts no device swap, so the session keeps the
///   worker, the caches and the device it had;
/// * closing and reopening that window re-decides the capability against
///   the same session, so a healthy device may have it back;
/// * a session whose own device has been lost keeps its state across the
///   whole churn, so no later window can hand zero-copy back to it.
#[gpui::test]
fn a_second_windows_capability_check_never_swaps_the_sessions_device(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    // The installed worker is a real thread, so it will touch the
    // scheduler from off the test thread — every sibling test that builds
    // one says so the same way.
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    project.update(cx, |project, cx| {
        project.install_eval_worker(None, EpochHooks::new("session", &log), 0, cx);
        project.configure_viewer_surface(true, cx);
    });
    project.read_with(cx, |project, cx| {
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the fixture never enabled the surface"
        );
    });

    // The second window paints, finds it cannot sample the worker's
    // texture, and falls back.
    project.update(cx, |project, cx| {
        project.configure_viewer_surface(false, cx)
    });
    project.read_with(cx, |project, cx| {
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the mismatching window did not reach the CPU fallback"
        );
        assert!(
            !project.gpu_device.read(cx).eval_restart_in_progress,
            "a second window's device mismatch was taken for a device loss and \
             started an epoch swap"
        );
        assert!(
            !project.gpu_device.read(cx).restore_surface_after_swap,
            "a second window's mismatch left a swap's surface intent behind"
        );
    });

    // Reattached, then detached again: the same session answers again.
    project.update(cx, |project, cx| project.configure_viewer_surface(true, cx));
    project.read_with(cx, |project, cx| {
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "a healthy session could not get zero-copy back for a reopened window"
        );
    });

    // The session's own device dies, and the window churn starts over.
    project.update(cx, |project, cx| {
        assert!(
            project.gpu_device.update(cx, |gpu, _| gpu
                .gpu_state
                .record_loss(ravel_gpu::GpuLossReason::Unknown)),
            "the injected loss was not the first"
        );
        project.configure_viewer_surface(false, cx);
        project.configure_viewer_surface(true, cx);
    });
    project.read_with(cx, |project, cx| {
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "a reopened window handed zero-copy back to a device that is gone"
        );
        assert!(
            project.gpu_device.read(cx).gpu_state.lost(),
            "the window churn replaced the session's device state, so the capability \
             was decided against a device no window lent it"
        );
    });

    // One worker for the whole sequence. A capability answer that rebuilt
    // the pipeline would throw away the session's caches every time a
    // window opened.
    let log = log.lock().unwrap();
    assert_eq!(
        log.iter().filter(|entry| *entry == "session built").count(),
        1,
        "the session's worker was built more than once: {log:?}"
    );
    assert!(
        !log.iter().any(|entry| entry.ends_with("dropped")),
        "the window churn retired the session's worker: {log:?}"
    );
}

/// `GPULOSS-5`: the export side follows the epoch, and the retiring device
/// is out of reach the moment the swap is accepted.
///
/// [`crate::export::RenderService::ensure_queue`] builds its queue — a
/// second `GpuEvalHooks`, with a second texture pool on the same cache
/// budget — from [`ProjectState::gpu_context`] at the moment of a
/// submission. That single read is the whole of "the new epoch's queue
/// uses the new context", and what it needs is for the retiring context to
/// be gone from there **before** the swap gives up the UI thread: an
/// export submitted during the teardown would otherwise open a pool on the
/// device the session is leaving, charged to the budget the replacement is
/// about to be built against. The retired queue itself is cancelled and
/// stopped by the same swap (`take_queue_for_new_gpu`, pinned by
/// `a_device_epoch_swap_waits_for_the_old_worker_then_publishes_a_new_frame`).
///
/// Needs an adapter: the two contexts have to be told apart, and the mark
/// is a loss injected into the retiring one — a state no replacement
/// context can carry, since each brings its own.
#[gpui::test]
fn only_the_new_epochs_context_is_left_for_a_render_queue(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let (Ok(retiring), Ok(replacement)) = (GpuContext::new_blocking(), GpuContext::new_blocking())
    else {
        eprintln!("skipping: no GPU adapter available");
        return;
    };
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    project.update(cx, |project, cx| {
        project.install_eval_worker(Some(retiring.clone()), EpochHooks::new("old", &log), 0, cx);
    });
    assert!(
        retiring.inject_device_loss(ravel_gpu::GpuLossReason::Unknown),
        "the injected loss was not the first"
    );
    project.read_with(cx, |project, cx| {
        assert!(
            project.gpu_context(cx).is_some_and(GpuContext::lost),
            "the fixture did not put the session on the retiring device"
        );
    });

    let swap_log = log.clone();
    project.update(cx, |project, cx| {
        assert!(
            project.restart_eval_worker(
                Some(replacement),
                move |_, _| EpochHooks::new("new", &swap_log),
                cx
            ),
            "the swap was refused"
        );
        assert!(
            project.gpu_context(cx).is_none(),
            "an export submitted during the swap would build its queue on the \
             device the session is retiring"
        );
    });
    await_swap(&project, cx);

    project.read_with(cx, |project, cx| {
        let gpu = project.gpu_context(cx).expect("the replacement device");
        assert!(
            !gpu.lost(),
            "a queue built after the swap would still run on the retiring device"
        );
    });
}

/// The paths where **no evaluation follows** — an emptied composition, one
/// that stopped compiling — have to clear the band on their way out *and*
/// forget the frame-cache version it was published at.
///
/// Forgetting the version is the half that is easy to miss: without it,
/// returning to a fully cached composition is all cache hits, the version
/// never moves, and `publish_cache_band`'s recompute guard skips forever —
/// the band would be gone for the rest of the session (`CACHE-6`).
#[gpui::test]
fn a_path_with_no_evaluation_clears_the_band_and_its_version(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let comp_id = project.read_with(cx, |project, cx| {
        project.document(cx).root_comp.expect("root comp")
    });
    cx.update(|cx| {
        crate::panels::set_active_composition(Some(comp_id), cx);
        crate::panels::set_cache_band(comp_id, vec![0..10, 20..30], cx);
    });
    project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.published_band = Some(BandKey {
                version: 7,
                comp: comp_id,
                context: EvalContext::new(0, FrameRate::new(30, 1), (1, 1)),
            })
        });
    });

    // No active composition: `build_viewer_request` returns `Ok(None)`,
    // the viewer is blanked, and nothing is ever evaluated.
    cx.update(|cx| crate::panels::set_active_composition(None, cx));
    project.update(cx, |project, cx| {
        project.request_viewer_eval(InvalidationHint::None, cx);
    });

    // Read the band back through the composition it belonged to.
    cx.update(|cx| {
        crate::panels::set_active_composition(Some(comp_id), cx);
        assert!(
            crate::panels::cache_band(cx).is_empty(),
            "the blank path kept the band of the composition before it"
        );
    });
    project.read_with(cx, |project, cx| {
        assert!(
            project.eval_session.read(cx).published_band.is_none(),
            "the band was cleared but its version was latched: it can \
             never be republished from a cache that stops changing"
        );
    });
}

/// A project on a viewer worker **without read-ahead**, so the frame cache
/// holds exactly the frames a test asked for and its version moves only
/// when the test makes it. The band tests below assert that a change
/// *which moves no cache entry* still recomputes the band.
fn band_project(
    cx: &mut TestAppContext,
) -> (
    Entity<ProjectState>,
    futures::channel::mpsc::UnboundedReceiver<ViewerUpdate>,
) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());
    project.update(cx, |project, cx| {
        let config = EvalServiceConfig {
            budget: Some(budget),
            read_ahead: None,
            generation: 0,
            sim_jump_frames: None,
        };
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(EvalService::spawn_with_config(
                FrameHooks,
                config,
                move |update| {
                    let _ = tx.unbounded_send(ViewerUpdate::from_eval(update));
                },
            ));
        });
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });
    (project, rx)
}

/// Block until the worker has answered the **latest** request, then check
/// the active composition has `frame` cached under the context the viewer
/// asks with right now.
///
/// Deterministic because the worker inserts a finished frame into the frame
/// cache *before* it sends the request's update (`insert_at` precedes
/// `on_update`), and there is no read-ahead here to insert anything later.
/// Requests the worker coalesced never send, so the wait is for the update
/// of the newest generation, not for a count.
fn settle(
    project: &Entity<ProjectState>,
    rx: &mut futures::channel::mpsc::UnboundedReceiver<ViewerUpdate>,
    frame: u64,
    cx: &mut TestAppContext,
) {
    let latest = project.read_with(cx, |p, cx| {
        p.eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .latest_generation()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(update) = rx.try_recv()
            && update.generation >= latest
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never answered generation {latest}"
        );
        std::thread::yield_now();
    }
    let cached = project.read_with(cx, |project, cx| {
        let comp = project.active_composition(cx).unwrap();
        let ctx = project.viewer_eval_context(comp, 0, cx);
        project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .frame_cache()
            .cached_ranges(comp.id, &ctx)
            .iter()
            .any(|range| range.contains(&frame))
    });
    assert!(cached, "frame {frame} is not cached after the update");
}

/// Park the playhead on `frame`. The frame cache slots a frame by
/// composition and position alone, so one frame holds one factor at a
/// time: two factors are both cached only at *different* frames.
fn goto_frame(frame: u64, cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(crate::panels::PlaybackPosition {
            frame,
            ..Default::default()
        })
    });
}

fn published_band_ranges(cx: &mut TestAppContext) -> Vec<std::ops::Range<u64>> {
    cx.update(|cx| crate::panels::cache_band(cx).to_vec())
}

/// Republish the band and return the key it now stands at.
fn publish_band(project: &Entity<ProjectState>, cx: &mut TestAppContext) -> BandKey {
    project.update(cx, |project, cx| project.publish_cache_band(cx));
    project.read_with(cx, |project, cx| {
        project
            .eval_session
            .read(cx)
            .published_band
            .expect("a band")
    })
}

/// Frame 0 cached at `Full`, frame 1 cached at `Half`; going back to
/// `Full` on frame 0 is a pure cache hit, so the frame cache's version does
/// not move, and a band keyed on the version alone stays at `Half`'s
/// `[1, 2)` (`MED-APP-39`).
#[gpui::test]
fn returning_to_a_cached_factor_recomputes_the_band(cx: &mut TestAppContext) {
    let (project, mut rx) = band_project(cx);
    goto_frame(0, cx);
    project.update(cx, |p, cx| {
        p.set_viewer_resolution(ViewerResolution::Full, cx)
    });
    settle(&project, &mut rx, 0, cx);
    publish_band(&project, cx);

    goto_frame(1, cx);
    project.update(cx, |p, cx| {
        p.set_viewer_resolution(ViewerResolution::Half, cx)
    });
    settle(&project, &mut rx, 1, cx);
    let half = publish_band(&project, cx);
    assert_eq!(published_band_ranges(cx), vec![1..2], "the fixture");

    goto_frame(0, cx);
    project.update(cx, |p, cx| {
        p.set_viewer_resolution(ViewerResolution::Full, cx)
    });
    settle(&project, &mut rx, 0, cx);
    let back = publish_band(&project, cx);
    assert_eq!(back.version, half.version, "the return must be a pure hit");
    assert_eq!(
        published_band_ranges(cx),
        vec![0..1],
        "the band still stands at the factor the user left"
    );
}

/// The `VRES-4` downgrade lifting changes the effective factor without any
/// setter that could clear the band.
#[gpui::test]
fn lifting_the_adaptive_downgrade_recomputes_the_band(cx: &mut TestAppContext) {
    let (project, mut rx) = band_project(cx);
    goto_frame(0, cx);
    project.update(cx, |p, cx| {
        p.set_viewer_resolution(ViewerResolution::Full, cx)
    });
    settle(&project, &mut rx, 0, cx);
    publish_band(&project, cx);

    // A gesture is in flight: one factor lower, on another frame.
    goto_frame(1, cx);
    project.update(cx, |p, cx| {
        p.viewer_display
            .update(cx, |vd, _| vd.viewer_input_active = true);
        p.request_viewer_eval(InvalidationHint::None, cx);
    });
    settle(&project, &mut rx, 1, cx);
    let lowered = publish_band(&project, cx);
    assert_eq!(published_band_ranges(cx), vec![1..2], "the fixture");

    // The gesture ends on frame 0: the full-factor frame is a cache hit.
    goto_frame(0, cx);
    project.update(cx, |p, cx| {
        p.viewer_display
            .update(cx, |vd, _| vd.viewer_input_active = false);
        p.request_viewer_eval(InvalidationHint::None, cx);
    });
    settle(&project, &mut rx, 0, cx);
    let lifted = publish_band(&project, cx);
    assert_eq!(
        lifted.version, lowered.version,
        "the lift must be a pure hit"
    );
    assert_eq!(published_band_ranges(cx), vec![0..1]);
}

/// Switching to a composition whose frames are all cached adds nothing,
/// so only the composition in the key can tell the band is another's.
#[gpui::test]
fn switching_to_a_cached_composition_recomputes_the_band(cx: &mut TestAppContext) {
    let (project, mut rx) = band_project(cx);
    settle(&project, &mut rx, 0, cx);
    let first = project.read_with(cx, |p, cx| p.document(cx).root_comp.unwrap());

    let second = project.update(cx, |project, cx| {
        let second = ravel_core::id::CompId::next();
        let composition = ravel_core::composition::Composition::new(
            second,
            "Second",
            (64, 64),
            FrameRate::new(30, 1),
            30,
        );
        let document = project.document(cx).clone().with_composition(composition);
        let document = ravel_ui::document::add_layer(&document, second, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        project.set_active_composition(Some(second), cx);
        second
    });
    settle(&project, &mut rx, 0, cx);

    project.update(cx, |p, cx| p.set_active_composition(Some(first), cx));
    settle(&project, &mut rx, 0, cx);
    let on_first = publish_band(&project, cx);
    assert_eq!(on_first.comp, first);

    project.update(cx, |p, cx| p.set_active_composition(Some(second), cx));
    settle(&project, &mut rx, 0, cx);
    let on_second = publish_band(&project, cx);
    assert_eq!(
        on_second.version, on_first.version,
        "the switch must be a pure hit"
    );
    assert_eq!(on_second.comp, second);
}

#[gpui::test]
fn save_and_open_failures_emit_visible_operation_events(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-directory");
    std::fs::write(&blocker, b"file").unwrap();
    let save_path = blocker.join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(save_path.clone(), None, cx);
    });
    cx.run_until_parked();
    assert!(
        recorder.read_with(cx, |recorder, _cx| recorder.0.iter().any(
            |event| matches!(event, ProjectEvent::SaveFailed { path, .. } if path == &save_path)
        ))
    );

    let missing = dir.path().join("missing.ravprj");
    project.update(cx, |project, cx| {
        project.load_project_from(missing.clone(), cx);
    });
    cx.run_until_parked();
    assert!(recorder.read_with(cx, |recorder, _cx| recorder.0.iter().any(
        |event| matches!(event, ProjectEvent::OpenFailed { path, too_new: false, .. } if path == &missing)
    )));

    let skipped = crate::media::import::ImportFailure {
        path: dir.path().join("unsupported.xyz"),
        reason: "unsupported format".into(),
    };
    project.update(cx, |project, cx| {
        project.import_media(Vec::new(), vec![skipped.clone()], cx);
    });
    assert!(
        recorder.read_with(cx, |recorder, _cx| recorder.0.iter().any(|event| {
            matches!(
                event,
            ProjectEvent::MediaImportSkipped { failures }
                if failures == std::slice::from_ref(&skipped)
            )
        }))
    );
}

/// Count the device-loss announcements a recorder has seen.
fn loss_events(recorder: &gpui::Entity<ProjectEventRecorder>, cx: &mut TestAppContext) -> usize {
    recorder.read_with(cx, |recorder, _cx| {
        recorder
            .0
            .iter()
            .filter(|event| matches!(event, ProjectEvent::GpuDeviceLost(_)))
            .count()
    })
}

/// Losses announced with a given scope. The scope is what picks the
/// message, so a test that only counted the events could not tell
/// "restart Ravel" from "no restart is needed".
fn gpu_losses_of_scope(
    recorder: &gpui::Entity<ProjectEventRecorder>,
    scope: GpuLossScope,
    cx: &mut TestAppContext,
) -> usize {
    recorder.read_with(cx, |recorder, _cx| {
        recorder
            .0
            .iter()
            .filter(|event| matches!(event, ProjectEvent::GpuDeviceLost(s) if *s == scope))
            .count()
    })
}

/// `GPULOSS-4`: the loss of the device Ravel owns itself takes zero-copy
/// away, permanently, and rebuilds nothing.
///
/// Three properties in one sequence, because they are one decision:
///
/// * the surface capability goes false, so the worker goes back to CPU
///   frames and the viewer keeps a picture;
/// * no device epoch swap starts. macOS has no route to a replacement
///   device, so a restart would build a new worker on the same dead one
///   and call it a recovery;
/// * a later capability re-check cannot turn it back on. That is what
///   makes this *settled* rather than a value the next window overwrites.
#[gpui::test]
fn a_self_owned_device_loss_settles_the_viewer_on_the_cpu_fallback(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);

    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the fixture never turned zero-copy on"
        );

        // Exactly what the loss callback Ravel registered on its own
        // device does — the injection point `GPULOSS-1` exists for, so a
        // machine with no device to kill can still drive this path.
        assert!(
            project.gpu_device.update(cx, |gpu, _| gpu
                .gpu_state
                .record_loss(ravel_gpu::GpuLossReason::Unknown)),
            "the injection recorded no first loss"
        );
        // Observed through an ordinary update path, not a poll: this is
        // the one every document edit and playhead move goes through.
        project.request_viewer_eval(InvalidationHint::None, cx);

        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "a dead device is still being asked for zero-copy frames"
        );
        assert!(
            !project.gpu_device.read(cx).eval_restart_in_progress,
            "the loss started a device epoch swap on a platform with no replacement device"
        );

        // What a second window's capability detection would hand back.
        project.configure_viewer_surface(true, cx);
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "a capability re-check re-enabled zero-copy on a dead device"
        );
    });
    cx.run_until_parked();

    assert_eq!(
        loss_events(&recorder, cx),
        1,
        "the fallback was announced as something other than one loss"
    );
    // The scope is what chooses the message. A self-owned loss has no
    // replacement device, so the notice has to be the one that asks for a
    // restart — announcing the recoverable message here would promise a
    // repair that cannot happen on this platform.
    assert_eq!(
        gpu_losses_of_scope(&recorder, GpuLossScope::SelfOwned, cx),
        1,
        "a self-owned loss was announced as the recoverable kind"
    );
    assert_eq!(
        gpu_losses_of_scope(&recorder, GpuLossScope::Adopted, cx),
        0,
        "a self-owned loss was announced as the recoverable kind"
    );
}

/// `MED-APP-42` / `SWEEP-5-02`: a self-owned device loss (macOS) must blank
/// `ViewerFrame` with a generation fence so any retired GPU frame lease is
/// released immediately — even if no replacement CPU frame ever arrives — and
/// a subsequent CPU frame replaces the blank cleanly.
#[gpui::test]
fn self_owned_device_loss_blanks_and_releases_retired_lease_before_cpu_fallback(
    cx: &mut TestAppContext,
) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let lease = Arc::new(FrameBuffer::from_f32(1, 1, vec![0.0; 4]));
    let watched = Arc::downgrade(&lease);
    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 4,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(lease)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    assert!(
        watched.upgrade().is_some(),
        "the fixture never placed the lease in ViewerFrame"
    );

    // Inject self-owned loss with no background eval worker running: even when
    // no replacement frame can be produced, the retired lease must be released
    // synchronously and ViewerFrame must transition to Blank.
    project.update(cx, |project, cx| {
        assert!(project.gpu_device.update(cx, |gpu, _| {
            gpu.gpu_state.record_loss(ravel_gpu::GpuLossReason::Unknown)
        }));
        project.request_viewer_eval(InvalidationHint::None, cx);
    });

    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "self-owned device loss must blank ViewerFrame immediately"
        );
    });
    assert!(
        watched.upgrade().is_none(),
        "self-owned device loss left the retired frame lease pinned in ViewerFrame"
    );

    // An older in-flight update at or below the fence must not overwrite the blank.
    let stale_lease = Arc::new(FrameBuffer::from_f32(1, 1, vec![0.0; 4]));
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 4,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(stale_lease)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "a fenced pre-loss update overwrote the blank frame"
        );
    });

    // A newer CPU frame (generation > fence) cleanly replaces the blank.
    let cpu_frame = Arc::new(FrameBuffer::from_f32(1, 1, vec![1.0, 0.0, 0.0, 1.0]));
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 5,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(cpu_frame)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Frame { .. })
            ),
            "the replacement CPU frame did not overwrite the blank"
        );
    });
}

/// Worker-backed companion for `MED-APP-42`: when a direct
/// `report_gpu_device_loss` fires with an active worker (even if zero-copy is
/// already off and playback is paused), it must clear both `SharedFrameCache`
/// and `CacheBandState`, fence any outstanding pre-loss generation, and request
/// a replacement CPU frame so the viewer does not remain stuck on `Blank`.
#[gpui::test]
fn direct_self_owned_loss_clears_cache_band_fences_in_flight_and_requests_cpu_replacement(
    cx: &mut TestAppContext,
) {
    use crate::panels::{ViewerFrame, cache_band};

    disable_background_eval_for_tests();
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    // Populate a real worker, cache a frame on CPU (surface disabled), and
    // confirm both the frame cache and Timeline cache band reflect it.
    let initial_published = project.update(cx, |project, cx| {
        project.install_eval_worker(None, EpochHooks::new("worker", &log), 0, cx);
        let comp = project.document(cx).root_comp.expect("root comp");
        let document = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(document, InvalidationHint::Structural, cx);
        project.eval_session.read(cx).published_generation
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            project.eval_session.read(cx).published_generation
        }) > initial_published
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "initial worker evaluation never published"
        );
        std::thread::yield_now();
    }

    let (fenced_generation, outstanding_generation) = project.update(cx, |project, cx| {
        assert!(
            !cache_band(cx).is_empty(),
            "fixture expected a non-empty Timeline cache band before loss"
        );
        // Submit an in-flight evaluation newer than `published_generation`,
        // then report a self-owned device loss directly while surface is off.
        project.request_viewer_eval(InvalidationHint::None, cx);
        let outstanding = project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .expect("worker")
            .latest_generation();
        let before_fence = project.eval_session.read(cx).published_generation;
        assert!(outstanding > before_fence);

        assert!(project.gpu_device.update(cx, |gpu, _| {
            gpu.gpu_state.record_loss(ravel_gpu::GpuLossReason::Unknown)
        }));
        project.report_gpu_device_loss(false, cx);

        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "direct self-owned loss must blank ViewerFrame synchronously"
        );
        assert!(
            cache_band(cx).is_empty(),
            "direct self-owned loss must clear CacheBandState alongside SharedFrameCache"
        );
        assert_eq!(
            project
                .eval_session
                .read(cx)
                .eval
                .as_ref()
                .expect("worker")
                .frame_cache()
                .stats()
                .entries,
            0,
            "direct self-owned loss must clear SharedFrameCache"
        );
        let fenced = project.eval_session.read(cx).published_generation;
        assert!(
            fenced >= outstanding,
            "fence ({fenced}) must cover outstanding pre-loss generation ({outstanding})"
        );
        (fenced, outstanding)
    });

    // Replaying the pre-loss outstanding generation must be rejected by the fence.
    project.update(cx, |project, cx| {
        let stale = Arc::new(FrameBuffer::from_f32(1, 1, vec![0.0; 4]));
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: outstanding_generation,
                frame: 0,
                results: vec![(NodeId::next(), Ok(display_frame_leasing(stale)))],
                scoped: Vec::new(),
                timings: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "outstanding pre-loss generation bypassed the fence"
        );
    });

    // Because `report_gpu_device_loss` requested a replacement CPU evaluation,
    // the worker publishes a newer generation and replaces `Blank` without any
    // further user input.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            project.eval_session.read(cx).published_generation
        }) > fenced_generation
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "replacement CPU evaluation after direct self-owned loss never published"
        );
        std::thread::yield_now();
    }

    cx.update(|cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Frame { .. })
            ),
            "replacement CPU frame did not replace Blank after direct self-owned loss"
        );
    });
}

/// An explicit teardown is not a loss: `record_loss` refuses
/// [`ravel_gpu::GpuLossReason::Destroyed`], so nothing downstream may
/// treat a device the owner destroyed as a session that lost its GPU.
///
/// Without this, shutting a context down would take zero-copy away and
/// tell the user to restart — on the way out of a perfectly healthy
/// session.
#[gpui::test]
fn an_explicit_device_destruction_does_not_disable_the_surface(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);

    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        assert!(
            !project.gpu_device.update(cx, |gpu, _| gpu
                .gpu_state
                .record_loss(ravel_gpu::GpuLossReason::Destroyed)),
            "an explicit destruction was recorded as a loss"
        );
        project.request_viewer_eval(InvalidationHint::None, cx);
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "an explicit destruction took the zero-copy surface away"
        );
    });
    cx.run_until_parked();

    assert_eq!(
        loss_events(&recorder, cx),
        0,
        "an explicit destruction was announced as a device loss"
    );
}

/// The disable is one decision, taken once — not re-taken by every later
/// observation of the same loss.
///
/// The flag is put back by hand here because nothing in the tree can put
/// it back: that is the point. With the one-shot guard gone, every
/// subsequent update path would re-run the decision, and "how many times
/// did this session lose its GPU" would stop having an answer — the same
/// reason the announcement is one-shot.
#[gpui::test]
fn a_repeat_loss_observation_does_not_disable_the_surface_again(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);

    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        project.gpu_device.update(cx, |gpu, _| {
            gpu.gpu_state.record_loss(ravel_gpu::GpuLossReason::Unknown)
        });
        project.request_viewer_eval(InvalidationHint::None, cx);
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the first observation did not disable the surface"
        );

        // A repeat callback on the same device, and the flag forced back
        // on behind the decision's back.
        assert!(
            !project.gpu_device.update(cx, |gpu, _| gpu
                .gpu_state
                .record_loss(ravel_gpu::GpuLossReason::Unknown)),
            "a repeat callback recorded a second loss"
        );
        project
            .gpu_device
            .read(cx)
            .viewer_surface_enabled
            .store(true, Ordering::Release);
        project.request_viewer_eval(InvalidationHint::None, cx);
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the disable ran a second time for one loss"
        );
    });
    cx.run_until_parked();

    assert_eq!(
        loss_events(&recorder, cx),
        1,
        "one loss was announced more than once"
    );
}

/// `GPULOSS-3`: zero-copy is off **before** the teardown starts, and the
/// swap that started it is the one entitled to it back.
///
/// The assertion inside the closure is the point. Lowering it afterwards
/// would leave a window in which the retiring device is still being
/// sampled, and a test that only read the flag at the end cannot tell the
/// two orders apart — nothing raises it in between either way.
#[gpui::test]
fn taking_a_replacement_device_lowers_zero_copy_before_the_swap_starts(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        let started = project.swap_device_with_surface_off(
            |this, cx| {
                assert!(
                    !this
                        .gpu_device
                        .read(cx)
                        .viewer_surface_enabled
                        .load(Ordering::Acquire),
                    "the swap ran with zero-copy still enabled on the outgoing device"
                );
                true
            },
            cx,
        );
        assert!(started, "the stub swap reported no start");
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "zero-copy came back before a worker existed on the new device"
        );
        assert!(
            project.gpu_device.read(cx).restore_surface_after_swap,
            "the swap that started recorded no claim to the surface"
        );
    });
}

/// A swap that was refused leaves the capability where it belongs: off,
/// and leaves **no claim** behind.
///
/// `restart_eval_on_gpu` answers `false` when an epoch swap is already
/// running, which is the normal answer for every poll after the first one.
/// Recording an intent on that answer would hand the surface to the swap
/// in flight on the strength of a request that was ignored.
#[gpui::test]
fn a_refused_device_swap_leaves_zero_copy_off(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        let started = project.swap_device_with_surface_off(|_this, _cx| false, cx);
        assert!(!started, "the stub swap was reported as started");
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "a refused swap restored zero-copy"
        );
        assert!(
            !project.gpu_device.read(cx).restore_surface_after_swap,
            "a refused swap left a claim for the swap in flight to consume"
        );
    });
}

/// `GPULOSS-3`: the surface comes back when the replacement worker is
/// **running**, not when the swap was accepted.
///
/// `restart_eval_worker` only reserves the swap: it returns as soon as the
/// retirement is queued and installs the replacement after an await. The
/// real path is driven here — a worker retired and a stub replacement
/// built — because that gap is where the bug lives. Zero-copy enabled
/// across it means the viewer may hand GPUI the frame the **retired**
/// device produced, and on the adopted-host platforms the paint guard
/// cannot object: the adopted-device global has already moved to the new
/// device, so it compares that device with itself.
#[gpui::test]
fn zero_copy_returns_only_when_the_replacement_worker_is_running(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    project.update(cx, |project, cx| {
        project.install_eval_worker(None, EpochHooks::new("old", &log), 0, cx);
        project.configure_viewer_surface(true, cx);
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the fixture never turned zero-copy on"
        );
    });

    let hooks_log = log.clone();
    project.update(cx, |project, cx| {
        let started = project.swap_device_with_surface_off(
            move |this, cx| {
                this.restart_eval_worker(None, move |_, _| EpochHooks::new("new", &hooks_log), cx)
            },
            cx,
        );
        assert!(started, "the swap was refused");
        // Same turn: the retired worker is still being joined and there
        // is no worker on the replacement device at all.
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "zero-copy was enabled while the session had no evaluation worker"
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            !project.gpu_device.read(cx).eval_restart_in_progress
        }) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the swap never finished; log: {:?}",
            log.lock().unwrap()
        );
        std::thread::yield_now();
    }

    project.read_with(cx, |project, cx| {
        assert!(
            project.eval_session.read(cx).eval.is_some(),
            "the swap left the session without a worker"
        );
        assert!(
            project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the landed swap did not hand zero-copy back"
        );
        assert!(
            !project.gpu_device.read(cx).restore_surface_after_swap,
            "the claim outlived the swap that made it"
        );
    });
}

/// `GPULOSS-4`: after the loss the evaluation keeps running and the viewer
/// keeps getting frames — on the CPU road, from the worker that was
/// already there.
///
/// A real worker thread takes part because "evaluation continues" is a
/// statement about the worker, not about `on_eval_update`: the failure
/// this rules out is a loss that retires the worker (or stops requesting
/// from it) and leaves the viewer holding the last frame the dead device
/// produced.
#[gpui::test]
fn evaluation_continues_after_a_device_loss_and_keeps_publishing(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    // A real worker sends its results through the production channel, so
    // the scheduler is woken from a thread it does not own. The wait below
    // is bounded by a deadline instead.
    cx.executor().allow_parking();
    let project = cx.new(ProjectState::new);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));

    let fenced_generation = project.update(cx, |project, cx| {
        project.install_eval_worker(None, EpochHooks::new("lost", &log), 0, cx);
        project.configure_viewer_surface(true, cx);
        project.gpu_device.update(cx, |gpu, _| {
            gpu.gpu_state.record_loss(ravel_gpu::GpuLossReason::Unknown)
        });
        let comp = project.document(cx).root_comp.expect("root comp");
        let document = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(document, InvalidationHint::Structural, cx);
        // `MED-APP-42`: self-owned device loss synchronously fences in-flight
        // GPU work and blanks `ViewerFrame` so retired leases are released
        // before the replacement CPU frame arrives.
        assert!(
            matches!(
                cx.try_global::<crate::panels::ViewerFrame>(),
                Some(crate::panels::ViewerFrame::Blank { .. })
            ),
            "self-owned device loss must blank ViewerFrame before the CPU fallback lands"
        );
        project.eval_session.read(cx).published_generation
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |project, cx| {
            project.eval_session.read(cx).published_generation
        }) > fenced_generation
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no frame was published after the device loss; log: {:?}",
            log.lock().unwrap()
        );
        std::thread::yield_now();
    }

    project.read_with(cx, |project, cx| {
        assert!(
            matches!(
                cx.try_global::<crate::panels::ViewerFrame>(),
                Some(crate::panels::ViewerFrame::Frame { .. })
            ),
            "the viewer lost its picture instead of falling back to a CPU frame"
        );
        assert!(
            !project
                .gpu_device
                .read(cx)
                .viewer_surface_enabled
                .load(Ordering::Acquire),
            "the frame that reached the viewer was asked for on the dead device"
        );
        assert!(
            project.eval_session.read(cx).eval.is_some(),
            "the loss retired the worker on a platform with no replacement device"
        );
    });
}

#[gpui::test]
fn gpu_device_loss_emits_one_session_event(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);

    project.update(cx, |project, cx| {
        // Every paint that still holds the dead frame reports again; only
        // the first one may reach the user.
        project.report_gpu_device_loss(true, cx);
        project.report_gpu_device_loss(true, cx);
        project.configure_viewer_surface(false, cx);
    });
    cx.run_until_parked();

    assert_eq!(
        recorder.read_with(cx, |recorder, _cx| {
            recorder
                .0
                .iter()
                .filter(|event| matches!(event, ProjectEvent::GpuDeviceLost(_)))
                .count()
        }),
        1,
        "a device loss is announced once per session"
    );
}

#[gpui::test]
fn superseded_open_failure_does_not_emit_a_stale_error(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let recorder = record_events(&project, cx);
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.ravprj");
    let valid = dir.path().join("valid.ravprj");
    let document = project.read_with(cx, |project, cx| project.document(cx).clone());
    ravel_project::ProjectFile::from_document("valid", "2026-01-01T00:00:00Z", document)
        .save(&valid)
        .unwrap();

    project.update(cx, |project, cx| {
        project.load_project_from(missing.clone(), cx);
        project.load_project_from(valid.clone(), cx);
    });
    cx.run_until_parked();

    assert_eq!(
        project.read_with(cx, |project, cx| project
            .project_path(cx)
            .map(Path::to_path_buf)),
        Some(valid)
    );
    assert!(
        recorder.read_with(cx, |recorder, _cx| recorder.0.iter().all(
            |event| !matches!(event, ProjectEvent::OpenFailed { path, .. } if path == &missing)
        ))
    );
}

#[gpui::test]
fn viewer_request_keeps_composition_coordinate_resolution(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let (comp_resolution, ctx) = project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        let comp_resolution = project.active_composition(cx).unwrap().resolution;
        let request = project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap();
        (comp_resolution, request.ctx)
    });

    assert_eq!(
        ctx.resolution,
        ViewerResolution::default().apply(comp_resolution)
    );
    assert_eq!(ctx.comp_resolution, comp_resolution);
}

/// A composition with one content layer, plus its compiled shell chain's
/// output node and one other synthetic node of that graph.
fn project_with_a_shell_target(
    project: &mut ProjectState,
    cx: &mut Context<ProjectState>,
) -> (Composition, NodeId, NodeId) {
    let comp_id = project.document(cx).root_comp.unwrap();
    let document =
        ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
    project.commit_document(document, InvalidationHint::Structural, cx);
    let comp = project.active_composition(cx).unwrap().clone();
    let compiled = project.compiled_root_parts(cx).unwrap().unwrap();
    let synthetic = compiled
        .0
        .nodes()
        .find(|node| node.id != compiled.1)
        .expect("the compiled shell chain has more than its output node")
        .id;
    (comp, compiled.1, synthetic)
}

/// A scoped outcome as the worker tags one, in an arbitrary but fixed
/// layer scope — these tests are about publication, not about which
/// network a value came from.
fn scoped_result(
    node: NodeId,
    output: ravel_core::runtime::EvalOutput,
) -> ravel_core::runtime::ScopedResult {
    ravel_core::runtime::ScopedResult {
        path: vec![PathSegment::Layer(CompId::new(1), LayerId::new(1))],
        node,
        output,
    }
}

fn target_in(network: &NetworkPath, node: NodeId) -> EvalTarget {
    EvalTarget {
        network: network.clone(),
        node,
        output: OutputPortIndex(0),
    }
}

/// Completion criterion: no active overlay declares a target, so the
/// request carries the composition output and nothing else.
#[gpui::test]
fn viewer_request_without_active_overlay_targets_keeps_only_the_composition_output(
    cx: &mut TestAppContext,
) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (_, output, _) = project_with_a_shell_target(project, cx);
        // The production registry: none of its overlays declares a target.
        let request = project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap();
        assert_eq!(request.nodes, vec![output]);
    });
}

/// The composition request runs at the root scope and no `NetworkPath`
/// denotes that scope, so **nothing** rides along on it — not even a
/// target whose `NodeId` happens to name a node of the compiled shell
/// graph.
///
/// That collision is the whole point. `deterministic_node_id` packs
/// `comp << 32 | layer << 8 | role`, so with composition id 0 a synthetic
/// node lands in the ordinary node-id range; a membership test would
/// accept this target and hand the overlay a compositing node's result.
#[gpui::test]
fn the_composition_request_carries_no_overlay_target_even_on_an_id_collision(
    cx: &mut TestAppContext,
) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, output, synthetic) = project_with_a_shell_target(project, cx);
        let layer = comp.layers.front().unwrap().id;
        // A target naming a node that *is* in the request's graph.
        let network = NetworkPath::layer(comp.id, layer);
        let overlays = OverlayRegistry::new(vec![Box::new(TargetOverlay {
            target: target_in(&network, synthetic),
        })]);

        let request = project
            .build_viewer_request(0, &overlays, cx)
            .unwrap()
            .unwrap();

        assert!(
            request.graph.node(synthetic).is_some(),
            "the collision this test exists for did not occur",
        );
        assert_eq!(
            request.nodes,
            vec![output],
            "an overlay target displaced the composition output",
        );
        // The colliding id is not in the layer network, so nothing is
        // requested for it — and had it been, it would have been pulled
        // from that network's graph, never from the shell graph the
        // collision lives in.
        assert!(request.scoped.is_empty());
    });
}

/// The whole point of unit 3: an overlay target reaches the request the
/// viewer actually posts, carrying its own network's graph and path.
/// Unit 2's aggregation was dormant precisely because nothing did this.
#[gpui::test]
fn the_viewer_request_carries_the_overlays_scoped_targets(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, output, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the seeded layer network")
            .nodes()
            .next()
            .expect("a node to target")
            .id;
        let overlays = OverlayRegistry::new(vec![Box::new(TargetOverlay {
            target: target_in(&network, node),
        })]);

        let request = project
            .build_viewer_request(0, &overlays, cx)
            .unwrap()
            .unwrap();

        assert_eq!(request.nodes, vec![output], "target 0 is the comp output");
        assert_eq!(request.scoped.len(), 1, "the overlay target was dropped");
        assert_eq!(request.scoped[0].node, node);
        assert_eq!(request.scoped[0].path, network.segments());
        assert!(request.scoped[0].graph.node(node).is_some());
        // Layer-local time, which is the context `comp.network` enters the
        // network with — a request-frame pull would miss that cache entry.
        let layer = comp.layers.front().unwrap();
        assert_eq!(
            request.scoped[0].ctx.frame,
            ravel_ui::keyframes::layer_local_frame(layer, 0),
        );
    });
}

/// A layer that has not started yet composites as transparent, so an
/// overlay must not annotate it — and the evaluation it would need must
/// not be paid for either.
///
/// The trap this pins: `Layer::local_frame` clamps at zero, so a layer
/// starting at composition frame 5 reports its own `in_frame` at
/// composition frame 0 and passes an `>= in_frame` interval test while
/// showing nothing.
#[gpui::test]
fn a_layer_that_has_not_started_contributes_no_scoped_target(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let layer = Layer {
            ..content_layer().with_time(5, 0, 300)
        };
        let layer_id = layer.id;
        let document = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        let comp = project.active_composition(cx).unwrap().clone();

        let network = NetworkPath::layer(comp_id, layer_id);
        let node = ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the layer network")
            .nodes()
            .next()
            .expect("a node to target")
            .id;
        let overlays = OverlayRegistry::new(vec![Box::new(TargetOverlay {
            target: target_in(&network, node),
        })]);
        let document = project.document(cx).clone();
        let ctx = project.overlay_context_for_request(&document, &comp, 0, cx);

        let before_start = scoped_eval_targets(
            &document,
            &project.viewer_eval_context(&comp, 0, cx),
            overlays.eval_targets(&ctx),
        );
        assert!(
            before_start.is_empty(),
            "an overlay target rode along for a layer that is not on screen"
        );

        // The very first frame the layer *is* on screen still asks, at the
        // layer-local frame the compositing chain enters the network with.
        let at_start = scoped_eval_targets(
            &document,
            &project.viewer_eval_context(&comp, 5, cx),
            overlays.eval_targets(&ctx),
        );
        assert_eq!(at_start.len(), 1);
        assert_eq!(at_start[0].ctx.frame, 0);
    });
}

/// Completion criterion: two overlays wanting the same node cost one
/// scoped target, hence one evaluation. Folding is by `(scope, node)` —
/// evaluation is per node, so two targets differing only in output port
/// are the same pull.
#[gpui::test]
fn duplicate_overlay_targets_are_folded_in_the_eval_request(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, _, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the seeded layer network")
            .nodes()
            .next()
            .expect("a node to target")
            .id;
        let target = target_in(&network, node);
        let mut other_port = target.clone();
        other_port.output = OutputPortIndex(1);
        let overlays = OverlayRegistry::new(vec![
            Box::new(TargetOverlay {
                target: target.clone(),
            }),
            Box::new(TargetOverlay {
                target: target.clone(),
            }),
            Box::new(TargetOverlay { target: other_port }),
        ]);
        let document = project.document(cx).clone();
        let ctx = project.overlay_context_for_request(&document, &comp, 0, cx);
        let eval = project.viewer_eval_context(&comp, 0, cx);

        let scoped = scoped_eval_targets(&document, &eval, overlays.eval_targets(&ctx));

        assert_eq!(scoped.len(), 1, "the same node was pulled more than once");
        assert_eq!(scoped[0].node, node);
        assert_eq!(scoped[0].path, network.segments());
    });
}

/// A `NodeId` means nothing without the network it came from. Each target
/// is therefore evaluated **in its own network**, with that network's
/// graph and path — never against the request's graph, where an id can
/// only collide.
#[gpui::test]
fn overlay_targets_carry_the_network_they_name(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, _, synthetic) = project_with_a_shell_target(project, cx);
        let layer = comp.layers.front().unwrap().id;
        let network = NetworkPath::layer(comp.id, layer);
        let node = ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the seeded layer network")
            .nodes()
            .next()
            .expect("a node to target")
            .id;
        let overlays = OverlayRegistry::new(vec![
            Box::new(TargetOverlay {
                target: target_in(&network, node),
            }),
            // A network that does not exist has nothing to evaluate.
            Box::new(TargetOverlay {
                target: target_in(
                    &NetworkPath::layer(CompId::new(comp.id.raw() + 1), layer),
                    node,
                ),
            }),
        ]);
        let document = project.document(cx).clone();
        let ctx = project.overlay_context_for_request(&document, &comp, 0, cx);
        let eval = project.viewer_eval_context(&comp, 0, cx);

        let scoped = scoped_eval_targets(&document, &eval, overlays.eval_targets(&ctx));

        assert_eq!(scoped.len(), 1, "an unresolvable network was requested");
        assert_eq!(scoped[0].path, network.segments());
        assert!(
            scoped[0].graph.node(node).is_some(),
            "the target was not paired with its own network's graph",
        );
        assert!(
            scoped[0].graph.node(synthetic).is_none(),
            "the shell graph was handed to a layer-network target",
        );
    });
}

// -----------------------------------------------------------------
// Targets declared by the selection rather than by an overlay
// -----------------------------------------------------------------

/// The selection as the node editor publishes it.
fn select_nodes(network: &NetworkPath, ids: Vec<NodeId>, cx: &mut App) {
    crate::panels::set_properties_target(
        crate::panels::PropertiesTarget::Nodes {
            network: network.clone(),
            ids,
        },
        cx,
    );
}

/// The node of a seeded layer network that declares a geometry output.
fn geometry_node_of(project: &ProjectState, network: &NetworkPath, cx: &App) -> NodeId {
    ravel_ui::document::resolve_network(project.document(cx), network)
        .expect("the seeded layer network")
        .nodes()
        .find(|node| {
            node.outputs
                .iter()
                .any(|port| port.data_type == DataTypeId::GEOMETRY)
        })
        .expect("the content layer's In node declares a geometry output")
        .id
}

/// A layer network holding `shared` — an id another layer's network holds
/// too — plus a node only this network has, so the graph a target was
/// paired with can be told from its twin's.
fn layer_holding(shared: NodeId, marker: NodeId) -> Layer {
    let mut layer = content_layer();
    layer.network = layer
        .network
        .clone()
        .add_node(Node::new(shared, "shape.rect").with_output("geometry", DataTypeId::GEOMETRY))
        .unwrap()
        .add_node(Node::new(marker, "shape.ellipse").with_output("geometry", DataTypeId::GEOMETRY))
        .unwrap();
    layer
}

/// A geometry with one point at `x`, as a node result.
fn geometry_value(x: f32) -> Arc<dyn ravel_core::types::NodeData> {
    Arc::new(ravel_core::geometry::Geometry::from_points(vec![
        ravel_core::types::Vec2(x, 0.0),
    ]))
}

/// The published result of the target `network`/`node` names.
fn published_result(
    network: &NetworkPath,
    node: NodeId,
    cx: &App,
) -> Option<Arc<dyn ravel_core::types::NodeData>> {
    cx.try_global::<EvalResults>()?
        .values
        .get(&(network.segments(), node))
        .cloned()
}

/// The unit's point: a consumer that is **not** an overlay declares an
/// evaluation target, through the selection, and reads the value back from
/// the same global the overlays read.
///
/// The registry is deliberately empty. The geometry overlay would ask for
/// the same node in production — which is why this costs nothing — but a
/// panel outside the Viewer cannot depend on an overlay being active, and
/// with the overlays taken away the target has to still be there.
///
/// The frame is asserted alongside it: the selected node rides in `scoped`
/// precisely so that `results[0]` stays the composition output, and a
/// regression that displaced it would be invisible in the results map.
#[gpui::test]
fn the_selected_nodes_result_is_published_beside_the_viewer_frame(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, output, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = geometry_node_of(project, &network, cx);
        select_nodes(&network, vec![node], cx);

        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();

        assert_eq!(request.nodes, vec![output], "target 0 is the comp output");
        assert_eq!(
            request.scoped.len(),
            1,
            "the selection declared no evaluation target",
        );
        assert_eq!(request.scoped[0].node, node);
        assert_eq!(request.scoped[0].path, network.segments());
        assert!(request.scoped[0].graph.node(node).is_some());

        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(output, Ok(blank_display_frame(4, 4)))],
                timings: Vec::new(),
                scoped: vec![ravel_core::runtime::ScopedResult {
                    path: network.segments(),
                    node,
                    output: Ok(geometry_value(7.0)),
                }],
                provisional: false,
            }),
            cx,
        );

        let value = published_result(&network, node, cx)
            .expect("the selected node's result was not published");
        let geometry = value
            .downcast_ref::<ravel_core::geometry::Geometry>()
            .expect("the value published is the one the target evaluated to");
        assert_eq!(geometry.point_count(), 1);
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Frame { .. })
            ),
            "the composition output stopped reaching the viewer",
        );
    });
}

/// The two declarers overlap by design — the geometry overlay asks for
/// every geometry node of the selected network, which includes the
/// selected one — and the overlap costs one evaluation, not two. This is
/// what makes the selection's declaration nearly free in the case that
/// actually happens.
#[gpui::test]
fn the_selection_and_an_overlay_wanting_the_same_node_cost_one_target(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, _, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = geometry_node_of(project, &network, cx);
        select_nodes(&network, vec![node], cx);
        let overlays = OverlayRegistry::new(vec![Box::new(TargetOverlay {
            target: target_in(&network, node),
        })]);

        let request = project
            .build_viewer_request(0, &overlays, cx)
            .unwrap()
            .unwrap();

        assert_eq!(
            request.scoped.len(),
            1,
            "the same node was pulled once per declarer",
        );
        assert_eq!(request.scoped[0].node, node);
    });
}

/// Deselecting withdraws the target, and the next evaluation — which no
/// longer carries it — replaces the map that held its value.
#[gpui::test]
fn deselecting_withdraws_the_target_and_its_result(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, output, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = geometry_node_of(project, &network, cx);
        select_nodes(&network, vec![node], cx);
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(output, Ok(blank_display_frame(4, 4)))],
                timings: Vec::new(),
                scoped: vec![ravel_core::runtime::ScopedResult {
                    path: network.segments(),
                    node,
                    output: Ok(geometry_value(7.0)),
                }],
                provisional: false,
            }),
            cx,
        );
        assert!(published_result(&network, node, cx).is_some());

        crate::panels::set_properties_target(crate::panels::PropertiesTarget::Empty, cx);
        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();
        assert!(
            request.scoped.is_empty(),
            "a withdrawn selection kept asking for its node",
        );

        // The evaluation that request stands for lands with no scoped
        // results at all, which is what has to clear the value.
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 2,
                frame: 0,
                results: vec![(output, Ok(blank_display_frame(4, 4)))],
                timings: Vec::new(),
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        );
        assert!(
            published_result(&network, node, cx).is_none(),
            "the deselected node's result outlived the selection",
        );
    });
}

/// A `NodeId` is not an identity: the selection names a network, and the
/// target has to be evaluated in **that** network's graph. Two layers here
/// hold the very same id, so a declarer that dropped the network would
/// have a 50 % chance of publishing the other layer's geometry under this
/// layer's key.
#[gpui::test]
fn the_selected_node_target_carries_the_network_the_selection_names(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let shared = NodeId::next();
        let (marker_a, marker_b) = (NodeId::next(), NodeId::next());
        let layer_a = layer_holding(shared, marker_a);
        let layer_b = layer_holding(shared, marker_b);
        let (id_a, id_b) = (layer_a.id, layer_b.id);
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, layer_a).unwrap();
        let document = ravel_ui::document::add_layer(&document, comp_id, layer_b).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        let network_a = NetworkPath::layer(comp_id, id_a);
        let network_b = NetworkPath::layer(comp_id, id_b);
        select_nodes(&network_a, vec![shared], cx);

        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();

        assert_eq!(request.scoped.len(), 1);
        assert_eq!(request.scoped[0].node, shared);
        assert_eq!(request.scoped[0].path, network_a.segments());
        assert_ne!(network_a.segments(), network_b.segments());
        assert!(
            request.scoped[0].graph.node(marker_a).is_some(),
            "the target was paired with a graph that is not the selected network's",
        );
        assert!(
            request.scoped[0].graph.node(marker_b).is_none(),
            "the other layer's network was handed to this target",
        );
    });
}

/// A selection made in another composition is not evaluated for the one on
/// screen.
///
/// `PropertiesTarget::Nodes` deliberately survives a composition switch —
/// `drop_stale_layer_properties_target` only withdraws the layer-selection
/// writers' targets — and the node editor republishes later, through a
/// global observer. In between, `set_active_composition` re-requests the
/// evaluation, so without a gate the request built for composition B
/// carries a scoped target from A: an evaluation nothing on screen can
/// consume, published under A's key while B is shown.
#[gpui::test]
fn a_selection_from_another_composition_is_not_evaluated(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp_a, _, _) = project_with_a_shell_target(project, cx);
        let network_a = NetworkPath::layer(comp_a.id, comp_a.layers.front().unwrap().id);
        let node = geometry_node_of(project, &network_a, cx);
        select_nodes(&network_a, vec![node], cx);

        // A second composition, made active and given something to render.
        let other = project
            .create_composition(
                ravel_ui::document::CompositionSettings::fallback("Other"),
                cx,
            )
            .expect("composition is created");
        let document =
            ravel_ui::document::add_layer(project.document(cx), other, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        // The precondition this test exists for: the node target is still
        // the one made in composition A.
        assert!(
            matches!(
                &crate::panels::properties_target(cx),
                crate::panels::PropertiesTarget::Nodes { network, .. } if network == &network_a
            ),
            "the switch withdrew the node target, so this test proves nothing",
        );

        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();

        assert!(
            request.scoped.is_empty(),
            "a node of the composition that is no longer shown was evaluated",
        );
    });
}

/// The same id in two **compositions**, which is where the collision risk
/// is highest: `deterministic_node_id` packs `comp << 32 | layer << 8 |
/// role`, so with composition id 0 a synthetic node lands in the ordinary
/// node-id range. A target that travelled without its composition would
/// publish under a key another composition's node also owns.
#[gpui::test]
fn the_selected_node_target_carries_the_composition_the_selection_names(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let shared = NodeId::next();
        let (marker_root, marker_other) = (NodeId::next(), NodeId::next());
        let root = project.document(cx).root_comp.unwrap();
        let layer_root = layer_holding(shared, marker_root);
        let id_root = layer_root.id;
        let document =
            ravel_ui::document::add_layer(project.document(cx), root, layer_root).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        // A second composition holding the *same* node id.
        let other = project
            .create_composition(
                ravel_ui::document::CompositionSettings::fallback("Other"),
                cx,
            )
            .expect("composition is created");
        let layer_other = layer_holding(shared, marker_other);
        let id_other = layer_other.id;
        let document =
            ravel_ui::document::add_layer(project.document(cx), other, layer_other).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        // `create_composition` left `other` active, which is the one the
        // selection is made in.
        let network_other = NetworkPath::layer(other, id_other);
        let network_root = NetworkPath::layer(root, id_root);
        select_nodes(&network_other, vec![shared], cx);

        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();

        assert_eq!(request.scoped.len(), 1);
        assert_eq!(request.scoped[0].node, shared);
        assert_eq!(request.scoped[0].path, network_other.segments());
        assert_ne!(
            network_other.segments(),
            network_root.segments(),
            "the two compositions' scopes must differ for this to prove anything",
        );
        assert!(
            request.scoped[0].graph.node(marker_other).is_some(),
            "the target was paired with a graph that is not the selected composition's",
        );
        assert!(
            request.scoped[0].graph.node(marker_root).is_none(),
            "the other composition's network was handed to this target",
        );
    });
}

/// A node that declares no geometry output — `rasterize`, the network's
/// Out node — is not requested at all. There is nothing an attribute
/// inspector could show, and the pull would be paid for every frame.
#[gpui::test]
fn a_selected_node_without_a_geometry_output_is_not_requested(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, _, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = ravel_ui::document::resolve_network(project.document(cx), &network)
            .expect("the seeded layer network")
            .nodes()
            .find(|node| node.outputs.is_empty())
            .expect("the content layer's Out node declares no output")
            .id;
        select_nodes(&network, vec![node], cx);

        let request = project
            .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
            .unwrap()
            .unwrap();

        assert!(
            request.scoped.is_empty(),
            "a node with no geometry output was evaluated anyway",
        );
    });
}

/// The other Properties targets name no node, so there is no node output
/// to ask for. Each one leaves the request exactly as an empty selection
/// does.
#[gpui::test]
fn properties_targets_other_than_nodes_declare_no_target(cx: &mut TestAppContext) {
    use crate::panels::PropertiesTarget;
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, _, _) = project_with_a_shell_target(project, cx);
        let layer = comp.layers.front().unwrap().id;
        for target in [
            PropertiesTarget::Empty,
            PropertiesTarget::Layer {
                comp_id: comp.id,
                layer_id: layer,
            },
            PropertiesTarget::Layers {
                comp_id: comp.id,
                layer_ids: vec![layer],
            },
            PropertiesTarget::Composition { comp_id: comp.id },
            PropertiesTarget::MediaAsset {
                id: ravel_core::id::AssetId::next(),
            },
            PropertiesTarget::Project,
        ] {
            crate::panels::set_properties_target(target.clone(), cx);
            let request = project
                .build_viewer_request(0, &OverlayRegistry::new(Vec::new()), cx)
                .unwrap()
                .unwrap();
            assert!(
                request.scoped.is_empty(),
                "{target:?} asked for a node evaluation",
            );
        }
    });
}

/// The selected node's evaluation is allowed to fail — an inspector shows
/// nothing then — but the frame it rides along with is a separate target
/// and still reaches the viewer.
#[gpui::test]
fn a_failed_selected_node_target_keeps_the_viewer_frame(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let (comp, output, _) = project_with_a_shell_target(project, cx);
        let network = NetworkPath::layer(comp.id, comp.layers.front().unwrap().id);
        let node = geometry_node_of(project, &network, cx);
        select_nodes(&network, vec![node], cx);

        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(output, Ok(blank_display_frame(4, 4)))],
                timings: Vec::new(),
                scoped: vec![ravel_core::runtime::ScopedResult {
                    path: network.segments(),
                    node,
                    output: Err(ravel_core::eval::EvalError::MissingProcessor(node)),
                }],
                provisional: false,
            }),
            cx,
        );

        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Frame { .. })
            ),
            "a failed inspection target took the viewer frame down with it",
        );
        assert!(
            published_result(&network, node, cx).is_none(),
            "a failed target published a value",
        );
    });
}

/// The viewer is the interactive path, so it asks for `Preview` — and it
/// asks at every preview factor, because the two are independent axes.
/// `EvalContext` defaults to `Final`, so a viewer request that lost this
/// call would keep working and just quietly pay export-grade cost, which
/// is exactly the kind of regression only an assertion catches.
#[gpui::test]
fn viewer_request_asks_for_preview_quality(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        for factor in ViewerResolution::ALL {
            project.set_viewer_resolution(factor, cx);
            let ctx = project
                .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
                .unwrap()
                .unwrap()
                .ctx;
            assert_eq!(ctx.quality, Quality::Preview, "{factor:?}");
        }
    });
}

/// The preview factor is what decides the evaluation resolution, and the
/// composition resolution stays the coordinate basis at every factor —
/// that pair is what keeps the viewer's on-screen scale correct when the
/// evaluation buffer is smaller than (or equal to) the composition.
#[gpui::test]
fn viewer_request_resolution_follows_the_preview_factor(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        // The session starts on the factor that preserves the previous
        // interactive cost.
        assert_eq!(project.viewer_resolution(cx), ViewerResolution::Half);
        let comp_resolution = project.active_composition(cx).unwrap().resolution;

        for factor in ViewerResolution::ALL {
            project.set_viewer_resolution(factor, cx);
            assert_eq!(project.viewer_resolution(cx), factor);
            // Nothing is adapting the factor down yet, so the effective
            // one is the selection. A hardcoded or stale effective factor
            // would evaluate at something the picker never asked for.
            assert_eq!(
                project.effective_viewer_resolution(cx),
                factor,
                "{factor:?}"
            );

            let ctx = project
                .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
                .unwrap()
                .unwrap()
                .ctx;
            assert_eq!(ctx.resolution, factor.apply(comp_resolution), "{factor:?}");
            assert_eq!(ctx.comp_resolution, comp_resolution, "{factor:?}");
        }

        // `Full` evaluates the composition itself: the hidden 1024 px
        // long-edge cap this replaced made that unreachable for any
        // composition larger than the cap.
        project.set_viewer_resolution(ViewerResolution::Full, cx);
        let ctx = project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap()
            .ctx;
        assert_eq!(ctx.resolution, comp_resolution);
    });
}

/// `INSP-2`: the display channel is a *display* option, and two things
/// follow that this asserts.
///
/// The evaluation request must be byte-identical in every mode — a mode
/// that reached [`EvalContext`] would turn each switch into a full
/// recompute of every node, which is exactly what the unit must not do.
/// And a switch must cost **one** evaluation: one to redo the transform,
/// and none at all when the mode asked for is already the one in effect.
///
/// What the frame-cache invalidation itself buys is measured where it can
/// be observed —
/// `ravel_core`'s `invalidating_the_finished_frames_refinalizes_without_reprocessing`.
/// There is no evaluation worker in a headless test, so there is no cache
/// here to invalidate.
#[gpui::test]
fn the_display_channel_never_changes_the_evaluation_request(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        let request = |project: &mut ProjectState, cx: &mut Context<ProjectState>| {
            project
                .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
                .unwrap()
                .unwrap()
                .ctx
        };

        // The session opens on the composite: an inspection mode is never
        // restored, so it can never be inherited either.
        assert_eq!(project.display_channel(cx), DisplayChannel::Rgb);
        let baseline = request(project, cx);
        // The setup's own `Structural` is still pending — there is no
        // worker to hand it to — and the assertion below is about what
        // the *switch* asks for.
        project
            .eval_session
            .update(cx, |eval, _| eval.pending_hint = InvalidationHint::None);

        for channel in DisplayChannel::ALL {
            let before = project.viewer_eval_requests(cx);
            let already_active = project.display_channel(cx) == channel;
            project.set_display_channel(channel, cx);
            assert_eq!(project.display_channel(cx), channel);

            let expected = if already_active { before } else { before + 1 };
            assert_eq!(
                project.viewer_eval_requests(cx),
                expected,
                "{channel:?} did not cost exactly one evaluation"
            );
            // With no worker the posted hint stays here, which is the only
            // place it can be read. `Structural` would mark every node
            // dirty to redo a byte conversion.
            assert!(
                matches!(
                    project.eval_session.read(cx).pending_hint,
                    InvalidationHint::None
                ),
                "{channel:?} asked for {:?} instead of no invalidation",
                project.eval_session.read(cx).pending_hint
            );
            // The same mode again is not a change, so it must not pay for
            // a transform that would produce the picture already on
            // screen.
            project.set_display_channel(channel, cx);
            assert_eq!(
                project.viewer_eval_requests(cx),
                expected,
                "{channel:?} re-evaluated for a mode already in effect"
            );

            assert_eq!(
                request(project, cx),
                baseline,
                "{channel:?} changed the evaluation request"
            );
        }
    });
}

/// The finished frames of **every** composition go, not just the active
/// one's: the channel is viewer-wide, so a frame another composition
/// finished under the previous mode is just as stale, and switching to it
/// would hand those bytes straight back.
///
/// Two compositions is the smallest fixture that can tell the two
/// invalidations apart — with one, dropping "the active composition" and
/// dropping everything look identical. The assertion reads the cache
/// directly rather than counting hits on a later evaluation: what the
/// call does to the cache is synchronous, while what a later evaluation
/// costs depends on read-ahead and on which frame the worker finishes
/// first (counting hits made this test flaky, 2 runs in 3).
#[gpui::test]
fn switching_the_display_channel_drops_every_compositions_frames(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());

    let second = project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(spawn_viewer_eval_service(FrameHooks, budget, 0, tx))
        });
        let first = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), first, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        let second = ravel_core::id::CompId::next();
        let composition = ravel_core::composition::Composition::new(
            second,
            "Second",
            (64, 64),
            FrameRate::new(30, 1),
            30,
        );
        let document = project.document(cx).clone().with_composition(composition);
        let document = ravel_ui::document::add_layer(&document, second, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        // Cache the second composition while it is the one being viewed,
        // then leave it behind.
        project.set_active_composition(Some(second), cx);
        project.request_viewer_eval(InvalidationHint::None, cx);
        second
    });

    // The entry it has to keep until the channel changes.
    let ctx = project.read_with(cx, |project, cx| {
        let comp = project.document(cx).get_composition(second).unwrap();
        project.viewer_eval_context(comp, 0, cx)
    });
    let cached = |cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            !project
                .eval_session
                .read(cx)
                .eval
                .as_ref()
                .unwrap()
                .frame_cache()
                .cached_ranges(second, &ctx)
                .is_empty()
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !cached(cx) {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never cached the second composition"
        );
        let _ = rx.try_recv();
        std::thread::yield_now();
    }

    project.update(cx, |project, cx| {
        let first = project.document(cx).root_comp.unwrap();
        project.set_active_composition(Some(first), cx);
        project.set_display_channel(DisplayChannel::Alpha, cx);
    });

    assert!(
        !cached(cx),
        "a composition kept the frames it finished in the previous channel"
    );
}

/// The other half of `INSP-2`'s switch, and the half a headless
/// `ProjectState` normally cannot see: the finished frames have to be
/// dropped, or the re-evaluation is a **cache hit** that hands back the
/// bytes of the previous mode. The evaluation request is identical in
/// every mode by design (the test above), which is exactly what makes
/// that hit certain.
///
/// A real worker is installed here rather than waited for: with no
/// service there is no cache, and the property is about the cache. The
/// second evaluation must be a miss.
#[gpui::test]
fn switching_the_display_channel_drops_the_finished_frames(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());

    project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(spawn_viewer_eval_service(FrameHooks, budget, 0, tx))
        });
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });

    let mut await_frame = || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if rx.try_recv().is_ok() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the evaluation worker sent no result"
            );
            std::thread::yield_now();
        }
    };
    await_frame();

    let stats = |project: &ProjectState, cx: &App| {
        project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .frame_cache()
            .stats()
    };
    project.read_with(cx, |project, cx| {
        assert_eq!(stats(project, cx).hits, 0, "the first evaluation was a hit");
    });

    project.update(cx, |project, cx| {
        project.set_display_channel(DisplayChannel::Alpha, cx);
    });
    await_frame();

    project.read_with(cx, |project, cx| {
        assert_eq!(
            stats(project, cx).hits,
            0,
            "the mode switch was served from the frame cache, so the \
             viewer kept the previous mode's picture"
        );
    });
}

/// Switching the pixel readout on has to drop the finished frames too
/// (`INSP-3`), and for a sharper reason than the channel switch: a frame
/// finished with the readout off carries **no float source at all**, so a
/// cache hit would leave the readout permanently blank on that frame
/// rather than merely showing the previous mode. Switching it off has the
/// mirror problem — the cached frames would keep the 16-bytes-a-pixel
/// copies the user just stopped paying for.
///
/// A real worker is installed for the reason
/// `switching_the_display_channel_drops_the_finished_frames` installs one:
/// with no service there is no cache, and the property is about the cache.
#[gpui::test]
fn switching_the_pixel_readout_drops_the_finished_frames(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());

    project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(spawn_viewer_eval_service(FrameHooks, budget, 0, tx))
        });
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });

    let mut await_frame = || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if rx.try_recv().is_ok() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the evaluation worker sent no result"
            );
            std::thread::yield_now();
        }
    };
    await_frame();

    let stats = |project: &ProjectState, cx: &App| {
        project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .frame_cache()
            .stats()
    };
    project.read_with(cx, |project, cx| {
        assert_eq!(stats(project, cx).hits, 0, "the first evaluation was a hit");
    });

    // On, then off: both directions leave the cached frames wrong.
    for on in [true, false] {
        project.update(cx, |project, cx| project.set_pixel_readout(on, cx));
        await_frame();
        project.read_with(cx, |project, cx| {
            assert_eq!(
                stats(project, cx).hits,
                0,
                "switching the readout {on} was served from the frame cache,                      so the viewer kept a frame finished under the other setting"
            );
        });
    }
}

/// A document with one evaluable layer and `selected` as the preview
/// factor: the starting point of every adaptive-resolution test. Returns
/// the composition resolution, which is the basis the factor scales.
fn project_at_factor(
    project: &Entity<ProjectState>,
    selected: ViewerResolution,
    cx: &mut TestAppContext,
) -> (u32, u32) {
    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp_id, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        project.set_viewer_resolution(selected, cx);
        project.active_composition(cx).unwrap().resolution
    })
}

fn eval_resolution(project: &Entity<ProjectState>, cx: &mut TestAppContext) -> (u32, u32) {
    project.update(cx, |project, cx| {
        project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap()
            .ctx
            .resolution
    })
}

fn eval_requests(project: &Entity<ProjectState>, cx: &mut TestAppContext) -> u64 {
    project.update(cx, |project, cx| project.viewer_eval_requests(cx))
}

/// A live, uncommitted edit is a gesture in progress, so the viewer
/// evaluates one factor below the selection until the input settles
/// (REQ-UI-004, `VRES-4`).
///
/// Two ways this breaks silently: the drop never happens (a scrub at
/// `Full` keeps paying full-resolution evaluation per mouse move, which is
/// what the unit exists to fix), or the drop is written into the
/// *selection* instead of the effective factor — the picker would then
/// walk down one step per gesture and `ui_state.json` would persist a
/// factor the user never chose.
#[gpui::test]
fn a_live_edit_lowers_the_preview_factor_and_it_returns_when_input_settles(
    cx: &mut TestAppContext,
) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let comp_resolution = project_at_factor(&project, ViewerResolution::Full, cx);
    let before = eval_requests(&project, cx);

    project.update(cx, |project, cx| {
        let document = project.document(cx).clone();
        project.apply_document(document, InvalidationHint::None, cx);
        assert_eq!(project.viewer_resolution(cx), ViewerResolution::Full);
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Half
        );
    });
    assert_eq!(
        eval_resolution(&project, cx),
        ViewerResolution::Half.apply(comp_resolution),
        "the mid-gesture evaluation must be built from the lowered factor"
    );

    cx.executor().advance_clock(VIEWER_INPUT_SETTLE * 2);

    project.update(cx, |project, cx| {
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Full,
            "the factor never came back, so the preview stays coarse forever"
        );
        // The edit's own request plus exactly one from the settle timer.
        assert_eq!(project.viewer_eval_requests(cx), before + 2);
    });
    assert_eq!(eval_resolution(&project, cx), comp_resolution);
}

/// While the input continues, the lowered factor holds and no extra
/// evaluation is posted: every signal re-arms the timer, and only the last
/// one owns the generation.
///
/// Drop the epoch check in the settle timer and this fails twice over —
/// the first move's timer restores the factor in the middle of the drag
/// (evaluating an intermediate frame at full resolution, the one thing the
/// plan says must not happen) and every move ends up paying for a second
/// evaluation.
#[gpui::test]
fn continuing_input_holds_the_lowered_factor_and_re_evaluates_once(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    project_at_factor(&project, ViewerResolution::Full, cx);
    let before = eval_requests(&project, cx);

    // Three moves of one drag, each closer together than the settle
    // window, so no timer can expire between them.
    for move_index in 0..3 {
        if move_index > 0 {
            cx.executor().advance_clock(VIEWER_INPUT_SETTLE / 3);
        }
        project.update(cx, |project, cx| {
            let document = project.document(cx).clone();
            project.apply_document(document, InvalidationHint::None, cx);
            assert_eq!(
                project.effective_viewer_resolution(cx),
                ViewerResolution::Half,
                "move {move_index}"
            );
        });
    }
    project.update(cx, |project, cx| {
        assert_eq!(
            project.viewer_eval_requests(cx),
            before + 3,
            "an extra evaluation ran mid-drag"
        );
    });

    cx.executor().advance_clock(VIEWER_INPUT_SETTLE * 2);

    project.update(cx, |project, cx| {
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Full
        );
        // All three armed timers have expired by now; exactly one of them
        // still owns the generation, so the drag is followed by one
        // re-evaluation, not three.
        assert_eq!(project.viewer_eval_requests(cx), before + 4);
    });
}

/// `Quarter` is already the coarsest factor, so the adaptive step is a
/// no-op there: nothing is lowered, and no settle re-evaluation is posted
/// either — that one would be a second evaluation at the *same*
/// resolution at the end of every gesture.
///
/// Reuse `cycled()` for the adaptive step instead of `lowered()` and this
/// fails loudly: `Quarter` would wrap to `Full` and a drag would get four
/// times more expensive rather than cheaper.
#[gpui::test]
fn quarter_never_adapts_lower(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let comp_resolution = project_at_factor(&project, ViewerResolution::Quarter, cx);
    let before = eval_requests(&project, cx);

    project.update(cx, |project, cx| {
        let document = project.document(cx).clone();
        project.apply_document(document, InvalidationHint::None, cx);
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Quarter
        );
    });
    assert_eq!(
        eval_resolution(&project, cx),
        ViewerResolution::Quarter.apply(comp_resolution)
    );

    cx.executor().advance_clock(VIEWER_INPUT_SETTLE * 2);

    project.update(cx, |project, cx| {
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Quarter
        );
        assert_eq!(
            project.viewer_eval_requests(cx),
            before + 1,
            "the gesture's own evaluation only: nothing was lowered, so \
             nothing has to be restored"
        );
    });
}

/// A committed edit is not an input signal. A single-click edit is one
/// evaluation; lowering the factor for it would throw that evaluation away
/// and pay for a second one a settle window later — twice the cost for a
/// coarser first frame.
#[gpui::test]
fn a_committed_edit_does_not_lower_the_preview_factor(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let comp_resolution = project_at_factor(&project, ViewerResolution::Full, cx);
    let before = eval_requests(&project, cx);

    project.update(cx, |project, cx| {
        let document = project.document(cx).clone();
        project.commit_document(document, InvalidationHint::None, cx);
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Full
        );
    });
    assert_eq!(eval_resolution(&project, cx), comp_resolution);

    cx.executor().advance_clock(VIEWER_INPUT_SETTLE * 2);

    project.update(cx, |project, cx| {
        assert_eq!(
            project.effective_viewer_resolution(cx),
            ViewerResolution::Full
        );
        assert_eq!(
            project.viewer_eval_requests(cx),
            before + 1,
            "a commit armed a settle timer, so every click pays twice"
        );
    });
}

/// A layer whose network carries a keyframed custom parameter on the In
/// node, plus keyframed opacity on the shell.
fn content_layer() -> Layer {
    let mut curve = KeyframeCurve::new();
    curve.insert(0, 0.0, Interpolation::Linear);
    curve.insert(24, 1.0, Interpolation::Linear);
    let intensity = AnimationChannel::keyframes(curve);

    let mut opacity_curve = KeyframeCurve::new();
    opacity_curve.insert(0, 0.0, Interpolation::Linear);
    opacity_curve.insert(15, 1.0, Interpolation::Linear);

    let network = Graph::new()
        .add_node(
            Node::new(NodeId::next(), net::NET_IN_TYPE_KEY)
                .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
                .with_output(net::PORT_TIME, DataTypeId::SCALAR)
                .with_output("intensity", DataTypeId::SCALAR)
                // Current-format In nodes carry `f` (see the load-time
                // port normalization) so the roundtrip stays exact.
                .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR)
                .with_param("intensity", ParameterValue::Channel(intensity)),
        )
        .unwrap()
        .add_node(
            Node::new(NodeId::next(), net::NET_OUT_TYPE_KEY)
                .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
        )
        .unwrap();

    Layer {
        opacity: AnimationChannel::keyframes(opacity_curve),
        ..Layer::new(LayerId::next(), "Solid 1", network)
            .with_time(0, 0, 300)
            .with_blend_mode(BlendMode::Screen)
    }
}

/// `MED-UI-01`: dropping the compiled shell chain on every document change
/// made a scrub recompile the active composition on the UI thread once per
/// mouse move, at a cost linear in the layer count. The chain is topology;
/// values live in the `Document` the request carries, and every shell
/// processor reads them from there at process time.
///
/// Both halves matter, so both are asserted: the chain survives a value
/// edit (`Shell` for a layer shell field, `Params` for a node parameter —
/// the two hints the scrub paths actually send), *and* the edited value is
/// in the document the next request carries. A test that only checked
/// retention would pass just as well if the edit stopped reaching the
/// viewer entirely.
///
/// The `Shell` half is also `RESP-3`'s guard (#193): a shell edit carries
/// a hint of its own so that information nodes reading the shell are
/// invalidated, and that hint must stay below `Structural` — the gate
/// above drops the chain on `Structural` alone, and a scrub posts one
/// hint per mouse move.
#[gpui::test]
fn a_value_edit_keeps_the_compiled_chain_and_still_reaches_the_viewer(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        let comp_id = project.document(cx).root_comp.unwrap();
        let layer = content_layer();
        let layer_id = layer.id;
        let node = layer
            .network
            .nodes()
            .find(|node| node.type_key == net::NET_IN_TYPE_KEY)
            .expect("the content layer has an In node")
            .id;
        let document = ravel_ui::document::add_layer(project.document(cx), comp_id, layer).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);

        project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap();
        // The synthetic nodes are `Arc`ed, and a recompile allocates new
        // ones. Pointer identity is therefore the one thing that tells
        // "kept" from "rebuilt to something equal" — the ids are
        // deterministic, so structural equality cannot.
        let merge_id = project
            .eval_session
            .read(cx)
            .compiled
            .as_ref()
            .expect("building a request should have compiled the chain")
            .graph
            .nodes()
            .find(|node| node.type_key.starts_with("comp.merge."))
            .expect("the compiled chain merges the layer over the background")
            .id;
        let compiled_merge = |project: &ProjectState, cx: &App| {
            project
                .eval_session
                .read(cx)
                .compiled
                .as_ref()
                .expect("the chain is compiled")
                .graph
                .node(merge_id)
                .expect("the layer's merge node")
                .clone()
        };
        let before = compiled_merge(project, cx);

        // A layer shell scrub: the `opacity` field, edited and
        // classified under the **same** key, so the hint is the one the
        // Properties panel would send for this very edit.
        let document =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layer_id, |layer| {
                layer.opacity = AnimationChannel::constant(0.25);
            })
            .unwrap();
        let hint = ravel_ui::invalidation::layer_field_hint(
            "opacity",
            comp_id,
            document
                .get_composition(comp_id)
                .unwrap()
                .get_layer(layer_id)
                .unwrap(),
        );
        // Spelt out rather than `!= Structural`: a decision that posted
        // `None` would satisfy the weaker form and leave every shell
        // reader stale, so the assertion has to name what it wants.
        assert_eq!(
            hint,
            InvalidationHint::shell(comp_id, Some(layer_id)),
            "a shell edit no longer posts Shell naming its own shell: \
             RESP-3 (#193) is guarded by what this hint is, not only by \
             what it is not"
        );
        project.apply_document(document, hint, cx);
        assert!(
            Arc::ptr_eq(&before, &compiled_merge(project, cx)),
            "a layer value edit must not discard the compiled chain"
        );

        // A node parameter scrub inside the layer network.
        let path = ravel_ui::document::NetworkPath::layer(comp_id, layer_id);
        let network = ravel_ui::document::resolve_network(project.document(cx), &path)
            .unwrap()
            .clone()
            .set_params(
                node,
                &[ravel_core::graph::Parameter {
                    key: "intensity".into(),
                    value: ParameterValue::Channel(AnimationChannel::constant(0.5)),
                }],
            )
            .unwrap();
        let document =
            ravel_ui::document::replace_network(project.document(cx), &path, network).unwrap();
        project.apply_document(document, InvalidationHint::Params(vec![node]), cx);
        assert!(
            Arc::ptr_eq(&before, &compiled_merge(project, cx)),
            "a node parameter edit must not discard the compiled chain"
        );

        // The retained chain does not strand the edits: the request carries
        // the live document, which is where the shell processors read.
        let request = project
            .build_viewer_request(0, &OverlayRegistry::builtin(), cx)
            .unwrap()
            .unwrap();
        let document = request.document.as_ref().expect("the request carries one");
        let ctx = EvalContext::new(0, FrameRate::new(30, 1), (16, 16));
        let layer = document
            .get_composition(comp_id)
            .unwrap()
            .get_layer(layer_id)
            .unwrap();
        assert_eq!(
            layer.opacity.evaluate(0.0, &ctx),
            0.25,
            "the layer edit must be in the document the request carries"
        );
        let intensity = layer
            .network
            .node(node)
            .unwrap()
            .parameters
            .iter()
            .find(|param| param.key == "intensity")
            .expect("the In node keeps its intensity parameter");
        assert!(
            matches!(
                &intensity.value,
                ParameterValue::Channel(channel) if channel.evaluate(0.0, &ctx) == 0.5
            ),
            "the node edit must be in the document the request carries"
        );

        // A structural edit still rebuilds, and it has to: the blend mode
        // picks the merge node's type key, so it is one of the few values
        // the chain bakes in rather than reads back from the document.
        assert_eq!(before.type_key, "comp.merge.screen");
        let document =
            ravel_ui::document::update_layer(project.document(cx), comp_id, layer_id, |layer| {
                layer.blend_mode = BlendMode::Multiply;
            })
            .unwrap();
        project.apply_document(document, InvalidationHint::Structural, cx);
        let after = compiled_merge(project, cx);
        assert!(
            !Arc::ptr_eq(&before, &after),
            "a structural edit must rebuild the compiled chain"
        );
        assert_eq!(
            after.type_key, "comp.merge.multiply",
            "the rebuilt chain must carry the new blend mode"
        );
    });
}

/// Stand-in for one of the five panels that observe `ProjectState` to
/// mirror the document, counting how often it would rebuild its model.
struct ObserverProbe {
    rebuilds: usize,
    _sub: gpui::Subscription,
}

fn observer_probe(
    project: &gpui::Entity<ProjectState>,
    cx: &mut TestAppContext,
) -> gpui::Entity<ObserverProbe> {
    let doc_entity = project.read_with(cx, |project, _cx| project.document_entity().clone());
    cx.new(|cx| ObserverProbe {
        rebuilds: 0,
        _sub: cx.observe(&doc_entity, |this: &mut ObserverProbe, _doc, _cx| {
            this.rebuilds += 1;
        }),
    })
}

/// RESP-1 regression (CRIT-01): an evaluation result reaches the UI through
/// globals only. Notifying `ProjectState` observers here made all five
/// document-mirroring panels rebuild their models on every playback frame,
/// which multiplied every other render cost by the frame rate.
#[gpui::test]
fn eval_results_do_not_rebuild_document_panels(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let probe = observer_probe(&project, cx);
    cx.run_until_parked();
    let baseline = probe.read_with(cx, |probe, _cx| probe.rebuilds);

    for generation in 1..=3 {
        project.update(cx, |project, cx| {
            project.on_eval_update(
                ViewerUpdate::from_eval(EvalUpdate {
                    generation,
                    frame: generation,
                    results: vec![(NodeId::new(1), Ok(blank_display_frame(4, 4)))],
                    timings: Vec::new(),
                    scoped: Vec::new(),
                    provisional: false,
                }),
                cx,
            );
        });
    }
    cx.run_until_parked();

    // The frames did arrive — this is not a test that nothing happened.
    assert!(matches!(
        cx.update(|cx| cx.try_global::<ViewerFrame>().cloned()),
        Some(ViewerFrame::Frame { .. })
    ));
    assert_eq!(
        probe.read_with(cx, |probe, _cx| probe.rebuilds),
        baseline,
        "evaluation results must not notify document-mirroring observers"
    );

    // The probe is wired: a real document change still reaches it.
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();
    assert!(
        probe.read_with(cx, |probe, _cx| probe.rebuilds) > baseline,
        "a document edit must still notify observers"
    );
}

/// PGRP-5: the node bodies' parameter rows are UI state, so hiding them
/// has to survive save → File ▸ New → load. The default direction is what
/// the write filter can get backwards, so both are asserted: hidden comes
/// back hidden, and a project saved with the rows showing opens showing
/// them.
#[gpui::test]
fn hiding_the_node_parameter_values_survives_a_save_and_load(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_param_rows_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hidden_path = dir.join("hidden.ravprj");
    let shown_path = dir.join("shown.ravprj");
    for path in [&hidden_path, &shown_path] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    cx.update(|cx| {
        assert!(
            crate::panels::show_node_param_values(cx),
            "the rows are drawn until someone turns them off"
        );
        crate::panels::set_show_node_param_values(false, cx);
    });
    project.update(cx, |project, cx| {
        project.save_project_to(hidden_path.clone(), None, cx);
    });
    cx.run_until_parked();

    // File ▸ New goes back to the default, so the reload has something to
    // change.
    project.update(cx, |project, cx| project.new_document(cx));
    cx.update(|cx| assert!(crate::panels::show_node_param_values(cx)));
    project.update(cx, |project, cx| {
        project.save_project_to(shown_path.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        project.load_project_from(hidden_path.clone(), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(
            !crate::panels::show_node_param_values(cx),
            "the saved session had the rows hidden"
        );
    });

    project.update(cx, |project, cx| {
        project.load_project_from(shown_path.clone(), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(
            crate::panels::show_node_param_values(cx),
            "a project saved with the rows showing must not open hidden"
        );
    });

    for path in [&hidden_path, &shown_path] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// `VRES-3`: the viewer's preview resolution factor is UI state, so a
/// chosen factor has to survive save → File ▸ New → load. Both directions
/// are asserted, because the write filter (only a non-default factor gets
/// an entry) is what can get them backwards: `Full` comes back `Full`, and
/// a project saved at the default does not open at the previous project's
/// factor.
#[gpui::test]
fn the_preview_resolution_survives_a_save_and_load(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_preview_res_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let full_path = dir.join("full.ravprj");
    let default_path = dir.join("default.ravprj");
    for path in [&full_path, &default_path] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    project.update(cx, |project, cx| {
        assert_eq!(project.viewer_resolution(cx), ViewerResolution::default());
        project.set_viewer_resolution(ViewerResolution::Full, cx);
        project.save_project_to(full_path.clone(), None, cx);
    });
    cx.run_until_parked();

    // File ▸ New replaces the UI state with the default one, so the
    // factor goes back to the default with it — the same rule the beat
    // grid and the loop ranges follow, and what makes the second file the
    // one saved at the default.
    project.update(cx, |project, cx| {
        project.new_document(cx);
        assert_eq!(
            project.viewer_resolution(cx),
            ViewerResolution::default(),
            "a new project must not inherit the closing project's factor"
        );
        project.save_project_to(default_path.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        project.set_viewer_resolution(ViewerResolution::Quarter, cx);
        project.load_project_from(full_path.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.viewer_resolution(cx)),
        ViewerResolution::Full,
        "the saved session was evaluating at full resolution"
    );

    project.update(cx, |project, cx| {
        project.load_project_from(default_path.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.viewer_resolution(cx)),
        ViewerResolution::default(),
        "a project saved at the default must not inherit the open one's factor"
    );

    for path in [&full_path, &default_path] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// `DocumentState` notifies only on document mutations (edit, undo/redo, load),
/// never on composition switches, completed saves, GPU state changes, or pixel
/// readout toggles.
#[gpui::test]
fn document_entity_notifies_for_document_changes_only(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let doc_probe = observer_probe(&project, cx);
    let persistence_entity =
        project.read_with(cx, |project, _cx| project.persistence_entity().clone());
    let persistence_probe = cx.new(|cx| ObserverProbe {
        rebuilds: 0,
        _sub: cx.observe(&persistence_entity, |this: &mut ObserverProbe, _p, _cx| {
            this.rebuilds += 1;
        }),
    });
    cx.run_until_parked();
    let doc_count = |cx: &mut TestAppContext| doc_probe.read_with(cx, |p, _cx| p.rebuilds);
    let persist_count =
        |cx: &mut TestAppContext| persistence_probe.read_with(cx, |p, _cx| p.rebuilds);

    let dir = std::env::temp_dir().join(format!("ravel_epoch_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("epoch.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    // Edit.
    let before = doc_count(cx);
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();
    let after_edit = doc_count(cx);
    assert!(
        after_edit > before,
        "an edit must notify document observers"
    );

    // Undo and redo.
    project.update(cx, |project, cx| assert!(project.undo(cx)));
    cx.run_until_parked();
    let after_undo = doc_count(cx);
    assert!(
        after_undo > after_edit,
        "undo must notify document observers"
    );
    project.update(cx, |project, cx| assert!(project.redo(cx)));
    cx.run_until_parked();
    assert!(
        doc_count(cx) > after_undo,
        "redo must notify document observers"
    );

    // A composition switch leaves the document untouched; SelectionState
    // carries the switch without waking DocumentState.
    let root = project.read_with(cx, |project, cx| project.document(cx).root_comp);
    project.update(cx, |project, cx| {
        project
            .create_composition(
                ravel_ui::document::CompositionSettings::fallback("Other"),
                cx,
            )
            .expect("composition is created")
    });
    cx.run_until_parked();
    let before_switch = doc_count(cx);
    project.update(cx, |project, cx| project.set_active_composition(root, cx));
    cx.run_until_parked();
    assert_eq!(
        doc_count(cx),
        before_switch,
        "a composition switch must not notify DocumentState"
    );

    // Non-document state changes (completed save, GPU capability, pixel readout)
    // notify their own entities, never DocumentState.
    let before_save = doc_count(cx);
    let persist_before_save = persist_count(cx);
    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx)
    });
    cx.run_until_parked();
    assert!(
        !project.read_with(cx, |project, cx| project.is_dirty(cx)),
        "save completed"
    );
    assert!(
        persist_count(cx) > persist_before_save,
        "a completed save must notify PersistenceState observers (title bar)"
    );
    project.update(cx, |project, cx| {
        project.configure_viewer_surface(true, cx);
        project.set_pixel_readout(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        doc_count(cx),
        before_save,
        "save completion, GPU surface change, and pixel readout must not notify DocumentState"
    );

    // A load replaces the document and notifies DocumentState even though
    // `revision` deliberately does not advance.
    let before_load = doc_count(cx);
    let revision_before =
        project.read_with(cx, |project, cx| project.persistence.read(cx).revision);
    project.update(cx, |project, cx| {
        project.load_project_from(path.clone(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        project.read_with(cx, |project, cx| project.persistence.read(cx).revision),
        revision_before,
        "load must not bump revision (its contract)"
    );
    assert!(
        doc_count(cx) > before_load,
        "a load must notify DocumentState"
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

/// Per-node timings are the one evaluation output a panel reads outside
/// `ViewerFrame` (the Node Editor load readout). They are published as a
/// global for every arriving result, including one dropped as stale, so
/// dropping the entity notify cannot stall the readout.
///
/// This covers the publishing half only. That the Node Editor actually
/// repaints from the global is `tests/eval_result_fanout.rs`, which needs
/// a window to build the panel.
#[gpui::test]
fn timings_publish_even_for_a_dropped_stale_result(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    // Timings are kept only for nodes the document still has, so the two
    // measured nodes have to be real ones.
    let (first, second) = seed_two_node_layer(&project, cx);

    let update = |generation, node: NodeId, micros| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(node, Ok(blank_display_frame(4, 4)))],
            timings: vec![(node, std::time::Duration::from_micros(micros))],
            scoped: Vec::new(),
            provisional: false,
        })
    };

    project.update(cx, |project, cx| {
        project.on_eval_update(update(2, first, 500), cx)
    });
    // Generation 1 is older than the published 2, so its frame is dropped.
    project.update(cx, |project, cx| {
        project.on_eval_update(update(1, second, 900), cx)
    });

    cx.update(|cx| {
        let timings = cx.try_global::<NodeEvalTimings>().expect("timings global");
        assert_eq!(
            timings.0.get(&first).copied(),
            Some(std::time::Duration::from_micros(500))
        );
        assert_eq!(
            timings.0.get(&second).copied(),
            Some(std::time::Duration::from_micros(900)),
            "a dropped result still contributes its timings"
        );
    });
}

/// Add a layer holding a two-node network to the root composition and
/// return the ids of its nodes.
fn seed_two_node_layer(
    project: &gpui::Entity<ProjectState>,
    cx: &mut TestAppContext,
) -> (NodeId, NodeId) {
    let first = NodeId::next();
    let second = NodeId::next();
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let network = Graph::new()
            .add_node(
                Node::new(first, net::NET_IN_TYPE_KEY)
                    .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(second, net::NET_OUT_TYPE_KEY)
                    .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap();
        let layer = Layer::new(LayerId::next(), "Timed", network).with_time(0, 0, 300);
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, layer).expect("add layer");
        project.commit_document(document, InvalidationHint::Structural, cx);
    });
    (first, second)
}

/// The timings global is a display cache, not a log: the evaluator also
/// measures the synthetic compositing nodes, and a deleted node keeps its
/// last measurement forever. Both would grow the global for the whole
/// session, so a write keeps only what the document still has
/// (issue HIGH-21, main cause C).
#[gpui::test]
fn timings_never_outgrow_the_document(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (first, second) = seed_two_node_layer(&project, cx);

    let publish = |project: &gpui::Entity<ProjectState>,
                   cx: &mut TestAppContext,
                   timings: Vec<(NodeId, std::time::Duration)>| {
        project.update(cx, |project, cx| {
            project.on_eval_update(
                ViewerUpdate::from_eval(EvalUpdate {
                    generation: project.eval_session.read(cx).published_generation + 1,
                    frame: 0,
                    results: vec![(first, Ok(blank_display_frame(4, 4)))],
                    scoped: Vec::new(),
                    timings,
                    provisional: false,
                }),
                cx,
            )
        });
    };
    let document_nodes = |project: &gpui::Entity<ProjectState>, cx: &mut TestAppContext| {
        project.read_with(cx, |project, cx| {
            document_node_ids(project.document(cx)).len()
        })
    };
    let stored = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.try_global::<NodeEvalTimings>()
                .map(|t| (*t.0).clone())
                .unwrap_or_default()
        })
    };

    // A node the document never had (a synthetic compositing node) is not
    // stored at all.
    let ghost = NodeId::next();
    publish(
        &project,
        cx,
        vec![
            (first, std::time::Duration::from_micros(100)),
            (ghost, std::time::Duration::from_micros(200)),
        ],
    );
    let timings = stored(cx);
    assert!(timings.contains_key(&first));
    assert!(
        !timings.contains_key(&ghost),
        "a node outside the document must not be stored"
    );
    assert!(timings.len() <= document_nodes(&project, cx));

    // A node that *was* measured and is then deleted is dropped by the
    // deletion itself — not by the next evaluation result. Waiting for
    // one would leave the measurement to be inherited by whatever reuses
    // the id (a reopened project, a new node), and playback stopped at a
    // deletion publishes nothing more.
    publish(
        &project,
        cx,
        vec![(second, std::time::Duration::from_micros(300))],
    );
    assert!(stored(cx).contains_key(&second));

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let layer = project
            .document(cx)
            .get_composition(comp)
            .expect("root comp")
            .layers
            .iter()
            .find(|layer| layer.network.node(second).is_some())
            .expect("seeded layer")
            .id;
        let document = ravel_ui::document::remove_layer(project.document(cx), comp, layer)
            .expect("remove layer");
        project.commit_document(document, InvalidationHint::Structural, cx);
    });

    let timings = stored(cx);
    assert!(
        !timings.contains_key(&second),
        "the deletion itself drops the measurement"
    );
    assert!(
        !timings.contains_key(&first),
        "the whole layer is gone, so neither node survives"
    );
    assert!(timings.len() <= document_nodes(&project, cx));

    // And a result that carries no timings of its own still cannot
    // resurrect anything.
    publish(&project, cx, vec![]);
    assert!(stored(cx).is_empty());
}

/// Node ids are reused across documents — a persisted id is just a
/// number, and the id counters know nothing of the document being
/// replaced — so a measurement that survived a project load would be
/// drawn under a completely unrelated node. Pruning cannot catch that
/// (the id is live in both documents), so a replacement clears the
/// readouts outright.
#[gpui::test]
fn a_replaced_document_does_not_inherit_readouts_through_a_reused_id(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (first, _second) = seed_two_node_layer(&project, cx);

    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(first, Ok(blank_display_frame(4, 4)))],
                timings: vec![(first, std::time::Duration::from_micros(500))],
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        )
    });
    assert!(cx.update(|cx| cx.global::<NodeEvalTimings>().0.contains_key(&first)));

    // A different document that happens to hold a node with the same id.
    project.update(cx, |project, cx| {
        let mut document = default_document(FrameRate::new(30, 1));
        let comp = document.root_comp.expect("root comp");
        let network = Graph::new()
            .add_node(
                Node::new(first, net::NET_OUT_TYPE_KEY)
                    .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap();
        let layer = Layer::new(LayerId::next(), "Reused", network).with_time(0, 0, 300);
        document = ravel_ui::document::add_layer(&document, comp, layer).expect("add layer");
        project.replace_document(
            document,
            None,
            &UiState::with_active_comp(Some(comp)),
            SettingsLayer::default(),
            cx,
        );
    });

    assert!(
        !cx.update(|cx| cx.global::<NodeEvalTimings>().0.contains_key(&first)),
        "the previous document's measurement must not follow the id"
    );
}

/// The live-node scan walks every composition, every layer network and
/// every nested subnet, so it must not run per mouse move. A scrub drag
/// posts `InvalidationHint::Params` on every move: that notifies `DocumentState`
/// but cannot change the node set, so it must leave `structure_epoch` — and
/// the cached scan — alone.
#[gpui::test]
fn a_parameter_edit_does_not_rescan_the_document_for_node_ids(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (first, _second) = seed_two_node_layer(&project, cx);
    let probe = observer_probe(&project, cx);

    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(first, Ok(blank_display_frame(4, 4)))],
                timings: vec![(first, std::time::Duration::from_micros(500))],
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        )
    });
    cx.run_until_parked();
    let scanned_at = project.read_with(cx, |project, cx| {
        project.eval_session.read(cx).live_nodes_epoch
    });
    assert!(scanned_at.is_some(), "the first result scans the document");
    let structure = project.read_with(cx, |project, cx| {
        project.eval_session.read(cx).structure_epoch
    });
    let doc_before = probe.read_with(cx, |p, _cx| p.rebuilds);

    // Ten scrub-drag moves.
    for _ in 0..10 {
        project.update(cx, |project, cx| {
            let document = project.document(cx).clone();
            project.apply_document(document, InvalidationHint::Params(vec![first]), cx);
        });
    }
    cx.run_until_parked();

    assert!(
        probe.read_with(cx, |p, _cx| p.rebuilds) > doc_before,
        "panels still rebuild for a parameter edit"
    );
    project.read_with(cx, |project, cx| {
        let eval = project.eval_session.read(cx);
        assert_eq!(
            eval.structure_epoch, structure,
            "a parameter edit cannot change the node set"
        );
        assert_eq!(
            eval.live_nodes_epoch, scanned_at,
            "so the document is not walked again"
        );
    });

    // A topology change is what invalidates the scan.
    project.update(cx, |project, cx| {
        let document = project.document(cx).clone();
        project.commit_document(document, InvalidationHint::Structural, cx);
    });
    project.read_with(cx, |project, cx| {
        let eval = project.eval_session.read(cx);
        assert!(eval.structure_epoch > structure);
        assert_eq!(
            eval.live_nodes_epoch,
            Some(eval.structure_epoch),
            "the sweep re-scans at the new structure epoch"
        );
    });
}

#[gpui::test]
fn dirty_tracks_edits_save_completion_and_new_baseline(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    assert!(!project.read_with(cx, |project, cx| project.is_dirty(cx)));

    let dir = std::env::temp_dir().join(format!("ravel_dirty_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("dirty.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        assert!(project.is_dirty(cx));
        project.save_project_to(path.clone(), None, cx);
        // A request alone is not a completed save.
        assert!(project.is_dirty(cx));
    });
    cx.run_until_parked();
    assert!(!project.read_with(cx, |project, cx| project.is_dirty(cx)));

    project.update(cx, |project, cx| project.new_document(cx));
    assert!(!project.read_with(cx, |project, cx| project.is_dirty(cx)));

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

#[gpui::test]
fn edit_after_save_request_remains_dirty(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_stale_save_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("stale.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let one_layer =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(one_layer, InvalidationHint::Structural, cx);
        project.save_project_to(path.clone(), None, cx);

        let two_layers =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(two_layers, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();

    assert!(project.read_with(cx, |project, cx| project.is_dirty(cx)));
    let saved = ravel_project::ProjectFile::load(&path).unwrap();
    assert_eq!(
        ravel_ui::document::root_composition(&saved.document)
            .unwrap()
            .layer_count(),
        1,
        "the completed save must retain its request-time snapshot"
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

#[gpui::test]
fn guarded_save_callback_waits_behind_an_in_flight_save(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_guard_queue_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.ravprj");
    let guarded = dir.join("guarded.ravprj");
    for path in [&first, &guarded] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    let outcome = std::rc::Rc::new(std::cell::Cell::new(None));
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        project.save_project_to(first.clone(), None, cx);
        let callback_outcome = outcome.clone();
        project.save_project_to_then(
            guarded.clone(),
            None,
            move |result, _cx| callback_outcome.set(Some(result)),
            cx,
        );
        assert_eq!(outcome.get(), None);
    });
    cx.run_until_parked();

    assert_eq!(outcome.get(), Some(SaveOutcome::Saved));
    assert!(first.exists());
    assert!(guarded.exists());
    assert!(!project.read_with(cx, |project, cx| project.is_dirty(cx)));

    for path in [&first, &guarded] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// Save → New → Load restores layers, keyframes, and custom parameters;
/// loading replaces the undo history wholesale (REQ-LAYER-009).
#[gpui::test]
fn save_new_load_roundtrips_the_document(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_project_state_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("roundtrip.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    // Commit content, then save (the write completes on the test
    // dispatcher).
    let saved = project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(path.clone(), None, cx);
        project.document(cx).clone()
    });
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert_eq!(project.project_path(cx), Some(path.as_path()));
        assert!(!project.is_dirty(cx));
    });

    // File ▸ New: default document, cleared path, fresh undo history.
    project.update(cx, |project, cx| {
        project.new_document(cx);
        assert!(project.project_path(cx).is_none());
        assert!(!project.is_dirty(cx));
        assert!(!project.undo(cx), "a new document has no undo history");
        assert_eq!(project.active_composition(cx).unwrap().layer_count(), 0);
    });

    // File ▸ Open: the saved content is restored exactly.
    project.update(cx, |project, cx| {
        project.load_project_from(path.clone(), cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        assert_eq!(project.document(cx), &saved);
        assert_eq!(project.project_path(cx), Some(path.as_path()));
        assert!(!project.is_dirty(cx));
        assert!(!project.undo(cx), "loading is not an undo step");
    });

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

/// A temp directory holding a `from/` and a `to/` project, each with a
/// `footage/clip.mov`, plus the two `.ravprj` paths. The caller removes
/// `root` when it is done.
fn two_project_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("ravel_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for side in ["from", "to"] {
        std::fs::create_dir_all(root.join(side).join("footage")).unwrap();
        std::fs::write(
            root.join(side).join("footage").join("clip.mov"),
            b"not really a movie",
        )
        .unwrap();
    }
    (root.clone(), root.join("from"), root.join("to"))
}

/// The asset as the archive at `path` records it, i.e. what reopening the
/// project would give the user.
fn reopened_asset(path: &Path, asset: AssetId) -> MediaAssetEntry {
    ravel_project::ProjectFile::load(path)
        .expect("the archive reopens")
        .document
        .get_media_asset(asset)
        .expect("the asset survived the round trip")
        .clone()
}

/// `Save As` into another directory rebases every asset reference the way
/// the **writer** does, so the live document holds what the archive it
/// just wrote holds (media-import plan unit 6, carried over from unit 1).
///
/// `Save As` copies the project, not the footage: a project-relative clip
/// stays the clip beside the *old* `.ravprj`, and the stored form turns
/// absolute — which is exactly what
/// `ProjectFile::to_archive_for_root(new_root)` writes. Resolving the
/// pre-save relative form against the new root instead would leave the
/// session pointing at a file that does not exist and disagreeing with
/// its own archive.
///
/// And the rebase is not an edit: the project stays saved and the undo
/// history stays exactly as deep as it was.
#[gpui::test]
fn save_as_leaves_the_live_document_agreeing_with_the_archive(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let (root, from, to) = two_project_roots("save_as_agree");
    let clip = from.join("footage").join("clip.mov");
    let first = from.join("proj.ravprj");
    let second = to.join("proj.ravprj");

    // Save a project holding a clip that lives inside it, so the archive
    // records the reference relative (REQ-PROJ-001).
    let asset = AssetId::next();
    project.update(cx, |project, cx| {
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset(asset, clip.clone());
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(first.clone(), None, cx);
    });
    cx.run_until_parked();

    // Reopen it: the live document now holds the *relative* form, and
    // loading leaves no undo history behind.
    project.update(cx, |project, cx| {
        project.load_project_from(first.clone(), cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        let entry = project.document(cx).get_media_asset(asset).expect("asset");
        assert_eq!(entry.path, AssetPath::Relative("./footage/clip.mov".into()));
        assert_eq!(entry.resolved.as_deref(), Some(clip.as_path()));
        assert!(!project.is_dirty(cx));
        assert!(!project.undo(cx), "loading is not an undo step");
    });

    // Save As into the other directory.
    project.update(cx, |project, cx| {
        project.save_project_to(second.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        let entry = project.document(cx).get_media_asset(asset).expect("asset");
        assert_eq!(
            entry.path,
            AssetPath::Absolute(clip.clone()),
            "the footage did not move with the project, so the stored form did"
        );
        assert_eq!(
            entry.resolved.as_deref(),
            Some(clip.as_path()),
            "and it still resolves to the clip that exists"
        );
        assert_eq!(
            reopened_asset(&second, asset),
            *entry,
            "the archive and the live document say the same thing"
        );
        assert!(
            !project.is_dirty(cx),
            "the rebase must not make a just-saved project dirty"
        );
        assert!(!project.undo(cx), "the rebase must not push an undo step");
    });

    let _ = std::fs::remove_dir_all(&root);
}

/// A `${PROJECT_ROOT}` reference is the one form the writer deliberately
/// leaves alone, so `Save As` re-resolves it against the **new** root.
/// This is what the plan's carried-over requirement is for: a variable
/// path is only worth setting if moving the project follows it.
#[gpui::test]
fn save_as_re_resolves_a_variable_path_against_the_new_root(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let (root, from, to) = two_project_roots("save_as_variable");
    let first = from.join("proj.ravprj");
    let second = to.join("proj.ravprj");

    let asset = AssetId::next();
    project.update(cx, |project, cx| {
        let mut entry = MediaAssetEntry::from_absolute(from.join("footage").join("clip.mov"));
        entry.path = AssetPath::Variable("${PROJECT_ROOT}/footage/clip.mov".into());
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset_entry(asset, entry);
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(first.clone(), None, cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        project.load_project_from(first.clone(), cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        project.save_project_to(second.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        let entry = project.document(cx).get_media_asset(asset).expect("asset");
        assert_eq!(
            entry.path,
            AssetPath::Variable("${PROJECT_ROOT}/footage/clip.mov".into()),
            "a variable path the user set is never rewritten"
        );
        assert_eq!(
            entry.resolved.as_deref(),
            Some(to.join("footage").join("clip.mov").as_path()),
            "it follows the project to the new root"
        );
        assert_eq!(reopened_asset(&second, asset), *entry);
        assert!(!project.is_dirty(cx));
        assert!(!project.undo(cx), "the rebase must not push an undo step");
    });

    let _ = std::fs::remove_dir_all(&root);
}

/// The rebase reaches the **retained versions** too, so an undo taken
/// after a `Save As` does not hand back the old root's reading.
///
/// A variable path is the fixture because it is the form whose meaning
/// actually moves with the project: without the mapping, the version
/// `Cmd+Z` restores still resolves `${PROJECT_ROOT}` against the directory
/// the project no longer lives in.
#[gpui::test]
fn an_undo_after_save_as_keeps_the_new_roots_resolution(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let (root, from, to) = two_project_roots("undo_root");
    let first = from.join("proj.ravprj");
    let second = to.join("proj.ravprj");

    let asset = AssetId::next();
    project.update(cx, |project, cx| {
        let mut entry = MediaAssetEntry::from_absolute(from.join("footage").join("clip.mov"));
        entry.path = AssetPath::Variable("${PROJECT_ROOT}/footage/clip.mov".into());
        let doc = project
            .document(cx)
            .clone()
            .with_media_asset_entry(asset, entry);
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(first.clone(), None, cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        project.load_project_from(first.clone(), cx);
    });
    cx.run_until_parked();

    // One ordinary edit, so there is a version to go back to. It leaves
    // the asset alone: what the undo has to restore correctly is the
    // *reference*, not the edit.
    project.update(cx, |project, cx| {
        let mut doc = project.document(cx).clone();
        doc.root_comp = None;
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(second.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        assert!(project.undo(cx), "the edit is a step to take back");
        let entry = project.document(cx).get_media_asset(asset).expect("asset");
        assert_eq!(
            entry.resolved.as_deref(),
            Some(to.join("footage").join("clip.mov").as_path()),
            "the restored version resolves against the root the project now has"
        );
    });

    let _ = std::fs::remove_dir_all(&root);
}

/// A failed load keeps the current document and path untouched.
#[gpui::test]
fn failed_load_keeps_the_current_document(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let before = project.read_with(cx, |project, cx| project.document(cx).clone());

    let missing = std::env::temp_dir().join("ravel_definitely_missing_12345.ravprj");
    let _ = std::fs::remove_file(&missing);
    project.update(cx, |project, cx| {
        project.load_project_from(missing, cx);
    });
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        assert_eq!(project.document(cx), &before);
        assert!(project.project_path(cx).is_none());
    });
}

/// A save whose write finishes after File ▸ New must not adopt its path
/// onto the fresh document (the path describes different content).
#[gpui::test]
fn save_completing_after_new_does_not_adopt_the_path(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_project_race_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("race.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
        // New replaces the document identity before the write lands.
        project.new_document(cx);
    });
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        assert!(project.project_path(cx).is_none());
    });

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

/// A load whose read finishes after an intervening edit is discarded
/// rather than silently dropping the user's edit.
#[gpui::test]
fn load_completing_after_an_edit_is_discarded(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_load_race_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("load_race.ravprj");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));

    // Save a document with one layer, then start over.
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| project.new_document(cx));

    // Start loading, then edit before the read completes.
    project.update(cx, |project, cx| {
        project.load_project_from(path.clone(), cx);
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        // The edit survived; the in-flight load was discarded.
        assert!(project.project_path(cx).is_none());
        assert_eq!(project.active_composition(cx).unwrap().layer_count(), 1);
    });

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(ravel_project::container::backup_path(&path));
    let _ = std::fs::remove_dir(&dir);
}

/// A save requested while another is in flight is queued, not run
/// concurrently: both files are written in order and the final adopted
/// path is the last request's.
#[gpui::test]
fn concurrent_saves_are_serialized(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_save_queue_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.ravprj");
    let second = dir.join("second.ravprj");
    for path in [&first, &second] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    project.update(cx, |project, cx| {
        project.save_project_to(first.clone(), None, cx);
        project.save_project_to(second.clone(), None, cx);
    });
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        assert_eq!(project.project_path(cx), Some(second.as_path()));
    });
    assert!(first.exists());
    assert!(second.exists());

    for path in [&first, &second] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// A queued save writes the document snapshot from request time: a New
/// between request and execution must neither change what the queued
/// save writes nor let it adopt the path.
#[gpui::test]
fn queued_save_uses_the_request_time_snapshot(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_save_snap_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.ravprj");
    let second = dir.join("second.ravprj");
    for path in [&first, &second] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        // A runs; B is queued. Both snapshot the one-layer document.
        project.save_project_to(first.clone(), None, cx);
        project.save_project_to(second.clone(), None, cx);
        // New replaces the document before B executes.
        project.new_document(cx);
    });
    cx.run_until_parked();

    // B wrote the request-time snapshot (one layer), not the empty
    // replacement document; neither save adopted its path.
    project.read_with(cx, |project, cx| {
        assert!(project.project_path(cx).is_none());
    });
    let loaded_b = ravel_project::ProjectFile::load(&second).unwrap();
    let root_b = ravel_ui::document::root_composition(&loaded_b.document).expect("root comp in B");
    assert_eq!(root_b.layer_count(), 1, "B must contain the old document");

    for path in [&first, &second] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// Three rapid saves queue all destinations; none is silently dropped.
#[gpui::test]
fn a_third_save_does_not_overwrite_the_second(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_save_third_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths: Vec<_> = ["one.ravprj", "two.ravprj", "three.ravprj"]
        .iter()
        .map(|name| dir.join(name))
        .collect();
    for path in &paths {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    project.update(cx, |project, cx| {
        for path in &paths {
            project.save_project_to(path.clone(), None, cx);
        }
    });
    cx.run_until_parked();

    for path in &paths {
        assert!(path.exists(), "{} was written", path.display());
    }
    project.read_with(cx, |project, cx| {
        assert_eq!(project.project_path(cx), Some(paths[2].as_path()));
    });

    for path in &paths {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// Overlapping File ▸ Open requests resolve latest-wins: the earlier
/// load is discarded even if it completes first.
#[gpui::test]
fn overlapping_loads_resolve_latest_wins(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let dir = std::env::temp_dir().join(format!("ravel_load_wins_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path_a = dir.join("a.ravprj");
    let path_b = dir.join("b.ravprj");
    for path in [&path_a, &path_b] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }

    // File A: one layer. File B: two layers.
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(path_a.clone(), None, cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        project.save_project_to(path_b.clone(), None, cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| project.new_document(cx));

    // Request A, then B, before either completes.
    project.update(cx, |project, cx| {
        project.load_project_from(path_a.clone(), cx);
        project.load_project_from(path_b.clone(), cx);
    });
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        assert_eq!(project.project_path(cx), Some(path_b.as_path()));
        assert_eq!(project.active_composition(cx).unwrap().layer_count(), 2);
    });

    for path in [&path_a, &path_b] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(ravel_project::container::backup_path(path));
    }
    let _ = std::fs::remove_dir(&dir);
}

/// Reproduces the stale-viewer bug: a structural edit (Geometry node
/// deleted upstream of a Rasterize) makes the evaluation fail, and the
/// error must replace the previously shown frame instead of leaving it
/// on screen; a later successful evaluation restores normal drawing.
/// `CM-7`: a frame that reaches the host still linear means the display
/// transform did not run — a shader that will not compile, a lost device.
/// The viewer must say so rather than blank, which is what it did before
/// the error was surfaced. A `Scalar` still blanks: that is not a frame
/// anyone expected to see.
#[gpui::test]
fn an_untransformed_frame_becomes_a_viewer_error(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let update = |generation, value: Arc<dyn ravel_core::types::NodeData>| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(NodeId::new(1), Ok(value))],
            timings: Vec::new(),
            scoped: Vec::new(),
            provisional: false,
        })
    };

    project.update(cx, |project, cx| {
        project.on_eval_update(update(1, Arc::new(FrameBuffer::new_zeroed(4, 4))), cx)
    });
    project.read_with(cx, |_, cx| match cx.try_global::<ViewerFrame>() {
        Some(ViewerFrame::Error { message, .. }) => assert_eq!(
            message.as_ref(),
            ravel_i18n::translate("viewer.display_transform_failed"),
            "the error must be the localized display-transform message",
        ),
        other => panic!("expected an error overlay, got {other:?}"),
    });

    project.update(cx, |project, cx| {
        project.on_eval_update(update(2, Arc::new(ravel_core::types::Scalar(1.0))), cx)
    });
    project.read_with(cx, |_, cx| {
        assert!(
            matches!(
                cx.try_global::<ViewerFrame>(),
                Some(ViewerFrame::Blank { .. })
            ),
            "a non-frame output still blanks",
        )
    });
}

#[gpui::test]
fn eval_error_replaces_the_frame_and_recovers(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    let ok_update = |generation| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(NodeId::new(1), Ok(blank_display_frame(4, 4)))],
            timings: Vec::new(),
            scoped: Vec::new(),
            provisional: false,
        })
    };
    let err_update = |generation| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(
                NodeId::new(1),
                Err(ravel_core::eval::EvalError::NodeNotFound(NodeId::new(42))),
            )],
            timings: Vec::new(),
            scoped: Vec::new(),
            provisional: false,
        })
    };

    // A good frame is published.
    project.update(cx, |project, cx| project.on_eval_update(ok_update(1), cx));
    project.read_with(cx, |project, cx| match cx.try_global::<ViewerFrame>() {
        Some(ViewerFrame::Frame {
            image,
            composition_resolution,
            ..
        }) => {
            assert_eq!((image.width(), image.height()), (4, 4));
            assert_eq!(
                *composition_resolution,
                project.active_composition(cx).unwrap().resolution
            );
        }
        other => panic!("expected a published frame, got {other:?}"),
    });

    // The structural edit makes the evaluation fail: the error replaces
    // the frame (before the fix, the stale frame was kept).
    project.update(cx, |project, cx| project.on_eval_update(err_update(2), cx));
    project.read_with(cx, |project, cx| match cx.try_global::<ViewerFrame>() {
        Some(ViewerFrame::Error {
            message,
            composition_resolution,
        }) => {
            assert!(message.contains("42"), "unexpected message: {message}");
            // The error carries the full composition resolution so the
            // panel can share normal output's viewport geometry.
            let comp = project.active_composition(cx).expect("root comp");
            assert_eq!(*composition_resolution, Some(comp.resolution));
        }
        other => panic!("expected an error state, got {other:?}"),
    });

    // Fixing the graph restores normal drawing.
    project.update(cx, |project, cx| project.on_eval_update(ok_update(3), cx));
    project.read_with(cx, |_, cx| match cx.try_global::<ViewerFrame>() {
        Some(ViewerFrame::Frame { .. }) => {}
        other => panic!("expected recovery to a frame, got {other:?}"),
    });
}

/// A non-frame (e.g. Geometry) successful output blanks the viewer.
#[gpui::test]
fn non_frame_output_blanks_the_viewer(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 0,
                results: vec![(NodeId::new(1), Ok(Arc::new(ravel_core::types::Scalar(1.0))))],
                timings: Vec::new(),
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |project, cx| {
        let expected = project.active_composition(cx).unwrap().resolution;
        assert!(matches!(
            cx.try_global::<ViewerFrame>(),
            Some(ViewerFrame::Blank {
                composition_resolution: Some(resolution),
            }) if *resolution == expected
        ));
    });
}

/// Monotonic publication (generation-starvation regression): a result
/// that is newer than the displayed one is published even when it is no
/// longer the very latest request, and an older in-flight result can
/// never overwrite a newer one.
#[gpui::test]
fn newer_results_publish_and_older_ones_never_regress(cx: &mut TestAppContext) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);

    // Distinguish generations by frame size.
    let update = |generation, size| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(NodeId::new(1), Ok(blank_display_frame(size, size)))],
            timings: Vec::new(),
            scoped: Vec::new(),
            provisional: false,
        })
    };
    let shown_size = |cx: &mut TestAppContext| {
        project.read_with(cx, |_, cx| match cx.try_global::<ViewerFrame>() {
            Some(ViewerFrame::Frame { image, .. }) => image.width(),
            other => panic!("expected a frame, got {other:?}"),
        })
    };

    project.update(cx, |project, cx| project.on_eval_update(update(1, 1), cx));
    assert_eq!(shown_size(cx), 1);

    // Under load the coalescing window has moved on (a newer request
    // exists), but this completed result is still newer than what is on
    // screen: it must be published, not starved.
    project.update(cx, |project, cx| project.on_eval_update(update(3, 3), cx));
    assert_eq!(shown_size(cx), 3);

    // An older in-flight result arriving late must not move the display
    // backwards.
    project.update(cx, |project, cx| project.on_eval_update(update(2, 2), cx));
    assert_eq!(shown_size(cx), 3);
}

/// A path that blanks the viewer evaluates nothing, so nothing will
/// arrive to replace the snapshot: it has to be dropped on the way out or
/// the overlays keep drawing the last composition's results over a blank
/// frame.
#[gpui::test]
fn a_path_with_no_evaluation_drops_the_scoped_results(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let stale = NodeId::new(9001);
    cx.update(|cx| {
        cx.set_global(EvalResults::new(HashMap::from([(
            (
                vec![PathSegment::Layer(CompId::new(1), LayerId::new(1))],
                stale,
            ),
            Arc::new(ravel_core::types::Scalar(1.0)) as Arc<dyn ravel_core::types::NodeData>,
        )])));
    });

    // No active composition: `build_viewer_request` returns `Ok(None)`.
    cx.update(|cx| crate::panels::set_active_composition(None, cx));
    project.update(cx, |project, cx| {
        project.request_viewer_eval(InvalidationHint::None, cx);
    });

    cx.update(|cx| {
        assert!(
            cx.global::<EvalResults>().values.is_empty(),
            "the blank path kept the results of the composition before it"
        );
    });
}

/// A change that makes an in-flight result wrong to show fences the
/// display: a result requested before the switch is dropped whatever it
/// carries, and the first one requested after it is published.
fn assert_switch_fences_stale_results(
    cx: &mut TestAppContext,
    switch: impl FnOnce(&mut ProjectState, &mut Context<ProjectState>),
) {
    use crate::panels::ViewerFrame;

    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, _rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());
    let scalar: Arc<dyn ravel_core::types::NodeData> = Arc::new(ravel_core::types::Scalar(2.0));
    // Frame size tells the updates apart; the overlay node tells whether
    // the scoped results were installed.
    let update = |generation, size| {
        ViewerUpdate::from_eval(EvalUpdate {
            generation,
            frame: 0,
            results: vec![(NodeId::new(1), Ok(blank_display_frame(size, size)))],
            timings: Vec::new(),
            // One overlay node per size, so a snapshot that changed hands
            // shows up as a different key.
            scoped: vec![scoped_result(
                NodeId::new(9000 + u64::from(size)),
                Ok(scalar.clone()),
            )],
            provisional: false,
        })
    };
    let shown = |cx: &mut TestAppContext| {
        project.read_with(cx, |_, cx| {
            let size = match cx.try_global::<ViewerFrame>() {
                Some(ViewerFrame::Frame { image, .. }) => image.width(),
                other => panic!("expected a frame, got {other:?}"),
            };
            let overlays = cx.try_global::<EvalResults>().map_or(Vec::new(), |r| {
                r.values.keys().map(|(_, node)| *node).collect()
            });
            (size, overlays)
        })
    };

    // A second composition with a layer, so switching to it posts a
    // request (an empty one would blank and fence on its own).
    let second = project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(spawn_viewer_eval_service(FrameHooks, budget, 0, tx))
        });
        let first = project.document(cx).root_comp.unwrap();
        let document =
            ravel_ui::document::add_layer(project.document(cx), first, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        let second = CompId::next();
        let composition = ravel_core::composition::Composition::new(
            second,
            "Second",
            (64, 64),
            FrameRate::new(30, 1),
            30,
        );
        let document = project.document(cx).clone().with_composition(composition);
        let document = ravel_ui::document::add_layer(&document, second, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        second
    });
    cx.update(|cx| crate::panels::set_active_composition_for_tests(Some(second), cx));
    // Put a known frame on screen, then leave one request in flight above it.
    let stale = project.update(cx, |project, cx| {
        project.on_eval_update(update(1, 2), cx);
        project.request_viewer_eval(InvalidationHint::None, cx);
        let stale = project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .latest_generation();
        assert!(
            stale > 1,
            "the in-flight request must be newer than the frame shown"
        );
        switch(project, cx);
        stale
    });
    assert_eq!(shown(cx), (2, vec![NodeId::new(9002)]));

    // The result of the request made under the old state: dropped.
    project.update(cx, |project, cx| {
        project.on_eval_update(update(stale, 8), cx)
    });
    assert_eq!(
        shown(cx),
        (2, vec![NodeId::new(9002)]),
        "a pre-switch result was published"
    );

    // The request the switch itself made: published.
    project.update(cx, |project, cx| {
        let fresh = project
            .eval_session
            .read(cx)
            .eval
            .as_ref()
            .unwrap()
            .latest_generation();
        assert!(fresh > stale, "the switch posted no request");
        project.on_eval_update(update(fresh, 16), cx);
    });
    assert_eq!(
        shown(cx),
        (16, vec![NodeId::new(9016)]),
        "the post-switch result was not published"
    );
}

#[gpui::test]
fn switching_the_composition_fences_in_flight_results(cx: &mut TestAppContext) {
    // The fixture is viewing its second composition; switch back.
    assert_switch_fences_stale_results(cx, |project, cx| {
        let first = project.document(cx).root_comp.unwrap();
        project.set_active_composition(Some(first), cx);
    });
}

#[gpui::test]
fn replacing_the_document_fences_in_flight_results(cx: &mut TestAppContext) {
    assert_switch_fences_stale_results(cx, |project, cx| {
        let document = default_document(FrameRate::new(30, 1));
        let comp = document.root_comp.expect("root comp");
        let document = ravel_ui::document::add_layer(&document, comp, content_layer()).unwrap();
        project.replace_document(
            document,
            None,
            &UiState::with_active_comp(Some(comp)),
            SettingsLayer::default(),
            cx,
        );
    });
}

#[gpui::test]
fn switching_the_display_channel_fences_in_flight_results(cx: &mut TestAppContext) {
    assert_switch_fences_stale_results(cx, |project, cx| {
        project.set_display_channel(DisplayChannel::Alpha, cx);
    });
}

/// The asset a change to `MOVIE` touches; `content_layer` alone has none.
const MOVIE: &str = "/ravel/tests/overwritten.mov";

fn add_movie_asset(project: &mut ProjectState, cx: &mut Context<ProjectState>) -> AssetId {
    let id = AssetId::next();
    let document = project
        .document(cx)
        .clone()
        .with_media_asset_entry(id, MediaAssetEntry::from_absolute(MOVIE));
    project.commit_document(document, InvalidationHint::Structural, cx);
    id
}

/// A result requested before the file changed read the old bytes, so it
/// is dropped whatever it carries; the request the change made is shown.
/// Breaks on: removing `fence_in_flight_results` from
/// `advance_changed_assets`.
#[gpui::test]
fn an_overwritten_file_fences_in_flight_results(cx: &mut TestAppContext) {
    assert_switch_fences_stale_results(cx, |project, cx| {
        add_movie_asset(project, cx);
        let changed = HashSet::from([PathBuf::from(MOVIE)]);
        assert!(project.advance_changed_assets(&changed, cx));
    });
}

/// The audio cache is keyed by path, which an overwrite keeps, so the
/// project has to tell the audio service. Breaks on: removing the
/// `audio::invalidate_assets` call in `advance_changed_assets`.
#[gpui::test]
fn an_overwritten_file_drops_the_assets_decoded_audio(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let audio = cx.new(|_| crate::audio::AudioService::with_sink(None, 48_000));
    cx.update(|cx| cx.set_global(crate::audio::AudioServiceHandle(audio.downgrade())));
    let id = project.update(cx, add_movie_asset);
    audio.update(cx, |audio, _cx| {
        audio.cache_decoded(
            ravel_audio::mixdown::CacheKey {
                asset_id: id,
                stream_index: 1,
                resolved: Some(Arc::from(Path::new(MOVIE))),
            },
            ravel_audio::mixdown::DecodedAudio {
                samples: vec![0.0; 8].into(),
                sample_rate: 48_000,
                channels: 2,
            },
        );
        assert!(audio.holds_decode_state(id));
    });

    project.update(cx, |project, cx| {
        let changed = HashSet::from([PathBuf::from(MOVIE)]);
        assert!(project.advance_changed_assets(&changed, cx));
    });

    assert!(!audio.read_with(cx, |audio, _cx| audio.holds_decode_state(id)));
}

/// The change is not an edit: no undo step, no dirty flag, and the
/// retained versions carry the new revision — while a viewer request goes
/// out, since the picture is wrong now.
#[gpui::test]
fn an_overwritten_file_is_not_an_edit_but_requests_the_picture(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let (tx, _rx) = futures::channel::mpsc::unbounded::<ViewerUpdate>();
    let budget =
        SharedCacheBudget::new(ravel_project::settings::ResolvedSettings::default().cache_budget());
    let revision_of = |project: &ProjectState, id, cx: &App| {
        project
            .document(cx)
            .get_media_asset(id)
            .expect("asset")
            .content_revision
    };
    let (id, before) = project.update(cx, |project, cx| {
        project.eval_session.update(cx, |eval, _| {
            eval.eval = Some(spawn_viewer_eval_service(FrameHooks, budget, 0, tx))
        });
        let comp = project.document(cx).root_comp.expect("root comp");
        let document =
            ravel_ui::document::add_layer(project.document(cx), comp, content_layer()).unwrap();
        project.commit_document(document, InvalidationHint::Structural, cx);
        let id = add_movie_asset(project, cx);
        project
            .persistence
            .update(cx, |p, _cx| p.saved_revision = p.revision);
        (
            id,
            project
                .eval_session
                .read(cx)
                .eval
                .as_ref()
                .unwrap()
                .latest_generation(),
        )
    });
    assert!(!project.read_with(cx, |project, cx| project.is_dirty(cx)));

    // An unrelated path touches nothing and asks for nothing.
    project.update(cx, |project, cx| {
        let elsewhere = HashSet::from([PathBuf::from("/ravel/tests/other.mov")]);
        assert!(!project.advance_changed_assets(&elsewhere, cx));
    });
    assert_eq!(
        project.read_with(cx, |project, cx| revision_of(project, id, cx)),
        0
    );

    project.update(cx, |project, cx| {
        let changed = HashSet::from([PathBuf::from(MOVIE)]);
        assert!(project.advance_changed_assets(&changed, cx));
    });
    project.read_with(cx, |project, cx| {
        assert_eq!(revision_of(project, id, cx), 1);
        assert!(!project.is_dirty(cx), "the project file did not change");
        assert!(
            project
                .eval_session
                .read(cx)
                .eval
                .as_ref()
                .unwrap()
                .latest_generation()
                > before,
            "no request went out for the new content"
        );
    });

    // One undo undoes the import, not the overwrite; the overwrite is
    // carried into the version it lands on and into redo.
    project.update(cx, |project, cx| {
        assert!(project.undo(cx));
        assert!(project.document(cx).get_media_asset(id).is_none());
        assert!(project.redo(cx));
    });
    assert_eq!(
        project.read_with(cx, |project, cx| revision_of(project, id, cx)),
        1,
        "redo restored a revision older than the file on disk"
    );
}

#[gpui::test]
fn switching_the_pixel_readout_fences_in_flight_results(cx: &mut TestAppContext) {
    assert_switch_fences_stale_results(cx, |project, cx| {
        project.set_pixel_readout(true, cx);
    });
}

#[gpui::test]
fn an_edit_batch_that_changes_nothing_records_no_undo_step(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    project.update(cx, |project, cx| {
        assert!(!project.document.read(cx).store.can_undo());
        project
            .commit_edit_ops(&[], cx)
            .expect("an empty batch applies");
        assert!(!project.document.read(cx).store.can_undo());
    });
}

/// One batch is one undo step: a composition and a layer in it, reached
/// through an alias, arrive as one step that one `undo` takes back whole.
#[gpui::test]
fn a_multi_op_edit_batch_is_one_undo_step(cx: &mut TestAppContext) {
    use ravel_core::edit::{CompRef, CompositionSettings, EditOp};
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    project.update(cx, |project, cx| {
        let original = project.document(cx).clone();
        assert!(!project.document.read(cx).store.can_undo());
        let ops = [
            EditOp::AddComposition {
                settings: CompositionSettings::fallback("Batch"),
                alias: Some("c".into()),
            },
            EditOp::AddLayer {
                comp: CompRef::Alias("c".into()),
                template: "solid".into(),
                alias: None,
            },
        ];
        project
            .commit_edit_ops(&ops, cx)
            .expect("the batch applies");
        assert_ne!(*project.document(cx), original, "the batch changed nothing");
        assert!(project.undo(cx), "the batch left no undo step");
        assert_eq!(*project.document(cx), original);
        assert!(
            !project.document.read(cx).store.can_undo(),
            "the batch took more than one step"
        );
    });
}

/// Keyframes and shell edits ride the same path: a batch that adds a layer,
/// keys its opacity and renames it is one undo step.
#[gpui::test]
fn keyframe_and_layer_edits_in_one_batch_are_one_undo_step(cx: &mut TestAppContext) {
    use ravel_core::composition::ShellProperty;
    use ravel_core::edit::{
        ChannelTarget, CompRef, CompositionSettings, EditOp, KeyInput, KeyInterpolation, LayerRef,
    };
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    project.update(cx, |project, cx| {
        let original = project.document(cx).clone();
        let comp = || CompRef::Alias("c".into());
        let layer = || LayerRef::Alias("l".into());
        let ops = [
            EditOp::AddComposition {
                settings: CompositionSettings::fallback("Batch"),
                alias: Some("c".into()),
            },
            EditOp::AddLayer {
                comp: comp(),
                template: "solid".into(),
                alias: Some("l".into()),
            },
            EditOp::SetKeyframes {
                target: ChannelTarget::Shell {
                    comp: comp(),
                    layer: layer(),
                    property: ShellProperty::Opacity,
                },
                component: 0,
                keys: vec![KeyInput {
                    frame: 0,
                    value: 0.5,
                    interpolation: KeyInterpolation::Linear,
                }],
            },
            EditOp::SetLayer {
                comp: comp(),
                layer: layer(),
                name: Some("Keyed".into()),
                start_frame: None,
                in_frame: None,
                out_frame: None,
                anchor_point: None,
                position: None,
                scale: None,
                rotation: None,
                opacity: None,
                blend_mode: None,
                parent: None,
                solo: None,
                muted: None,
                locked: None,
            },
        ];
        project
            .commit_edit_ops(&ops, cx)
            .expect("the batch applies");
        assert_ne!(*project.document(cx), original);
        assert!(project.undo(cx), "the batch left no undo step");
        assert_eq!(*project.document(cx), original);
        assert!(
            !project.document.read(cx).store.can_undo(),
            "more than one step"
        );
    });
}

/// A batch whose second operation fails is refused whole: the first one is
/// not committed and no undo step is left.
#[gpui::test]
fn a_failing_edit_batch_changes_nothing_and_records_no_undo_step(cx: &mut TestAppContext) {
    use ravel_core::edit::{CompRef, CompositionSettings, EditOp};
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    project.update(cx, |project, cx| {
        let original = project.document(cx).clone();
        let ops = [
            EditOp::AddComposition {
                settings: CompositionSettings::fallback("Doomed"),
                alias: None,
            },
            EditOp::AddLayer {
                comp: CompRef::Alias("never-defined".into()),
                template: "solid".into(),
                alias: None,
            },
        ];
        let err = project
            .commit_edit_ops(&ops, cx)
            .expect_err("the second operation must fail");
        assert_eq!(err.index, 1);
        assert_eq!(*project.document(cx), original);
        assert!(!project.document.read(cx).store.can_undo());
    });
}

/// The overlay snapshot is published with the frame it belongs to: an
/// accepted update installs its targets, a stale one changes nothing, and
/// an accepted update whose target did not return leaves no earlier value
/// behind for an overlay to paint.
#[gpui::test]
fn scoped_results_track_the_published_frame(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let overlay_node = NodeId::new(9001);
    let frame = blank_display_frame(4, 4);
    let scalar: Arc<dyn ravel_core::types::NodeData> = Arc::new(ravel_core::types::Scalar(2.0));
    let overlay_values = |cx: &App| {
        cx.try_global::<EvalResults>()
            .map(|results| {
                results
                    .values
                    .keys()
                    .map(|(_, node)| *node)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };

    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 2,
                frame: 10,
                results: vec![(NodeId::new(1), Ok(frame.clone()))],
                timings: Vec::new(),
                scoped: vec![scoped_result(overlay_node, Ok(scalar.clone()))],
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |_, cx| {
        assert_eq!(overlay_values(cx), vec![overlay_node]);
    });

    // Dropped as older than the published frame, so it must not install
    // its own targets either.
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 9,
                results: vec![(NodeId::new(1), Ok(frame.clone()))],
                timings: Vec::new(),
                scoped: vec![scoped_result(NodeId::new(9002), Ok(scalar.clone()))],
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |_, cx| {
        assert_eq!(overlay_values(cx), vec![overlay_node]);
    });

    // A target that failed contributes an `Err`, which is not a value: the
    // previous frame's result must not stand in for it.
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 3,
                frame: 11,
                results: vec![(NodeId::new(1), Ok(frame))],
                timings: Vec::new(),
                scoped: vec![scoped_result(
                    overlay_node,
                    Err(ravel_core::eval::EvalError::MissingProcessor(overlay_node)),
                )],
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |_, cx| {
        assert!(overlay_values(cx).is_empty());
    });
}

/// An overlay annotates the frame under it. When target 0 fails or is not
/// a frame the viewer shows an error or a blank, so the later targets'
/// values — however successful — describe a composition that is not on
/// screen and must not be published.
#[gpui::test]
fn scoped_results_are_withheld_when_the_frame_is_not_an_image(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let project = cx.new(ProjectState::new);
    let overlay_node = NodeId::new(9001);
    let scalar: Arc<dyn ravel_core::types::NodeData> = Arc::new(ravel_core::types::Scalar(2.0));
    let overlay_is_empty = |cx: &App| {
        cx.try_global::<EvalResults>()
            .is_none_or(|results| results.values.is_empty())
    };

    // Target 0 failed: the viewer publishes an error frame.
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 1,
                frame: 10,
                results: vec![
                    (
                        NodeId::new(1),
                        Err(ravel_core::eval::EvalError::MissingProcessor(NodeId::new(
                            1,
                        ))),
                    ),
                    (overlay_node, Ok(scalar.clone())),
                ],
                timings: Vec::new(),
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |_, cx| {
        assert!(
            matches!(
                cx.global::<crate::panels::ViewerFrame>(),
                crate::panels::ViewerFrame::Error { .. }
            ),
            "this test needs the error frame it is written against",
        );
        assert!(
            overlay_is_empty(cx),
            "an overlay result was published over an error frame",
        );
    });

    // Target 0 is not a frame at all: the viewer blanks.
    project.update(cx, |project, cx| {
        project.on_eval_update(
            ViewerUpdate::from_eval(EvalUpdate {
                generation: 2,
                frame: 11,
                results: vec![
                    (NodeId::new(1), Ok(scalar.clone())),
                    (overlay_node, Ok(scalar.clone())),
                ],
                timings: Vec::new(),
                scoped: Vec::new(),
                provisional: false,
            }),
            cx,
        );
    });
    project.read_with(cx, |_, cx| {
        assert!(
            matches!(
                cx.global::<crate::panels::ViewerFrame>(),
                crate::panels::ViewerFrame::Blank { .. }
            ),
            "this test needs the blank frame it is written against",
        );
        assert!(
            overlay_is_empty(cx),
            "an overlay result was published over a blank frame",
        );
    });
}

#[gpui::test]
fn auto_save_writes_dirty_saved_project_after_interval_elapses(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    std::fs::write(
        &settings_path,
        "[auto_save]\nenabled = true\ninterval_seconds = 15\n",
    )
    .unwrap();
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let path = dir.path().join("project.ravprj");

    // Initial manual save establishes `project_path`.
    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(!project.is_dirty(cx));
        assert_eq!(
            project.persistence_entity().read(cx).auto_save_interval(),
            Some(Duration::from_secs(15))
        );
    });

    // Make a committed edit so the project is dirty.
    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });
    project.read_with(cx, |project, cx| assert!(project.is_dirty(cx)));

    // Before the interval expires, auto-save has not run.
    cx.background_executor
        .advance_clock(Duration::from_secs(14));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| assert!(project.is_dirty(cx)));

    // Crossing the interval triggers auto-save and persists the added layer.
    cx.background_executor.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(
            !project.is_dirty(cx),
            "auto-save must clear dirty state once the archive write succeeds"
        );
    });
    let loaded = ravel_project::ProjectFile::load(&path).expect("load auto-saved project");
    let root = loaded.document.root_comp.expect("root comp");
    assert_eq!(
        loaded.document.get_composition(root).unwrap().layer_count(),
        1
    );
}

#[gpui::test]
fn auto_save_failure_emits_save_failed_event(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    std::fs::write(
        &settings_path,
        "[auto_save]\nenabled = true\ninterval_seconds = 10\n",
    )
    .unwrap();
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let recorder = record_events(&project, cx);

    let sub = dir.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let path = sub.join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();

    // Replace the parent directory with a regular file so the next write fails.
    std::fs::remove_dir_all(&sub).unwrap();
    std::fs::write(&sub, b"blocker").unwrap();

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    cx.background_executor
        .advance_clock(Duration::from_secs(10));
    cx.run_until_parked();

    assert!(
        recorder.read_with(cx, |recorder, _cx| {
            recorder.0.iter().any(
                |event| matches!(event, ProjectEvent::SaveFailed { path: failed, .. } if failed == &path),
            )
        }),
        "auto-save write failure must surface through ProjectEvent::SaveFailed"
    );
    project.read_with(cx, |project, cx| {
        assert!(
            project.is_dirty(cx),
            "failed auto-save must leave the project marked dirty"
        );
    });
}

#[gpui::test]
fn auto_save_disabled_in_settings_does_not_save(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let path = dir.path().join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();

    // Disable auto-save through the live settings path.
    cx.update(|cx| {
        crate::app_settings::update(
            crate::app_settings::SettingsScope::Global,
            |layer| layer.auto_save.enabled = Some(false),
            cx,
        );
    });
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert_eq!(
            project.persistence_entity().read(cx).auto_save_interval(),
            None
        );
    });

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    cx.background_executor
        .advance_clock(Duration::from_secs(600));
    cx.run_until_parked();

    project.read_with(cx, |project, cx| {
        assert!(
            project.is_dirty(cx),
            "disabled auto-save must not run when time elapses"
        );
    });
    let loaded = ravel_project::ProjectFile::load(&path).expect("load original project");
    let root = loaded.document.root_comp.expect("root comp");
    assert_eq!(
        loaded.document.get_composition(root).unwrap().layer_count(),
        0
    );
}

#[gpui::test]
fn auto_save_skips_uncommitted_gesture_until_committed(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    std::fs::write(
        &settings_path,
        "[auto_save]\nenabled = true\ninterval_seconds = 10\n",
    )
    .unwrap();
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let path = dir.path().join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();

    // A live mid-gesture edit must not be baked onto disk by the timer.
    let updated = project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.apply_document(doc.clone(), InvalidationHint::Structural, cx);
        doc
    });
    cx.background_executor
        .advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(
            project.is_dirty(cx),
            "uncommitted gesture must not be auto-saved mid-drag"
        );
    });

    // Once committed, the next auto-save interval persists it.
    project.update(cx, |project, cx| {
        project.commit_document(updated, InvalidationHint::Structural, cx);
    });
    cx.background_executor
        .advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(!project.is_dirty(cx));
    });
}

#[gpui::test]
fn auto_save_is_suspended_while_guard_is_held_and_resumes_on_drop(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    std::fs::write(
        &settings_path,
        "[auto_save]\nenabled = true\ninterval_seconds = 10\n",
    )
    .unwrap();
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let path = dir.path().join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
    });

    // While a suspension guard is held (e.g. unsaved-changes dialog or active
    // interactive drag), even committed dirty edits must not be auto-saved.
    let guard = project.read_with(cx, |project, cx| project.suspend_auto_save(cx));
    cx.background_executor
        .advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(
            project.is_dirty(cx),
            "auto-save must stay suspended while guard is held"
        );
    });

    drop(guard);
    cx.background_executor
        .advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    project.read_with(cx, |project, cx| {
        assert!(
            !project.is_dirty(cx),
            "auto-save must resume after suspension guard drops"
        );
    });
}

#[gpui::test]
fn auto_save_changed_during_write_suppresses_manual_warning(cx: &mut TestAppContext) {
    disable_background_eval_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.toml");
    std::fs::write(
        &settings_path,
        "[auto_save]\nenabled = true\ninterval_seconds = 10\n",
    )
    .unwrap();
    let file = crate::app_settings::read_global_settings_at(Some(settings_path));
    cx.update(|cx| crate::app_settings::install(file, cx));

    let project = cx.new(ProjectState::new);
    cx.update(|cx| cx.set_global(ProjectStateHandle(project.downgrade())));
    let recorder = record_events(&project, cx);
    let path = dir.path().join("project.ravprj");

    project.update(cx, |project, cx| {
        project.save_project_to(path.clone(), None, cx);
    });
    cx.run_until_parked();

    project.update(cx, |project, cx| {
        let comp = project.document(cx).root_comp.expect("root comp");
        let doc = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add layer");
        project.commit_document(doc, InvalidationHint::Structural, cx);
        // Enqueue an auto-save directly and mutate again before the background
        // write finishes so `spawn_save` hits `SaveEffect::ChangedDuringWrite`.
        project.maybe_auto_save(cx);
        let doc2 = ravel_ui::document::add_layer(project.document(cx), comp, content_layer())
            .expect("add second layer");
        project.commit_document(doc2, InvalidationHint::Structural, cx);
    });
    cx.run_until_parked();

    assert!(
        recorder.read_with(cx, |recorder, _cx| {
            !recorder
                .0
                .iter()
                .any(|event| matches!(event, ProjectEvent::SaveChangedDuringWrite { .. }))
        }),
        "background auto-save must not emit the manual SaveChangedDuringWrite warning"
    );
    project.read_with(cx, |project, cx| {
        assert!(
            project.is_dirty(cx),
            "edits made during auto-save must leave the project dirty for the next tick"
        );
    });
}
