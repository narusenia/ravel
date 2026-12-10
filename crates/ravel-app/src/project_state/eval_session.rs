// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Background evaluation session, compiled composition root, generation
//! fencing, and Timeline cache-band tracking.

use super::{NodeEvalTimings, ViewerDisplayState};
use crate::panels::ViewerImage;
use crate::panels::viewer::overlay::{
    EvalResultKey, EvalResults, EvalTarget, OverlayContext, OverlayRegistry, box_select_candidates,
};
use gpui::App;
use ravel_core::cache_budget::SharedCacheBudget;
use ravel_core::composition::compile::{CompileError, compile_composition};
use ravel_core::composition::{Composition, Document};
use ravel_core::eval::{EvalContext, Quality};
use ravel_core::graph::Graph;
use ravel_core::id::{CompId, NodeId};
use ravel_core::registry::NodeRegistry;
use ravel_core::runtime::{
    EvalRequest, EvalService, EvalServiceConfig, EvalUpdate, EvalWorkerHooks, InvalidationHint,
    ReadAhead, ScopedTarget,
};
use ravel_core::types::FrameBuffer;
use ravel_gpu::GpuFrameBuffer;
use ravel_i18n::t;
use ravel_nodes::DisplayFrame;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// Frames a forward jump may skip before a stateful node answers
/// provisionally: about a second of footage, the same span read-ahead fills.
pub(super) const VIEWER_SIM_JUMP_FRAMES: u64 = 24;

/// The inputs of one Timeline cache band (`CACHE-6`).
#[derive(Clone, Copy, PartialEq)]
pub(super) struct BandKey {
    pub(super) version: u64,
    pub(super) comp: CompId,
    pub(super) context: EvalContext,
}

pub(super) struct CompiledRoot {
    pub(super) graph: Graph,
    pub(super) output: NodeId,
}

/// Every node id the document can evaluate: every layer network of every
/// composition, and the subnets nested inside them.
pub(super) fn document_node_ids(document: &Document) -> HashSet<NodeId> {
    fn scan_graph(graph: &Graph, ids: &mut HashSet<NodeId>) {
        for node in graph.nodes() {
            ids.insert(node.id);
            if let Some(subnet) = &node.subnet {
                scan_graph(subnet, ids);
            }
        }
    }

    let mut ids = HashSet::new();
    for comp in document.compositions.values() {
        for layer in &comp.layers {
            scan_graph(&layer.network, &mut ids);
        }
    }
    ids
}

/// What one completed evaluation produced for the viewer.
pub(super) enum ViewerOutput {
    /// A frame, already converted to the display image.
    Image(ViewerImage),
    /// A display-encoded frame whose texture is ready for GPUI to sample
    /// without a CPU round trip.
    Gpu(GpuFrameBuffer),
    /// The output is not a displayable frame (a `Scalar`, or a frame with
    /// degenerate dimensions): the viewer blanks.
    NotAFrame,
    /// The evaluation failed; the message becomes the viewer's error overlay.
    Failed(String),
}

/// One evaluation result on its way to the UI, with the display conversion
/// already applied.
pub(crate) struct ViewerUpdate {
    pub(super) generation: u64,
    frame: u64,
    timings: Vec<(NodeId, Duration)>,
    pub(super) output: ViewerOutput,
    linear: Option<Arc<FrameBuffer>>,
    scoped_results: Vec<(EvalResultKey, Arc<dyn ravel_core::types::NodeData>)>,
    pub(super) provisional: bool,
}

fn frame_shaped(value: &dyn ravel_core::types::NodeData) -> bool {
    value.downcast_ref::<FrameBuffer>().is_some() || value.is_gpu_resident()
}

impl ViewerUpdate {
    pub(crate) fn from_eval(update: EvalUpdate) -> Self {
        let mut linear = None;
        let output = match update.results.into_iter().next() {
            Some((_, Ok(data))) => match data.downcast_ref::<DisplayFrame>() {
                Some(frame) => {
                    linear = frame.linear().cloned();
                    match frame.gpu_frame() {
                        Some(gpu) => ViewerOutput::Gpu(gpu.clone()),
                        None => match ViewerImage::from_display_frame(frame) {
                            Some(image) => ViewerOutput::Image(image),
                            None => ViewerOutput::NotAFrame,
                        },
                    }
                }
                None if frame_shaped(data.as_ref()) => {
                    ViewerOutput::Failed(t!("viewer.display_transform_failed"))
                }
                None => ViewerOutput::NotAFrame,
            },
            Some((_, Err(err))) => ViewerOutput::Failed(err.to_string()),
            None => ViewerOutput::NotAFrame,
        };
        let scoped_results = update
            .scoped
            .into_iter()
            .filter_map(|scoped| {
                scoped
                    .output
                    .ok()
                    .map(|value| ((scoped.path, scoped.node), value))
            })
            .collect();
        Self {
            generation: update.generation,
            frame: update.frame,
            timings: update.timings,
            output,
            linear,
            scoped_results,
            provisional: update.provisional,
        }
    }
}

pub(super) fn viewer_eval_config(budget: SharedCacheBudget, generation: u64) -> EvalServiceConfig {
    EvalServiceConfig {
        budget: Some(budget),
        read_ahead: Some(ReadAhead::default()),
        generation,
        sim_jump_frames: Some(VIEWER_SIM_JUMP_FRAMES),
    }
}

pub(super) fn spawn_viewer_eval_service<H: EvalWorkerHooks>(
    hooks: H,
    budget: SharedCacheBudget,
    generation: u64,
    updates: futures::channel::mpsc::UnboundedSender<ViewerUpdate>,
) -> EvalService {
    let config = viewer_eval_config(budget, generation);
    EvalService::spawn_with_config(hooks, config, move |update| {
        let _ = updates.unbounded_send(ViewerUpdate::from_eval(update));
    })
}

/// GPUI entity owning the background evaluation worker, generation fence,
/// compiled root cache, cache budget, and Timeline cache-band tracking.
///
/// Evaluation outputs are published via globals (`ViewerFrame`, `EvalResults`,
/// `NodeEvalTimings`) rather than entity notifications, so document-mirroring
/// panels never wake on frame completions.
pub struct EvalSession {
    pub(super) eval: Option<EvalService>,
    pub(super) cache_budget: SharedCacheBudget,
    pub(super) compiled: Option<CompiledRoot>,
    pub(super) pending_hint: InvalidationHint,
    pub(super) published_generation: u64,
    pub(super) published_provisional: bool,
    pub(super) published_band: Option<BandKey>,
    pub(super) structure_epoch: u64,
    pub(super) live_nodes: HashSet<NodeId>,
    pub(super) live_nodes_epoch: Option<u64>,
    pub(super) viewer_eval_requests: u64,
}

impl EvalSession {
    pub(crate) fn new(cache_budget: SharedCacheBudget) -> Self {
        Self {
            eval: None,
            cache_budget,
            compiled: None,
            pending_hint: InvalidationHint::None,
            published_generation: 0,
            published_provisional: false,
            published_band: None,
            structure_epoch: 0,
            live_nodes: HashSet::new(),
            live_nodes_epoch: None,
            viewer_eval_requests: 0,
        }
    }

    pub fn cache_budget(&self) -> &SharedCacheBudget {
        &self.cache_budget
    }

    pub fn viewer_eval_requests(&self) -> u64 {
        self.viewer_eval_requests
    }

    pub(super) fn fence_in_flight_results(&mut self) {
        if let Some(eval) = self.eval.as_ref() {
            self.fence_at(self.published_generation.max(eval.latest_generation()));
        }
    }

    pub(super) fn fence_at(&mut self, generation: u64) {
        self.published_generation = generation;
        self.published_provisional = false;
    }

    pub(super) fn clear_frame_cache(&self) {
        if let Some(eval) = self.eval.as_ref() {
            eval.frame_cache().clear();
        }
    }

    pub(super) fn clear_cache_band(&mut self, cx: &mut App) {
        self.published_band = None;
        crate::panels::clear_cache_band(cx);
    }

    pub(super) fn prune_eval_timings(&mut self, document: &Document, cx: &mut App) {
        if self.live_nodes_epoch == Some(self.structure_epoch) {
            return;
        }
        self.live_nodes = document_node_ids(document);
        self.live_nodes_epoch = Some(self.structure_epoch);

        let Some(mut timings) = cx.try_global::<NodeEvalTimings>().cloned() else {
            return;
        };
        if !timings.0.keys().any(|id| !self.live_nodes.contains(id)) {
            return;
        }
        Arc::make_mut(&mut timings.0).retain(|id, _| self.live_nodes.contains(id));
        cx.set_global(timings);
    }

    pub(super) fn compiled_root(
        &mut self,
        document: &Document,
        cx: &App,
    ) -> Result<Option<&CompiledRoot>, CompileError> {
        if self.compiled.is_none() {
            let Some(comp) = crate::panels::active_composition_in(document, cx) else {
                return Ok(None);
            };
            match compile_composition(comp, Graph::new()) {
                Ok(result) => {
                    self.compiled = Some(CompiledRoot {
                        graph: result.graph,
                        output: result.output_node,
                    });
                }
                Err(CompileError::NoActiveLayers(_)) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(self.compiled.as_ref())
    }

    pub(super) fn build_viewer_request(
        &mut self,
        document: &Document,
        registry: &Arc<NodeRegistry>,
        viewer_display: &ViewerDisplayState,
        frame: u64,
        overlays: &OverlayRegistry,
        cx: &App,
    ) -> Result<Option<EvalRequest>, CompileError> {
        let document = Arc::new(document.clone());
        let Some(comp) = crate::panels::active_composition_in(&document, cx).cloned() else {
            return Ok(None);
        };
        let ctx = viewer_eval_context(viewer_display, &comp, frame);
        let overlay_context =
            overlay_context_for_request(&document, registry, viewer_display, &comp, frame, cx);
        let Some(compiled) = self.compiled_root(&document, cx)? else {
            return Ok(None);
        };
        let graph = compiled.graph.clone();
        let output = compiled.output;
        let path = Vec::new();
        let nodes = vec![output];
        let scoped = scoped_eval_targets(
            &document,
            &ctx,
            overlays
                .eval_targets(&overlay_context)
                .into_iter()
                .chain(crate::panels::selected_node_eval_target(&document, cx))
                .collect(),
        );
        Ok(Some(EvalRequest {
            comp: Some(comp.id),
            graph,
            nodes,
            scoped,
            path,
            ctx,
            document: Some(document),
            hint: InvalidationHint::None,
        }))
    }

    pub(super) fn request_viewer_eval(
        &mut self,
        document: &Document,
        registry: &Arc<NodeRegistry>,
        viewer_display: &ViewerDisplayState,
        hint: InvalidationHint,
        cx: &mut App,
    ) {
        self.viewer_eval_requests += 1;
        let pending = std::mem::replace(&mut self.pending_hint, InvalidationHint::None);
        self.pending_hint = pending.merge(hint);

        let position = cx
            .try_global::<crate::panels::PlaybackPosition>()
            .copied()
            .unwrap_or_default();

        let request = match self.build_viewer_request(
            document,
            registry,
            viewer_display,
            position.frame,
            &OverlayRegistry::builtin(),
            cx,
        ) {
            Ok(Some(request)) => request,
            Ok(None) => {
                if let Some(eval) = self.eval.as_mut() {
                    let fence = eval.cancel_pending();
                    self.fence_at(fence);
                }
                let frame = viewer_blank(document, cx);
                cx.set_global(frame);
                cx.set_global(EvalResults::default());
                self.clear_cache_band(cx);
                return;
            }
            Err(err) => {
                tracing::error!(%err, "active composition compilation failed");
                if let Some(eval) = self.eval.as_mut() {
                    let fence = eval.cancel_pending();
                    self.fence_at(fence);
                }
                let frame = viewer_error(document, err.to_string().into(), cx);
                cx.set_global(frame);
                cx.set_global(EvalResults::default());
                self.clear_cache_band(cx);
                return;
            }
        };
        let hint = std::mem::replace(&mut self.pending_hint, InvalidationHint::None);
        if let Some(eval) = self.eval.as_mut() {
            eval.request(EvalRequest { hint, ..request });
        } else {
            self.pending_hint = hint;
            cx.set_global(EvalResults::default());
        }
    }

    pub(super) fn on_eval_update(
        &mut self,
        document: &Document,
        viewer_display: &ViewerDisplayState,
        update: ViewerUpdate,
        cx: &mut App,
    ) {
        self.prune_eval_timings(document, cx);
        if !update.timings.is_empty() {
            let mut timings = cx
                .try_global::<NodeEvalTimings>()
                .cloned()
                .unwrap_or_default();
            let has_change = update
                .timings
                .iter()
                .any(|(id, dur)| self.live_nodes.contains(id) && timings.0.get(id) != Some(dur));
            if has_change {
                let map = Arc::make_mut(&mut timings.0);
                for &(id, dur) in &update.timings {
                    if self.live_nodes.contains(&id) {
                        map.insert(id, dur);
                    }
                }
                cx.set_global(timings);
            }
        }

        let supersedes = self.published_provisional
            && !update.provisional
            && update.generation == self.published_generation;
        if update.generation < self.published_generation
            || (update.generation == self.published_generation && !supersedes)
        {
            tracing::debug!(
                generation = update.generation,
                published = self.published_generation,
                frame = update.frame,
                dropped = true,
                "viewer update dropped (older than published)"
            );
            return;
        }
        let scoped_results: HashMap<_, _> = update.scoped_results.into_iter().collect();
        let active_comp = crate::panels::active_composition_in(document, cx);
        let frame = match update.output {
            ViewerOutput::Image(image) => crate::panels::ViewerFrame::Frame {
                composition_resolution: active_comp
                    .map(|c| c.resolution)
                    .unwrap_or((image.width(), image.height())),
                image,
                linear: update.linear,
            },
            ViewerOutput::Gpu(frame) => crate::panels::ViewerFrame::GpuFrame {
                composition_resolution: active_comp
                    .map(|c| c.resolution)
                    .unwrap_or((frame.width(), frame.height())),
                frame,
                linear: update.linear,
            },
            ViewerOutput::NotAFrame => viewer_blank(document, cx),
            ViewerOutput::Failed(message) => {
                tracing::debug!(%message, "viewer evaluation failed");
                viewer_error(document, message.into(), cx)
            }
        };
        let published = match &frame {
            crate::panels::ViewerFrame::Frame { .. } => "frame",
            crate::panels::ViewerFrame::GpuFrame { .. } => "gpu-frame",
            crate::panels::ViewerFrame::Blank { .. } => "blank",
            crate::panels::ViewerFrame::Error { .. } => "error",
        };
        let scoped_results = match &frame {
            crate::panels::ViewerFrame::Frame { .. }
            | crate::panels::ViewerFrame::GpuFrame { .. } => scoped_results,
            crate::panels::ViewerFrame::Blank { .. } | crate::panels::ViewerFrame::Error { .. } => {
                HashMap::new()
            }
        };
        cx.set_global(EvalResults::new(scoped_results));
        tracing::debug!(
            generation = update.generation,
            frame = update.frame,
            published,
            "viewer frame published"
        );
        self.published_generation = update.generation;
        self.published_provisional = update.provisional;
        cx.set_global(frame);
        self.publish_cache_band(document, viewer_display, cx);
    }

    pub(super) fn publish_cache_band(
        &mut self,
        document: &Document,
        viewer_display: &ViewerDisplayState,
        cx: &mut App,
    ) {
        let Some(eval) = self.eval.as_ref() else {
            return;
        };
        let Some(comp) = crate::panels::active_composition_in(document, cx) else {
            return;
        };
        let id = comp.id;
        let context = viewer_eval_context(viewer_display, comp, 0);
        let key = BandKey {
            version: eval.frame_cache().version(),
            comp: id,
            context,
        };
        if self.published_band == Some(key) {
            return;
        }
        let ranges = eval.frame_cache().cached_ranges(id, &context);
        self.published_band = Some(key);
        crate::panels::set_cache_band(id, ranges, cx);
    }
}

pub(super) fn viewer_error(
    document: &Document,
    message: gpui::SharedString,
    cx: &App,
) -> crate::panels::ViewerFrame {
    let composition_resolution =
        crate::panels::active_composition_in(document, cx).map(|c| c.resolution);
    crate::panels::ViewerFrame::Error {
        message,
        composition_resolution,
    }
}

pub(super) fn viewer_blank(document: &Document, cx: &App) -> crate::panels::ViewerFrame {
    crate::panels::ViewerFrame::Blank {
        composition_resolution: crate::panels::active_composition_in(document, cx)
            .map(|c| c.resolution),
    }
}

pub(super) fn viewer_eval_context(
    viewer_display: &ViewerDisplayState,
    comp: &Composition,
    frame: u64,
) -> EvalContext {
    EvalContext::new(
        frame,
        comp.frame_rate,
        viewer_display
            .effective_viewer_resolution()
            .apply(comp.resolution),
    )
    .with_comp_resolution(comp.resolution)
    .with_quality(Quality::Preview)
}

pub(super) fn overlay_context_for_request(
    document: &Document,
    registry: &Arc<NodeRegistry>,
    viewer_display: &ViewerDisplayState,
    comp: &Composition,
    frame: u64,
    cx: &App,
) -> OverlayContext {
    OverlayContext {
        resolution: Some(comp.resolution),
        eval_resolution: Some(
            viewer_display
                .effective_viewer_resolution()
                .apply(comp.resolution),
        ),
        playback: cx
            .try_global::<crate::panels::PlaybackPosition>()
            .copied()
            .or(Some(crate::panels::PlaybackPosition {
                frame,
                fps: comp.frame_rate,
            })),
        document: Some(document.clone()),
        selection: cx
            .try_global::<crate::panels::SelectionState>()
            .map(|state| state.canvas().clone()),
        layer_selection: crate::panels::layer_selection(cx),
        tool: cx
            .try_global::<crate::panels::ToolState>()
            .map(|state| state.active),
        results: cx.try_global::<EvalResults>().cloned().unwrap_or_default(),
        registry: Some(registry.clone()),
        box_select: box_select_candidates(cx),
        ..OverlayContext::default()
    }
}

pub(super) fn scoped_eval_targets(
    document: &Document,
    ctx: &EvalContext,
    targets: Vec<EvalTarget>,
) -> Vec<ScopedTarget> {
    let mut scoped: Vec<ScopedTarget> = Vec::new();
    for target in targets {
        let path = target.network.segments();
        if scoped
            .iter()
            .any(|existing| existing.node == target.node && existing.path == path)
        {
            continue;
        }
        let Some(graph) = ravel_ui::document::resolve_network(document, &target.network) else {
            continue;
        };
        if graph.node(target.node).is_none() {
            continue;
        }
        let Some(layer) = document
            .get_composition(target.network.comp)
            .and_then(|comp| comp.get_layer(target.network.layer))
        else {
            continue;
        };
        let Some(local_frame) = layer.displayed_local_frame(ctx.frame) else {
            continue;
        };
        scoped.push(ScopedTarget {
            path,
            graph: graph.clone(),
            node: target.node,
            ctx: ctx.with_frame(local_frame),
        });
    }
    scoped
}
