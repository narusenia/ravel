// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Hybrid Pull + Dirty Notification DAG evaluation engine.
//!
//! The engine implements the model described in
//! `docs/specifications/architecture.md` (REQ-CORE-002), extended for the
//! layer-network model (REQ-LAYER-007):
//!
//! ```text
//! parameter change
//!     │  push: mark the node and everything downstream dirty
//!     ▼
//! output node pull request
//!     │  recursively evaluate inputs first (depth-first)
//!     ▼
//! per node:
//!     dirty == false && cache valid → return cached value
//!     dirty == true  || cache stale → run `process` → cache → clear dirty
//! ```
//!
//! Network scopes (REQ-LAYER-007/009): a node may evaluate another graph
//! (a layer's network, a subnet) through [`EvalScope::evaluate_sub`]. Each
//! such nested evaluation pushes a [`PathSegment`] onto the current path;
//! cache and dirty state are keyed by the full path (`CompId / LayerId /
//! [SubnetNodeId ...] / NodeId`), so the same inner graph evaluated through
//! different owners keeps independent results. Contexts are scoped: the
//! caller passes a rewritten [`EvalContext`] (e.g. layer-local time) which
//! only the nested evaluation sees.
//!
//! Key properties guaranteed by [`Evaluator::evaluate`]:
//!
//! * **Diamond de-duplication** — a node reached through multiple paths in a
//!   single pull is processed at most once (per-run memoization).
//! * **Cycle safety** — a cyclic graph produces [`EvalError::CycleDetected`]
//!   instead of overflowing the stack; re-entering the same network scope
//!   recursively (A → B → A through Layer Ref / PreComp) is likewise rejected.
//! * **Selective re-evaluation** — clean nodes whose inputs did not change are
//!   served from cache; only time-dependent nodes (and their downstream) are
//!   re-evaluated when the [`EvalContext`] moves in time. Nodes with animated
//!   parameters (keyframed channels, node-output bindings) count as
//!   time-dependent. What a cached value is specific to — the quantised
//!   position ([`TimeKey`]), resolution, frame rate, [`Precision`] and the
//!   bypass flag — is stated once, in `CacheIdentity`.
//! * **Bypass** — a node whose [`crate::graph::NodeMetadata::bypassed`] flag
//!   is set skips `process` and yields, per output port, the value of the
//!   first connected non-parameter input port that accepts the port's data
//!   type (single-output nodes yield the value directly, multi-output nodes
//!   a [`PortRecord`]; see [`bypass_passthrough_plan`]). Only the inputs the
//!   pass-through actually uses are pulled: unused inputs and parameter
//!   sources are never evaluated, so their failure cannot fail the bypass.
//!   A node with no type-matching connected input for some output port is
//!   processed normally — bypass is ignored, never an error. The flag is
//!   part of cache validity, so toggling it recomputes the node even when
//!   no invalidation reached the evaluator.

use crate::animation::channel::{AnimationChannel, ChannelSource};
use crate::cache_budget::{SharedCacheBudget, Tier};
use crate::composition::compile::NodeRole;
use crate::composition::{Document, Layer};
use crate::graph::{Graph, Node, ParameterValue};
use crate::id::{CompId, InputPortIndex, LayerId, NodeId, OutputPortIndex};
use crate::network;
use crate::runtime::ShellScope;
use crate::types::{FrameRate, NodeData, PortRecord, Scalar};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use thiserror::Error;

mod sim;
use sim::SimCache;
pub use sim::{
    SimInputs, SimState, SimStepper, StatefulAdapter, StatefulProcessor, stateful_processor,
};

/// Maximum number of recursively pulled nodes (including parameter-source
/// bindings) in one evaluation branch. Returning an error at this boundary
/// keeps malformed or adversarial graphs from overflowing the process stack.
pub const MAX_EVALUATION_DEPTH: usize = 256;

/// Stack size of every thread that runs an [`Evaluator`] in production
/// (`EvalService` and `RenderQueue` workers).
///
/// [`MAX_EVALUATION_DEPTH`] only bounds the recursion; whether that bound fits
/// depends on the stack under it. A pull costs roughly 1–2 KiB of stack per
/// level with a trivial processor (measured: 256 levels overflow 256 KiB and
/// fit 512 KiB, debug and release alike), so the platform's 2 MiB default
/// leaves little room for processors with large frames. The size is a
/// reservation — pages are committed as they are touched on every platform
/// Rust supports — so a generous figure costs address space, not memory.
pub const EVAL_THREAD_STACK_SIZE: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
struct ResolveBudget {
    owner: NodeId,
    depth: usize,
}

impl ResolveBudget {
    fn deeper(self) -> Self {
        Self {
            depth: self.depth + 1,
            ..self
        }
    }
}

struct ResolveOptions<'a> {
    skip: &'a dyn Fn(&str) -> bool,
    budget: ResolveBudget,
}

// ===========================================================================
// Errors
// ===========================================================================

/// Structured recoverable errors a [`NodeProcessor::process`] can return
/// inside its `anyhow::Error` (`SWEEP-5-06`, `MED-MED-13`).
///
/// Keeping [`NodeProcessor::process`]'s signature as `anyhow::Result`
/// preserves every built-in and plugin processor while allowing callers
/// (GPU fallback, offline media reporting, CLI/MCP diagnostics) to branch on
/// concrete failure classes through [`EvalError::processor_error`].
#[derive(Debug, Error)]
pub enum ProcessorError {
    /// GPU memory allocation or dispatch failed due to out-of-memory.
    #[error("GPU out of memory: {detail}")]
    GpuOutOfMemory { detail: String },

    /// A referenced media asset or backing file is missing or unreadable.
    #[error("media unavailable ({asset}): {detail}")]
    MissingMedia { asset: String, detail: String },

    /// One or more parameter values or input combinations are invalid.
    #[error("invalid parameter {param:?}: {detail}")]
    InvalidParameter { param: String, detail: String },
}

/// Errors that can occur while evaluating the node graph.
#[derive(Debug, Error)]
pub enum EvalError {
    /// A cycle was encountered during the recursive pull.
    #[error("cycle detected during evaluation at node {0}")]
    CycleDetected(NodeId),

    #[error("evaluation depth exceeded the limit of {limit} at node {node}")]
    DepthLimitExceeded { node: NodeId, limit: usize },

    /// No processor was registered for a node that needed evaluation.
    #[error("no processor registered for node {0}")]
    MissingProcessor(NodeId),

    /// The requested node does not exist in the graph.
    #[error("node {0} not found in graph")]
    NodeNotFound(NodeId),

    /// A node's [`NodeProcessor::process`] returned an error.
    #[error("processing failed for node {node}: {source}")]
    ProcessFailed {
        node: NodeId,
        #[source]
        source: anyhow::Error,
    },

    /// A read-ahead evaluation gave way to interactive work before running
    /// `node` (`CACHE-9`). Not a failure: the frames already computed stay
    /// cached and the request is simply not answered.
    #[error("evaluation cancelled before node {0}")]
    Cancelled(NodeId),
}

impl EvalError {
    /// Whether this error is a read-ahead cancellation, **including one that
    /// travelled up through a nested evaluation**.
    ///
    /// `comp.network`, `subnet` and `layer.ref` run their inner graph from
    /// inside `process()` and propagate its error with `?`, so the evaluator
    /// wraps a nested [`EvalError::Cancelled`] in
    /// [`EvalError::ProcessFailed`]. Matching only the outer variant would
    /// report an interrupted read-ahead as a failed evaluation.
    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Cancelled(_) => true,
            Self::ProcessFailed { source, .. } => source
                .downcast_ref::<EvalError>()
                .is_some_and(EvalError::is_cancelled),
            _ => false,
        }
    }

    /// Walks nested [`EvalError::ProcessFailed`] frames (from `comp.network`,
    /// `subnet`, `layer.ref`) and returns the innermost structured
    /// [`ProcessorError`], if the failing processor emitted one
    /// (`SWEEP-5-06`, `MED-MED-13`).
    pub fn processor_error(&self) -> Option<&ProcessorError> {
        match self {
            Self::ProcessFailed { source, .. } => {
                if let Some(inner) = source.downcast_ref::<EvalError>() {
                    return inner.processor_error();
                }
                source.downcast_ref::<ProcessorError>()
            }
            _ => None,
        }
    }

    /// Formats this error with the full cause chain and with node IDs resolved
    /// to human-readable layer names and node type keys from `doc`
    /// (`SWEEP-5-06`, `MED-CORE-14`).
    pub fn describe_in_document(
        &self,
        doc: &Document,
        comp: Option<&crate::composition::Composition>,
        compiled: Option<&Graph>,
    ) -> String {
        let mut scopes: Vec<String> = Vec::new();
        let mut current = self;
        let mut current_graph: Option<&Graph> = compiled;

        loop {
            match current {
                Self::ProcessFailed { node, source } => {
                    // Synthetic shell node (comp.network / transform / opacity / matte / merge).
                    if let Some((comp_id, layer_id, role)) =
                        crate::composition::compile::decode_deterministic_node_id(*node)
                        && let Some(layer) = doc
                            .get_composition(comp_id)
                            .map(Arc::as_ref)
                            .or_else(|| comp.filter(|c| c.id == comp_id))
                            .and_then(|c| c.get_layer(layer_id))
                    {
                        if let Some(inner) = source.downcast_ref::<EvalError>() {
                            let scope = if role == crate::composition::compile::NodeRole::Network {
                                format!("layer {:?}", layer.name)
                            } else {
                                format!("layer {:?} [{role:?}]", layer.name)
                            };
                            scopes.push(scope);
                            current = inner;
                            current_graph = Some(&layer.network);
                            continue;
                        }
                        let prefix = join_scopes(&scopes);
                        return format!(
                            "{prefix}layer {:?} [{role:?}] ({node}): {source:#}",
                            layer.name
                        );
                    }

                    // Regular node inside the active graph (or searched across the document).
                    let resolved = resolve_node_in_doc(*node, current_graph, doc, comp);
                    if let Some(inner) = source.downcast_ref::<EvalError>() {
                        if let Some((layer_name, found)) = resolved {
                            if let Some(name) = layer_name {
                                let tag = format!("layer {name:?}");
                                if scopes.last().is_none_or(|last| last != &tag) {
                                    scopes.push(tag);
                                }
                            }
                            if let Some(sub) = found.subnet.as_deref() {
                                scopes.push(format!("subnet {}", format_node_identity(found)));
                                current_graph = Some(sub);
                            } else {
                                scopes.push(format!("node {}", format_node_identity(found)));
                                current_graph = None;
                            }
                        } else {
                            scopes.push(format!("node {node}"));
                            current_graph = None;
                        }
                        current = inner;
                        continue;
                    }

                    if let Some((layer_name, found)) = resolved {
                        if let Some(name) = layer_name {
                            let tag = format!("layer {name:?}");
                            if scopes.last().is_none_or(|last| last != &tag) {
                                scopes.push(tag);
                            }
                        }
                        let prefix = join_scopes(&scopes);
                        return format!("{prefix}node {}: {source:#}", format_node_identity(found));
                    }

                    let prefix = join_scopes(&scopes);
                    return format!("{prefix}processing failed for node {node}: {source:#}");
                }
                Self::CycleDetected(node)
                | Self::DepthLimitExceeded { node, .. }
                | Self::MissingProcessor(node)
                | Self::NodeNotFound(node)
                | Self::Cancelled(node) => {
                    if let Some((layer_name, found)) =
                        resolve_node_in_doc(*node, current_graph, doc, comp)
                    {
                        if let Some(name) = layer_name {
                            let tag = format!("layer {name:?}");
                            if scopes.last().is_none_or(|last| last != &tag) {
                                scopes.push(tag);
                            }
                        }
                        let prefix = join_scopes(&scopes);
                        return format!("{prefix}{current} [{}]", format_node_identity(found));
                    }
                    let prefix = join_scopes(&scopes);
                    return format!("{prefix}{current}");
                }
            }
        }
    }
}

fn join_scopes(scopes: &[String]) -> String {
    if scopes.is_empty() {
        String::new()
    } else {
        format!("{}, ", scopes.join(", "))
    }
}

fn format_node_identity(node: &Node) -> String {
    match node.metadata.label.as_deref() {
        Some(label) if !label.is_empty() && label != node.type_key => {
            format!("{label:?} [{}] ({})", node.type_key, node.id)
        }
        _ => format!("{} ({})", node.type_key, node.id),
    }
}

fn find_node_recursive(graph: &Graph, id: NodeId) -> Option<&Node> {
    if let Some(node) = graph.node(id) {
        return Some(node);
    }
    for node in graph.nodes() {
        if let Some(sub) = node.subnet.as_deref()
            && let Some(found) = find_node_recursive(sub, id)
        {
            return Some(found);
        }
    }
    None
}

fn resolve_node_in_doc<'a>(
    id: NodeId,
    current_graph: Option<&'a Graph>,
    doc: &'a Document,
    comp: Option<&'a crate::composition::Composition>,
) -> Option<(Option<&'a str>, &'a Node)> {
    if let Some(graph) = current_graph
        && let Some(node) = find_node_recursive(graph, id)
    {
        return Some((None, node));
    }
    if let Some(c) = comp {
        for layer in &c.layers {
            if let Some(node) = find_node_recursive(&layer.network, id) {
                return Some((Some(layer.name.as_str()), node));
            }
        }
    }
    for c in doc.compositions.values() {
        for layer in &c.layers {
            if let Some(node) = find_node_recursive(&layer.network, id) {
                return Some((Some(layer.name.as_str()), node));
            }
        }
    }
    None
}

// ===========================================================================
// Cache identity axes: TimeKey / Precision
// ===========================================================================

/// A frame position quantised to 1/[`TimeKey::SUBFRAME_SCALE`] of a frame.
///
/// The same instant is reached by different arithmetic routes — `frame / fps`,
/// a shutter offset around a centre time, a time remap — which agree to within
/// a few ULP but not bit-exactly. Keying the cache on raw `f64` bits would turn
/// that into a silent full miss with no way to trace it, so every route is
/// quantised through [`TimeKey::from_frame_position`], the single rounding site
/// in the engine.
///
/// The quantum is chosen so the collision condition can be *stated*, not so
/// that collisions are impossible: 1/4096 frame is exactly one motion-blur
/// sample interval at the smallest useful shutter angle (11.25° = 1/32 frame)
/// with 128 samples, and 128 ticks apart in the 360° / 32 samples case.
/// `M7-output-layer/motion-blur.md`'s sample-count clamp reads [`TimeKey::SUBFRAME_SCALE`]
/// to warn when a requested interval would fall below one tick instead of
/// silently collapsing the samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeKey(i64);

impl TimeKey {
    /// Ticks per frame. One tick is the finest distinguishable sub-frame
    /// position.
    pub const SUBFRAME_SCALE: f64 = 4096.0;

    /// The key of a value that does not depend on time at all.
    ///
    /// Time-independent nodes (constants, static generators) carry this so
    /// their cached value keeps being served across frames.
    pub const TIMELESS: TimeKey = TimeKey(i64::MIN);

    /// Quantise a continuous frame position (see
    /// [`EvalContext::sample_frame`]).
    ///
    /// Rounding is half-away-from-zero and happens only here, so two routes
    /// that compute the same position differently land on the same tick.
    /// A non-finite or out-of-range position saturates (`NaN` → tick 0) and
    /// is kept off [`TimeKey::TIMELESS`], which no real position may claim.
    pub fn from_frame_position(frames: f64) -> Self {
        let ticks = (frames * Self::SUBFRAME_SCALE).round() as i64;
        TimeKey(ticks.max(i64::MIN + 1))
    }

    /// The quantised position in ticks. [`TimeKey::TIMELESS`] has no frame
    /// position and yields `i64::MIN`.
    pub fn ticks(self) -> i64 {
        self.0
    }

    /// The quantised position back in frames — the inverse of
    /// [`from_frame_position`](Self::from_frame_position), lossy by exactly the
    /// quantum it applied.
    ///
    /// A value read at this position instead of the raw one is a value the
    /// cache can serve: two requests that share a tick share the answer. That
    /// matters for anything **discrete**, where a sub-tick difference is a
    /// different value rather than an imperceptibly different one (see
    /// `materialize_params`). Meaningless for [`TimeKey::TIMELESS`], which
    /// names no position.
    pub fn frame_position(self) -> f64 {
        self.0 as f64 / Self::SUBFRAME_SCALE
    }

    /// Whether this is the time-independent key.
    pub fn is_timeless(self) -> bool {
        self == Self::TIMELESS
    }
}

/// Storage precision of a cached value, ordered `U8 < F16 < F32`.
///
/// The one cache-identity axis compared by order instead of equality: a stored
/// entry serves a request whose floor it meets or exceeds, because handing a
/// higher-precision value to a lower requirement is lossless and needs no
/// conversion. The reverse misses, which is what keeps an export from picking
/// up a reduced preview entry (`M3-responsiveness/cache.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Precision {
    /// 8-bit unsigned normalised.
    U8,
    /// 16-bit float.
    F16,
    /// 32-bit float — the working precision of every pixel operation.
    #[default]
    F32,
}

/// How much work an evaluation is allowed to spend on the same picture.
///
/// The sample-count axis: motion blur (and later effects that trade samples
/// for speed) reads it to decide how many shutter samples to integrate. It is
/// **orthogonal to resolution** — the viewer's `ViewerResolution` factor scales
/// `EvalContext::resolution`, and either factor combines with either stage.
///
/// Unlike [`Precision`] this axis has **no order and no downgrade**. A picture
/// built from two shutter samples is not "the same frame, coarser": it is a
/// different image, so a [`Quality::Preview`] entry may never answer a
/// [`Quality::Final`] request and a `Final` entry may never answer a `Preview`
/// one either. Deriving `PartialOrd` would make that mistake expressible, so
/// this type deliberately does not — the only comparison the cache can write
/// is equality. For the same reason the axis is excluded from any future
/// approximate-hit scheme (`M3-responsiveness/cache.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Quality {
    /// Interactive preview: the fewest samples that still shows the effect.
    Preview,
    /// Full quality, as delivered to an export. The default, so a path that
    /// never mentions quality cannot silently ship a preview-grade picture.
    #[default]
    Final,
}

// ===========================================================================
// EvalContext
// ===========================================================================

/// Per-evaluation context describing the point in time being rendered and the
/// target output configuration.
///
/// Internal processing is always 32-bit float with no artificial resolution or
/// frame-rate limits (REQ-CORE-009); `resolution` is therefore an unconstrained
/// `(u32, u32)`. Geometry coordinates are expressed relative to
/// `comp_resolution` and scaled to the output canvas by pixel-producing nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EvalContext {
    /// Frame index being evaluated (0-based).
    pub frame: u64,
    /// Time of `frame` in seconds (`frame / fps`).
    pub time: f64,
    /// Frame rate of the timeline being evaluated.
    pub fps: FrameRate,
    /// Target output resolution in pixels (`width`, `height`).
    pub resolution: (u32, u32),
    /// Composition-space resolution used as the geometry coordinate basis.
    pub comp_resolution: (u32, u32),
    /// Lowest storage precision this evaluation accepts.
    ///
    /// Requests declare a floor; a cached entry records the floor it was
    /// produced under and is reused only when that guarantee still covers the
    /// request (see [`Precision`]). Preview paths may lower it; an export
    /// leaves it at [`Precision::F32`] so it can never be served a reduced
    /// entry. The default is [`Precision::F32`].
    pub min_precision: Precision,
    /// Quality stage this evaluation is produced for.
    ///
    /// Interactive paths lower it to [`Quality::Preview`]; everything else —
    /// an export above all — leaves it at the default [`Quality::Final`].
    /// Matched by equality in the cache and never downgraded (see
    /// [`Quality`]).
    pub quality: Quality,
}

impl EvalContext {
    /// Build a context for `frame`, deriving `time` from `fps`.
    pub fn new(frame: u64, fps: FrameRate, resolution: (u32, u32)) -> Self {
        let time = frame as f64 / fps.as_f64();
        Self {
            frame,
            time,
            fps,
            resolution,
            comp_resolution: resolution,
            min_precision: Precision::F32,
            quality: Quality::Final,
        }
    }

    /// This context moved to `frame`, with `time` re-derived from `fps`.
    pub fn at_frame(&self, frame: u64) -> Self {
        Self {
            frame,
            time: frame as f64 / self.fps.as_f64(),
            ..*self
        }
    }

    /// Use `comp_resolution` as the coordinate basis for this evaluation.
    pub fn with_comp_resolution(mut self, comp_resolution: (u32, u32)) -> Self {
        self.comp_resolution = comp_resolution;
        self
    }

    /// Accept cached values stored at `min_precision` or above.
    pub fn with_min_precision(mut self, min_precision: Precision) -> Self {
        self.min_precision = min_precision;
        self
    }

    /// Evaluate for `quality`. Values produced under one stage are never
    /// served to the other (see [`Quality`]).
    pub fn with_quality(mut self, quality: Quality) -> Self {
        self.quality = quality;
        self
    }

    /// The same context moved to `frame`, on the frame grid.
    ///
    /// Every other axis — resolution, coordinate basis, precision floor,
    /// quality — is carried over unchanged, which is what makes a frame
    /// produced from it answer the request the playhead will make when it
    /// arrives there. Any sub-frame offset is dropped: a playhead lands on
    /// the grid, so `time` is re-derived from `frame` exactly as
    /// [`EvalContext::new`] does.
    pub fn with_frame(mut self, frame: u64) -> Self {
        self.frame = frame;
        self.time = frame as f64 / self.fps.as_f64();
        self
    }

    /// Continuous frame position for sampling animation channels.
    ///
    /// Keyframes are anchored to integer frames, but a context may sit between
    /// them: motion blur evaluates a shutter interval and time remapping maps
    /// onto fractional source frames. `frame` stays the integer index used for
    /// keyframe editing and the UI, while `time` carries the continuous
    /// position.
    ///
    /// Expressed as the integer frame plus the sub-frame offset implied by
    /// `time`, so a context that sits exactly on the frame grid returns
    /// `frame` bit-exactly whatever the frame rate (30000/1001 included).
    pub fn sample_frame(&self) -> f64 {
        let fps = self.fps.as_f64();
        let frame_time = self.frame as f64 / fps;
        self.frame as f64 + (self.time - frame_time) * fps
    }

    /// Scale factor from composition space to the output canvas, per axis.
    /// Composition-space geometry (shell transforms, shape coordinates) is
    /// multiplied by this when it produces pixels; `1.0` when the canvas is
    /// the composition itself, which is the case for every UI-side context.
    pub fn comp_to_canvas_scale(&self) -> (f64, f64) {
        (
            self.resolution.0 as f64 / self.comp_resolution.0 as f64,
            self.resolution.1 as f64 / self.comp_resolution.1 as f64,
        )
    }
}

// ===========================================================================
// PathSegment / NodeKey
// ===========================================================================

/// One segment of a network ownership path.
///
/// The full path (`CompId / LayerId / [SubnetNodeId ...]`) identifies which
/// network instance an evaluated node belongs to (REQ-LAYER-009); combined
/// with the node id it forms the cache/dirty key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathSegment {
    /// A layer's owned network.
    Layer(CompId, LayerId),
    /// A subnet node's inner graph (id of the subnet node in its parent
    /// graph, REQ-LAYER-003).
    Subnet(NodeId),
    /// A nested composition. Reserved for PreComp (v2).
    Comp(CompId),
    /// The `i`th evaluation of an iteration node.
    Iteration(NodeId, u32),
    /// Evaluation beneath a time-shift node, identified by the shifted frame.
    ///
    /// This segment is reserved for time remapping. Motion blur samples
    /// sequentially and does not use it, nor does a layer shell's `time_remap`,
    /// which places the entire layer at one time.
    TimeShift(NodeId, u64),
}

/// An ownership path interned by a single [`Evaluator`].
///
/// Stands in for a `Vec<PathSegment>` everywhere the evaluator keys something
/// by scope. A `PathId` is only meaningful against the interner that issued
/// it, which is why it is **private to this module and never leaves the
/// evaluator**: the lifetime of the interner is the whole argument for the id
/// being a valid name for a path, and handing one out would leave that
/// argument behind.
///
/// `PathId(0)` is always the root path (see [`PathInterner::default`]), so the
/// derived `Default` of both this and [`Evaluator`] start at the root scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct PathId(u32);

/// The root (empty) path, interned by construction.
const ROOT_PATH: PathId = PathId(0);

/// How many `TimeShift` scopes one owner node keeps cached at once; the rest
/// are evicted least recently entered first (see [`PathInterner`]).
const MAX_TIME_SHIFT_SCOPES_PER_OWNER: usize = 64;

/// `Vec<PathSegment>` ⇆ [`PathId`], one table per evaluator.
///
/// Node visits used to key the cache, the dirty set, the in-flight run map
/// and the visiting set by a full `Vec<PathSegment>`, so each visit paid
/// three or four heap allocations and hashed the whole path every time.
/// Interning moves that cost to scope entry — once per network, not once per
/// node — and leaves the hot keys `Copy`.
///
/// # Growth
///
/// Ids are not reused while anything may still name them: a path stays
/// interned even after its scope's caches are dropped, because a live
/// `NodeKey` elsewhere may still name it. The table is therefore bounded by
/// the number of *distinct* scopes an evaluator has entered, which the
/// document's structure bounds in turn — layers and subnets are finite, and
/// `Iteration` is bounded by the iteration count.
/// [`Evaluator::invalidate_all`] resets it.
///
/// `PathSegment::TimeShift` carries a frame number, so scrubbing would grow
/// the table without bound. The evaluator therefore keeps at most
/// [`MAX_TIME_SHIFT_SCOPES_PER_OWNER`] shift scopes per owner node
/// (least recently entered goes first). An evicted scope is *retired*, not
/// freed on the spot: the pull that evicted it may still hold `NodeKey`s
/// naming its ids. At the start of the next top-level pull nothing is in
/// flight, so [`Evaluator::release_retired_scopes`] drops the scope's cache
/// entries and state and hands its ids back through [`PathInterner::release`]
/// for reuse. Live entries and table size are thus bounded by
/// `owners × cap` (plus what one pull enters), whatever frames are scrubbed.
struct PathInterner {
    /// [`PathId`] → the segments it names, indexed by `PathId.0`. `None` is
    /// a released slot waiting in `free`.
    paths: Vec<Option<Vec<PathSegment>>>,
    /// Released ids, reused by [`Self::intern`] before the table grows.
    free: Vec<PathId>,
    /// The reverse direction, so re-entering a scope reuses its id.
    ids: HashMap<Vec<PathSegment>, PathId>,
    /// Strict prefix → every live interned descendant [`PathId`] strictly
    /// deeper than that prefix.
    ///
    /// Keeps scope invalidation (`invalidate_changed_bindings`,
    /// `invalidate_scope`) proportional to the affected scope's own
    /// descendants instead of scanning every interned path (`MED-CORE-20`).
    by_prefix: HashMap<Vec<PathSegment>, HashSet<PathId>>,
}

impl Default for PathInterner {
    /// Seeded with the root path, so [`ROOT_PATH`] is valid immediately.
    fn default() -> Self {
        let mut ids = HashMap::new();
        ids.insert(Vec::new(), ROOT_PATH);
        Self {
            paths: vec![Some(Vec::new())],
            free: Vec::new(),
            ids,
            by_prefix: HashMap::new(),
        }
    }
}

impl PathInterner {
    /// The id of `path`, assigning one if this is the first time it is seen.
    ///
    /// The only place a path is cloned; every later use of the same scope is
    /// a hash of the path and nothing more.
    fn intern(&mut self, path: &[PathSegment]) -> PathId {
        if let Some(id) = self.ids.get(path) {
            return *id;
        }
        let owned = path.to_vec();
        let id = if let Some(id) = self.free.pop() {
            self.paths[id.0 as usize] = Some(owned.clone());
            id
        } else {
            self.paths.push(Some(owned.clone()));
            PathId(u32::try_from(self.paths.len() - 1).expect("path count fits in u32"))
        };
        for prefix_len in 0..owned.len() {
            self.by_prefix
                .entry(owned[..prefix_len].to_vec())
                .or_default()
                .insert(id);
        }
        self.ids.insert(owned, id);
        id
    }

    /// Give `released` back for reuse. The caller must have dropped every
    /// key and record that names them, and no pull may be in flight.
    fn release(&mut self, released: &HashSet<PathId>) {
        for id in released {
            if let Some(path) = self.paths[id.0 as usize].take() {
                for prefix_len in 0..path.len() {
                    if let Some(descendants) = self.by_prefix.get_mut(&path[..prefix_len]) {
                        descendants.remove(id);
                        if descendants.is_empty() {
                            self.by_prefix.remove(&path[..prefix_len]);
                        }
                    }
                }
                self.ids.remove(&path);
                self.free.push(*id);
            }
        }
    }

    /// The segments `id` names.
    ///
    /// Panics on an id this interner did not issue, which is unreachable:
    /// ids never leave the evaluator, and a released id is no longer named.
    fn path(&self, id: PathId) -> &[PathSegment] {
        self.paths[id.0 as usize]
            .as_deref()
            .expect("path id is live")
    }

    /// The id `path` already has, if it has one. Never assigns.
    ///
    /// Lets a read-only caller ask about a path without interning it as a
    /// side effect.
    fn id_of(&self, path: &[PathSegment]) -> Option<PathId> {
        self.ids.get(path).copied()
    }

    /// Every live interned path strictly deeper than `prefix`.
    fn strict_descendants(&self, prefix: &[PathSegment]) -> Option<&HashSet<PathId>> {
        self.by_prefix.get(prefix)
    }

    /// The ids of every interned path that starts with `prefix`.
    ///
    /// Uses [`Self::by_prefix`] so lookup costs `O(descendants)` rather than
    /// scanning every interned path.
    fn ids_under(&self, prefix: &[PathSegment]) -> HashSet<PathId> {
        let mut out = HashSet::new();
        if let Some(id) = self.ids.get(prefix) {
            out.insert(*id);
        }
        if let Some(descendants) = self.by_prefix.get(prefix) {
            out.extend(descendants.iter().copied());
        }
        out
    }

    /// [`Self::ids_under`] for several prefixes without scanning unrelated paths.
    fn ids_under_any(&self, prefixes: &[&[PathSegment]]) -> HashSet<PathId> {
        let mut out = HashSet::new();
        for prefix in prefixes {
            if let Some(id) = self.ids.get(*prefix) {
                out.insert(*id);
            }
            if let Some(descendants) = self.by_prefix.get(*prefix) {
                out.extend(descendants.iter().copied());
            }
        }
        out
    }

    /// Forget every path, keeping only the root.
    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Cache/dirty key: a node id qualified by its ownership path.
///
/// `Copy`, and two `u32`-sized fields wide, because it is constructed and
/// hashed several times per node visit — see [`PathId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct NodeKey {
    path: PathId,
    node: NodeId,
}

/// The named values of a scope's [`Bindings`].
pub type BindingValues = Vec<(String, Arc<dyn NodeData>)>;

/// Named input bindings offered to a nested scope's interface node
/// (e.g. the `source` frame of an adjustment layer's `net.in`).
///
/// A binding is a value **and, optionally, a way to produce it again at another
/// frame** ([`Rebind`]). The values are materialised at the frame the scope was
/// entered at; a scope reached through a time shift
/// ([`EvalScope::evaluate_time_shifted`]) must not read them, because they are
/// the wrong frame's — it asks [`EvalScope::bindings_at`], which re-pulls them
/// in the scope that produced them. Producers that attach no [`Rebind`] (a
/// `layer.ref`, which binds nothing) keep the plain "carried over" behaviour.
#[derive(Clone, Default)]
pub struct Bindings {
    values: BindingValues,
    source: Option<BindingSource>,
}

impl Bindings {
    /// Plain values, with no way to produce them at another frame.
    pub fn new(values: BindingValues) -> Self {
        Self {
            values,
            source: None,
        }
    }

    /// `values`, produced for the scope entry's frame by something that can
    /// produce them again for any other one.
    pub fn rebindable(values: BindingValues, rebind: Arc<dyn Rebind>) -> Self {
        Self {
            values,
            source: Some(BindingSource {
                rebind,
                anchor: None,
                at: None,
            }),
        }
    }

    /// The named values.
    pub fn values(&self) -> &[(String, Arc<dyn NodeData>)] {
        &self.values
    }

    /// Whether these bindings can be produced at another frame.
    pub fn is_rebindable(&self) -> bool {
        self.source.is_some()
    }
}

impl From<BindingValues> for Bindings {
    fn from(values: BindingValues) -> Self {
        Self::new(values)
    }
}

/// How a scope's bindings are produced again at another frame.
///
/// Implemented by the processor that opens the scope. [`Self::rebind`] runs
/// **in the scope that opened it** — the evaluator positions itself on the
/// producer's node, graph and path first — with `at` in the *inner* scope's
/// time domain (the context a shifted pull of the inner scope carries). A
/// producer whose inner time is not its outer time (a layer network) maps `at`
/// back itself. Pull what it needs through [`EvalScope::process_args_at`] and
/// build the values with the same function it used the first time, so there is
/// one rule for both.
pub trait Rebind: Send + Sync {
    /// The values for `at`.
    fn rebind(
        &self,
        scope: &mut dyn EvalScope,
        at: &EvalContext,
    ) -> Result<BindingValues, EvalError>;
}

/// What a node's `process` is given, produced for an arbitrary frame
/// ([`EvalScope::process_args_at`]).
pub struct ProcessArgs {
    /// The node being processed.
    pub node: Arc<Node>,
    /// One slot per declared input port; parameter ports are stripped.
    pub inputs: Vec<Option<Arc<dyn NodeData>>>,
    /// Parameters resolved for the frame.
    pub params: ResolvedParams,
}

#[derive(Clone)]
struct BindingSource {
    rebind: Arc<dyn Rebind>,
    /// Where the producer sits on the evaluation stacks. Set when the scope is
    /// first entered and carried by every shifted copy.
    anchor: Option<Anchor>,
    /// The `(frame, time bits)` the values were produced for.
    at: Option<(u64, u64)>,
}

/// The depth of each evaluation stack at the moment a scope was opened by its
/// producer: enough to stand where the producer stood and pull again.
///
/// Stacks are strictly LIFO and a binding lives above its producer, so these
/// lengths name live entries for as long as the bindings are reachable.
#[derive(Clone, Copy)]
struct Anchor {
    path_len: usize,
    active_len: usize,
    bindings_len: usize,
    processing_len: usize,
    path_id: PathId,
}

/// Binding names whose value is not the same `Arc` in `old` and `new`,
/// including names present in only one of the two.
///
/// The single place binding identity is decided. Both consumers read this
/// result: scoped invalidation drops what the named ports reach, and the
/// interface node's per-port freshness reports only the named ports as new
/// (`CacheMiss::BindingsChanged`). An empty result means the scope may reuse
/// everything it cached.
///
/// Identity is pointer equality, so the answer is conservative in the safe
/// direction: an unchanged value rebuilt into a fresh `Arc` counts as
/// changed, a changed value never counts as unchanged.
fn binding_delta(
    old: &[(String, Arc<dyn NodeData>)],
    new: &[(String, Arc<dyn NodeData>)],
) -> Vec<String> {
    let mut changed: Vec<String> = Vec::new();
    for (name, value) in new {
        let same = old
            .iter()
            .find(|(n, _)| n == name)
            .is_some_and(|(_, previous)| Arc::ptr_eq(previous, value));
        if !same {
            changed.push(name.clone());
        }
    }
    for (name, _) in old {
        if !new.iter().any(|(n, _)| n == name) {
            changed.push(name.clone());
        }
    }
    changed
}

/// The node of the enclosing graph that owns the scope `segment` opens, if
/// the segment names one.
fn scope_owner_node(segment: &PathSegment) -> Option<NodeId> {
    match segment {
        PathSegment::Subnet(node)
        | PathSegment::Iteration(node, _)
        | PathSegment::TimeShift(node, _) => Some(*node),
        PathSegment::Layer(_, _) | PathSegment::Comp(_) => None,
    }
}

/// Output-port indices of `node` whose value comes from one of the bindings
/// in `changed`.
fn rebound_output_ports(node: &Node, changed: &[String]) -> Vec<usize> {
    if changed.is_empty() {
        return Vec::new();
    }
    node.outputs
        .iter()
        .enumerate()
        .filter(|(_, port)| changed.contains(&port.name))
        .map(|(index, _)| index)
        .collect()
}

// ===========================================================================
// ResolvedParams
// ===========================================================================

/// A parameter value after evaluation-time resolution (REQ-LAYER-004).
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Str(String),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    /// Path control points pass through unresolved (constant-only in v1).
    PathPoints(Vec<crate::graph::PathPoint>),
    /// A scalar transfer curve passes through unresolved: the curve's own
    /// shape is not animatable in v1, and no wire type carries one.
    Curve(crate::param_curve::CurveParam),
    /// A colour ramp passes through unresolved, for the same reasons a curve
    /// does.
    Ramp(crate::param_ramp::RampParam),
}

/// Per-frame parameter values passed to [`NodeProcessor::process`].
///
/// Built by the evaluator from the node's [`ParameterValue`]s at each
/// `process` call: constants pass through, channels are sampled at the
/// current frame, and `NodeOutput` sources are pulled from the graph.
/// Processors therefore never capture parameter values at construction.
#[derive(Clone, Debug, Default)]
pub struct ResolvedParams {
    /// Sorted by key so lookups use binary search (`O(log P)`) and inline
    /// `SmolStr` avoids per-parameter key heap allocations (`LOW-CORE-09`).
    values: Vec<(smol_str::SmolStr, ResolvedValue)>,
}

impl ResolvedParams {
    /// Look up a parameter by key.
    pub fn get(&self, key: &str) -> Option<&ResolvedValue> {
        self.values
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .ok()
            .map(|idx| &self.values[idx].1)
    }

    /// Replace (or insert) the resolved value for `key`. Used by the
    /// evaluator to overlay connected parameter-port values over the
    /// node's stored parameters.
    pub fn set(&mut self, key: &str, value: ResolvedValue) {
        match self.values.binary_search_by(|(k, _)| k.as_str().cmp(key)) {
            Ok(idx) => self.values[idx].1 = value,
            Err(idx) => self
                .values
                .insert(idx, (smol_str::SmolStr::new(key), value)),
        }
    }

    /// Float parameter, if present and a float.
    pub fn f32(&self, key: &str) -> Option<f32> {
        match self.get(key) {
            Some(ResolvedValue::Float(v)) => Some(*v),
            _ => None,
        }
    }

    /// Float parameter or `default` when absent.
    pub fn f32_or(&self, key: &str, default: f32) -> f32 {
        self.f32(key).unwrap_or(default)
    }

    /// Int parameter or `default` when absent.
    pub fn i32_or(&self, key: &str, default: i32) -> i32 {
        match self.get(key) {
            Some(ResolvedValue::Int(v)) => *v,
            _ => default,
        }
    }

    /// Bool parameter or `default` when absent.
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some(ResolvedValue::Bool(v)) => *v,
            _ => default,
        }
    }

    /// String parameter or `default` when absent.
    pub fn str_or<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        match self.get(key) {
            Some(ResolvedValue::Str(v)) => v.as_str(),
            _ => default,
        }
    }

    /// Path control points parameter, if present.
    pub fn path_points(&self, key: &str) -> Option<&[crate::graph::PathPoint]> {
        match self.get(key) {
            Some(ResolvedValue::PathPoints(points)) => Some(points),
            _ => None,
        }
    }

    /// Transfer curve parameter, if present and a curve.
    pub fn curve(&self, key: &str) -> Option<&crate::param_curve::CurveParam> {
        match self.get(key) {
            Some(ResolvedValue::Curve(curve)) => Some(curve),
            _ => None,
        }
    }

    /// Colour ramp parameter, if present and a ramp.
    pub fn ramp(&self, key: &str) -> Option<&crate::param_ramp::RampParam> {
        match self.get(key) {
            Some(ResolvedValue::Ramp(ramp)) => Some(ramp),
            _ => None,
        }
    }

    /// Vec2 parameter or `default` when absent.
    pub fn vec2_or(&self, key: &str, default: [f32; 2]) -> [f32; 2] {
        match self.get(key) {
            Some(ResolvedValue::Vec2(v)) => *v,
            _ => default,
        }
    }

    /// Vec3 parameter or `default` when absent.
    pub fn vec3_or(&self, key: &str, default: [f32; 3]) -> [f32; 3] {
        match self.get(key) {
            Some(ResolvedValue::Vec3(v)) => *v,
            _ => default,
        }
    }

    /// Vec4 parameter or `default` when absent.
    pub fn vec4_or(&self, key: &str, default: [f32; 4]) -> [f32; 4] {
        match self.get(key) {
            Some(ResolvedValue::Vec4(v)) => *v,
            _ => default,
        }
    }
}

// ===========================================================================
// NodeProcessor
// ===========================================================================

/// The per-node-type processing logic invoked by the evaluator.
///
/// Implementors transform their (already-evaluated) `inputs` into a single
/// output value — or a [`PortRecord`] holding one value per output port for
/// multi-output nodes. `inputs` has one slot per declared input port (port
/// order); unconnected ports arrive as `None`. Values are `Arc`-shared so
/// interface nodes can pass them through without copying. Per-frame
/// parameter values arrive via `params`; processors must not capture
/// parameters at construction.
pub trait NodeProcessor: Send + Sync {
    /// Process `inputs` for the given evaluation `ctx` and produce one output.
    ///
    /// `node` is the graph node being evaluated (ports, metadata, type key).
    /// `scope` lets processors evaluate nested graphs (network boundary,
    /// subnet) or resolve document references (Layer Ref, PreComp).
    fn process(
        &self,
        node: &Node,
        ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>>;

    /// Whether this node's output depends on the [`EvalContext`] (frame/time).
    ///
    /// Time-dependent nodes (clips, time samplers, audio-reactive sources, …)
    /// are re-evaluated whenever the frame advances; time-independent nodes
    /// (constants, static generators) are served from cache across frames.
    /// Nodes with animated parameters are treated as time-dependent by the
    /// evaluator regardless of this flag.
    fn is_time_dependent(&self) -> bool {
        false
    }

    /// Whether this processor pulls its (non-parameter) inputs itself, so the
    /// evaluator must not evaluate them before [`Self::process`].
    ///
    /// A time node reads its upstream at a frame of its own choosing through
    /// [`EvalScope::evaluate_input_at`]. The eager pull would first evaluate
    /// that upstream at `ctx.frame`, which a freeze never uses and a remap
    /// only uses by coincidence, and it would put a second cache entry for the
    /// wrong frame in the way. Such a processor receives `None` in the slots of
    /// its ordinary input ports; parameter ports are still pulled and applied.
    ///
    /// Cache correctness without the eager pull: besides the usual dirty and
    /// frame-advance checks, the evaluator remembers the `(port, frame)` pulls
    /// the last `process` made and replays them before serving a cached value;
    /// a recomputed result counts as a fresh input and forces a re-run, as an
    /// eager input's freshness does for an ordinary node. A processor that
    /// returns `true` here and is time-independent must be a pure function of
    /// the frames it names itself (a freeze).
    fn pulls_inputs_itself(&self) -> bool {
        false
    }

    /// Whether a change to this processor's node requires constructing it
    /// again.
    ///
    /// A processor that captured values off the node at construction has to be
    /// rebuilt when they change, so the default is `true` — a new node type is
    /// correct without touching this. Processors that read everything they need
    /// from the `node` and `params` handed to [`Self::process`] hold nothing
    /// stale and override it to `false`; the evaluator then only drops their
    /// cached values (see [`Evaluator::invalidate_node`]) instead of paying for
    /// a rebuild, which for the GPU processors means recompiling a shader and
    /// recreating a compute pipeline on every parameter edit.
    fn rebuild_on_node_change(&self) -> bool {
        true
    }
}

// ===========================================================================
// EvalScope
// ===========================================================================

/// Re-entrant evaluation services handed to [`NodeProcessor::process`].
///
/// Implemented by [`Evaluator`]. A processor that owns or references another
/// graph (network boundary node, subnet node, Layer Ref) pulls values from it
/// through [`EvalScope::evaluate_sub`], passing a (possibly rewritten)
/// [`EvalContext`] and input bindings for the inner graph's interface node.
pub trait EvalScope {
    /// Evaluate `output` inside `graph` as the nested scope `segment`.
    ///
    /// `bindings` are named values offered to the inner graph's interface
    /// node (e.g. the `source` frame of an adjustment layer's `net.in`).
    /// Re-entering a scope that is already on the evaluation stack yields
    /// [`EvalError::CycleDetected`]. Call it from inside `process`: the scope
    /// the bindings are produced in is the node being processed.
    fn evaluate_sub(
        &mut self,
        segment: PathSegment,
        graph: &Graph,
        output: NodeId,
        ctx: &EvalContext,
        bindings: Bindings,
    ) -> Result<Arc<dyn NodeData>, EvalError>;

    /// Evaluate `upstream` of `graph` at `frame` instead of `ctx.frame`, as
    /// the scope `TimeShift(shift_node, frame)`.
    ///
    /// `shift_node` is the calling node. The shifted pull keeps its own cache
    /// entries, so the same upstream node can hold values for `ctx.frame` and
    /// `frame` at once, and dirtying `shift_node` drops every shifted scope.
    /// The enclosing scope's bindings are **read at `frame`**, not carried over
    /// from `ctx.frame`: a `net.in` under the shift gets the subnet pin / the
    /// adjustment layer's `source` / the iteration piece as they are at the
    /// shifted frame, re-pulled in the scope that produced them
    /// ([`Self::bindings_at`]). Bindings with no way to be produced again are
    /// carried over unchanged. A producer whose inner time differs from its
    /// outer time defines the mapping: an adjustment layer's network shifted by
    /// `d` frames reads its `source` `d` frames away in composition time, a rule
    /// that holds under a time remap (which has no inverse). This is a time remap only: not motion blur, and
    /// not a layer shell's `time_remap`.
    fn evaluate_time_shifted(
        &mut self,
        shift_node: NodeId,
        frame: u64,
        graph: &Graph,
        upstream: NodeId,
        ctx: &EvalContext,
    ) -> Result<Arc<dyn NodeData>, EvalError> {
        let shifted = ctx.at_frame(frame);
        let bindings = self.bindings_at(&shifted)?;
        self.evaluate_sub(
            PathSegment::TimeShift(shift_node, frame),
            graph,
            upstream,
            &shifted,
            bindings,
        )
    }

    /// Evaluate what is wired into input `port` of `node` at `frame` instead of
    /// `ctx.frame`; `None` if nothing is connected there.
    ///
    /// `node` is the node being processed. The edge is resolved in the graph
    /// that node is being evaluated in (which a processor does not hold), then
    /// the source is pulled through [`Self::evaluate_time_shifted`], so the
    /// shifted pull has its own cache entries and inherits that method's
    /// limits. Pair it with [`NodeProcessor::pulls_inputs_itself`]; without
    /// that the input has already been evaluated at `ctx.frame`. A multi-output
    /// source yields the value of the connected output port. Only valid from
    /// inside `process`.
    fn evaluate_input_at(
        &mut self,
        node: &Node,
        port: usize,
        frame: u64,
        ctx: &EvalContext,
    ) -> Result<Option<Arc<dyn NodeData>>, EvalError>;

    /// The state of the stateful node `node` at `ctx.frame`, filling the
    /// simulation cache up to it (REQ-CORE-011).
    ///
    /// Only the [`StatefulAdapter`] calls this, from inside its own `process`;
    /// the scope runs `stepper` over every frame the node's track does not yet
    /// hold, pulling the node's inputs and parameters **at each of those
    /// frames**. The default refuses, which is right for any scope that has no
    /// simulation cache.
    fn sim_state(
        &mut self,
        node: &Node,
        ctx: &EvalContext,
        stepper: &dyn SimStepper,
    ) -> Result<SimState, EvalError> {
        let _ = (ctx, stepper);
        Err(EvalError::ProcessFailed {
            node: node.id,
            source: anyhow::anyhow!("this evaluation scope has no simulation cache"),
        })
    }

    /// Bindings offered by the caller of the innermost active scope, as they
    /// are at the frame the scope was entered at.
    fn bindings(&self) -> &[(String, Arc<dyn NodeData>)];

    /// The innermost scope's bindings produced for `at` instead.
    ///
    /// Bindings that can be produced again ([`Rebind`]) are re-pulled in the
    /// scope that opened this one, as a pull of `at` — its own cache entries,
    /// under a time-shift scope of the producing node. The result carries the
    /// same re-pull, so a shift inside a shift reads the right frame too. The
    /// default (and bindings with no [`Rebind`], or already produced for `at`)
    /// returns the values it has.
    fn bindings_at(&mut self, at: &EvalContext) -> Result<Bindings, EvalError> {
        let _ = at;
        Ok(Bindings::new(self.bindings().to_vec()))
    }

    /// The inputs and parameters of the node being processed, resolved for
    /// `at` instead of the frame `process` was called at: every input pulled as
    /// a shifted pull and every parameter port, identifier and channel read at
    /// `at`. A [`Rebind`] uses this to produce its producer's bindings again.
    /// The default refuses: only a scope that is inside a `process` can answer.
    fn process_args_at(&mut self, at: &EvalContext) -> Result<ProcessArgs, EvalError> {
        let _ = at;
        Err(EvalError::ProcessFailed {
            node: NodeId::new(0),
            source: anyhow::anyhow!("this evaluation scope cannot pull a node's arguments"),
        })
    }

    /// The document being evaluated, if the evaluator was given one.
    fn document(&self) -> Option<Arc<Document>>;

    /// The ownership path of the scope currently being evaluated
    /// (REQ-LAYER-009). Lets processors locate their enclosing layer —
    /// e.g. Layer Ref resolves "the same composition" from the innermost
    /// [`PathSegment::Layer`].
    fn path(&self) -> &[PathSegment] {
        &[]
    }
}

// ===========================================================================
// Processor registration
// ===========================================================================

/// Somewhere node processors can be registered.
///
/// [`Evaluator`] is the obvious implementation; the point of the trait is the
/// *other* one. The evaluation worker hands its hook a restricted view rather
/// than the evaluator itself (see `runtime::eval_service::ProcessorSync`), so
/// registration helpers like `ravel_nodes::register_all_processors` are
/// written against this instead of against `&mut Evaluator`.
pub trait ProcessorRegistry {
    /// Register (or replace) the processor for `node`, invalidating it.
    fn register(&mut self, node: NodeId, processor: Arc<dyn NodeProcessor>);

    /// The processor currently registered for `node`.
    fn processor(&self, node: NodeId) -> Option<&Arc<dyn NodeProcessor>>;

    /// Drop `node`'s cached values and mark it dirty, keeping its processor.
    fn invalidate_node(&mut self, node: NodeId);
}

impl ProcessorRegistry for Evaluator {
    fn register(&mut self, node: NodeId, processor: Arc<dyn NodeProcessor>) {
        Evaluator::register(self, node, processor);
    }

    fn processor(&self, node: NodeId) -> Option<&Arc<dyn NodeProcessor>> {
        Evaluator::processor(self, node)
    }

    fn invalidate_node(&mut self, node: NodeId) {
        Evaluator::invalidate_node(self, node);
    }
}

// ===========================================================================
// Cache entry
// ===========================================================================

/// Everything about an evaluation that a cached value is *specific to*.
///
/// One place decides what "the same evaluation" means, so the rule cannot
/// drift between the pass-through path, the processing path and the layers
/// that will key on it later (`M3-responsiveness/cache.md`). Every axis but
/// [`Precision`] is matched by equality; precision is matched by order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CacheIdentity {
    /// Quantised frame position, or [`TimeKey::TIMELESS`] when the value does
    /// not depend on time.
    pub(crate) time: TimeKey,
    /// Target output resolution.
    pub(crate) resolution: (u32, u32),
    /// Composition-space coordinate basis.
    pub(crate) comp_resolution: (u32, u32),
    /// Frame rate of the timeline the value was produced for.
    pub(crate) fps: FrameRate,
    /// Storage precision the value is guaranteed to hold.
    pub(crate) precision: Precision,
    /// Quality stage the value was produced under. Equality, never order:
    /// a preview-grade picture is a different image, not a coarser copy of
    /// the final one, so neither stage substitutes for the other.
    pub(crate) quality: Quality,
    /// The node's bypass flag when this value was produced. Toggling bypass
    /// is a metadata edit that keeps ports and wiring, so the flag is part
    /// of cache validity: a pull after a toggle must not serve the stale
    /// processed (or pass-through) result.
    pub(crate) bypassed: bool,
    /// Digest of the node's parameter expressions and what they read
    /// ([`node_expression_digest`]); `0` when the node has none.
    ///
    /// The other axes describe the *request*; this one describes the node,
    /// because an expression is the only part of a parameter whose value is
    /// not read before the cache decision is made. Constants and keyframes
    /// are resolved from the graph on every pull, so an edit to one reaches
    /// the value through the usual dirty marking; an expression edit changes
    /// a source string that nothing else in the identity can see.
    ///
    /// # Why a 64-bit digest rather than the expressions themselves
    ///
    /// This struct is `Copy` and is compared on **every** node pull, hit or
    /// miss. Holding the sources — a `Vec` of strings and dependency sets —
    /// would cost `Copy`, put a heap allocation and a deep comparison on the
    /// hot path, and make every `CacheEntry` carry them. A digest keeps the
    /// identity a handful of scalars.
    ///
    /// The trade is a collision returning a stale value at probability 2⁻⁶⁴
    /// per pair of distinct expression sets. That is far below the rate at
    /// which the rest of the system is wrong for ordinary reasons, and the
    /// digest covers everything a structural comparison would (see
    /// [`hash_channel_expressions`]).
    pub(crate) expressions: u64,
}

impl CacheIdentity {
    /// The identity of a value produced for `ctx`.
    ///
    /// `time_dependent` selects the time axis: a time-varying node (a
    /// time-dependent processor or animated parameters) is specific to the
    /// quantised position, everything else is [`TimeKey::TIMELESS`] and keeps
    /// being served across frames.
    pub(crate) fn of(
        ctx: &EvalContext,
        time_dependent: bool,
        bypassed: bool,
        expressions: u64,
    ) -> Self {
        Self {
            time: if time_dependent {
                TimeKey::from_frame_position(ctx.sample_frame())
            } else {
                TimeKey::TIMELESS
            },
            resolution: ctx.resolution,
            comp_resolution: ctx.comp_resolution,
            fps: ctx.fps,
            precision: ctx.min_precision,
            quality: ctx.quality,
            bypassed,
            expressions,
        }
    }

    /// The identity of one output-stage frame produced for `ctx`
    /// (`CACHE-5`).
    ///
    /// A composition output is time-varying by construction, is never
    /// bypassed (bypass is a *node* flag and the frame cache keys on the
    /// composition, not on the node that happened to compile to its output),
    /// and carries no expression digest: an expression edit reaches this
    /// layer as a document change, which drops the whole composition's
    /// frames.
    pub(crate) fn of_frame(ctx: &EvalContext) -> Self {
        Self::of(ctx, true, false, 0)
    }

    /// Why a value stored under `self` cannot answer a request for `wanted`,
    /// or `None` when it can.
    pub(crate) fn mismatch(&self, wanted: &Self) -> Option<CacheMiss> {
        if self.bypassed != wanted.bypassed {
            Some(CacheMiss::BypassToggled)
        } else if self.expressions != wanted.expressions {
            Some(CacheMiss::ExpressionChanged)
        } else if self.resolution != wanted.resolution
            || self.comp_resolution != wanted.comp_resolution
        {
            Some(CacheMiss::ResolutionChanged)
        } else if self.fps != wanted.fps {
            Some(CacheMiss::FpsChanged)
        } else if self.time != wanted.time {
            Some(CacheMiss::FrameAdvanced)
        } else if self.quality != wanted.quality {
            // Equality in both directions on purpose: `Preview` cannot answer
            // `Final` (the export would ship a coarse picture) and `Final`
            // cannot answer `Preview` either, because the two are different
            // images rather than two grades of one.
            Some(CacheMiss::QualityChanged)
        } else if self.precision < wanted.precision {
            // The only ordered axis: a stored value at or above the requested
            // floor is handed over as-is, never converted.
            Some(CacheMiss::PrecisionInsufficient)
        } else {
            None
        }
    }
}

struct CacheEntry {
    /// What this value is specific to. A request whose identity this one
    /// covers is served from `value`.
    identity: CacheIdentity,
    value: Arc<dyn NodeData>,
    /// The budget claim this value holds. Dropping the entry releases it, so
    /// no removal path has to remember to. `None` when the evaluator runs
    /// without a budget (tests, examples, the unbounded pre-`CACHE-3`
    /// behaviour).
    reservation: Option<crate::cache_budget::Reservation>,
    /// What the value cost when it was stored, and where. Kept alongside the
    /// reservation so the store's own per-tier totals stay right even without
    /// a budget, and so a value whose size changed after caching (it cannot —
    /// values are immutable) could never desynchronise the accounting.
    bytes: u64,
    tier: Tier,
}

/// Why a cached value could not be served for a node pull. Surfaced in
/// `trace`/`debug` logs so a stale-looking frame can be classified as a
/// genuine recompute or a cache bug, and counted per reason by
/// [`Evaluator::cache_stats`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CacheMiss {
    /// The node (or upstream) was marked dirty by an edit.
    Dirty,
    /// An input edge delivered a freshly recomputed value in this pull.
    InputFresh,
    /// A `NodeOutput`-bound parameter resolved to a fresh value.
    ParamsFresh,
    /// The node's bypass flag changed since the entry was computed.
    BypassToggled,
    /// The cached entry was computed at a different resolution.
    ResolutionChanged,
    /// The cached entry was computed at a different frame rate.
    FpsChanged,
    /// The node is time-varying and the evaluated position moved since the
    /// entry was computed (a new frame, or a new sub-frame position within
    /// the same frame).
    FrameAdvanced,
    /// The cached entry was computed for the other quality stage. Symmetric:
    /// switching either way misses, because the stages are different images
    /// rather than two grades of one (see [`Quality`]).
    QualityChanged,
    /// The cached entry is stored below the precision the request demands.
    PrecisionInsufficient,
    /// A network interface node whose scope was re-entered with a different
    /// value bound to one of its output ports. Bindings are values rather
    /// than context, so they cannot live in [`CacheIdentity`]; keeping the
    /// reason distinct is what lets the interface node report freshness per
    /// output port instead of poisoning every consumer (MED-CORE-02).
    BindingsChanged,
    /// A parameter expression was rewritten since the entry was computed.
    ///
    /// An expression is part of what the node *is*, like the bypass flag and
    /// unlike a frame position, so an edit that keeps the graph shape must
    /// still invalidate the value (REQ-CORE-014). Without this axis, editing
    /// an expression at a fixed frame would serve the old picture back.
    ExpressionChanged,
    /// No cached entry exists for this node at this path.
    NoEntry,
}

impl CacheMiss {
    /// Every reason, in the order [`CacheMiss::index`] assigns.
    pub const ALL: [CacheMiss; 12] = [
        CacheMiss::Dirty,
        CacheMiss::InputFresh,
        CacheMiss::ParamsFresh,
        CacheMiss::BypassToggled,
        CacheMiss::ResolutionChanged,
        CacheMiss::FpsChanged,
        CacheMiss::FrameAdvanced,
        CacheMiss::QualityChanged,
        CacheMiss::PrecisionInsufficient,
        CacheMiss::BindingsChanged,
        CacheMiss::ExpressionChanged,
        CacheMiss::NoEntry,
    ];

    /// How many reasons there are.
    pub const COUNT: usize = Self::ALL.len();

    /// This reason's slot in the per-reason tallies.
    pub const fn index(self) -> usize {
        match self {
            CacheMiss::Dirty => 0,
            CacheMiss::InputFresh => 1,
            CacheMiss::ParamsFresh => 2,
            CacheMiss::BypassToggled => 3,
            CacheMiss::ResolutionChanged => 4,
            CacheMiss::FpsChanged => 5,
            CacheMiss::FrameAdvanced => 6,
            CacheMiss::QualityChanged => 7,
            CacheMiss::PrecisionInsufficient => 8,
            CacheMiss::BindingsChanged => 9,
            CacheMiss::ExpressionChanged => 10,
            CacheMiss::NoEntry => 11,
        }
    }

    /// Stable identifier used in logs and statistics.
    pub fn as_str(self) -> &'static str {
        match self {
            CacheMiss::Dirty => "dirty",
            CacheMiss::InputFresh => "input_fresh",
            CacheMiss::ParamsFresh => "params_fresh",
            CacheMiss::BypassToggled => "bypass_toggled",
            CacheMiss::ResolutionChanged => "resolution_changed",
            CacheMiss::FpsChanged => "fps_changed",
            CacheMiss::FrameAdvanced => "frame_advanced",
            CacheMiss::QualityChanged => "quality_changed",
            CacheMiss::PrecisionInsufficient => "precision_insufficient",
            CacheMiss::BindingsChanged => "bindings_changed",
            CacheMiss::ExpressionChanged => "expression_changed",
            CacheMiss::NoEntry => "no_entry",
        }
    }
}

// ===========================================================================
// Cache store
// ===========================================================================

/// The evaluator's cache, dirty set, byte accounting and reverse index, with
/// **no way to reach any of them directly**.
///
/// This is a module, not just a struct, on purpose. The four collections have
/// to move together: a cached value owns a budget reservation, a `(node,
/// path)` pair has to appear in the reverse index exactly while it is present
/// in the cache or the dirty set, and the per-tier byte totals have to match
/// what is stored. There were nine places that mutated the two maps directly
/// and one forgotten index update would have been a silent wrong answer, so
/// the fields are private to `cache_store` and every mutation goes through
/// the handful of methods below (MED-CORE-07).
mod cache_store {
    use super::{CacheEntry, CacheIdentity, NodeKey, PathId};
    use crate::cache_budget::{CacheKind, Evicted, ReservationId, SharedCacheBudget, Tier};
    use crate::id::NodeId;
    use crate::types::NodeData;
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    /// Why a `(node, path)` pair is in the reverse index.
    ///
    /// A pair leaves the index when both reasons are gone; keeping one flag
    /// per collection is what lets `cache` and `dirty` be pruned
    /// independently without the index guessing.
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    struct Presence {
        cached: bool,
        dirty: bool,
    }

    impl Presence {
        fn is_empty(self) -> bool {
            !self.cached && !self.dirty
        }
    }

    /// Cache + dirty set + budget accounting + `NodeId → paths` index.
    #[derive(Default)]
    pub(super) struct CacheStore {
        entries: HashMap<NodeKey, CacheEntry>,
        dirty: HashSet<NodeKey>,
        /// `NodeId → the paths that node appears at`, maintained by every
        /// mutation below.
        ///
        /// Exists so [`Self::forget_node`] — reached from `register()` on
        /// every parameter tick — costs the node's own paths instead of a
        /// walk over the whole cache (MED-CORE-07).
        by_node: HashMap<NodeId, HashMap<PathId, Presence>>,
        /// `PathId → the nodes cached or dirty at that path`, maintained in
        /// lockstep with `by_node`.
        ///
        /// Exists so [`Self::forget_path`] — reached from scoped binding and
        /// scope invalidation — costs the entries at that path instead of a
        /// walk over the whole cache (`MED-CORE-20`).
        by_path: HashMap<PathId, HashSet<NodeId>>,
        /// Reservation → the key that owns it, so an eviction list can be
        /// turned back into cache keys.
        by_reservation: HashMap<ReservationId, NodeKey>,
        /// Eviction entries this store was handed that belong to another
        /// cache. Drained by the worker (see [`Self::drop_evicted`]).
        foreign_evictions: Vec<Evicted>,
        budget: Option<SharedCacheBudget>,
        /// Whether values produced right now come from read-ahead
        /// (`CACHE-9`). Speculative reservations are the first the budget
        /// gives up, so a frame nobody asked for cannot push out one a user
        /// waited for — the node results of a speculative evaluation
        /// included.
        speculative: bool,
        /// Bytes cached per [`Tier`], in [`Tier::ALL`] order.
        used: [u64; 3],
        /// Cache/dirty entries this store has looked at, ever.
        ///
        /// The observable in the MED-CORE-07 regression test: "`register()`
        /// does not scan the cache" is a statement about how many entries a
        /// call touches, and timing it would only produce a flaky test.
        #[cfg(test)]
        entries_examined: usize,
    }

    impl CacheStore {
        /// A store that reports to `budget`. Without one it is unbounded —
        /// the behaviour every test and example keeps.
        pub(super) fn new(budget: Option<SharedCacheBudget>) -> Self {
            Self {
                budget,
                ..Self::default()
            }
        }

        /// The budget this store answers to, so a structural reset can build
        /// a fresh store that still answers to the same one.
        pub(super) fn budget(&self) -> Option<&SharedCacheBudget> {
            self.budget.as_ref()
        }

        /// Rank values produced from now on as read-ahead, or stop.
        pub(super) fn set_speculative(&mut self, speculative: bool) {
            self.speculative = speculative;
        }

        #[cfg(test)]
        pub(super) fn entries_examined(&self) -> usize {
            self.entries_examined
        }

        #[cfg(test)]
        fn examine(&mut self, count: usize) {
            self.entries_examined += count;
        }

        #[cfg(not(test))]
        #[inline]
        fn examine(&mut self, _count: usize) {}

        // ----- reads --------------------------------------------------------

        /// The cached entry for `key`, if any. Does not count as a use.
        pub(super) fn peek(&mut self, key: &NodeKey) -> Option<&CacheEntry> {
            self.examine(1);
            self.entries.get(key)
        }

        /// The cached value for `key`, marking it as most recently used.
        ///
        /// Separate from [`Self::peek`] because only a served value is a use:
        /// promoting on every validity probe would make the eviction order
        /// meaningless.
        pub(super) fn get_used(&mut self, key: &NodeKey) -> Option<Arc<dyn NodeData>> {
            self.examine(1);
            let entry = self.entries.get(key)?;
            let value = entry.value.clone();
            if let (Some(budget), Some(reservation)) = (&self.budget, &entry.reservation) {
                budget.touch(reservation.id());
            }
            Some(value)
        }

        /// Whether `key` is marked dirty.
        pub(super) fn is_dirty(&self, key: &NodeKey) -> bool {
            self.dirty.contains(key)
        }

        /// Whether a value is cached for `key`. Neither a use nor an examine:
        /// invalidation assertions must not perturb what they measure.
        #[cfg(test)]
        pub(super) fn contains(&self, key: &NodeKey) -> bool {
            self.entries.contains_key(key)
        }

        /// Number of cached values.
        pub(super) fn len(&self) -> usize {
            self.entries.len()
        }

        /// Bytes cached in each [`Tier`], in [`Tier::ALL`] order.
        pub(super) fn used_bytes(&self) -> [u64; 3] {
            self.used
        }

        // ----- writes -------------------------------------------------------

        /// Store `value` for `key`, clear its dirty flag, and drop whatever
        /// the budget says has to go to make room.
        ///
        /// The eviction list never contains `key` itself: a value the
        /// evaluator just produced is not thrown away before it is returned.
        pub(super) fn insert(
            &mut self,
            key: NodeKey,
            identity: CacheIdentity,
            value: Arc<dyn NodeData>,
        ) {
            self.unmark_dirty(&key);
            // Replacing an entry releases the old claim first, so a node
            // recomputed every frame does not accumulate reservations.
            self.drop_value(&key);

            let bytes = value.byte_size();
            // A GPU-resident value costs VRAM, not host memory: the tier is a
            // property of the value, which is why `CacheKind::NodeResult`
            // carries one.
            let tier = if value.is_gpu_resident() {
                Tier::Vram
            } else {
                Tier::Ram
            };
            let (reservation, evicted) = match &self.budget {
                Some(budget) => {
                    let kind = CacheKind::NodeResult(tier);
                    let (reservation, evicted) = match self.speculative {
                        true => budget.reserve_speculative(kind, bytes),
                        false => budget.reserve(kind, bytes),
                    };
                    (Some(reservation), evicted)
                }
                None => (None, Vec::new()),
            };
            if let Some(reservation) = &reservation {
                self.by_reservation.insert(reservation.id(), key);
            }
            self.used[tier_index(tier)] += bytes;
            self.index_mut(&key).cached = true;
            self.examine(1);
            self.entries.insert(
                key,
                CacheEntry {
                    identity,
                    value,
                    reservation,
                    bytes,
                    tier,
                },
            );

            self.drop_evicted(&evicted);
        }

        /// Drop the values `evicted` names that this store owns, and park the
        /// rest for their owner.
        ///
        /// The budget's pots are shared: a node-result reservation can push a
        /// frame-cache entry out and vice versa. An id nobody drops leaves
        /// the budget counting fewer bytes than the process holds — the exact
        /// failure `cache_budget`'s module documentation calls the unsafe
        /// direction — so foreign ids are buffered rather than skipped, and
        /// the evaluation worker hands them to the cache that owns them
        /// ([`super::Evaluator::take_foreign_evictions`]).
        pub(super) fn drop_evicted(&mut self, evicted: &[Evicted]) {
            for entry in evicted {
                let Some(victim) = self.by_reservation.remove(&entry.id) else {
                    self.foreign_evictions.push(*entry);
                    continue;
                };
                self.drop_value(&victim);
                self.prune_index(&victim);
            }
        }

        /// Take the eviction entries this store was told about but does not
        /// own, so the worker can route them to the cache that does.
        pub(super) fn take_foreign_evictions(&mut self) -> Vec<Evicted> {
            std::mem::take(&mut self.foreign_evictions)
        }

        /// Mark `key` dirty. Returns whether it was not already.
        pub(super) fn mark_dirty(&mut self, key: NodeKey) -> bool {
            if self.dirty.contains(&key) {
                return false;
            }
            self.index_mut(&key).dirty = true;
            self.dirty.insert(key);
            true
        }

        /// Clear `key`'s dirty flag.
        pub(super) fn unmark_dirty(&mut self, key: &NodeKey) {
            if self.dirty.remove(key) {
                if let Some(presence) = self.index_get_mut(key) {
                    presence.dirty = false;
                }
                self.prune_index(key);
            }
        }

        /// Drop `key`'s cached value *and* dirty flag.
        ///
        /// The two always move together at every call site — a stale value
        /// left behind a cleared dirty flag would be served on the next pull.
        pub(super) fn remove(&mut self, key: &NodeKey) {
            self.drop_value(key);
            self.dirty.remove(key);
            if let Some(presence) = self.index_get_mut(key) {
                presence.dirty = false;
            }
            self.prune_index(key);
        }

        /// Drop everything about `node`, at every path it appears at.
        ///
        /// Returns the paths it was found at, for the caller's scope-owner
        /// invalidation. **O(paths of `node`)**, not O(cache): this is the
        /// call `register()` makes on every parameter tick, and walking the
        /// cache here was MED-CORE-07's second half.
        pub(super) fn forget_node(&mut self, node: NodeId) -> Vec<PathId> {
            let Some(paths) = self.by_node.remove(&node) else {
                return Vec::new();
            };
            let paths: Vec<PathId> = paths.into_keys().collect();
            self.examine(paths.len());
            for path in &paths {
                let key = NodeKey { path: *path, node };
                self.drop_value(&key);
                self.dirty.remove(&key);
                if let Some(nodes) = self.by_path.get_mut(path) {
                    nodes.remove(&node);
                    if nodes.is_empty() {
                        self.by_path.remove(path);
                    }
                }
            }
            paths
        }

        /// Drop every cached value and dirty flag stored directly at `path`.
        ///
        /// **O(nodes at `path`)**, not O(cache): uses `by_path` so scope and
        /// binding invalidation never scans unrelated scopes (`MED-CORE-20`).
        pub(super) fn forget_path(&mut self, path: PathId) {
            let Some(nodes) = self.by_path.remove(&path) else {
                return;
            };
            self.examine(nodes.len());
            for node in nodes {
                let key = NodeKey { path, node };
                self.drop_value(&key);
                self.dirty.remove(&key);
                if let Some(paths) = self.by_node.get_mut(&node) {
                    paths.remove(&path);
                    if paths.is_empty() {
                        self.by_node.remove(&node);
                    }
                }
            }
        }

        /// Drop every cached value and dirty flag.
        pub(super) fn clear(&mut self) {
            self.examine(self.entries.len() + self.dirty.len());
            // Reservations release as the entries drop.
            self.entries.clear();
            self.dirty.clear();
            self.by_node.clear();
            self.by_path.clear();
            self.by_reservation.clear();
            self.used = [0; 3];
        }

        // ----- internals ----------------------------------------------------

        /// Remove `key`'s cached value, releasing its bytes. Leaves the
        /// index entry's `cached` flag cleared but does not prune it — the
        /// caller decides, because most callers touch the dirty flag too.
        fn drop_value(&mut self, key: &NodeKey) {
            self.examine(1);
            let Some(entry) = self.entries.remove(key) else {
                return;
            };
            let index = tier_index(entry.tier);
            self.used[index] = self.used[index].saturating_sub(entry.bytes);
            if let Some(reservation) = &entry.reservation {
                self.by_reservation.remove(&reservation.id());
            }
            if let Some(presence) = self.index_get_mut(key) {
                presence.cached = false;
            }
            // `entry` drops here: the reservation releases its bytes back to
            // the budget, with no lock held by this store.
        }

        fn index_mut(&mut self, key: &NodeKey) -> &mut Presence {
            self.by_path.entry(key.path).or_default().insert(key.node);
            self.by_node
                .entry(key.node)
                .or_default()
                .entry(key.path)
                .or_default()
        }

        fn index_get_mut(&mut self, key: &NodeKey) -> Option<&mut Presence> {
            self.by_node.get_mut(&key.node)?.get_mut(&key.path)
        }

        /// Forget `key` in the index once nothing refers to it any more.
        fn prune_index(&mut self, key: &NodeKey) {
            let Some(paths) = self.by_node.get_mut(&key.node) else {
                return;
            };
            if paths.get(&key.path).is_some_and(|p| p.is_empty()) {
                paths.remove(&key.path);
                if let Some(nodes) = self.by_path.get_mut(&key.path) {
                    nodes.remove(&key.node);
                    if nodes.is_empty() {
                        self.by_path.remove(&key.path);
                    }
                }
            }
            if paths.is_empty() {
                self.by_node.remove(&key.node);
            }
        }

        /// Whether the index describes exactly what is stored.
        ///
        /// The invariant the whole module exists to hold. Checked from the
        /// tests after every kind of mutation; a violation here is the silent
        /// failure mode that direct field access would have produced.
        #[cfg(test)]
        pub(super) fn index_is_consistent(&self) -> bool {
            let mut expected: HashMap<NodeId, HashMap<PathId, Presence>> = HashMap::new();
            let mut expected_by_path: HashMap<PathId, HashSet<NodeId>> = HashMap::new();
            for key in self.entries.keys() {
                expected
                    .entry(key.node)
                    .or_default()
                    .entry(key.path)
                    .or_default()
                    .cached = true;
                expected_by_path
                    .entry(key.path)
                    .or_default()
                    .insert(key.node);
            }
            for key in &self.dirty {
                expected
                    .entry(key.node)
                    .or_default()
                    .entry(key.path)
                    .or_default()
                    .dirty = true;
                expected_by_path
                    .entry(key.path)
                    .or_default()
                    .insert(key.node);
            }
            if expected != self.by_node || expected_by_path != self.by_path {
                return false;
            }
            let mut used = [0u64; 3];
            for entry in self.entries.values() {
                used[tier_index(entry.tier)] += entry.bytes;
            }
            used == self.used
        }
    }

    fn tier_index(tier: Tier) -> usize {
        match tier {
            Tier::Vram => 0,
            Tier::Ram => 1,
            Tier::Disk => 2,
        }
    }
}

use cache_store::CacheStore;

// ===========================================================================
// Graph index
// ===========================================================================

/// Wire adjacency of one graph, derived once and reused while the graph is
/// the same object.
///
/// `Graph` stores edges as an `imbl::HashMap<EdgeId, Edge>` and nothing else, so
/// asking "what feeds this node" costs a scan of every edge in the graph. Both
/// hot loops asked it per node — [`Evaluator::eval_node`] once per visit and
/// [`Evaluator::mark_dirty_at`] once per dirtied node — which made a single
/// pull O(N·E). Indexing both directions in one pass makes each question a
/// lookup, and the index survives as long as the graph is untouched.
///
/// The index is cached **per scope path**: subnet recursion evaluates a
/// different graph at each level, and one shared slot would answer for the
/// wrong one. Validity is [`Graph::ptr_eq`] — `true` proves the persistent
/// maps are the same root, so the derived adjacency still describes them; a
/// `false` negative only costs a rebuild.
///
/// This deliberately covers **wire edges only**, not the `NodeOutput`
/// parameter bindings [`Graph::downstream_adjacency`] also spans. The two
/// callers here are the wire-level ones (`eval_node` pulls connected inputs,
/// `mark_dirty_at` floods `outputs_of`), and folding parameter bindings in
/// would silently widen the dirty set. [`ScopeReach`] keeps using
/// `downstream_adjacency` for the binding-level question it asks.
struct GraphIndex {
    /// The graph the maps were derived from, compared by pointer identity.
    graph: Graph,
    /// Target node → its incoming edges as `(target_port, source,
    /// source_port)`, in the graph's own edge iteration order.
    in_edges: HashMap<NodeId, Vec<(InputPortIndex, NodeId, OutputPortIndex)>>,
    /// Source node → the nodes its wires feed, in the same order.
    out_nodes: HashMap<NodeId, Vec<NodeId>>,
}

impl GraphIndex {
    /// Index both directions in one pass over the edges.
    fn of(graph: &Graph) -> Self {
        let mut in_edges: HashMap<NodeId, Vec<(InputPortIndex, NodeId, OutputPortIndex)>> =
            HashMap::new();
        let mut out_nodes: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for edge in graph.edges() {
            in_edges.entry(edge.target).or_default().push((
                edge.target_port,
                edge.source,
                edge.source_port,
            ));
            out_nodes.entry(edge.source).or_default().push(edge.target);
        }
        Self {
            graph: graph.clone(),
            in_edges,
            out_nodes,
        }
    }

    /// Incoming edges of `node`; empty when nothing feeds it.
    fn in_edges(&self, node: NodeId) -> &[(InputPortIndex, NodeId, OutputPortIndex)] {
        self.in_edges.get(&node).map_or(&[], Vec::as_slice)
    }

    /// Nodes `node` feeds; empty when it feeds nothing.
    fn out_nodes(&self, node: NodeId) -> &[NodeId] {
        self.out_nodes.get(&node).map_or(&[], Vec::as_slice)
    }
}

// ===========================================================================
// Scope reach
// ===========================================================================

/// What a scope's bindings can reach, derived once per (scope, graph).
///
/// A binding change may only invalidate what the matching interface output
/// port actually feeds. Computing that means flooding the network, which must
/// not happen per frame — so the answer is kept per scope and reused for as
/// long as the scope's graph is the same object (`Graph` is immutable, and
/// structural sharing makes an untouched network compare equal by pointer).
///
/// The interface node itself is deliberately **not** in the sets. Its
/// recompute is decided in [`Evaluator::eval_node`] through
/// [`CacheMiss::BindingsChanged`], which is also what lets its unrelated
/// output ports stay unfresh for their consumers.
///
/// # Invariant
///
/// The reach is traced from interface nodes only, so **an interface node must
/// be the only kind of processor that reads [`EvalScope::bindings`]**. A
/// processor that read a bound name without sitting downstream of the port
/// exposing it would keep a value built from the previous binding. Today
/// `net.in` is the sole caller; a new one has to expose the value through an
/// interface output port (or the binding name must go unclaimed, which falls
/// back to dropping the whole scope).
struct ScopeReach {
    /// The graph the sets were derived from, compared by pointer identity.
    graph: Graph,
    /// Interface output-port name → every node the port's value feeds,
    /// transitively, through wires and `NodeOutput` parameter bindings.
    ///
    /// A name absent from this map is exposed by no interface node in the
    /// graph, and a change to it cannot be traced (see the fallback in
    /// [`Evaluator::invalidate_changed_bindings`]).
    downstream: HashMap<String, HashSet<NodeId>>,
}

impl ScopeReach {
    fn of(graph: &Graph) -> Self {
        let adjacency = graph.downstream_adjacency();
        // Direct consumers of each output port, wires and parameter pulls
        // alike, indexed once so the per-port flood below is a lookup.
        let mut consumers: HashMap<(NodeId, OutputPortIndex), Vec<NodeId>> = HashMap::new();
        for edge in graph.edges() {
            consumers
                .entry((edge.source, edge.source_port))
                .or_default()
                .push(edge.target);
        }
        for node in graph.nodes() {
            for source in node.parameter_sources() {
                consumers.entry(source).or_default().push(node.id);
            }
        }

        let mut downstream: HashMap<String, HashSet<NodeId>> = HashMap::new();
        for interface in graph.nodes().filter(|node| network::is_in_node(node)) {
            for (index, port) in interface.outputs.iter().enumerate() {
                let mut stack = consumers
                    .get(&(interface.id, OutputPortIndex(index as u32)))
                    .cloned()
                    .unwrap_or_default();
                // Several interface nodes may expose the same port name; the
                // entry is their union.
                let reached = downstream.entry(port.name.clone()).or_default();
                while let Some(current) = stack.pop() {
                    if reached.insert(current) {
                        stack.extend(adjacency.get(&current).into_iter().flatten().copied());
                    }
                }
            }
        }
        Self {
            graph: graph.clone(),
            downstream,
        }
    }
}

// ===========================================================================
// Evaluator
// ===========================================================================

/// Asked before every `process()` of a read-ahead evaluation: `true` gives
/// way (`CACHE-9`).
pub type CancelCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Hybrid Pull + Dirty Notification evaluator.
///
/// Owns the per-node processors, the result cache, and the dirty set. The
/// graph itself is passed in to each call so the same evaluator can follow an
/// immutable graph across undo/redo (version switching).
///
/// (See [`CancelCheck`] for the read-ahead yield point.)
///
/// Processors are registered by [`NodeId`] alone: ids are globally unique
/// (`NodeId::next`), so nodes from every graph (root graph, layer networks)
/// share one registry while cache/dirty state is keyed by full path.
#[derive(Default)]
pub struct Evaluator {
    processors: HashMap<NodeId, Arc<dyn NodeProcessor>>,
    /// Cached values, dirty flags, byte accounting and the `NodeId → paths`
    /// index, behind one API that keeps them consistent (see
    /// [`cache_store`]).
    store: CacheStore,
    document: Option<Arc<Document>>,
    /// Set while this evaluator is running read-ahead (`CACHE-9`): node
    /// results are reserved at the speculative rank, and this is asked
    /// before every `process()` so speculation gives way to a request a user
    /// is waiting for.
    read_ahead: Option<CancelCheck>,
    path: Vec<PathSegment>,
    /// `self.path`, interned. Kept in step with it so a node visit never
    /// has to hash or clone the path itself (see [`PathId`]).
    path_id: PathId,
    /// Every scope path this evaluator has entered, so the hot keys can be
    /// `Copy`.
    paths: PathInterner,
    active_scopes: Vec<PathSegment>,
    bindings_stack: Vec<Bindings>,
    /// Node currently being processed and its branch-wide recursion depth,
    /// per recursion level. [`EvalScope::evaluate_sub`] carries that depth
    /// across network boundaries instead of resetting the stack budget.
    processing: Vec<(NodeKey, usize)>,
    /// The graph each entry of `processing` is evaluated in, so
    /// [`EvalScope::evaluate_input_at`] can resolve a node's wires.
    processing_graphs: Vec<Graph>,
    /// Per self-pulling node ([`NodeProcessor::pulls_inputs_itself`]), the
    /// `(port, frame)` shifted pulls its last `process` made. Such a node skips
    /// the eager input pull that tells an ordinary node its input changed, so
    /// its cache entry is validated by re-issuing these pulls (cheap while
    /// their entries are cached) and treating a fresh result as a miss.
    pull_log: HashMap<NodeKey, Vec<(usize, u64)>>,
    /// Whether the last [`EvalScope::evaluate_sub`] recomputed its root.
    last_sub_fresh: bool,
    /// Nested scope path → the nodes whose `process` opened it. Scoped
    /// invalidation uses this to drop every consumer's cached value (e.g. both
    /// `comp.network` and any shell processor reading a bound `NodeOutput` in
    /// the same layer scope), so a network edit propagates to the whole shell
    /// chain automatically.
    scope_owners: HashMap<PathId, Vec<NodeKey>>,
    /// Live `TimeShift` scopes per owner node, least recently entered first
    /// (see [`MAX_TIME_SHIFT_SCOPES_PER_OWNER`]).
    time_shift_scopes: HashMap<NodeId, Vec<PathId>>,
    /// Iteration scopes by the node that opened them, so dirtying a node
    /// finds its scopes without scanning every scope. Kept in step with
    /// `scope_owners` (inserted on entry, pruned in `prune_scope_state`).
    iteration_scopes: HashMap<NodeKey, Vec<PathId>>,
    /// Evicted shift scopes whose ids are released at the next top-level
    /// pull (see [`PathInterner`]).
    retired_scopes: Vec<PathId>,
    /// Bindings last used per nested scope. A scope re-entered with
    /// different bindings (e.g. an adjustment layer's changing lower stack)
    /// has the cached values those bindings reach dropped before evaluation.
    scope_bindings: HashMap<PathId, Bindings>,
    /// What each nested scope's bindings reach, per scope path. Rebuilt only
    /// when the scope's graph is a different object (see [`ScopeReach`]).
    scope_reach: HashMap<PathId, ScopeReach>,
    /// Wire adjacency of each scope's graph, per scope path. Rebuilt only
    /// when the scope's graph is a different object (see [`GraphIndex`]).
    ///
    /// Held behind an `Arc` so a caller can keep reading the adjacency while
    /// it recurses through `&mut self`.
    graph_index: HashMap<PathId, Arc<GraphIndex>>,
    /// Binding names that changed on entry to each active scope, parallel to
    /// `bindings_stack`. Read by [`Self::eval_node`] to decide which of an
    /// interface node's output ports carry a new value.
    binding_changes: Vec<Vec<String>>,
    /// Per-output-port freshness of the interface nodes that recomputed for
    /// a binding change alone, within the current top-level evaluation.
    ///
    /// Absence means "as fresh as the node": only a binding-only recompute
    /// can leave some of a node's ports unchanged, so this map is empty on
    /// every ordinary pull.
    fresh_output_ports: HashMap<NodeKey, Vec<bool>>,
    /// Simulation state of the stateful nodes (REQ-CORE-011), apart from
    /// `store` and keyed by the same [`NodeKey`] (see [`sim`]).
    sim: SimCache,
    /// Per node, the value of `epoch_clock` when it was last invalidated or
    /// re-registered. A sim's premise hashes the epochs of the nodes it reads,
    /// because a swapped processor or a reloaded media file changes a state
    /// without changing anything the structural hash can see.
    node_epochs: HashMap<NodeId, u64>,
    /// Bumped by every entry written to `node_epochs`; a premise records it so
    /// the fast path can tell nothing was invalidated since.
    epoch_clock: u64,
    /// Whether a stateful node is filling its track right now. A second one
    /// starting inside the fill is a simulation downstream of a simulation,
    /// which v1 refuses.
    sim_active: bool,
    /// Forward-jump length beyond which a stateful node answers with its
    /// last held state instead of filling the gap (see
    /// [`Evaluator::set_sim_provisional`]). `None` fills always.
    sim_provisional_after: Option<u64>,
    /// The pulls that so answered since the last
    /// [`Evaluator::settle_provisional`].
    sim_provisional: Vec<sim::ProvisionalSim>,
    /// Asked between the frames of a fill; `true` stops it.
    sim_cancel: Option<CancelCheck>,
    /// Wall-clock `process()` durations recorded by the current top-level
    /// evaluation (see [`Evaluator::take_timings`]).
    timings: Vec<(NodeId, std::time::Duration)>,
    /// How many times the full [`ResolvedParams`] was materialised.
    ///
    /// Instrumentation for the HIGH-03 regression: materialisation is where
    /// constants (strings, path points, curves) get cloned, and a pull served
    /// from cache must not reach it. Nothing outside the tests reads this, so
    /// it is compiled out of production builds.
    #[cfg(test)]
    param_materializations: usize,
    /// Reusable scratch buffers for `eval_node`'s per-port input slots so
    /// node visits avoid per-visit `Vec` heap allocations (`LOW-CORE-09`).
    input_scratch: Vec<Vec<Option<Arc<dyn NodeData>>>>,
    /// Node pulls served from cache, and the reasons the rest were not.
    ///
    /// Compiled into production builds and read through
    /// [`Evaluator::cache_stats`]: "the cache stopped working" is only
    /// observable as a ratio, and CI has to be able to see it (the same
    /// argument as `GPUCOMP-7`'s readback counter).
    counters: CacheCounters,
}

/// Hit / miss tallies of every node pull an evaluator has served.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CacheCounters {
    hits: u64,
    /// Misses per [`CacheMiss`], indexed by [`CacheMiss::index`].
    misses: [u64; CacheMiss::COUNT],
}

impl CacheCounters {
    /// Count one pull decision. `None` is a hit.
    ///
    /// The single place either tally moves: the pass-through and processing
    /// paths both call it, and each returns before reaching the other, so a
    /// pull is counted exactly once.
    fn record(&mut self, miss: Option<CacheMiss>) {
        match miss {
            None => self.hits += 1,
            Some(miss) => self.misses[miss.index()] += 1,
        }
    }
}

/// What an [`Evaluator`]'s result cache has done and what it is holding.
///
/// Readable in production builds, not only in tests: a regression like "the
/// adjustment layer's scope stopped caching" has no other observable, and CI
/// has to be able to assert on it (the argument `GPUCOMP-7` makes for
/// readback counts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvalCacheStats {
    /// Node pulls served from the cache since the evaluator was built.
    pub hits: u64,
    /// Node pulls that had to recompute, per reason
    /// ([`CacheMiss::index`] order).
    pub misses_by_reason: [u64; CacheMiss::COUNT],
    /// Values currently cached.
    pub entries: usize,
    /// Bytes currently cached per tier, in `Tier::ALL` order.
    pub bytes_by_tier: [u64; 3],
}

impl EvalCacheStats {
    /// Pulls that recomputed, for any reason.
    pub fn misses(&self) -> u64 {
        self.misses_by_reason.iter().sum()
    }

    /// Pulls recorded, hits and misses together.
    pub fn pulls(&self) -> u64 {
        self.hits + self.misses()
    }

    /// Misses attributed to `reason`.
    pub fn misses_for(&self, reason: CacheMiss) -> u64 {
        self.misses_by_reason[reason.index()]
    }

    /// Share of pulls served from cache, or `None` when nothing was pulled.
    pub fn hit_rate(&self) -> Option<f64> {
        let pulls = self.pulls();
        (pulls > 0).then(|| self.hits as f64 / pulls as f64)
    }

    /// Bytes cached in `tier`.
    pub fn bytes(&self, tier: Tier) -> u64 {
        self.bytes_by_tier[match tier {
            Tier::Vram => 0,
            Tier::Ram => 1,
            Tier::Disk => 2,
        }]
    }
}

impl Evaluator {
    /// Create an evaluator with no processors registered and **no cache
    /// limit**.
    ///
    /// Used by tests, examples and any host that has not built a budget. The
    /// application uses [`Evaluator::with_budget`] so its node cache is
    /// accounted for alongside every other cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// An evaluator whose result cache reports to `budget` and evicts,
    /// least-recently-used first, when the budget says to.
    pub fn with_budget(budget: SharedCacheBudget) -> Self {
        Self {
            store: CacheStore::new(Some(budget)),
            ..Self::default()
        }
    }

    /// Drop every processor registration, cached value, dirty flag, document
    /// and scope record — **keeping the cache budget**.
    ///
    /// This is what a structural resync needs, and it exists so nothing has
    /// to write `*evaluator = Evaluator::new()` to get it. That assignment
    /// silently replaced a budgeted evaluator with an unbudgeted one, and
    /// because the evaluation worker escalates its first request to
    /// [`crate::runtime::InvalidationHint::Structural`], it happened before
    /// the first frame: the application's node cache had no limit at all
    /// while every unit test passed. Anything rebuilt from the graph belongs
    /// here; anything the service owns (the budget) must not.
    pub fn reset(&mut self) {
        let budget = self.store.budget().cloned();
        *self = Self {
            store: CacheStore::new(budget),
            ..Self::default()
        };
    }

    /// Run the evaluations that follow as read-ahead, or stop (`CACHE-9`).
    ///
    /// One switch for both halves of what "speculative" means, because they
    /// are the same statement:
    ///
    /// - **Rank.** Node results are reserved at the speculative rank, so
    ///   budget pressure empties everything a read-ahead produced before it
    ///   touches anything an interaction paid for. Ranking only the finished
    ///   frame would leave the node results of a speculative pull able to
    ///   evict an interactive entry.
    /// - **Yield.** `cancelled` is asked before every `process()`; a `true`
    ///   ends the pull with [`EvalError::Cancelled`]. The values already
    ///   computed stay cached — each is a complete, correct result — so the
    ///   work is not lost, only the answer.
    ///
    /// `None` restores ordinary evaluation, and is what an interactive
    /// request runs under.
    pub fn set_read_ahead(&mut self, cancelled: Option<CancelCheck>) {
        self.store.set_speculative(cancelled.is_some());
        self.read_ahead = cancelled;
    }

    // ----- registration ----------------------------------------------------

    /// Register (or replace) the processor for `node`. The node is marked
    /// dirty so its next pull recomputes.
    ///
    /// Replacements drop the node's cached values at every path, and the
    /// caches of the owners of the scopes containing it — otherwise a
    /// same-frame pull could serve the scope owner's stale cache and never
    /// reach the replaced processor.
    pub fn register(&mut self, node: NodeId, processor: Arc<dyn NodeProcessor>) {
        self.processors.insert(node, processor);
        self.invalidate_node(node);
        tracing::trace!(
            node = node.raw(),
            "processor registered; node caches dropped"
        );
    }

    // ----- statistics ------------------------------------------------------

    /// Hit / miss tallies and the bytes the result cache is holding.
    ///
    /// Counts every node pull since the evaluator was built, or since the
    /// last [`Self::reset_cache_stats`]. Use it to assert that a workflow
    /// stays cached — that scrubbing back over visited frames recomputes
    /// nothing, that an unrelated edit does not empty a scope — rather than
    /// timing it.
    pub fn cache_stats(&self) -> EvalCacheStats {
        EvalCacheStats {
            hits: self.counters.hits,
            misses_by_reason: self.counters.misses,
            entries: self.store.len(),
            bytes_by_tier: self.store.used_bytes(),
        }
    }

    /// Whether a value is currently cached for `key`.
    #[cfg(test)]
    fn cache_contains(&self, path: &[PathSegment], node: NodeId) -> bool {
        // A path this evaluator never interned cannot be in the cache, so
        // asking must not create an id for it.
        self.paths
            .id_of(path)
            .is_some_and(|path| self.store.contains(&NodeKey { path, node }))
    }

    /// Put a value straight into the result cache.
    ///
    /// Only for tests that need a warm cache without running an evaluation
    /// (document-diff invalidation, for instance, which has no graph).
    #[cfg(test)]
    fn seed_cache(
        &mut self,
        path: &[PathSegment],
        node: NodeId,
        identity: CacheIdentity,
        value: Arc<dyn NodeData>,
    ) {
        let path = self.paths.intern(path);
        self.store.insert(NodeKey { path, node }, identity, value);
    }

    /// Drop the cached values `evicted` names, **parking** the ids this
    /// evaluator does not own for [`Self::take_foreign_evictions`].
    ///
    /// The budget's pots are shared, so the output-stage frame cache and the
    /// shared decode cache can push node results out and be pushed out in
    /// turn. Whoever receives an eviction list routes the ids it does not own
    /// here (`M3-responsiveness/cache.md`, `CACHE-5`) — and because a worker has a third
    /// cache the evaluator cannot reach (`CACHE-8`, in the hooks), what this
    /// call cannot place is kept rather than discarded. Deciding an id
    /// belongs to nobody is the settling pass's job, not this one's.
    pub fn drop_evicted(&mut self, evicted: &[crate::cache_budget::Evicted]) {
        // Simulation tracks first: they hold their own reservations, and an
        // id the store does not know would otherwise be parked as foreign.
        let rest = self.sim.drop_evicted(evicted);
        self.store.drop_evicted(&rest);
    }

    /// Eviction entries the result cache was told about but does not own.
    ///
    /// **The caller must hand these to the cache that does.** The budget has
    /// already released their bytes, so an entry nobody drops makes the
    /// budget under-count real memory and the limit stops being a limit
    /// (`cache_budget`'s module documentation).
    pub fn take_foreign_evictions(&mut self) -> Vec<crate::cache_budget::Evicted> {
        self.store.take_foreign_evictions()
    }

    /// Zero the hit / miss tallies, keeping the cached values.
    ///
    /// The "measure from here" call: a test warms the cache, resets, and then
    /// asserts on the pulls it cares about.
    pub fn reset_cache_stats(&mut self) {
        self.counters = CacheCounters::default();
    }

    /// The processor currently registered for `node`.
    ///
    /// Lets a worker ask an existing registration whether replacing it would
    /// achieve anything (see [`NodeProcessor::rebuild_on_node_change`]) before
    /// paying to construct a new one.
    pub fn processor(&self, node: NodeId) -> Option<&Arc<dyn NodeProcessor>> {
        self.processors.get(&node)
    }

    /// Drop every cached value of `node` at every path and mark it dirty,
    /// keeping its processor registration.
    ///
    /// This is the invalidation half of [`Self::register`], for a node whose
    /// output changed but whose processor holds nothing derived from it. The
    /// caches of the owners of the scopes containing the node go too —
    /// otherwise a same-frame pull could serve a scope owner's stale cache and
    /// never reach the node at all.
    pub fn invalidate_node(&mut self, node: NodeId) {
        // Costs the node's own paths, not a walk over the cache: the store
        // keeps a `NodeId → paths` index precisely because `register()` (and
        // therefore this) runs for every changed node on every parameter tick
        // during a scrub (MED-CORE-07).
        for path in self.store.forget_node(node) {
            self.drop_scope_owner_caches(path);
        }
        self.pull_log.retain(|key, _| key.node != node);
        self.epoch_clock += 1;
        self.node_epochs.insert(node, self.epoch_clock);
        // A replaced or edited stateful node starts its simulation over: its
        // states were made by the processor and parameters it no longer has.
        self.sim.remove_node(node);
        self.store.mark_dirty(NodeKey {
            path: ROOT_PATH,
            node,
        });
    }

    /// Whether `node` (at the root scope) is currently marked dirty.
    pub fn is_dirty(&self, node: NodeId) -> bool {
        self.store.is_dirty(&NodeKey {
            path: ROOT_PATH,
            node,
        })
    }

    // ----- document ---------------------------------------------------------

    /// Set the document nested evaluations resolve layers/compositions from.
    ///
    /// Replacing the document invalidates the scopes whose networks changed
    /// between the old and new snapshots (structural sharing makes untouched
    /// scopes free), so undo/redo and edits never mix cached results across
    /// snapshots. Resolution/frame-rate changes and removed compositions
    /// conservatively drop every cache.
    pub fn set_document(&mut self, document: Arc<Document>) {
        if let Some(old) = self.document.as_ref().cloned() {
            // Media asset edits (path swaps) are invisible to the network
            // diff, so they conservatively drop every cache too.
            let structural_change = old.media_assets != document.media_assets
                || old.compositions.iter().any(|(id, old_comp)| {
                    match document.compositions.get(id) {
                        None => true, // composition removed
                        Some(new_comp) => {
                            old_comp.resolution != new_comp.resolution
                                || old_comp.frame_rate != new_comp.frame_rate
                                || old_comp.background_color != new_comp.background_color
                        }
                    }
                });
            if structural_change {
                tracing::debug!(
                    "document replaced with structural/resolution changes; \
                     invalidating all caches"
                );
                self.invalidate_all();
            } else {
                let changed = document.changed_network_paths(&old);
                if !changed.is_empty() {
                    tracing::debug!(
                        scopes = changed.len(),
                        "document network edits; invalidating changed scopes"
                    );
                }
                for prefix in changed {
                    self.invalidate_scope(&prefix);
                    self.sim_prune_layer(&prefix, &document);
                }
                // Shell-only edits (timing, transform, opacity, blend,
                // parenting) don't change networks but do change what the
                // synthetic shell nodes produce: drop their caches directly.
                for (comp_id, comp) in &document.compositions {
                    let Some(old_comp) = old.compositions.get(comp_id) else {
                        continue;
                    };
                    if Arc::ptr_eq(comp, old_comp) {
                        continue;
                    }
                    // Indexed once per composition. Everything below asks
                    // "where is layer X" per layer — and `Composition`
                    // answers that with a linear scan, so the ancestor walk
                    // alone was O(L²·depth) on every document swap.
                    let old_by_id: HashMap<LayerId, &Layer> =
                        old_comp.layers.iter().map(|l| (l.id, l)).collect();
                    let new_parents: HashMap<LayerId, Option<LayerId>> =
                        comp.layers.iter().map(|l| (l.id, l.parent)).collect();
                    let old_parents: HashMap<LayerId, Option<LayerId>> =
                        old_by_id.iter().map(|(id, l)| (*id, l.parent)).collect();

                    let mut shell_changed: HashSet<LayerId> = HashSet::new();
                    for layer in &comp.layers {
                        let Some(old_layer) = old_by_id.get(&layer.id) else {
                            continue;
                        };
                        if layer_shell_changed(layer, old_layer) {
                            shell_changed.insert(layer.id);
                        }
                    }
                    // A layer's world matrix folds in its whole parent chain,
                    // read straight from the document (REQ-LAYER-001), so an
                    // ancestor's shell edit changes what its descendants
                    // render — including their time placement, since each
                    // ancestor is sampled at its own local frame
                    // (REQ-LAYER-006). The compiled `parent_transform` edge
                    // carries that freshness only while the ancestor is
                    // active: a muted or un-soloed parent is not compiled, so
                    // there is no edge to carry it. Dropping the descendants'
                    // shell caches here covers both cases.
                    //
                    // The chain itself is compared old against new: removing a
                    // layer leaves its children's `parent` dangling (the shell
                    // is untouched, so the layer never enters `shell_changed`)
                    // and `world_matrix` then stops at the missing ancestor —
                    // a changed matrix that nothing else would invalidate.
                    for layer in &comp.layers {
                        let chain = ancestor_chain(&new_parents, layer.id);
                        let old_chain: Option<Vec<LayerId>> = old_by_id
                            .contains_key(&layer.id)
                            .then(|| ancestor_chain(&old_parents, layer.id));
                        let stale = shell_changed.contains(&layer.id)
                            || chain.iter().any(|id| shell_changed.contains(id))
                            || old_chain.is_some_and(|old_chain| {
                                old_chain != chain
                                    || old_chain.iter().any(|id| shell_changed.contains(id))
                            });
                        if !stale {
                            continue;
                        }
                        for role in [
                            NodeRole::Network,
                            NodeRole::Transform,
                            NodeRole::Opacity,
                            NodeRole::Matte,
                            NodeRole::Merge,
                        ] {
                            let Ok(id) = crate::composition::compile::try_deterministic_node_id(
                                *comp_id, layer.id, role,
                            ) else {
                                // Unencodable layers are never compiled into
                                // synthetic nodes (e.g. a muted layer with
                                // `LayerId >= 2^24`), so they hold no cache
                                // entries to drop.
                                continue;
                            };
                            self.store.remove(&NodeKey {
                                path: ROOT_PATH,
                                node: id,
                            });
                        }
                    }
                    // Layer Ref reads the referenced layer's shell (time
                    // placement) at process time — a document-side dependency
                    // invisible to the graph. Drop the scopes of layers whose
                    // networks reference a shell-changed layer so their
                    // layer.ref results recompute (REQ-LAYER-005).
                    if !shell_changed.is_empty() {
                        for layer in &comp.layers {
                            let mut targets = Vec::new();
                            crate::composition::validate::layer_ref_targets(
                                &layer.network,
                                &mut targets,
                            );
                            if targets.iter().any(|t| shell_changed.contains(t)) {
                                self.invalidate_scope(&[PathSegment::Layer(*comp_id, layer.id)]);
                            }
                        }
                    }
                }
                // Layers present only in the old snapshot: drop their scopes.
                for (comp_id, old_comp) in &old.compositions {
                    for layer in &old_comp.layers {
                        let removed = document
                            .compositions
                            .get(comp_id)
                            .is_none_or(|c| c.get_layer(layer.id).is_none());
                        if removed {
                            let prefix = [PathSegment::Layer(*comp_id, layer.id)];
                            self.invalidate_scope(&prefix);
                            self.sim_prune_layer(&prefix, &document);
                        }
                    }
                }
            }
        }
        self.document = Some(document);
    }

    /// Dirty the nodes that read shell fields of the compositions `scopes`
    /// names ([`InvalidationHint::Shell`]).
    ///
    /// The synthetic shell nodes are covered by the document diff in
    /// [`set_document`](Self::set_document); this is the half the diff cannot
    /// see. A node that reads a layer's transform or time placement off the
    /// `Document` has no incoming edge from it, so nothing else marks it
    /// stale and the next pull would serve its cached value.
    ///
    /// Invalidation is at composition granularity, and drops the reader's
    /// whole layer scope the way the `layer.ref` referrer pass above does: a
    /// scope's `layer` names the edited shell, but which readers look at it
    /// depends on each reader's own `layer` parameter, which only the node
    /// type knows how to resolve — and a reader nested in a subnet is at a
    /// path this walk does not enumerate.
    ///
    /// That composition filter is the whole answer only for a reader that
    /// cannot name a composition other than its own, which `layer.ref` and
    /// `layer.info` cannot. `comp.info` can, so its target **is** resolved —
    /// see [`names_an_edited_composition`].
    ///
    /// [`InvalidationHint::Shell`]: crate::runtime::InvalidationHint::Shell
    pub fn invalidate_shell_readers(&mut self, scopes: &[ShellScope]) {
        self.invalidate_readers_of(scopes, SHELL_READER_TYPE_KEYS);
    }

    /// The walk [`invalidate_shell_readers`](Self::invalidate_shell_readers)
    /// runs, with the reader types as an argument.
    ///
    /// Split out so the walk itself is testable without a document made of
    /// real reader nodes: a test passes a type it builds a document out of,
    /// while the production path above passes `SHELL_READER_TYPE_KEYS`. So
    /// nothing is swapped out under `cfg(test)` and the caller of record
    /// stays the one that runs.
    fn invalidate_readers_of(&mut self, scopes: &[ShellScope], keys: &[&str]) {
        if scopes.is_empty() || keys.is_empty() {
            return;
        }
        let Some(document) = self.document.clone() else {
            return;
        };
        for (comp_id, comp) in &document.compositions {
            // A reader sitting **in** an edited composition is affected
            // whatever it names: the `-1` default is that composition, and a
            // layer-scoped target is one of its own layers. Asking only this
            // is what the walk used to do, and for `layer.ref` / `layer.info`
            // it stays the whole question.
            let own = scopes.iter().any(|scope| scope.comp == *comp_id);
            for layer in &comp.layers {
                let reads_an_edit = if own {
                    holds_a_node_of(&layer.network, keys)
                } else {
                    names_an_edited_composition(&layer.network, keys, scopes)
                };
                if reads_an_edit {
                    self.invalidate_scope(&[PathSegment::Layer(*comp_id, layer.id)]);
                }
            }
        }
    }

    // ----- dirty propagation -----------------------------------------------

    /// Mark `node` and every node reachable downstream from it dirty (root
    /// scope).
    ///
    /// This is the **push** half of the model: invoked when a node's
    /// parameters (or wiring) change so that the next pull recomputes the
    /// affected subgraph and serves everything else from cache.
    pub fn mark_dirty(&mut self, graph: &Graph, node: NodeId) {
        self.mark_dirty_at(graph, &[], node);
    }

    /// [`mark_dirty`](Self::mark_dirty) for a node inside the network scope
    /// `path` (e.g. `&[PathSegment::Layer(comp, layer)]`).
    ///
    /// Also drops the cached values of the scope's owner (and its ancestor
    /// owners), so the next same-frame pull re-enters the dirtied network
    /// instead of serving the boundary's stale cache.
    pub fn mark_dirty_at(&mut self, graph: &Graph, path: &[PathSegment], node: NodeId) {
        // One indexed pass instead of a full edge scan (and a fresh `Vec`) per
        // dirtied node.
        let path_id = self.paths.intern(path);
        let index = self.graph_index(graph, path_id);
        // Terminates on a walk-local set, not on "already dirty": a node that
        // was registered but never pulled in this scope carries a dirty flag
        // from registration, and stopping there would hide its downstream. A
        // node reached only through a self-pulling time node
        // ([`NodeProcessor::pulls_inputs_itself`]) is exactly that — it is only
        // ever evaluated in shifted scopes.
        let mut visited = HashSet::new();
        let mut stack = vec![node];
        let mut dirtied: HashSet<NodeKey> = HashSet::new();
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            let key = NodeKey {
                path: path_id,
                node: current,
            };
            self.store.mark_dirty(key);
            stack.extend_from_slice(index.out_nodes(current));
            self.drop_time_shift_scopes(path_id, current);
            dirtied.insert(key);
        }
        self.drop_iteration_scopes(&dirtied);
        self.drop_scope_owner_caches(path_id);
    }

    /// Drop every cached value and clear the dirty set (forces a full recompute
    /// on the next pull). Processor registrations are kept.
    pub fn invalidate_all(&mut self) {
        self.store.clear();
        self.sim.clear();
        // Scope state is derived from evaluation and rebuilt on the next
        // entry, so a full invalidation drops it too: keeping it would hold
        // the bindings' frame buffers (and the `Graph` clones inside
        // `scope_reach`) alive behind an otherwise empty cache
        // (MED-CORE-07).
        self.scope_owners.clear();
        self.pull_log.clear();
        self.time_shift_scopes.clear();
        self.iteration_scopes.clear();
        self.retired_scopes.clear();
        self.scope_bindings.clear();
        self.scope_reach.clear();
        self.graph_index.clear();
        // Nothing keyed by a `PathId` survives the lines above, so the
        // interner can start over — the one point where it gives ids back.
        // The current scope is re-interned so `path_id` keeps naming the
        // same path it did.
        //
        // Reissuing ids is only safe because no evaluation is in flight: a
        // pull's `run` and `visiting` maps hold `PathId`s that would silently
        // start naming *different* paths. `EvalScope` — the whole of what a
        // processor can reach — exposes no invalidation, so this cannot run
        // underneath one.
        self.paths.clear();
        self.path_id = self.paths.intern(&self.path);
    }

    /// Drop cached values and dirty flags for every node whose path starts
    /// with `prefix` (e.g. one layer's network, subnets included).
    ///
    /// The cached values of the nodes that *own* matching scopes (network
    /// boundary nodes, subnet nodes) — and of the owners of every ancestor
    /// scope — are dropped as well: their recompute marks them fresh, which
    /// cascades to their downstream in the parent graph on the next pull.
    pub fn invalidate_scope(&mut self, prefix: &[PathSegment]) {
        // The prefix names a set of interned paths; drop each path through the
        // path index in `O(entries under prefix)` rather than scanning the cache.
        let under = self.paths.ids_under(prefix);
        for &path_id in &under {
            self.store.forget_path(path_id);
        }
        // Before the prune: the owner of the scope named by `prefix` is
        // itself recorded under `prefix`, and dropping the record first would
        // leave its cached value behind.
        let prefix_id = self.paths.intern(prefix);
        self.drop_scope_owner_caches(prefix_id);
        self.prune_scope_state(&under);
    }

    /// Forget the per-scope state of every scope under `prefix`.
    ///
    /// `scope_bindings` holds `Arc<dyn NodeData>` values — an adjustment
    /// layer's composited lower stack is a frame buffer — and `scope_reach`
    /// holds a `Graph` clone. Neither was ever pruned, so deleting layers
    /// through a long session leaked one of each per removed scope
    /// (MED-CORE-07).
    fn prune_scope_state(&mut self, under: &HashSet<PathId>) {
        self.scope_owners.retain(|scope, _| !under.contains(scope));
        self.iteration_scopes.retain(|_, scopes| {
            scopes.retain(|scope| !under.contains(scope));
            !scopes.is_empty()
        });
        self.scope_bindings
            .retain(|scope, _| !under.contains(scope));
        self.scope_reach.retain(|scope, _| !under.contains(scope));
        // Holds a `Graph` clone too, for the same reason.
        self.graph_index.retain(|scope, _| !under.contains(scope));
        self.pull_log.retain(|key, _| !under.contains(&key.path));
    }

    /// Drop the cached values under every shift scope that `node` opened
    /// from the scope `parent`: the shifted pulls read the same graph, so
    /// they go stale together with the node that spawned them.
    fn drop_time_shift_scopes(&mut self, parent: PathId, node: NodeId) {
        let Some(scopes) = self.time_shift_scopes.get(&node) else {
            return;
        };
        let parent_path = self.paths.path(parent);
        let owned: Vec<&[PathSegment]> = scopes
            .iter()
            .map(|id| self.paths.path(*id))
            .filter(|path| path.len() == parent_path.len() + 1 && path.starts_with(parent_path))
            .collect();
        let under = self.paths.ids_under_any(&owned);
        if under.is_empty() {
            return;
        }
        for &path_id in &under {
            self.store.forget_path(path_id);
        }
        self.drop_sim_under(&under);
        self.prune_scope_state(&under);
    }

    /// Drop the cached values under every `Iteration` scope owned by one of
    /// the `dirtied` nodes. The body of an iteration reads its input through
    /// bindings, so an edit upstream leaves iterations the next pull no longer
    /// enters (fewer pieces) holding stale values until the owner is dirtied
    /// again; dropping them all here keeps them from outliving their input.
    fn drop_iteration_scopes(&mut self, dirtied: &HashSet<NodeKey>) {
        let owned: Vec<PathId> = dirtied
            .iter()
            .filter_map(|key| self.iteration_scopes.get(key))
            .flatten()
            .copied()
            .collect();
        if owned.is_empty() {
            return;
        }
        let paths: Vec<&[PathSegment]> = owned.iter().map(|id| self.paths.path(*id)).collect();
        let under = self.paths.ids_under_any(&paths);
        for &path_id in &under {
            self.store.forget_path(path_id);
        }
        self.drop_sim_under(&under);
        self.prune_scope_state(&under);
    }

    /// Record that the shift scope `scope` was entered, retiring the owner's
    /// least recently entered scopes beyond the cap. A scope on the active
    /// path is never retired.
    fn touch_time_shift_scope(&mut self, owner: NodeId, scope: PathId) {
        let live = self.time_shift_scopes.entry(owner).or_default();
        live.retain(|id| *id != scope);
        live.push(scope);
        while live.len() > MAX_TIME_SHIFT_SCOPES_PER_OWNER {
            let paths = &self.paths;
            let active = &self.path;
            let Some(index) = live
                .iter()
                .position(|id| !active.starts_with(paths.path(*id)))
            else {
                break;
            };
            self.retired_scopes.push(live.remove(index));
        }
    }

    /// Drop the cache entries and state of retired shift scopes and release
    /// their ids. Runs only at the start of a top-level pull, when no
    /// `NodeKey` held by a pull can name them.
    fn release_retired_scopes(&mut self) {
        if self.retired_scopes.is_empty() {
            return;
        }
        let live: HashSet<PathId> = self.time_shift_scopes.values().flatten().copied().collect();
        let retired = std::mem::take(&mut self.retired_scopes);
        // Entered again since it was retired: it is live, keep it.
        let dead: Vec<&[PathSegment]> = retired
            .iter()
            .filter(|id| !live.contains(id))
            .map(|id| self.paths.path(*id))
            .collect();
        let under = self.paths.ids_under_any(&dead);
        for &path_id in &under {
            self.store.forget_path(path_id);
        }
        // Before `release` below hands the ids out again: a track left under
        // a released id would be found by whatever path gets it next.
        self.drop_sim_under(&under);
        self.prune_scope_state(&under);
        // A nested scope of another owner can sit under a retired one.
        for scopes in self.time_shift_scopes.values_mut() {
            scopes.retain(|id| !under.contains(id));
        }
        self.paths.release(&under);
    }

    /// Drop cached/dirty entries for the owners of `scope` and of every
    /// ancestor scope (e.g. for `[layer, subnet]`: the subnet node *and* the
    /// layer boundary).
    fn drop_scope_owner_caches(&mut self, scope: PathId) {
        let segments = self.paths.path(scope);
        let owners: Vec<NodeKey> = self
            .scope_owners
            .iter()
            .filter(|(owned, _)| segments.starts_with(self.paths.path(**owned)))
            .flat_map(|(_, owners)| owners.iter().copied())
            .collect();
        for owner in owners {
            self.store.remove(&owner);
        }
    }

    // ----- binding-scoped invalidation (MED-CORE-02) ------------------------

    /// Drop what a scope's changed bindings can reach, and nothing else.
    ///
    /// Freshness propagation alone would recompute the affected nodes that
    /// this pull actually visits, but a node the pull skips (a bypassed
    /// consumer's unused branch, a network evaluated for a different output)
    /// would keep a value produced from the previous bindings and be served
    /// it later, when the interface node is a plain cache hit. Dropping the
    /// reachable keys is what closes that window — the point of the unit is
    /// that "reachable" is no longer "the whole scope".
    fn invalidate_changed_bindings(&mut self, graph: &Graph, changed: &[String]) {
        let scope_id = self.path_id;
        self.refresh_scope_reach(graph, scope_id);
        // SAFETY of index: `refresh_scope_reach` just inserted the entry.
        let reach = &self.scope_reach[&scope_id];
        let mut affected: HashSet<NodeId> = HashSet::new();
        let mut traceable = true;
        for name in changed {
            match reach.downstream.get(name) {
                Some(nodes) => affected.extend(nodes.iter().copied()),
                // No interface node in this graph exposes an output port of
                // that name, so nothing here declares where the value goes.
                // A graph with no interface node at all lands here too. Fall
                // back to dropping the whole scope rather than guessing.
                None => {
                    traceable = false;
                    break;
                }
            }
        }

        let scope = self.paths.path(scope_id);
        if !traceable {
            tracing::debug!(
                scope_depth = scope.len(),
                "scope re-entered with a binding no interface port claims; \
                 dropping every scoped cache"
            );
            let under = self.paths.ids_under(scope);
            for &path_id in &under {
                self.store.forget_path(path_id);
            }
            return;
        }
        if affected.is_empty() {
            return;
        }
        tracing::debug!(
            scope_depth = scope.len(),
            affected = affected.len(),
            "scope re-entered with changed bindings; dropping what they reach"
        );
        // Drop affected nodes directly inside `scope_id` (`O(|affected|)`)
        // and only descendant paths of `scope` whose entry segment is owned by
        // an affected node (`O(affected descendants)`), leaving unrelated
        // scopes and unaffected nodes completely untouched (`MED-CORE-20`).
        let scope_len = scope.len();
        let drop_paths: Vec<PathId> = self
            .paths
            .strict_descendants(scope)
            .map(|descendants| {
                descendants
                    .iter()
                    .copied()
                    .filter(|&desc_id| {
                        let desc_path = self.paths.path(desc_id);
                        desc_path
                            .get(scope_len)
                            .is_some_and(|seg| match scope_owner_node(seg) {
                                Some(owner) => affected.contains(&owner),
                                None => true,
                            })
                    })
                    .collect()
            })
            .unwrap_or_default();
        for node in affected {
            self.store.remove(&NodeKey {
                path: scope_id,
                node,
            });
        }
        for path_id in drop_paths {
            self.store.forget_path(path_id);
        }
    }

    /// Make `self.scope_reach[scope]` describe `graph`, rebuilding it only
    /// when the scope's graph is a different object than last time.
    fn refresh_scope_reach(&mut self, graph: &Graph, scope: PathId) {
        let current = self
            .scope_reach
            .get(&scope)
            .is_some_and(|reach| reach.graph.ptr_eq(graph));
        if !current {
            self.scope_reach.insert(scope, ScopeReach::of(graph));
        }
    }

    /// The wire adjacency of `graph` as seen from `scope`, rebuilding it only
    /// when that scope's graph is a different object than last time.
    ///
    /// Keyed by scope so subnet recursion — which evaluates a *different*
    /// graph one level down — cannot be served the parent's adjacency.
    fn graph_index(&mut self, graph: &Graph, scope: PathId) -> Arc<GraphIndex> {
        if let Some(index) = self.graph_index.get(&scope)
            && index.graph.ptr_eq(graph)
        {
            return index.clone();
        }
        let index = Arc::new(GraphIndex::of(graph));
        self.graph_index.insert(scope, index.clone());
        index
    }

    /// [`Self::graph_index`] for the scope currently being evaluated.
    fn current_graph_index(&mut self, graph: &Graph) -> Arc<GraphIndex> {
        self.graph_index(graph, self.path_id)
    }

    /// Run `pull` standing where a binding's producer stood: the evaluation
    /// stacks cut back to `anchor`, then restored.
    ///
    /// The producer's `process` is still running further down the real stack;
    /// what a re-pull needs is its view — its path, graph, node and bindings —
    /// so the pull's cache entries land in the producer's scope
    /// (`<producer scope>/TimeShift(producer, frame)`) and not under whatever
    /// inner scope asked. Everything cut off is put back whatever `pull`
    /// returns, because the stacks are balanced by construction and a missed
    /// restore would corrupt the evaluation that is still in flight.
    fn at_anchor<T>(
        &mut self,
        anchor: Anchor,
        pull: impl FnOnce(&mut Self) -> Result<T, EvalError>,
    ) -> Result<T, EvalError> {
        if anchor.path_len > self.path.len()
            || anchor.active_len > self.active_scopes.len()
            || anchor.bindings_len > self.bindings_stack.len()
            || anchor.processing_len > self.processing.len()
            || anchor.processing_len > self.processing_graphs.len()
        {
            return Err(EvalError::ProcessFailed {
                node: NodeId::new(0),
                source: anyhow::anyhow!("the scope that produced these bindings is gone"),
            });
        }
        let path = self.path.split_off(anchor.path_len);
        let active = self.active_scopes.split_off(anchor.active_len);
        let bindings = self.bindings_stack.split_off(anchor.bindings_len);
        let changes = self.binding_changes.split_off(anchor.bindings_len);
        let processing = self.processing.split_off(anchor.processing_len);
        let graphs = self.processing_graphs.split_off(anchor.processing_len);
        let path_id = std::mem::replace(&mut self.path_id, anchor.path_id);

        let result = pull(self);

        self.path_id = path_id;
        self.path.extend(path);
        self.active_scopes.extend(active);
        self.bindings_stack.extend(bindings);
        self.binding_changes.extend(changes);
        self.processing.extend(processing);
        self.processing_graphs.extend(graphs);
        result
    }

    // ----- evaluation ------------------------------------------------------

    /// Pull-evaluate `output` for `ctx` at the root scope, returning its
    /// computed value.
    ///
    /// Inputs are evaluated recursively (depth-first). Nodes not reachable from
    /// `output` are never touched, satisfying "unused nodes are not evaluated".
    pub fn evaluate(
        &mut self,
        graph: &Graph,
        output: NodeId,
        ctx: &EvalContext,
    ) -> Result<Arc<dyn NodeData>, EvalError> {
        self.evaluate_at(&[], graph, output, ctx)
    }

    /// [`evaluate`](Self::evaluate) with the ownership path seeded to
    /// `path`, so cache keys and [`EvalScope::path`] match an evaluation
    /// reached through the owners in `path` (e.g. previewing a node inside
    /// a layer's network: `&[PathSegment::Layer(comp, layer)]`,
    /// REQ-LAYER-007/011).
    pub fn evaluate_at(
        &mut self,
        path: &[PathSegment],
        graph: &Graph,
        output: NodeId,
        ctx: &EvalContext,
    ) -> Result<Arc<dyn NodeData>, EvalError> {
        // `path_id` must name `path` before anything builds a cache key:
        // the two are one value in two forms, and a stale id here would give
        // this pull another scope's cached results.
        self.release_retired_scopes();
        self.path = path.to_vec();
        self.path_id = self.paths.intern(path);
        self.active_scopes = path.to_vec();
        self.bindings_stack.clear();
        self.bindings_stack.push(Bindings::default());
        self.binding_changes.clear();
        self.binding_changes.push(Vec::new());
        // Per-port freshness only describes the pull that recorded it.
        self.fresh_output_ports.clear();
        self.timings.clear();
        self.evaluate_inner(graph, output, ctx, 0)
    }

    /// Per-node wall-clock durations of every `process()` run by the most
    /// recent top-level evaluation (cache hits report nothing). Keyed by
    /// [`NodeId`] alone — ids are globally unique, and the display consumer
    /// (node editor load readout) does not distinguish owner instances.
    pub fn take_timings(&mut self) -> Vec<(NodeId, std::time::Duration)> {
        std::mem::take(&mut self.timings)
    }

    /// Shared tail of [`evaluate`](Self::evaluate) and
    /// [`EvalScope::evaluate_sub`]: runs the pull with the path/bindings
    /// state already set up by the caller.
    fn evaluate_inner(
        &mut self,
        graph: &Graph,
        output: NodeId,
        ctx: &EvalContext,
        depth: usize,
    ) -> Result<Arc<dyn NodeData>, EvalError> {
        if graph.node(output).is_none() {
            return Err(EvalError::NodeNotFound(output));
        }
        let span = tracing::debug_span!("evaluate", output = output.raw(), frame = ctx.frame);
        let _guard = span.enter();
        let mut run = HashMap::new();
        let mut visiting = HashSet::new();
        let result = self.eval_node(graph, output, ctx, &mut run, &mut visiting, depth);
        match &result {
            Ok((_, fresh)) => tracing::debug!(fresh = fresh, "evaluation complete"),
            Err(err) => tracing::debug!(%err, "evaluation failed"),
        }
        let (value, fresh) = result?;
        self.last_sub_fresh = fresh;
        Ok(value)
    }

    /// Returns `(value, fresh)` where `fresh` is `true` if the node was
    /// recomputed during this pull (as opposed to served from cache).
    fn take_input_buffer(&mut self, len: usize) -> Vec<Option<Arc<dyn NodeData>>> {
        let mut buf = self.input_scratch.pop().unwrap_or_default();
        buf.clear();
        buf.resize(len, None);
        buf
    }

    fn return_input_buffer(&mut self, mut buf: Vec<Option<Arc<dyn NodeData>>>) {
        buf.clear();
        if self.input_scratch.len() < 64 {
            self.input_scratch.push(buf);
        }
    }

    fn eval_node(
        &mut self,
        graph: &Graph,
        node: NodeId,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        depth: usize,
    ) -> Result<(Arc<dyn NodeData>, bool), EvalError> {
        let mut input_values = self.take_input_buffer(0);
        let outcome =
            self.eval_node_with_inputs(graph, node, ctx, run, visiting, depth, &mut input_values);
        self.return_input_buffer(input_values);
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_node_with_inputs(
        &mut self,
        graph: &Graph,
        node: NodeId,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        depth: usize,
        input_values: &mut Vec<Option<Arc<dyn NodeData>>>,
    ) -> Result<(Arc<dyn NodeData>, bool), EvalError> {
        if depth >= MAX_EVALUATION_DEPTH {
            return Err(EvalError::DepthLimitExceeded {
                node,
                limit: MAX_EVALUATION_DEPTH,
            });
        }
        let key = NodeKey {
            path: self.path_id,
            node,
        };

        // Already computed in this pull → reuse (diamond de-duplication).
        if let Some(cached) = run.get(&key) {
            return Ok(cached.clone());
        }
        // Re-entering a node still on the recursion stack means a cycle.
        if !visiting.insert(key) {
            return Err(EvalError::CycleDetected(node));
        }

        let node_ref = graph
            .node(node)
            .cloned()
            .ok_or(EvalError::NodeNotFound(node))?;

        // Incoming edges (endpoint metadata only — nothing is pulled yet).
        // Read from the scope's adjacency index rather than scanning every
        // edge in the graph once per visited node.
        let index = self.current_graph_index(graph);
        let in_edges = index.in_edges(node);

        // A bypassed node first derives its pass-through plan from the
        // declared port types: per output port, the single input port whose
        // connected value it passes through. Only those inputs are pulled —
        // unused inputs, parameter resolution, and the processor stay
        // untouched on the pass-through path, so a failing unused input or
        // parameter source cannot fail the bypass. A `None` plan (some
        // output port has no matching connected input) falls back to normal
        // processing below.
        let bypassed = node_ref.metadata.bypassed;
        let bypass_plan = if bypassed {
            bypass_passthrough_plan(&node_ref, in_edges)
        } else {
            None
        };

        input_values.clear();
        input_values.resize(node_ref.inputs.len(), None);
        let mut any_input_fresh = false;

        if let Some(plan) = &bypass_plan {
            for (target_port, source, source_port) in in_edges
                .iter()
                .filter(|(port, _, _)| plan.contains(&(port.0 as usize)))
            {
                self.pull_input(
                    graph,
                    node,
                    *target_port,
                    *source,
                    *source_port,
                    ctx,
                    input_values,
                    &mut any_input_fresh,
                    run,
                    visiting,
                    depth,
                )?;
            }
            if let Some(passed) = bypass_passthrough(&node_ref, input_values, plan) {
                // Pass-through path: no parameter resolution, no processor
                // (no timing recorded — no work was done). Cache validity
                // consumes the freshness of the used inputs pulled above:
                // a recomputed used input re-runs the pass-through, same
                // as a normal node. There is no frame check — the value is
                // a pure function of the used inputs, and the processor
                // (which could declare time dependence) is never consulted
                // on this path — hence `TimeKey::TIMELESS`. Parameters, and
                // so any expression on them, are not read either: the value
                // is an input handed straight through.
                let identity = CacheIdentity::of(ctx, false, true, 0);
                // Classified with the same reasons as the processing path so
                // `cache_stats()` reports one vocabulary — a pass-through
                // node that stopped caching has to be as visible as any
                // other.
                let miss = if self.store.is_dirty(&key) {
                    Some(CacheMiss::Dirty)
                } else if any_input_fresh {
                    Some(CacheMiss::InputFresh)
                } else {
                    match self.store.peek(&key) {
                        Some(entry) => entry.identity.mismatch(&identity),
                        None => Some(CacheMiss::NoEntry),
                    }
                };
                self.counters.record(miss);
                let result = if miss.is_none() {
                    // SAFETY of expect: a `None` miss implies the entry exists.
                    let value = self.store.get_used(&key).expect("cache hit has a value");
                    (value, false)
                } else {
                    self.store.insert(key, identity, passed.clone());
                    (passed, true)
                };
                visiting.remove(&key);
                run.insert(key, result.clone());
                return Ok(result);
            }
            // A selected input's value does not carry the output port's
            // type — only possible with a type-invalid edge (edge creation
            // is type-filtered). Fall through: pull the remaining inputs
            // and process the node normally.
        }

        // Evaluate upstream inputs into per-port slots (port order). Slots
        // a failed bypass attempt already pulled are skipped.
        let self_pulling = self
            .processors
            .get(&node)
            .is_some_and(|p| p.pulls_inputs_itself());
        for (target_port, source, source_port) in in_edges {
            if self_pulling
                && !node_ref
                    .inputs
                    .get(target_port.0 as usize)
                    .is_some_and(|port| port.is_param)
            {
                continue;
            }
            self.pull_input(
                graph,
                node,
                *target_port,
                *source,
                *source_port,
                ctx,
                input_values,
                &mut any_input_fresh,
                run,
                visiting,
                depth,
            )?;
        }

        let processor = self
            .processors
            .get(&node)
            .cloned()
            .ok_or(EvalError::MissingProcessor(node))?;

        // Parameter ports (REQ-LAYER-008 generalized): a connected
        // `is_param` port drives its parameter — strip the input so
        // processors never see it (all-input scanners like merge stay
        // correct) and convert the value before stored-parameter
        // resolution, so an overridden parameter's stored source is never
        // resolved (a dangling/cyclic stored binding must not fail the
        // node, and an overridden keyframed fallback must not force
        // per-frame recomputes). Unconnected ports and conversion failures
        // fall back to the stored parameter. Freshness of the driving
        // input is already in `any_input_fresh`.
        //
        // Identifier parameters are decided *before* the wires and never by
        // them: a reference is whatever the stored value statically names, or
        // nothing at all (`ParameterValue::identifier`). An id that changed
        // per frame could not be reserved by `Document::id_watermarks`, so a
        // fresh allocation would land on it and reconnect the reference to
        // unrelated footage (REQ-LAYER-009); ignoring the wire here is what
        // makes the reserved set and the evaluated set the same one. The port
        // stays visible and can still be disconnected — an existing document
        // must keep opening — and `ravel-cli render` reports every parameter
        // this drops (`docs/implementation/M1-correctness/render-warning-channel.md`).
        let overlays = parameter_overlays(&node_ref, input_values);
        let overridden =
            |key: &str| -> bool { overlays.iter().any(|(overlaid, _)| overlaid == key) };

        let time_dependent =
            processor.is_time_dependent() || node_has_animated_params(&node_ref, &overridden);
        let expressions = node_expression_digest(&node_ref, &overridden);

        // Resolve the *channel-backed* parameters before the cache decision:
        // a `NodeOutput` source is a hidden dependency, and a same-frame
        // change there must force a recompute (REQ-LAYER-004). Constants
        // cannot be fresh and are not needed to decide anything, so their
        // materialisation — which clones strings, path points and curves —
        // waits for the miss path (HIGH-03). Overridden keys are skipped
        // entirely and receive their overlay instead.
        let options = ResolveOptions {
            skip: &overridden,
            budget: ResolveBudget {
                owner: node_ref.id,
                depth,
            },
        };
        let (resolved_channels, params_fresh) =
            self.resolve_channel_params(graph, &node_ref, ctx, run, visiting, options)?;

        // Decide whether the cached value is still valid. Everything the
        // value is specific to lives in `CacheIdentity`; the freshness of
        // this pull (dirty, recomputed inputs, fresh parameter sources) is
        // checked first because it outranks any stored identity.
        let identity = CacheIdentity::of(ctx, time_dependent, bypassed, expressions);
        let miss = if self.store.is_dirty(&key) {
            Some(CacheMiss::Dirty)
        } else if any_input_fresh {
            Some(CacheMiss::InputFresh)
        } else if params_fresh {
            Some(CacheMiss::ParamsFresh)
        } else {
            match self.store.peek(&key) {
                Some(entry) => entry.identity.mismatch(&identity),
                None => Some(CacheMiss::NoEntry),
            }
        };

        // A self-pulling node has no eager pull to deliver its inputs'
        // freshness: replay the shifted pulls its cached value was made from.
        // Only worth doing when nothing else already forces a recompute.
        let miss = if miss.is_none()
            && processor.pulls_inputs_itself()
            && self.shifted_pulls_are_fresh(graph, node, key, ctx)
        {
            Some(CacheMiss::InputFresh)
        } else {
            miss
        };

        // A network interface node also carries the scope's bindings, which
        // are values and therefore outside `CacheIdentity`. Checking them
        // last is deliberate: `BindingsChanged` may only be the reason when
        // nothing else is, because it is the one reason that leaves the
        // node's other output ports unchanged.
        let interface = network::is_in_node(&node_ref);
        let rebound = if interface {
            rebound_output_ports(
                &node_ref,
                self.binding_changes
                    .last()
                    .map_or(&[][..], |v| v.as_slice()),
            )
        } else {
            Vec::new()
        };
        let miss = if miss.is_none() && !rebound.is_empty() {
            Some(CacheMiss::BindingsChanged)
        } else {
            miss
        };
        self.counters.record(miss);

        match miss {
            None => {
                tracing::trace!(
                    node = node.raw(),
                    frame = ctx.frame,
                    time_dependent,
                    "cache hit"
                );
            }
            Some(CacheMiss::FrameAdvanced) => {
                // The signal for animation correctness: a time-varying node
                // (animated params or time-dependent processor) being
                // re-pulled at a new position. Its *absence* during playback
                // means the cache is wrongly considered fresh.
                tracing::debug!(
                    node = node.raw(),
                    type_key = %node_ref.type_key,
                    frame = ctx.frame,
                    ticks = identity.time.ticks(),
                    cached_ticks = self
                        .store
                        .peek(&key)
                        .map(|entry| entry.identity.time.ticks()),
                    "time-varying node re-pulled at new position"
                );
            }
            Some(miss) => {
                tracing::trace!(
                    node = node.raw(),
                    type_key = %node_ref.type_key,
                    frame = ctx.frame,
                    reason = miss.as_str(),
                    "cache miss"
                );
            }
        }

        let result = if miss.is_none() {
            // SAFETY of expect: a `None` miss implies the entry exists.
            let value = self.store.get_used(&key).expect("cache hit has a value");
            (value, false)
        } else {
            // Only now are the constants materialised: this is the one path
            // that hands parameters to a processor.
            let mut params =
                self.materialize_params(&node_ref, resolved_channels, &overridden, ctx);
            for (param_key, resolved) in overlays {
                params.set(&param_key, resolved);
            }
            // The one place read-ahead can give way (`CACHE-9`). Checked
            // *here* rather than on entry to `eval_node`, because the pull is
            // top-down: a node's own check runs before its inputs are
            // evaluated, so it would have passed long before the interactive
            // request landed. Immediately before `process()` is where the
            // cost is about to be paid, and it is the one site every node
            // routes through.
            if let Some(cancelled) = &self.read_ahead
                && cancelled()
            {
                return Err(EvalError::Cancelled(node));
            }
            let span = tracing::debug_span!(
                "node_process",
                node = node.raw(),
                type_key = %node_ref.type_key
            );
            let _guard = span.enter();
            self.processing.push((key, depth));
            self.processing_graphs.push(graph.clone());
            self.pull_log.remove(&key);
            let started = std::time::Instant::now();
            let produced = processor
                .process(&node_ref, ctx, input_values, &params, self)
                .map_err(|source| EvalError::ProcessFailed { node, source });
            self.timings.push((node, started.elapsed()));
            self.processing.pop();
            self.processing_graphs.pop();
            let value = produced?;
            self.store.insert(key, identity, value.clone());
            (value, true)
        };

        if interface {
            // Report the interface node's freshness per output port, so a
            // rebound `source` does not drag the consumers of `t` or
            // `base_geometry` along with it. Only a binding-only recompute
            // can leave a port unchanged; every other reason (dirty, time,
            // resolution, fresh parameter source) moves all of them, and the
            // entry is removed so no consumer reads a narrower answer than
            // the node deserves.
            match (result.1, miss) {
                (true, Some(CacheMiss::BindingsChanged)) => {
                    let ports = (0..node_ref.outputs.len())
                        .map(|index| rebound.contains(&index))
                        .collect();
                    self.fresh_output_ports.insert(key, ports);
                }
                _ => {
                    self.fresh_output_ports.remove(&key);
                }
            }
        }

        visiting.remove(&key);
        run.insert(key, result.clone());
        Ok(result)
    }

    /// Whether `port` of `source` — a node this pull recomputed — actually
    /// delivered a new value.
    ///
    /// Only a network interface node recomputed for a binding change reports
    /// freshness per port (see `fresh_output_ports`); for every other node a
    /// recompute makes all of its outputs fresh.
    fn output_port_is_fresh(&self, source: NodeId, port: OutputPortIndex) -> bool {
        if self.fresh_output_ports.is_empty() {
            return true;
        }
        let key = NodeKey {
            path: self.path_id,
            node: source,
        };
        match self.fresh_output_ports.get(&key) {
            Some(ports) => ports.get(port.0 as usize).copied().unwrap_or(true),
            None => true,
        }
    }

    /// The shifted pull behind [`EvalScope::evaluate_input_at`]. `log` records
    /// it in `pull_log` so the cache replays it on a hit; a stateful node's
    /// fill passes `false`, because it validates by the premise hash instead
    /// and a replay of one pull per simulated frame would cost O(frames) on
    /// every cache hit.
    fn pull_input_at(
        &mut self,
        node: &Node,
        port: usize,
        frame: u64,
        ctx: &EvalContext,
        log: bool,
    ) -> Result<Option<Arc<dyn NodeData>>, EvalError> {
        let Some(graph) = self.processing_graphs.last().cloned() else {
            return Err(EvalError::ProcessFailed {
                node: node.id,
                source: anyhow::anyhow!("evaluate_input_at called outside process"),
            });
        };
        let index = self.current_graph_index(&graph);
        let Some(&(_, source, source_port)) = index
            .in_edges(node.id)
            .iter()
            .find(|(target, _, _)| target.0 as usize == port)
        else {
            // Nothing wired: no dependency to replay, so nothing to record.
            return Ok(None);
        };
        if log && let Some((key, _)) = self.processing.last() {
            let pulls = self.pull_log.entry(*key).or_default();
            if !pulls.contains(&(port, frame)) {
                pulls.push((port, frame));
            }
        }
        let value = self.evaluate_time_shifted(node.id, frame, &graph, source, ctx)?;
        let port_count = graph.node(source).map_or(1, |n| n.outputs.len());
        PortRecord::extract(&value, port_count, source_port)
            .map(Some)
            .ok_or_else(|| EvalError::ProcessFailed {
                node: source,
                source: anyhow::anyhow!("edge from port {source_port:?} has no value"),
            })
    }

    /// Replay the shifted pulls `node`'s cached value was made from; `true` if
    /// any recomputed (or failed, which `process` then reports).
    fn shifted_pulls_are_fresh(
        &mut self,
        graph: &Graph,
        node: NodeId,
        key: NodeKey,
        ctx: &EvalContext,
    ) -> bool {
        let Some(pulls) = self.pull_log.get(&key).cloned() else {
            return false;
        };
        let index = self.current_graph_index(graph);
        let mut fresh = false;
        for (port, frame) in pulls {
            let Some(&(_, source, _)) = index
                .in_edges(node)
                .iter()
                .find(|(target, _, _)| target.0 as usize == port)
            else {
                return true;
            };
            match self.evaluate_time_shifted(node, frame, graph, source, ctx) {
                Ok(_) => fresh |= self.last_sub_fresh,
                Err(_) => return true,
            }
        }
        fresh
    }

    /// Pull the incoming edge at `target_port` of `node` into
    /// `input_values`, OR-ing the source's freshness into `any_input_fresh`.
    /// Slots already filled are skipped (the bypass plan may name one input
    /// for several output ports, and a failed bypass attempt re-enters the
    /// normal path with the used slots already pulled).
    #[allow(clippy::too_many_arguments)]
    fn pull_input(
        &mut self,
        graph: &Graph,
        node: NodeId,
        target_port: InputPortIndex,
        source: NodeId,
        source_port: OutputPortIndex,
        ctx: &EvalContext,
        input_values: &mut [Option<Arc<dyn NodeData>>],
        any_input_fresh: &mut bool,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        depth: usize,
    ) -> Result<(), EvalError> {
        let slot = target_port.0 as usize;
        if slot >= input_values.len() {
            return Err(EvalError::ProcessFailed {
                node,
                source: anyhow::anyhow!(
                    "edge into port {target_port:?} is out of range \
                     ({} input ports)",
                    input_values.len()
                ),
            });
        }
        if input_values[slot].is_some() {
            return Ok(());
        }
        let (value, fresh) = self.eval_node(graph, source, ctx, run, visiting, depth + 1)?;
        *any_input_fresh |= fresh && self.output_port_is_fresh(source, source_port);
        let port_count = graph.node(source).map(|n| n.outputs.len()).unwrap_or(1);
        let extracted = PortRecord::extract(&value, port_count, source_port).ok_or_else(|| {
            EvalError::ProcessFailed {
                node: source,
                source: anyhow::anyhow!(
                    "edge from port {source_port:?} has no value \
                         (port out of range or missing record)"
                ),
            }
        })?;
        input_values[slot] = Some(extracted);
        Ok(())
    }

    // ----- parameter resolution (REQ-LAYER-004) -----------------------------

    /// Resolve the channel-backed parameters of `node`, in parameter order.
    ///
    /// Returns the resolved values by parameter index, and whether any
    /// `NodeOutput` source resolved to a *fresh* (recomputed) value — which
    /// the caller uses to force a recompute of the consuming node even at the
    /// same position in time.
    ///
    /// Only channels are resolved: they are the only parameters that can pull
    /// from the graph, hence the only ones the cache decision depends on.
    /// Constants are materialised later by [`Self::materialize_params`], and
    /// only when the node is actually processed (HIGH-03). Parameters for
    /// which `skip` returns true (connected parameter ports) are not resolved
    /// at all — the caller overlays their port value.
    fn resolve_channel_params(
        &mut self,
        graph: &Graph,
        node: &Node,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        options: ResolveOptions<'_>,
    ) -> Result<(Vec<(usize, ResolvedValue)>, bool), EvalError> {
        let mut any_fresh = false;
        // Stays unallocated for the (common) node with no channel parameters.
        let mut values: Vec<(usize, ResolvedValue)> = Vec::new();
        for (index, p) in node.parameters.iter().enumerate() {
            if (options.skip)(&p.key) {
                continue;
            }
            let value = match &p.value {
                ParameterValue::Float(_)
                | ParameterValue::Int(_)
                | ParameterValue::Bool(_)
                | ParameterValue::String(_)
                | ParameterValue::PathPoints(_)
                | ParameterValue::Curve(_)
                | ParameterValue::Ramp(_)
                // A step curve pulls nothing from the graph; it is sampled in
                // `materialize_params`, where the constants are.
                | ParameterValue::StringSteps(_) => continue,
                ParameterValue::Channel(ch) => {
                    let (v, fresh) =
                        self.resolve_channel(graph, ch, ctx, run, visiting, options.budget)?;
                    any_fresh |= fresh;
                    ResolvedValue::Float(v)
                }
                ParameterValue::IntChannel(ch) => {
                    let (v, fresh) =
                        self.resolve_int_channel(graph, ch, ctx, run, visiting, options.budget)?;
                    any_fresh |= fresh;
                    ResolvedValue::Int(v)
                }
                ParameterValue::Channel2(chs) => {
                    let mut v = [0.0; 2];
                    for (i, ch) in chs.iter().enumerate() {
                        let (x, fresh) =
                            self.resolve_channel(graph, ch, ctx, run, visiting, options.budget)?;
                        any_fresh |= fresh;
                        v[i] = x;
                    }
                    ResolvedValue::Vec2(v)
                }
                ParameterValue::Channel3(chs) => {
                    let mut v = [0.0; 3];
                    for (i, ch) in chs.iter().enumerate() {
                        let (x, fresh) =
                            self.resolve_channel(graph, ch, ctx, run, visiting, options.budget)?;
                        any_fresh |= fresh;
                        v[i] = x;
                    }
                    ResolvedValue::Vec3(v)
                }
                ParameterValue::Channel4(chs) => {
                    let mut v = [0.0; 4];
                    for (i, ch) in chs.iter().enumerate() {
                        let (x, fresh) =
                            self.resolve_channel(graph, ch, ctx, run, visiting, options.budget)?;
                        any_fresh |= fresh;
                        v[i] = x;
                    }
                    ResolvedValue::Vec4(v)
                }
            };
            values.push((index, value));
        }
        Ok((values, any_fresh))
    }

    /// Build the [`ResolvedParams`] handed to [`NodeProcessor::process`],
    /// reusing the channel values already resolved for the cache decision.
    ///
    /// Constants are cloned here and nowhere else, so a node served from
    /// cache never pays for its strings, path points or curves. `channels`
    /// arrives in parameter order, as does the result: the values a processor
    /// sees are identical to resolving every parameter in one pass.
    fn materialize_params(
        &mut self,
        node: &Node,
        channels: Vec<(usize, ResolvedValue)>,
        skip: &dyn Fn(&str) -> bool,
        ctx: &EvalContext,
    ) -> ResolvedParams {
        #[cfg(test)]
        {
            self.param_materializations += 1;
        }
        let mut channels = channels.into_iter().peekable();
        let mut values = Vec::with_capacity(node.parameters.len());
        for (index, p) in node.parameters.iter().enumerate() {
            if skip(&p.key) {
                continue;
            }
            let value = match channels.peek() {
                Some((resolved_index, _)) if *resolved_index == index => {
                    // SAFETY of unwrap: `peek` just proved the item exists.
                    channels.next().unwrap().1
                }
                _ => match &p.value {
                    ParameterValue::Float(v) => ResolvedValue::Float(*v),
                    ParameterValue::Int(v) => ResolvedValue::Int(*v),
                    ParameterValue::Bool(v) => ResolvedValue::Bool(*v),
                    ParameterValue::String(v) => ResolvedValue::Str(v.clone()),
                    // An animatable string is materialised here rather than in
                    // `resolve_channel_params`: a step curve pulls nothing
                    // from the graph, so the cache decision does not depend on
                    // it (the frame it is sampled at is already part of the
                    // cache identity, because `node_has_animated_params`
                    // reports a keyed step curve as time-varying). Sampling
                    // here keeps the string clone on the process path, where
                    // every other constant's clone already lives (HIGH-03).
                    // The processor still reads it with `str_or` and never
                    // learns the parameter is animated.
                    //
                    // The position goes through [`TimeKey`] first, so
                    // **evaluation and the cache see the same time**. The cache
                    // identity holds a quantised tick (1/4096 frame, CACHE-2),
                    // so frames 9.9999 and 10.0 are one entry; sampling the raw
                    // position would put `"first"` in that entry from 9.9999
                    // and then serve it for 10.0, where the key at 10 has taken
                    // over — the switch would simply not happen. A continuous
                    // channel does not care, because there the quantum costs a
                    // sub-quantum difference in the number; a step curve turns
                    // it into the wrong side of a discrete jump. Quantising the
                    // read is the cheaper half of the agreement: the
                    // alternative is a finer cache key for every node in the
                    // document.
                    ParameterValue::StringSteps(steps) => {
                        let at = TimeKey::from_frame_position(ctx.sample_frame()).frame_position();
                        ResolvedValue::Str(steps.sample(at).clone())
                    }
                    ParameterValue::PathPoints(points) => ResolvedValue::PathPoints(points.clone()),
                    ParameterValue::Curve(curve) => ResolvedValue::Curve(curve.clone()),
                    ParameterValue::Ramp(ramp) => ResolvedValue::Ramp(ramp.clone()),
                    // A channel that resolve_channel_params skipped is
                    // impossible: both walk the same parameters with the same
                    // `skip`. Falling back keeps the shape total.
                    ParameterValue::Channel(_)
                    | ParameterValue::Channel2(_)
                    | ParameterValue::Channel3(_)
                    | ParameterValue::Channel4(_)
                    | ParameterValue::IntChannel(_) => continue,
                },
            };
            values.push((smol_str::SmolStr::new(&p.key), value));
        }
        values.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        ResolvedParams { values }
    }

    fn resolve_channel(
        &mut self,
        graph: &Graph,
        channel: &AnimationChannel,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        budget: ResolveBudget,
    ) -> Result<(f32, bool), EvalError> {
        self.resolve_source(graph, &channel.source, ctx, run, visiting, budget)
    }

    fn resolve_source(
        &mut self,
        graph: &Graph,
        source: &ChannelSource,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        budget: ResolveBudget,
    ) -> Result<(f32, bool), EvalError> {
        if budget.depth >= MAX_EVALUATION_DEPTH {
            return Err(EvalError::DepthLimitExceeded {
                node: budget.owner,
                limit: MAX_EVALUATION_DEPTH,
            });
        }
        match source {
            ChannelSource::NodeOutput(target, port) => {
                let (value, fresh) =
                    self.eval_node(graph, *target, ctx, run, visiting, budget.depth + 1)?;
                let fresh = fresh && self.output_port_is_fresh(*target, *port);
                let port_count = graph.node(*target).map(|n| n.outputs.len()).unwrap_or(1);
                let extracted =
                    PortRecord::extract(&value, port_count, *port).ok_or_else(|| {
                        EvalError::ProcessFailed {
                            node: *target,
                            source: anyhow::anyhow!(
                                "NodeOutput binding: port {port:?} unavailable"
                            ),
                        }
                    })?;
                let scalar =
                    extracted
                        .downcast_ref::<Scalar>()
                        .ok_or_else(|| EvalError::ProcessFailed {
                            node: *target,
                            source: anyhow::anyhow!(
                                "NodeOutput binding expects a Scalar output, got {:?}",
                                extracted.data_type_id()
                            ),
                        })?;
                Ok((scalar.0, fresh))
            }
            ChannelSource::Blend(a, b, mode, factor) => {
                let factor = *factor;
                let (av, af) =
                    self.resolve_source(graph, a, ctx, run, visiting, budget.deeper())?;
                let (bv, bf) =
                    self.resolve_source(graph, b, ctx, run, visiting, budget.deeper())?;
                Ok((mode.blend(av, bv, factor), af || bf))
            }
            other => Ok((other.evaluate(ctx.sample_frame(), ctx), false)),
        }
    }

    fn resolve_int_channel(
        &mut self,
        graph: &Graph,
        channel: &crate::animation::int_channel::IntChannel,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        budget: ResolveBudget,
    ) -> Result<(i32, bool), EvalError> {
        use crate::animation::int_channel::{IntChannelSource, round_clamp_i32};
        match &channel.source {
            IntChannelSource::NodeOutput(..) | IntChannelSource::Blend(..) => {
                let (v, fresh) = self.resolve_int_source_f64(
                    graph,
                    &channel.source,
                    ctx,
                    run,
                    visiting,
                    budget,
                )?;
                Ok((round_clamp_i32(v), fresh))
            }
            other => Ok((other.evaluate(ctx.sample_frame(), ctx), false)),
        }
    }

    fn resolve_int_source_f64(
        &mut self,
        graph: &Graph,
        source: &crate::animation::int_channel::IntChannelSource,
        ctx: &EvalContext,
        run: &mut HashMap<NodeKey, (Arc<dyn NodeData>, bool)>,
        visiting: &mut HashSet<NodeKey>,
        budget: ResolveBudget,
    ) -> Result<(f64, bool), EvalError> {
        use crate::animation::int_channel::IntChannelSource;
        if budget.depth >= MAX_EVALUATION_DEPTH {
            return Err(EvalError::DepthLimitExceeded {
                node: budget.owner,
                limit: MAX_EVALUATION_DEPTH,
            });
        }
        match source {
            IntChannelSource::NodeOutput(target, port) => {
                let (value, fresh) =
                    self.eval_node(graph, *target, ctx, run, visiting, budget.depth + 1)?;
                let fresh = fresh && self.output_port_is_fresh(*target, *port);
                let port_count = graph.node(*target).map(|n| n.outputs.len()).unwrap_or(1);
                let extracted =
                    PortRecord::extract(&value, port_count, *port).ok_or_else(|| {
                        EvalError::ProcessFailed {
                            node: *target,
                            source: anyhow::anyhow!(
                                "NodeOutput binding: port {port:?} unavailable"
                            ),
                        }
                    })?;
                let scalar =
                    extracted
                        .downcast_ref::<Scalar>()
                        .ok_or_else(|| EvalError::ProcessFailed {
                            node: *target,
                            source: anyhow::anyhow!(
                                "NodeOutput binding expects a Scalar output, got {:?}",
                                extracted.data_type_id()
                            ),
                        })?;
                Ok((f64::from(scalar.0), fresh))
            }
            IntChannelSource::Blend(a, b, mode, factor) => {
                let factor = *factor;
                let (av, af) =
                    self.resolve_int_source_f64(graph, a, ctx, run, visiting, budget.deeper())?;
                let (bv, bf) =
                    self.resolve_int_source_f64(graph, b, ctx, run, visiting, budget.deeper())?;
                Ok((mode.blend_f64(av, bv, factor), af || bf))
            }
            other => Ok((other.evaluate_f64(ctx.sample_frame(), ctx), false)),
        }
    }
}

impl EvalScope for Evaluator {
    fn evaluate_sub(
        &mut self,
        segment: PathSegment,
        graph: &Graph,
        output: NodeId,
        ctx: &EvalContext,
        mut bindings: Bindings,
    ) -> Result<Arc<dyn NodeData>, EvalError> {
        if self.active_scopes.len() >= MAX_EVALUATION_DEPTH {
            return Err(EvalError::DepthLimitExceeded {
                node: output,
                limit: MAX_EVALUATION_DEPTH,
            });
        }
        if self.active_scopes.contains(&segment) {
            return Err(EvalError::CycleDetected(output));
        }
        // A producer's first entry records where it stands, so a later pull
        // can come back to it (see [`Anchor`]); a shifted copy already has it.
        // Without a node being processed there is no producer to come back to.
        if let Some(source) = &mut bindings.source
            && source.anchor.is_none()
            && !self.processing.is_empty()
        {
            source.anchor = Some(Anchor {
                path_len: self.path.len(),
                active_len: self.active_scopes.len(),
                bindings_len: self.bindings_stack.len(),
                processing_len: self.processing.len(),
                path_id: self.path_id,
            });
            source.at = Some((ctx.frame, ctx.time.to_bits()));
        }
        self.active_scopes.push(segment);
        self.path.push(segment);
        // The one place a scope path is interned: everything below — the
        // owner record, the bindings record, and every node key evaluated
        // inside this network — is keyed by the id from here on, so entering
        // a scope costs one hash and leaves the per-node keys `Copy`.
        let outer_path_id = self.path_id;
        self.path_id = self.paths.intern(&self.path);
        if let PathSegment::TimeShift(owner, _) = segment {
            self.touch_time_shift_scope(owner, self.path_id);
        }
        let depth = self
            .processing
            .last()
            .map_or(0, |(_owner, depth)| depth + 1);
        if let Some((owner, _depth)) = self.processing.last() {
            let owner = *owner;
            let owners = self.scope_owners.entry(self.path_id).or_default();
            if !owners.contains(&owner) {
                owners.push(owner);
            }
            if matches!(segment, PathSegment::Iteration(..)) {
                let scopes = self.iteration_scopes.entry(owner).or_default();
                if !scopes.contains(&self.path_id) {
                    scopes.push(self.path_id);
                }
            }
        }
        // A scope re-entered with different bindings (e.g. an adjustment
        // layer's lower stack) may not reuse the cached values those
        // bindings feed. Everything else in the scope survives — that is
        // what makes an adjustment layer's static generators cacheable
        // across frames (MED-CORE-02).
        let changed = match self.scope_bindings.get(&self.path_id) {
            Some(old) => binding_delta(&old.values, &bindings.values),
            None => binding_delta(&[], &bindings.values),
        };
        if !changed.is_empty() {
            self.invalidate_changed_bindings(graph, &changed);
        }
        self.scope_bindings.insert(self.path_id, bindings.clone());
        self.binding_changes.push(changed);
        self.bindings_stack.push(bindings);

        let result = self.evaluate_inner(graph, output, ctx, depth);

        self.bindings_stack.pop();
        self.binding_changes.pop();
        self.path.pop();
        self.path_id = outer_path_id;
        self.active_scopes.pop();
        result
    }

    fn evaluate_input_at(
        &mut self,
        node: &Node,
        port: usize,
        frame: u64,
        ctx: &EvalContext,
    ) -> Result<Option<Arc<dyn NodeData>>, EvalError> {
        self.pull_input_at(node, port, frame, ctx, true)
    }

    fn sim_state(
        &mut self,
        node: &Node,
        ctx: &EvalContext,
        stepper: &dyn SimStepper,
    ) -> Result<SimState, EvalError> {
        self.sim_state_at(node, ctx, stepper)
    }

    fn bindings(&self) -> &[(String, Arc<dyn NodeData>)] {
        self.bindings_stack
            .last()
            .map(|b| b.values.as_slice())
            .unwrap_or(&[])
    }

    fn bindings_at(&mut self, at: &EvalContext) -> Result<Bindings, EvalError> {
        let current = self.bindings_stack.last().cloned().unwrap_or_default();
        let Some(source) = &current.source else {
            return Ok(current);
        };
        let (Some(anchor), Some(made_at)) = (source.anchor, source.at) else {
            return Ok(current);
        };
        if made_at == (at.frame, at.time.to_bits()) {
            return Ok(current);
        }
        let rebind = source.rebind.clone();
        let values = self.at_anchor(anchor, |evaluator| rebind.rebind(evaluator, at))?;
        let mut shifted = current;
        shifted.values = values;
        if let Some(source) = &mut shifted.source {
            source.at = Some((at.frame, at.time.to_bits()));
        }
        Ok(shifted)
    }

    fn process_args_at(&mut self, at: &EvalContext) -> Result<ProcessArgs, EvalError> {
        let (Some(graph), Some((key, _))) = (
            self.processing_graphs.last().cloned(),
            self.processing.last(),
        ) else {
            return Err(EvalError::ProcessFailed {
                node: NodeId::new(0),
                source: anyhow::anyhow!("process_args_at called outside process"),
            });
        };
        let node = graph
            .node(key.node)
            .cloned()
            .ok_or(EvalError::NodeNotFound(key.node))?;
        let (inputs, params) = self.sim_inputs_at(&graph, &node, at)?;
        Ok(ProcessArgs {
            node,
            inputs,
            params,
        })
    }

    fn document(&self) -> Option<Arc<Document>> {
        self.document.clone()
    }

    fn path(&self) -> &[PathSegment] {
        &self.path
    }
}

// ===========================================================================
// Animated-parameter detection
// ===========================================================================

/// A layer's ancestor chain, nearest ancestor first, resolved through a
/// prebuilt `layer id → parent id` map.
///
/// Behaviourally identical to [`Composition::ancestors`](crate::composition::Composition::ancestors),
/// including both of its stopping conditions: a parent that is not in the
/// composition ends the chain, and a repeated id ends it too, so a corrupt
/// parent cycle terminates instead of looping. The difference is only that
/// each hop is a lookup rather than a scan of the layer vector — which is
/// what makes [`Evaluator::set_document`] linear in the layer count instead
/// of quadratic.
fn ancestor_chain(parents: &HashMap<LayerId, Option<LayerId>>, layer: LayerId) -> Vec<LayerId> {
    let mut chain = Vec::new();
    let mut seen = vec![layer];
    let mut current = parents.get(&layer).copied().flatten();
    while let Some(parent_id) = current {
        if seen.contains(&parent_id) {
            break;
        }
        let Some(grandparent) = parents.get(&parent_id) else {
            break;
        };
        seen.push(parent_id);
        chain.push(parent_id);
        current = *grandparent;
    }
    chain
}

/// Whether evaluation-relevant shell fields changed between two versions of
/// a layer (used by [`Evaluator::set_document`] cache invalidation).
fn layer_shell_changed(new: &Layer, old: &Layer) -> bool {
    new.start_frame != old.start_frame
        || new.in_frame != old.in_frame
        || new.out_frame != old.out_frame
        || new.transform != old.transform
        || new.opacity != old.opacity
        || new.blend_mode != old.blend_mode
        || new.adjustment != old.adjustment
        || new.parent != old.parent
        || new.time_remap != old.time_remap
        || new.track_matte != old.track_matte
}

/// Node types that read shell fields straight off the `Document`, with no
/// edge to carry the change — the ones
/// [`Evaluator::invalidate_shell_readers`] exists for.
///
/// Listing a type here is what puts it on the invalidation path: the walk is
/// driven by this list alone, so a reader that is not named reads a stale
/// shell for as long as its cache lives.
///
/// A reader is dropped when a scope names the composition its own network
/// sits in, **or** — for the one type that can point outside it — when its
/// target is a composition a scope names ([`names_an_edited_composition`]).
const SHELL_READER_TYPE_KEYS: &[&str] = &[
    crate::composition::validate::LAYER_INFO_TYPE_KEY,
    crate::composition::validate::COMP_INFO_TYPE_KEY,
];

/// Whether `network` holds a reader of one of `keys` that names a
/// composition **other than the one it sits in** which `scopes` names —
/// subnets included, for the same reason [`holds_a_node_of`] recurses.
///
/// Only `comp.info` can be such a reader. `layer.ref` and `layer.info` name a
/// layer of their own composition, so for those the composition filter in
/// [`Evaluator::invalidate_readers_of`] already decided; `comp.info` is the
/// first node type that can read a composition it does not live in, and
/// without this its cached values survive an edit to what it is reading.
///
/// **The parameter is read only once the type key has matched.** A shell edit
/// arrives every frame of a transform scrub, so a network holding no reader
/// must cost what it costs [`holds_a_node_of`]: one string compare per node.
/// `-1` names no id ([`ParameterValue::static_text_identifier`] answers
/// `None`), which is correct — a reader pointed at its own composition is the
/// case the filter above already answered.
///
/// [`ParameterValue::static_text_identifier`]: crate::graph::ParameterValue::static_text_identifier
fn names_an_edited_composition(network: &Graph, keys: &[&str], scopes: &[ShellScope]) -> bool {
    use crate::composition::validate::{COMP_INFO_COMP_PARAM, COMP_INFO_TYPE_KEY};
    network.nodes().any(|node| {
        (keys.contains(&node.type_key.as_str())
            && node.type_key == COMP_INFO_TYPE_KEY
            && node
                .parameters
                .iter()
                .find(|param| param.key == COMP_INFO_COMP_PARAM)
                .and_then(|param| param.value.static_text_identifier())
                .is_some_and(|raw| scopes.iter().any(|scope| scope.comp == CompId::new(raw))))
            || node
                .subnet
                .as_deref()
                .is_some_and(|inner| names_an_edited_composition(inner, keys, scopes))
    })
}

/// Whether `network` holds a node of one of `keys` — **subnets included**,
/// because a reader nested in a subnet reads the same shell as one at the top
/// of the network.
fn holds_a_node_of(network: &Graph, keys: &[&str]) -> bool {
    network.nodes().any(|node| {
        keys.contains(&node.type_key.as_str())
            || node
                .subnet
                .as_deref()
                .is_some_and(|inner| holds_a_node_of(inner, keys))
    })
}

/// The parameter values a node's wires and identifier rules decide before its
/// stored parameters are read, in `(key, value)` form.
///
/// Strips every connected `is_param` input out of `input_values` (a processor
/// never sees a parameter port as one of its inputs) and converts it into an
/// overlay. Shared by [`Evaluator::eval_node`] and the per-frame step of a
/// stateful node, so both read parameter ports by one rule.
fn parameter_overlays(
    node: &Node,
    input_values: &mut [Option<Arc<dyn NodeData>>],
) -> Vec<(String, ResolvedValue)> {
    let mut overlays: Vec<(String, ResolvedValue)> = Vec::new();
    for param in &node.parameters {
        if crate::composition::validate::is_identifier_parameter(&node.type_key, &param.key) {
            overlays.push((param.key.clone(), identifier_overlay(&param.value)));
        }
    }
    for (index, port) in node.inputs.iter().enumerate() {
        if !port.is_param {
            continue;
        }
        let Some(value) = input_values[index].take() else {
            continue;
        };
        // An identifier's overlay is already decided above; the input is
        // still stripped, because a processor must never see a parameter
        // port as one of its inputs.
        if overlays.iter().any(|(decided, _)| *decided == port.name) {
            continue;
        }
        let Some(param) = node.parameters.iter().find(|p| p.key == port.name) else {
            // Validate rejects this shape at document boundaries;
            // tolerate it at eval time.
            continue;
        };
        match param_port_overlay(&param.value, value.as_ref()) {
            Some(resolved) => overlays.push((port.name.clone(), resolved)),
            None => tracing::warn!(
                node = node.id.raw(),
                param = %port.name,
                got = ?value.data_type_id(),
                "parameter port value has an unconvertible type; \
                 falling back to the stored parameter"
            ),
        }
    }
    overlays
}

/// The value a processor sees for an **identifier** parameter: its stored
/// value when that value stands still, and the *unset* spelling of the
/// parameter's own type when it does not — because a wire, a keyframe curve or
/// a step curve on an identifier references nothing at all
/// ([`ParameterValue::identifier`]).
///
/// A static value passes through **verbatim**, including the ones that name no
/// id: an unset `""`, a pre-v9 asset name, a negative target. Those are the
/// processor's own diagnostics (`media` refuses an `asset_id` nobody set, and
/// says so), and flattening them into one "nothing" would trade a precise
/// complaint for a vague one.
///
/// The unset spellings, for the values that do not stand still, are ones the
/// processors already handle, so nothing downstream learns a new case:
/// [`AssetId::UNSET`](crate::id::AssetId::UNSET) is zero, the id no asset and
/// no layer has and no allocation can reach, so `media` resolves it to
/// **offline** exactly as it resolves a deleted asset and `layer.ref` reads it
/// as "no target set" exactly as it reads its empty default. Every parameter
/// in
/// [`is_identifier_parameter`](crate::composition::validate::is_identifier_parameter)
/// is one of the two types, so the `Int` arm is the fallthrough rather than a
/// guess.
fn identifier_overlay(param: &ParameterValue) -> ResolvedValue {
    if param.identifier().dynamic().is_some() {
        return match param {
            ParameterValue::String(_) | ParameterValue::StringSteps(_) => {
                ResolvedValue::Str(crate::id::AssetId::UNSET.to_param_value())
            }
            _ => ResolvedValue::Int(-1),
        };
    }
    match param {
        ParameterValue::Int(v) => ResolvedValue::Int(*v),
        ParameterValue::String(text) => ResolvedValue::Str(text.clone()),
        // Static because no key can move it, so the default is the only
        // value it ever samples to.
        ParameterValue::StringSteps(steps) => ResolvedValue::Str(steps.default_value().clone()),
        // A constant channel: the rounded id it holds, or "no target" for one
        // no `i32` can spell — which no persistable document can reference.
        ParameterValue::IntChannel(_) => ResolvedValue::Int(
            param
                .static_identifier()
                .and_then(|raw| i32::try_from(raw).ok())
                .unwrap_or(-1),
        ),
        // No other kind spells an identifier at all.
        _ => ResolvedValue::Int(-1),
    }
}

/// Convert a parameter-port input value to the [`ResolvedValue`] shape of
/// the parameter it drives (param-input-ports-plan Phase 2 conversion
/// rules): Scalar → Float / Int (rounded) / Bool (> 0.5), Vec2 → Channel2,
/// Vec3 → Channel3, Color *or* Vec4 → Channel4. `None` when the wire value
/// cannot drive the parameter (the caller falls back to the stored value).
fn param_port_overlay(param: &ParameterValue, data: &dyn NodeData) -> Option<ResolvedValue> {
    use crate::types::{Color, Vec2, Vec3, Vec4};
    match param {
        ParameterValue::Float(_) | ParameterValue::Channel(_) => data
            .downcast_ref::<Scalar>()
            .map(|s| ResolvedValue::Float(s.0)),
        ParameterValue::Int(_) | ParameterValue::IntChannel(_) => data
            .downcast_ref::<Scalar>()
            .map(|s| ResolvedValue::Int(s.0.round() as i32)),
        ParameterValue::Bool(_) => data
            .downcast_ref::<Scalar>()
            .map(|s| ResolvedValue::Bool(s.0 > 0.5)),
        ParameterValue::Channel2(_) => data
            .downcast_ref::<Vec2>()
            .map(|v| ResolvedValue::Vec2([v.0, v.1])),
        ParameterValue::Channel3(_) => data
            .downcast_ref::<Vec3>()
            .map(|v| ResolvedValue::Vec3([v.0, v.1, v.2])),
        // A 4-component parameter port accepts both readings of its four
        // floats, so either wire type drives it (`port_accepted_types`).
        ParameterValue::Channel4(_) => data
            .downcast_ref::<Color>()
            .map(|c| ResolvedValue::Vec4([c.r, c.g, c.b, c.a]))
            .or_else(|| {
                data.downcast_ref::<Vec4>()
                    .map(|v| ResolvedValue::Vec4([v.0, v.1, v.2, v.3]))
            }),
        ParameterValue::String(_)
        | ParameterValue::StringSteps(_)
        | ParameterValue::PathPoints(_)
        | ParameterValue::Curve(_)
        | ParameterValue::Ramp(_) => None,
    }
}

// ===========================================================================
// Bypass pass-through
// ===========================================================================

/// The pass-through plan of a bypassed node: per output port (in port
/// order), the index of the input port whose connected value is passed
/// through — the first non-parameter input port that accepts the output
/// port's data type and has a connected edge. Declared port types stand in
/// for the runtime value types: edge creation is type-filtered, so a
/// selected slot's value always carries the output port's data type
/// ([`bypass_passthrough`] still verifies before committing).
///
/// `None` when any output port has no matching connected input (pure
/// generators, unconnected inputs). The caller then pulls every input,
/// resolves parameters, and runs the node's processor as usual: bypass is
/// *ignored* rather than an error, so a stale or hand-edited `bypassed`
/// flag can never fail evaluation. The editor UI only offers bypass on
/// nodes where every output port matches ([`Node::is_bypassable`]).
fn bypass_passthrough_plan(
    node: &Node,
    in_edges: &[(InputPortIndex, NodeId, OutputPortIndex)],
) -> Option<Vec<usize>> {
    if node.outputs.is_empty() {
        return None;
    }
    node.outputs
        .iter()
        .map(|output| {
            node.inputs
                .iter()
                .enumerate()
                .find(|(slot, input)| {
                    !input.is_param
                        && (input.accepted_types.is_empty()
                            || input.accepted_types.contains(&output.data_type))
                        && in_edges
                            .iter()
                            .any(|(target_port, _, _)| target_port.0 as usize == *slot)
                })
                .map(|(slot, _)| slot)
        })
        .collect()
}

/// The pass-through value of a bypassed node: per output port (in port
/// order), the value of the input selected by the `plan`
/// ([`bypass_passthrough_plan`]), yielded unchanged — `process` is never
/// called.
///
/// Follows the output convention of [`PortRecord::extract`]: a single-output
/// node yields the matched value directly, a multi-output node yields a
/// [`PortRecord`] in output-port order.
///
/// `None` when a selected input's value does not carry the output port's
/// data type — only possible with a type-invalid edge (edge creation is
/// type-filtered, so a connected edge's value type matches the port's
/// declared type). The caller then pulls the remaining inputs and runs the
/// node's processor normally: bypass is *ignored* rather than an error.
fn bypass_passthrough(
    node: &Node,
    inputs: &[Option<Arc<dyn NodeData>>],
    plan: &[usize],
) -> Option<Arc<dyn NodeData>> {
    debug_assert_eq!(plan.len(), node.outputs.len());
    let mut values: Vec<Arc<dyn NodeData>> = Vec::with_capacity(plan.len());
    for (output, &slot) in node.outputs.iter().zip(plan) {
        let value = inputs.get(slot)?.as_ref()?;
        if value.data_type_id() != output.data_type {
            return None;
        }
        values.push(value.clone());
    }
    match values.len() {
        // Single-output convention: the value is yielded directly, not
        // wrapped in a record (same as `net.in`/`net.out`).
        1 => Some(values.pop().expect("one entry")),
        _ => Some(Arc::new(PortRecord(values))),
    }
}

/// Whether any parameter of `node` carries a time-varying source (keyframes,
/// expression, audio-reactive, or a node-output binding). Such nodes must be
/// re-evaluated when the frame advances even if the processor itself is
/// time-independent (REQ-LAYER-004). Parameters overridden by a connected
/// parameter port (`skip`) do not count — their stored source is inert.
fn node_has_animated_params(node: &Node, skip: &dyn Fn(&str) -> bool) -> bool {
    node.parameters.iter().any(|p| {
        if skip(&p.key) {
            return false;
        }
        match &p.value {
            ParameterValue::Channel(ch) => channel_is_time_varying(ch),
            ParameterValue::IntChannel(ch) => int_source_is_time_varying(&ch.source),
            ParameterValue::Channel2(chs) => chs.iter().any(channel_is_time_varying),
            ParameterValue::Channel3(chs) => chs.iter().any(channel_is_time_varying),
            ParameterValue::Channel4(chs) => chs.iter().any(channel_is_time_varying),
            // A step curve varies with time as soon as it has two keys to
            // switch between. One key holds the same string on every frame,
            // and none falls back to the default — treating either as animated
            // would recompute the node on every playback tick for nothing.
            ParameterValue::StringSteps(steps) => steps.len() > 1,
            _ => false,
        }
    })
}

fn channel_is_time_varying(channel: &AnimationChannel) -> bool {
    source_is_time_varying(&channel.source)
}

fn source_is_time_varying(source: &ChannelSource) -> bool {
    match source {
        ChannelSource::Constant(_) => false,
        // An expression is time-varying only if it reads the time axis.
        // `res.width / 2` is a number the whole timeline over, and treating it
        // as animated would key every consumer on the frame position and
        // recompute the node on every playback tick for nothing.
        ChannelSource::Expression(expression) => expression.is_time_varying(),
        ChannelSource::Keyframes(_)
        | ChannelSource::NodeOutput(_, _)
        | ChannelSource::AudioReactive(_) => true,
        ChannelSource::Blend(a, b, _, _) => source_is_time_varying(a) || source_is_time_varying(b),
    }
}

fn int_source_is_time_varying(source: &crate::animation::int_channel::IntChannelSource) -> bool {
    use crate::animation::int_channel::IntChannelSource;
    match source {
        IntChannelSource::Constant(_) => false,
        IntChannelSource::Expression(expression) => expression.is_time_varying(),
        IntChannelSource::Keyframes(_)
        | IntChannelSource::NodeOutput(_, _)
        | IntChannelSource::AudioReactive(_) => true,
        IntChannelSource::Blend(a, b, _, _) => {
            int_source_is_time_varying(a) || int_source_is_time_varying(b)
        }
    }
}

/// A digest of every parameter expression on `node`, for [`CacheIdentity`].
///
/// `0` when the node carries no expression, so a graph without expressions
/// keys exactly as it did before. Parameters overridden by a connected
/// parameter port (`skip`) are excluded for the same reason
/// [`node_has_animated_params`] excludes them: their stored source is inert.
///
/// Both the source text **and** the dependency sets go in. The sets are
/// derived from the text, so hashing them adds no discrimination — it makes
/// the identity say what it means, and it keeps the digest honest if a future
/// scope ever compiles one source into different programs.
fn node_expression_digest(node: &Node, skip: &dyn Fn(&str) -> bool) -> u64 {
    use std::hash::Hasher;

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut found = false;

    for parameter in &node.parameters {
        if skip(&parameter.key) {
            continue;
        }
        if let ParameterValue::IntChannel(channel) = &parameter.value {
            hash_int_channel_expressions(
                &parameter.key,
                0,
                &channel.source,
                &mut hasher,
                &mut found,
            );
            continue;
        }
        let channels: &[AnimationChannel] = match &parameter.value {
            ParameterValue::Channel(channel) => std::slice::from_ref(channel),
            ParameterValue::Channel2(channels) => channels,
            ParameterValue::Channel3(channels) => channels,
            ParameterValue::Channel4(channels) => channels,
            _ => continue,
        };
        for (index, channel) in channels.iter().enumerate() {
            hash_channel_expressions(
                &parameter.key,
                index,
                &channel.source,
                &mut hasher,
                &mut found,
            );
        }
    }

    // `max(1)` keeps "no expressions" distinguishable from a digest that
    // happened to hash to zero.
    if found { hasher.finish().max(1) } else { 0 }
}

/// Mix one channel's expressions into the digest.
///
/// **What the digest covers**, and so what an edit to cannot be missed:
///
/// * the parameter key, so moving an expression between parameters counts;
/// * the component index within a `Channel2` / `3` / `4`, so swapping the same
///   expression between `x` and `y` counts;
/// * the source text verbatim;
/// * the variable and attribute names the compiled program reads;
/// * both arms of a `Blend`, recursively, at any depth.
///
/// **What it deliberately does not cover** is anything that is not an
/// expression — a `Constant`'s value, a `Keyframes` curve, a `NodeOutput`
/// target, and a `Blend`'s mode and factor. Those are read out of the graph on
/// the miss path of every pull, so they are not stale *values*; what makes an
/// edit to one visible is the editor's invalidation (`InvalidationHint::Params`
/// → `invalidate_node`), exactly as it was before this digest existed. An
/// expression is different only because its source is text the identity could
/// not otherwise see.
fn hash_channel_expressions(
    key: &str,
    index: usize,
    source: &ChannelSource,
    hasher: &mut std::collections::hash_map::DefaultHasher,
    found: &mut bool,
) {
    use std::hash::Hash;

    match source {
        ChannelSource::Expression(expression) => {
            *found = true;
            key.hash(hasher);
            index.hash(hasher);
            expression.source().hash(hasher);
            if let Some(program) = expression.program() {
                program.dependencies().variables().hash(hasher);
                program.dependencies().attributes().hash(hasher);
            }
        }
        ChannelSource::Blend(a, b, _, _) => {
            hash_channel_expressions(key, index, a, hasher, found);
            hash_channel_expressions(key, index, b, hasher, found);
        }
        ChannelSource::Constant(_)
        | ChannelSource::Keyframes(_)
        | ChannelSource::NodeOutput(_, _)
        | ChannelSource::AudioReactive(_) => {}
    }
}

fn hash_int_channel_expressions(
    key: &str,
    index: usize,
    source: &crate::animation::int_channel::IntChannelSource,
    hasher: &mut std::collections::hash_map::DefaultHasher,
    found: &mut bool,
) {
    use crate::animation::int_channel::IntChannelSource;
    use std::hash::Hash;

    match source {
        IntChannelSource::Expression(expression) => {
            *found = true;
            key.hash(hasher);
            index.hash(hasher);
            expression.source().hash(hasher);
            if let Some(program) = expression.program() {
                program.dependencies().variables().hash(hasher);
                program.dependencies().attributes().hash(hasher);
            }
        }
        IntChannelSource::Blend(a, b, _, _) => {
            hash_int_channel_expressions(key, index, a, hasher, found);
            hash_int_channel_expressions(key, index, b, hasher, found);
        }
        IntChannelSource::Constant(_)
        | IntChannelSource::Keyframes(_)
        | IntChannelSource::NodeOutput(_, _)
        | IntChannelSource::AudioReactive(_) => {}
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::curve::KeyframeCurve;
    use crate::animation::interpolation::Interpolation;
    use crate::graph::Node;
    use crate::id::{DataTypeId, EdgeId, OutputPortIndex};

    const FPS: FrameRate = FrameRate { num: 30, den: 1 };

    fn ctx_at(frame: u64) -> EvalContext {
        EvalContext::new(frame, FPS, (1920, 1080))
    }

    // ---- shell readers ----------------------------------------------------

    /// The walk [`Evaluator::invalidate_shell_readers`] runs over each layer
    /// network. Driven with an explicit key list so the recursion is pinned
    /// independently of which node types happen to be registered as readers.
    ///
    /// What is worth pinning now is the subnet recursion: a reader dropped
    /// into a subnet reads the same shell as one at the top of the network,
    /// and a walk that stopped at the top would leave it serving a stale
    /// value with nothing to say so.
    #[test]
    fn the_shell_reader_walk_reaches_into_subnets() {
        let bare = Graph::new()
            .add_node(Node::new(NodeId::new(1), "shape.rect"))
            .unwrap();
        assert!(!holds_a_node_of(&bare, &["layer.info"]));
        assert!(
            !holds_a_node_of(&bare, SHELL_READER_TYPE_KEYS),
            "a shape is not a shell reader"
        );

        let top = bare
            .clone()
            .add_node(Node::new(NodeId::new(2), "layer.info"))
            .unwrap();
        assert!(holds_a_node_of(&top, &["layer.info"]));

        let nested = bare
            .clone()
            .add_node(Node::new(NodeId::new(3), "subnet").with_subnet(top.clone()))
            .unwrap();
        assert!(
            holds_a_node_of(&nested, &["layer.info"]),
            "a reader inside a subnet was missed"
        );

        let deeper = bare
            .add_node(Node::new(NodeId::new(4), "subnet").with_subnet(nested))
            .unwrap();
        assert!(holds_a_node_of(&deeper, &["layer.info"]));
    }

    /// The cross-composition half of the same walk, and the same subnet
    /// question asked of it.
    ///
    /// `comp.info` is the one reader that can name a composition it does not
    /// sit in, so its target is resolved rather than assumed — including
    /// inside a subnet, where a reader reads exactly the composition one at
    /// the top would. `-1` names no composition here on purpose: a reader
    /// pointed at its own is the case the composition filter in
    /// `invalidate_readers_of` has already answered.
    #[test]
    fn a_cross_composition_target_is_resolved_through_subnets() {
        use crate::composition::validate::{COMP_INFO_COMP_PARAM, COMP_INFO_TYPE_KEY};
        use crate::graph::ParameterValue;

        let edited = [ShellScope {
            comp: CompId::new(7),
            layer: None,
        }];
        let reader = |target: &str| {
            Node::new(NodeId::new(2), COMP_INFO_TYPE_KEY)
                .with_param(COMP_INFO_COMP_PARAM, ParameterValue::String(target.into()))
        };
        let network = |node: Node| Graph::new().add_node(node).unwrap();

        assert!(
            names_an_edited_composition(&network(reader("7")), SHELL_READER_TYPE_KEYS, &edited),
            "a reader naming the edited composition must be found"
        );
        assert!(
            !names_an_edited_composition(&network(reader("8")), SHELL_READER_TYPE_KEYS, &edited),
            "another composition's id must not match"
        );
        assert!(
            !names_an_edited_composition(&network(reader("-1")), SHELL_READER_TYPE_KEYS, &edited),
            "the self target names no composition here"
        );
        assert!(
            !names_an_edited_composition(&network(reader("7")), &["layer.info"], &edited),
            "a key list without comp.info resolves nothing"
        );

        // A layer network holding nothing but a subnet, and the reader two
        // levels down inside it.
        let nested = Graph::new()
            .add_node(Node::new(NodeId::new(3), "subnet").with_subnet(network(reader("7"))))
            .unwrap();
        assert!(
            names_an_edited_composition(&nested, SHELL_READER_TYPE_KEYS, &edited),
            "a reader inside a subnet was missed"
        );
        let deeper = Graph::new()
            .add_node(Node::new(NodeId::new(4), "subnet").with_subnet(nested))
            .unwrap();
        assert!(names_an_edited_composition(
            &deeper,
            SHELL_READER_TYPE_KEYS,
            &edited
        ));
    }

    /// The walk itself, end to end: a shell hint drops the evaluator scope of
    /// every layer whose network holds a reader, and leaves the rest cached.
    ///
    /// Driven through `invalidate_readers_of` with a type this test builds a
    /// document out of, so the walk is pinned whatever the registered reader
    /// list holds. The production entry point runs the same code with
    /// `SHELL_READER_TYPE_KEYS`.
    #[test]
    fn a_shell_hint_drops_the_scopes_of_the_layers_that_read_a_shell() {
        use crate::composition::Composition;
        const READER: &str = "test.shell_reader";
        let comp_id = CompId::new(1);
        let (reads, plain) = (LayerId::new(1), LayerId::new(2));

        let reads_calls = Arc::new(AtomicUsize::new(0));
        let plain_calls = Arc::new(AtomicUsize::new(0));

        let reads_network = Graph::new()
            .add_node(scalar_node(7))
            .unwrap()
            .add_node(Node::new(NodeId::new(70), READER))
            .unwrap();
        let plain_network = Graph::new().add_node(scalar_node(8)).unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(7),
            Arc::new(FrameSource {
                calls: reads_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(8),
            Arc::new(FrameSource {
                calls: plain_calls.clone(),
            }),
        );
        ev.set_document(Arc::new(
            Document::default().with_composition(
                Composition::new(comp_id, "C", (16, 16), FPS, 100)
                    .add_layer(Layer::new(reads, "reads a shell", reads_network.clone()))
                    .add_layer(Layer::new(plain, "reads nothing", plain_network.clone())),
            ),
        ));

        let pull = |ev: &mut Evaluator| {
            ev.evaluate_sub(
                PathSegment::Layer(comp_id, reads),
                &reads_network,
                NodeId::new(7),
                &ctx_at(0),
                Bindings::default(),
            )
            .unwrap();
            ev.evaluate_sub(
                PathSegment::Layer(comp_id, plain),
                &plain_network,
                NodeId::new(8),
                &ctx_at(0),
                Bindings::default(),
            )
            .unwrap();
            (
                reads_calls.load(Ordering::Relaxed),
                plain_calls.load(Ordering::Relaxed),
            )
        };

        assert_eq!(pull(&mut ev), (1, 1), "the first pull evaluated both");
        assert_eq!(pull(&mut ev), (1, 1), "the second pull was not a cache hit");

        // A scope in another composition reaches neither.
        ev.invalidate_readers_of(
            &[ShellScope {
                comp: CompId::new(9),
                layer: None,
            }],
            &[READER],
        );
        assert_eq!(
            pull(&mut ev),
            (1, 1),
            "another composition's shell edit dropped a scope"
        );

        // The production entry point, on the right composition: no type reads
        // a shell yet, so it is a no-op — by running the walk with an empty
        // list, not by being left uncalled.
        ev.invalidate_shell_readers(&[ShellScope {
            comp: comp_id,
            layer: None,
        }]);
        assert_eq!(
            pull(&mut ev),
            (1, 1),
            "a reader type appeared in SHELL_READER_TYPE_KEYS without this test being updated"
        );

        // The walk with a reader type: only the layer that holds one loses
        // its scope.
        ev.invalidate_readers_of(
            &[ShellScope {
                comp: comp_id,
                layer: None,
            }],
            &[READER],
        );
        assert_eq!(
            pull(&mut ev),
            (2, 1),
            "the reading layer's scope survived, or the other layer's did not"
        );
    }

    // ---- EvalContext::sample_frame ----------------------------------------

    #[test]
    fn sample_frame_is_exact_on_the_frame_grid() {
        for frame in [0u64, 1, 7, 30, 1_000_000] {
            assert_eq!(ctx_at(frame).sample_frame(), frame as f64);
        }
    }

    #[test]
    fn sample_frame_is_exact_on_a_non_integer_frame_rate() {
        // 30000/1001 makes `frame / fps` inexact; the sub-frame formulation
        // must still round-trip to the integer frame.
        const NTSC: FrameRate = FrameRate {
            num: 30000,
            den: 1001,
        };
        for frame in [0u64, 1, 7, 30, 12_345] {
            let ctx = EvalContext::new(frame, NTSC, (1920, 1080));
            assert_eq!(ctx.sample_frame(), frame as f64);
        }
    }

    #[test]
    fn sample_frame_follows_a_sub_frame_time() {
        let mut ctx = ctx_at(10);
        // Half a frame past frame 10 at 30 fps.
        ctx.time += 0.5 / FPS.as_f64();
        assert!((ctx.sample_frame() - 10.5).abs() < 1e-9);
    }

    fn scalar_node(id: u64) -> Node {
        Node::new(NodeId::new(id), "test")
            .with_input("a", &[DataTypeId::SCALAR])
            .with_input("b", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR)
    }

    /// A constant source that counts how many times it is processed.
    struct CountingConst {
        value: f32,
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for CountingConst {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(Scalar(self.value)))
        }
    }

    /// A time-dependent source emitting the current frame index as a scalar.
    struct FrameSource {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for FrameSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(Scalar(ctx.frame as f32)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    /// Sums all connected scalar inputs and adds 1; counts its invocations.
    struct CountingSum {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for CountingSum {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let mut sum = 1.0f32;
            for input in inputs.iter().flatten() {
                let s = input
                    .downcast_ref::<Scalar>()
                    .ok_or_else(|| anyhow::anyhow!("expected Scalar input"))?;
                sum += s.0;
            }
            Ok(Arc::new(Scalar(sum)))
        }
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    // ---- diamond de-duplication -------------------------------------------

    #[test]
    fn diamond_shared_node_evaluated_once() {
        //   1
        //  / \
        // 2   3
        //  \ /
        //   4
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(scalar_node(3))
            .unwrap()
            .add_node(scalar_node(4))
            .unwrap();
        let g = g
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
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(4),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(4),
                NodeId::new(3),
                OutputPortIndex(0),
                NodeId::new(4),
                InputPortIndex(1),
            )
            .unwrap();

        let shared_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 2.0,
                calls: shared_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(4),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(4), &ctx_at(0)).unwrap();
        // Shared root (node 1) must be processed exactly once.
        assert_eq!(shared_calls.load(Ordering::Relaxed), 1);
        // Value: n1=2; n2=1+2=3; n3=1+2=3; n4=1+3+3=7
        let s = out.downcast_ref::<Scalar>().unwrap();
        assert!((s.0 - 7.0).abs() < f32::EPSILON);
    }

    // ---- process timings ----------------------------------------------------

    #[test]
    fn take_timings_reports_only_freshly_processed_nodes() {
        let g = Graph::new().add_node(scalar_node(1)).unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        let timings = ev.take_timings();
        assert_eq!(timings.len(), 1);
        assert_eq!(timings[0].0, NodeId::new(1));
        // Draining leaves nothing behind.
        assert!(ev.take_timings().is_empty());

        // A fully cached pull records no process timings.
        ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!(ev.take_timings().is_empty());
    }

    // ---- cycle detection ---------------------------------------------------

    #[test]
    fn cycle_returns_error_without_panic() {
        // Build 1 → 2 → 1 via the unchecked test escape hatch.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge_unchecked(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .add_edge_unchecked(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(1),
                InputPortIndex(0),
            );

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let result = ev.evaluate(&g, NodeId::new(2), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::CycleDetected(_))));
    }

    // ---- dirty propagation -------------------------------------------------

    #[test]
    fn clean_nodes_served_from_cache() {
        // 1 → 2
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let c1 = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: c1.clone(),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(CountingSum { calls: c2.clone() }));

        ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert_eq!(c1.load(Ordering::Relaxed), 1);
        assert_eq!(c2.load(Ordering::Relaxed), 1);

        // Second pull at the same frame: nothing dirty → no recompute.
        ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert_eq!(c1.load(Ordering::Relaxed), 1);
        assert_eq!(c2.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn composition_resolution_change_invalidates_cache() {
        let g = Graph::new().add_node(scalar_node(1)).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: calls.clone(),
            }),
        );

        let canvas_ctx = EvalContext::new(0, FPS, (960, 540));
        ev.evaluate(&g, NodeId::new(1), &canvas_ctx).unwrap();
        ev.evaluate(&g, NodeId::new(1), &canvas_ctx).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let scaled_ctx = canvas_ctx.with_comp_resolution((1920, 1080));
        ev.evaluate(&g, NodeId::new(1), &scaled_ctx).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn dirty_propagates_downstream_only() {
        // 1 → 2 → 3, plus an unrelated 4 → 3 branch.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(scalar_node(3))
            .unwrap()
            .add_node(scalar_node(4))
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
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(4),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();

        let c1 = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::new(AtomicUsize::new(0));
        let c3 = Arc::new(AtomicUsize::new(0));
        let c4 = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: c1.clone(),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(CountingSum { calls: c2.clone() }));
        ev.register(
            NodeId::new(4),
            Arc::new(CountingConst {
                value: 9.0,
                calls: c4.clone(),
            }),
        );
        ev.register(NodeId::new(3), Arc::new(CountingSum { calls: c3.clone() }));

        ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert_eq!(c1.load(Ordering::Relaxed), 1);
        assert_eq!(c2.load(Ordering::Relaxed), 1);
        assert_eq!(c3.load(Ordering::Relaxed), 1);
        assert_eq!(c4.load(Ordering::Relaxed), 1);

        // Mark node 2 dirty: 2 and 3 must recompute, 1 and 4 must not.
        ev.mark_dirty(&g, NodeId::new(2));
        assert!(ev.is_dirty(NodeId::new(2)));
        assert!(ev.is_dirty(NodeId::new(3)));
        assert!(!ev.is_dirty(NodeId::new(1)));
        assert!(!ev.is_dirty(NodeId::new(4)));

        ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert_eq!(c1.load(Ordering::Relaxed), 1); // cached
        assert_eq!(c2.load(Ordering::Relaxed), 2); // recomputed
        assert_eq!(c3.load(Ordering::Relaxed), 2); // recomputed (input changed)
        assert_eq!(c4.load(Ordering::Relaxed), 1); // cached
    }

    // ---- frame-change selective re-evaluation ------------------------------

    #[test]
    fn frame_change_reevaluates_only_time_dependent() {
        // time-dependent 1 and constant 2 both feed sum 3.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(scalar_node(3))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();

        let frame_calls = Arc::new(AtomicUsize::new(0));
        let const_calls = Arc::new(AtomicUsize::new(0));
        let sum_calls = Arc::new(AtomicUsize::new(0));

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(FrameSource {
                calls: frame_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingConst {
                value: 10.0,
                calls: const_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );

        let out0 = ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert_eq!(frame_calls.load(Ordering::Relaxed), 1);
        assert_eq!(const_calls.load(Ordering::Relaxed), 1);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 1);
        // frame 0: 1 + 0 + 10 = 11
        assert!((out0.downcast_ref::<Scalar>().unwrap().0 - 11.0).abs() < f32::EPSILON);

        // Advance the frame. Time-dependent source (and its downstream sum)
        // recompute; the constant stays cached.
        let out5 = ev.evaluate(&g, NodeId::new(3), &ctx_at(5)).unwrap();
        assert_eq!(frame_calls.load(Ordering::Relaxed), 2); // recomputed
        assert_eq!(const_calls.load(Ordering::Relaxed), 1); // cached
        assert_eq!(sum_calls.load(Ordering::Relaxed), 2); // recomputed (input changed)
        // frame 5: 1 + 5 + 10 = 16
        assert!((out5.downcast_ref::<Scalar>().unwrap().0 - 16.0).abs() < f32::EPSILON);
    }

    // ---- unused node isolation ---------------------------------------------

    #[test]
    fn unconnected_nodes_are_not_evaluated() {
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap(); // never connected to the output

        let c1 = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: c1.clone(),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingConst {
                value: 2.0,
                calls: c2.clone(),
            }),
        );

        ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(c1.load(Ordering::Relaxed), 1);
        assert_eq!(c2.load(Ordering::Relaxed), 0);
    }

    /// The deepest evaluation the budget admits fits a sixteenth of the
    /// worker stack, leaving the rest for processors with large frames.
    ///
    /// Breaks on: raising [`MAX_EVALUATION_DEPTH`] or growing the per-level
    /// pull frame without growing [`EVAL_THREAD_STACK_SIZE`] (this test then
    /// aborts with a stack overflow instead of failing an assertion).
    ///
    /// The one-sixteenth margin holds for optimised code. At opt-level 0 (the
    /// `dev` profile) frames are several times larger, so an unoptimised build
    /// is held to the whole worker stack instead.
    #[test]
    fn the_deepest_admitted_evaluation_fits_a_sixteenth_of_the_worker_stack() {
        let divisor = if cfg!(debug_assertions) { 1 } else { 16 };
        std::thread::Builder::new()
            .stack_size(EVAL_THREAD_STACK_SIZE / divisor)
            .spawn(|| {
                let node_count = MAX_EVALUATION_DEPTH as u64;
                let mut graph = Graph::new();
                let calls = Arc::new(AtomicUsize::new(0));
                let mut evaluator = Evaluator::new();
                for raw in 1..=node_count {
                    graph = graph.add_node(scalar_node(raw)).unwrap();
                    evaluator.register(
                        NodeId::new(raw),
                        Arc::new(CountingSum {
                            calls: calls.clone(),
                        }),
                    );
                    if raw > 1 {
                        graph = graph
                            .add_edge(
                                EdgeId::new(raw - 1),
                                NodeId::new(raw - 1),
                                OutputPortIndex(0),
                                NodeId::new(raw),
                                InputPortIndex(0),
                            )
                            .unwrap();
                    }
                }
                evaluator
                    .evaluate(&graph, NodeId::new(node_count), &ctx_at(0))
                    .unwrap();
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_linear_graph_returns_an_error_before_stack_overflow() {
        let node_count = MAX_EVALUATION_DEPTH as u64 + 1;
        let mut graph = Graph::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut evaluator = Evaluator::new();
        for raw in 1..=node_count {
            graph = graph.add_node(scalar_node(raw)).unwrap();
            evaluator.register(
                NodeId::new(raw),
                Arc::new(CountingSum {
                    calls: calls.clone(),
                }),
            );
            if raw > 1 {
                graph = graph
                    .add_edge(
                        EdgeId::new(raw - 1),
                        NodeId::new(raw - 1),
                        OutputPortIndex(0),
                        NodeId::new(raw),
                        InputPortIndex(0),
                    )
                    .unwrap();
            }
        }

        assert!(matches!(
            evaluator.evaluate(&graph, NodeId::new(node_count), &ctx_at(0)),
            Err(EvalError::DepthLimitExceeded {
                limit: MAX_EVALUATION_DEPTH,
                ..
            })
        ));
    }

    #[test]
    fn depth_budget_is_preserved_across_a_network_boundary() {
        const CHAIN_LEN: u64 = 150;

        let chain = |first: u64| {
            let mut graph = Graph::new();
            for offset in 0..CHAIN_LEN {
                let raw = first + offset;
                graph = graph.add_node(scalar_node(raw)).unwrap();
                if offset > 0 {
                    graph = graph
                        .add_edge(
                            EdgeId::new(raw),
                            NodeId::new(raw - 1),
                            OutputPortIndex(0),
                            NodeId::new(raw),
                            InputPortIndex(0),
                        )
                        .unwrap();
                }
            }
            graph
        };

        let inner_first = 1_000;
        let inner = chain(inner_first);
        let outer = chain(1);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut evaluator = Evaluator::new();
        evaluator.register(
            NodeId::new(1),
            Arc::new(ScopedSource {
                inner,
                inner_output: NodeId::new(inner_first + CHAIN_LEN - 1),
                segment: PathSegment::Subnet(NodeId::new(1)),
                frame_offset: 0,
            }),
        );
        for raw in 2..=CHAIN_LEN {
            evaluator.register(
                NodeId::new(raw),
                Arc::new(CountingSum {
                    calls: calls.clone(),
                }),
            );
        }
        for raw in inner_first..(inner_first + CHAIN_LEN) {
            evaluator.register(
                NodeId::new(raw),
                Arc::new(CountingSum {
                    calls: calls.clone(),
                }),
            );
        }

        let error = match evaluator.evaluate(&outer, NodeId::new(CHAIN_LEN), &ctx_at(0)) {
            Ok(_) => panic!("mixed node/network depth should exceed the branch budget"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            EvalError::ProcessFailed { source, .. }
                if matches!(
                    source.downcast_ref::<EvalError>(),
                    Some(EvalError::DepthLimitExceeded {
                        limit: MAX_EVALUATION_DEPTH,
                        ..
                    })
                )
        ));
    }

    // ---- error handling ----------------------------------------------------

    #[test]
    fn missing_processor_errors() {
        let g = Graph::new().add_node(scalar_node(1)).unwrap();
        let mut ev = Evaluator::new();
        let result = ev.evaluate(&g, NodeId::new(1), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::MissingProcessor(_))));
    }

    #[test]
    fn evaluate_missing_node_errors() {
        let g = Graph::new();
        let mut ev = Evaluator::new();
        let result = ev.evaluate(&g, NodeId::new(42), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::NodeNotFound(_))));
    }

    #[test]
    fn process_failure_is_wrapped() {
        struct Failing;
        impl NodeProcessor for Failing {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Err(anyhow::anyhow!("boom"))
            }
        }
        let g = Graph::new().add_node(scalar_node(1)).unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Failing));
        let result = ev.evaluate(&g, NodeId::new(1), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::ProcessFailed { .. })));
    }

    // ---- scale -------------------------------------------------------------

    #[test]
    fn hundred_node_chain_completes() {
        // Linear chain 1 → 2 → … → 100.
        let mut g = Graph::new().add_node(scalar_node(1)).unwrap();
        for i in 2..=100u64 {
            g = g.add_node(scalar_node(i)).unwrap();
            g = g
                .add_edge(
                    EdgeId::new(i),
                    NodeId::new(i - 1),
                    OutputPortIndex(0),
                    NodeId::new(i),
                    InputPortIndex(0),
                )
                .unwrap();
        }

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 0.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        for i in 2..=100u64 {
            ev.register(
                NodeId::new(i),
                Arc::new(CountingSum {
                    calls: Arc::new(AtomicUsize::new(0)),
                }),
            );
        }

        let out = ev.evaluate(&g, NodeId::new(100), &ctx_at(0)).unwrap();
        // Each sum adds 1; chain of 99 sums over a 0.0 source → 99.0.
        let s = out.downcast_ref::<Scalar>().unwrap();
        assert!((s.0 - 99.0).abs() < f32::EPSILON);
    }

    // ---- parameter resolution (REQ-LAYER-004) ------------------------------

    /// Echoes resolved params into a Scalar for inspection.
    struct ParamEcho;
    impl NodeProcessor for ParamEcho {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(Scalar(params.f32_or("value", -1.0))))
        }
    }

    /// RESP-3: a processor whose output comes entirely from `node` and `params`
    /// does not need constructing again when the node changes, so the worker
    /// invalidates instead of re-registering. `invalidate_node` has to be as
    /// strong as `register`'s invalidation was, or a parameter edit would serve
    /// the cached value.
    #[test]
    fn invalidate_node_recomputes_without_replacing_the_processor() {
        let node = |value: f32| {
            Node::new(NodeId::new(1), "test")
                .with_output("out", DataTypeId::SCALAR)
                .with_param("value", ParameterValue::Float(value))
        };
        let g0 = Graph::new().add_node(node(1.0)).unwrap();

        let mut ev = Evaluator::new();
        let processor: Arc<dyn NodeProcessor> = Arc::new(ParamEcho);
        ev.register(NodeId::new(1), processor.clone());
        let v = ev.evaluate(&g0, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);

        // The parameter edit: same processor, new graph. Without the
        // invalidation the cached 1.0 would come back.
        let g1 = Graph::new().add_node(node(4.0)).unwrap();
        ev.invalidate_node(NodeId::new(1));
        assert!(ev.is_dirty(NodeId::new(1)), "the node must be marked dirty");
        assert!(
            ev.processor(NodeId::new(1))
                .is_some_and(|current| Arc::ptr_eq(current, &processor)),
            "the registration must survive an invalidation"
        );

        let v = ev.evaluate(&g1, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!(
            (v.downcast_ref::<Scalar>().unwrap().0 - 4.0).abs() < f32::EPSILON,
            "the edited value must be recomputed"
        );
    }

    /// The default has to be the conservative one: a processor that captured
    /// something off its node is the common case, and a new node type must be
    /// correct without anyone remembering to classify it.
    #[test]
    fn processors_are_rebuilt_on_node_change_by_default() {
        assert!(ParamEcho.rebuild_on_node_change());
    }

    /// The part of `register`'s invalidation that is easy to lose when
    /// extracting it: a node inside a layer network is cached under a non-empty
    /// path, and the network boundary that opened that scope caches the value it
    /// returned. Dropping only the nested entry would let the boundary's stale
    /// cache answer the next same-frame pull, so the edit would never be seen.
    #[test]
    fn invalidate_node_reaches_a_nested_node_and_its_scope_owner() {
        let inner_calls = Arc::new(AtomicUsize::new(0));
        let outer_calls = Arc::new(AtomicUsize::new(0));

        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let outer = Graph::new()
            .add_node(Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR))
            .unwrap();
        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(7),
                segment,
                calls: outer_calls.clone(),
            }),
        );
        let nested: Arc<dyn NodeProcessor> = Arc::new(FrameSource {
            calls: inner_calls.clone(),
        });
        ev.register(NodeId::new(7), nested.clone());

        // Warm both the nested value and the boundary's cache of it.
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);
        assert_eq!(outer_calls.load(Ordering::Relaxed), 1);
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(
            (
                inner_calls.load(Ordering::Relaxed),
                outer_calls.load(Ordering::Relaxed)
            ),
            (1, 1),
            "both levels must be cached before the invalidation means anything"
        );

        // The parameter edit on the nested node, same frame.
        ev.invalidate_node(NodeId::new(7));
        assert!(
            ev.processor(NodeId::new(7))
                .is_some_and(|current| Arc::ptr_eq(current, &nested)),
            "the nested registration must survive"
        );
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(
            inner_calls.load(Ordering::Relaxed),
            2,
            "the nested node must recompute"
        );
        assert_eq!(
            outer_calls.load(Ordering::Relaxed),
            2,
            "and the boundary must re-enter the scope instead of serving its cache"
        );
    }

    #[test]
    fn keyframed_parameter_animates_without_processor_rebuild() {
        let mut curve = KeyframeCurve::new();
        curve.insert(0, 0.0, Interpolation::Linear);
        curve.insert(10, 10.0, Interpolation::Linear);

        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::keyframes(curve)),
            );
        let g = Graph::new().add_node(node).unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(ParamEcho));

        let v0 = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!((v0.downcast_ref::<Scalar>().unwrap().0 - 0.0).abs() < 1e-4);

        // Animated params make the node time-varying: no dirty marking and no
        // processor rebuild, yet the new frame re-evaluates.
        let v5 = ev.evaluate(&g, NodeId::new(1), &ctx_at(5)).unwrap();
        assert!((v5.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < 1e-4);
    }

    /// An `IntChannel` is read with `i32_or`, which knows nothing about
    /// animation: the processor sees a different `i32` on every frame while
    /// its own code stays the code that read a constant `Int`.
    struct IntParamEcho;
    impl NodeProcessor for IntParamEcho {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(Scalar(params.i32_or("count", -1) as f32)))
        }
    }

    fn int_channel_node(value: ParameterValue) -> Graph {
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("count", value);
        Graph::new().add_node(node).unwrap()
    }

    #[test]
    fn keyframed_int_parameter_hands_a_new_int_to_the_processor_each_frame() {
        use crate::animation::{IntChannel, IntKeyframeCurve};
        let mut curve = IntKeyframeCurve::new();
        curve.insert(0, 0, Interpolation::Linear);
        curve.insert(10, 10, Interpolation::Linear);
        let g = int_channel_node(ParameterValue::IntChannel(IntChannel::keyframes(curve)));

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(IntParamEcho));

        for (frame, expected) in [(0u64, 0.0f32), (3, 3.0), (4, 4.0), (5, 5.0), (10, 10.0)] {
            let v = ev.evaluate(&g, NodeId::new(1), &ctx_at(frame)).unwrap();
            assert_eq!(
                v.downcast_ref::<Scalar>().unwrap().0,
                expected,
                "frame {frame}"
            );
        }
    }

    /// Fractional samples of an `IntChannel` (from linear interpolation or
    /// expressions) round half away from zero to `i32`.
    #[test]
    fn int_channel_rounding_is_half_away_from_zero() {
        use crate::animation::{IntChannel, IntChannelSource, ParameterExpression};
        let mut ev = Evaluator::new();
        for (expr, expected) in [
            ("0.4", 0.0f32),
            ("0.5", 1.0),
            ("1.5", 2.0),
            ("2.5", 3.0),
            ("-0.4", 0.0),
            ("-0.5", -1.0),
            ("-1.5", -2.0),
            ("-2.5", -3.0),
        ] {
            let g = int_channel_node(ParameterValue::IntChannel(IntChannel::new(
                IntChannelSource::Expression(ParameterExpression::new(expr)),
            )));
            ev.invalidate_node(NodeId::new(1));
            ev.register(NodeId::new(1), Arc::new(IntParamEcho));
            let v = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
            assert_eq!(
                v.downcast_ref::<Scalar>().unwrap().0,
                expected,
                "{expr} must round to {expected}"
            );
        }
    }

    /// A keyframed `IntChannel` makes its node time-varying. Missing it in
    /// `node_has_animated_params` would serve frame 0's cached value forever —
    /// the keys would be editable and have no effect.
    #[test]
    fn int_channel_keyframes_make_the_node_time_varying() {
        use crate::animation::{IntChannel, IntKeyframeCurve};
        let mut curve = IntKeyframeCurve::new();
        curve.insert(0, 0, Interpolation::Linear);
        curve.insert(10, 10, Interpolation::Linear);
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "count",
                ParameterValue::IntChannel(IntChannel::keyframes(curve)),
            );
        assert!(node_has_animated_params(&node, &|_| false));

        let constant = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("count", ParameterValue::IntChannel(IntChannel::constant(3)));
        assert!(
            !node_has_animated_params(&constant, &|_| false),
            "a constant int channel is not time-varying"
        );
    }

    /// A `StringSteps` parameter is read with `str_or`, which knows nothing
    /// about animation: the processor sees a different string on every frame
    /// while its own code stays the code that read a constant `String`.
    struct StringParamEcho;
    impl NodeProcessor for StringParamEcho {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(crate::types::PlainText(
                params.str_or("text", "<missing>").to_string(),
            )))
        }
    }

    fn string_steps_node(value: ParameterValue) -> Graph {
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::PLAIN_TEXT)
            .with_param("text", value);
        Graph::new().add_node(node).unwrap()
    }

    fn evaluated_text(ev: &mut Evaluator, g: &Graph, frame: u64) -> String {
        ev.evaluate(g, NodeId::new(1), &ctx_at(frame))
            .unwrap()
            .downcast_ref::<crate::types::PlainText>()
            .expect("plain text")
            .0
            .clone()
    }

    /// The string switches at the key's frame and holds until the next one,
    /// and the frames before the first key read the first key's value.
    #[test]
    fn a_keyed_string_parameter_switches_across_frames() {
        use crate::animation::StepCurve;
        let mut steps = StepCurve::new("unused default".to_string());
        steps.insert(5, "first".to_string());
        steps.insert(10, "second".to_string());
        let g = string_steps_node(ParameterValue::StringSteps(steps));

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(StringParamEcho));

        for (frame, expected) in [
            (0u64, "first"),
            (4, "first"),
            (5, "first"),
            (9, "first"),
            (10, "second"),
            (99, "second"),
        ] {
            assert_eq!(
                evaluated_text(&mut ev, &g, frame),
                expected,
                "frame {frame}"
            );
        }
    }

    /// An empty step curve falls back to its default value — the same rule an
    /// empty `KeyframeCurve` follows, and what makes removing the last key a
    /// return to the constant the parameter had.
    #[test]
    fn an_empty_string_step_curve_reads_its_default() {
        use crate::animation::StepCurve;
        let g = string_steps_node(ParameterValue::StringSteps(StepCurve::new(
            "fallback".to_string(),
        )));
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(StringParamEcho));
        assert_eq!(evaluated_text(&mut ev, &g, 0), "fallback");
        assert_eq!(evaluated_text(&mut ev, &g, 42), "fallback");
    }

    /// The cache identity quantises time to 1/4096 frame, so 9.9999 and 10.0
    /// are one entry. A step curve sampled at the raw position would put the
    /// pre-10 string in that entry and then serve it at 10.0, where the key at
    /// 10 has taken over — the switch would silently not happen for whichever
    /// order the two sub-frame positions were asked in. Both orders must answer
    /// with the key at 10.
    #[test]
    fn a_step_curve_agrees_with_the_cache_across_a_subframe_boundary() {
        use crate::animation::StepCurve;
        let mut steps = StepCurve::new("default".to_string());
        steps.insert(0, "first".to_string());
        steps.insert(10, "second".to_string());
        let g = string_steps_node(ParameterValue::StringSteps(steps));

        // The two positions share a tick, so they share a cache entry.
        assert_eq!(
            TimeKey::from_frame_position(9.9999),
            TimeKey::from_frame_position(10.0),
            "the premise: one tick, one entry"
        );

        // Frame 9 plus 0.9999 of a frame, and frame 10 exactly. One cache
        // entry serves both, so whichever is asked first decides the answer.
        let just_under = || {
            let mut ctx = ctx_at(9);
            ctx.time += 0.9999 / FPS.as_f64();
            ctx
        };
        let on_the_key = || ctx_at(10);

        for (label, order) in [
            ("sub-frame first", [just_under(), on_the_key()]),
            ("on the key first", [on_the_key(), just_under()]),
        ] {
            let mut ev = Evaluator::new();
            ev.register(NodeId::new(1), Arc::new(StringParamEcho));
            for ctx in order {
                let text = ev
                    .evaluate(&g, NodeId::new(1), &ctx)
                    .unwrap()
                    .downcast_ref::<crate::types::PlainText>()
                    .expect("plain text")
                    .0
                    .clone();
                assert_eq!(
                    text,
                    "second",
                    "{label}: {} quantises to frame 10, where the key at 10 holds",
                    ctx.sample_frame()
                );
            }
        }
    }

    /// Two keys make the node time-varying; one key or none does not. Missing
    /// the first would serve frame 0's cached string forever — the keys would
    /// be editable and have no effect — and reporting the others would
    /// recompute the node on every playback tick for a string that never
    /// changes.
    #[test]
    fn string_steps_are_time_varying_only_with_something_to_switch_to() {
        use crate::animation::StepCurve;
        let node_with = |steps: StepCurve<String>| {
            Node::new(NodeId::new(1), "test")
                .with_output("out", DataTypeId::PLAIN_TEXT)
                .with_param("text", ParameterValue::StringSteps(steps))
        };
        let mut two = StepCurve::new(String::new());
        two.insert(0, "a".to_string());
        two.insert(10, "b".to_string());
        assert!(node_has_animated_params(&node_with(two), &|_| false));

        let one = StepCurve::keyed(0, "a".to_string());
        assert!(
            !node_has_animated_params(&node_with(one), &|_| false),
            "one key holds the same string on every frame"
        );
        assert!(
            !node_has_animated_params(&node_with(StepCurve::new(String::new())), &|_| false),
            "an empty step curve is its default value on every frame"
        );
    }

    /// The curve editor and the keyframe model walk `channels()`; a step curve
    /// is not made of float components, so it must stay invisible to them
    /// whether it holds keys or not.
    #[test]
    fn string_steps_expose_no_channels() {
        use crate::animation::StepCurve;
        let mut steps = StepCurve::new(String::new());
        steps.insert(0, "a".to_string());
        assert!(ParameterValue::StringSteps(steps).channels().is_none());
        assert!(
            ParameterValue::StringSteps(StepCurve::<String>::default())
                .channels()
                .is_none()
        );
    }

    #[test]
    fn constant_channel_parameter_stays_cached() {
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::constant(3.0)),
            );
        let g = Graph::new().add_node(node).unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(ParamEcho));

        ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        let v = ev.evaluate(&g, NodeId::new(1), &ctx_at(9)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 3.0).abs() < f32::EPSILON);
    }

    // ---- parameter expressions in the cache identity (EXPR-3) ---------------

    /// Echoes `value`, counting the pulls that actually reached the processor.
    struct CountingValueEcho {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for CountingValueEcho {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(Scalar(params.f32_or("value", -1.0))))
        }
    }

    /// A node whose `value` parameter is driven by `source`.
    ///
    /// Every expression used below has a **variable** at its leaf. A source
    /// made only of literals folds to a constant while compiling, which would
    /// make these tests pass without any of the wiring they are checking.
    fn expression_node(id: u64, source: &str) -> Node {
        Node::new(NodeId::new(id), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::new(ChannelSource::Expression(
                    crate::animation::ParameterExpression::new(source),
                ))),
            )
    }

    fn expression_graph(source: &str) -> Graph {
        Graph::new().add_node(expression_node(1, source)).unwrap()
    }

    fn scalar(value: &Arc<dyn NodeData>) -> f32 {
        value.downcast_ref::<Scalar>().expect("Scalar").0
    }

    /// The failure this unit exists to prevent: the graph is replaced with one
    /// whose expression reads differently, at the same frame and with nothing
    /// marked dirty, and the cache must not answer with the old number.
    #[test]
    fn rewriting_an_expression_is_not_served_from_the_cache() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingValueEcho {
                calls: calls.clone(),
            }),
        );

        let before = ev
            .evaluate(&expression_graph("frame * 2"), NodeId::new(1), &ctx_at(3))
            .unwrap();
        assert_eq!(scalar(&before), 6.0);

        let after = ev
            .evaluate(&expression_graph("frame * 3"), NodeId::new(1), &ctx_at(3))
            .unwrap();
        assert_eq!(scalar(&after), 9.0, "the rewritten expression must be read");
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            ev.cache_stats().misses_for(CacheMiss::ExpressionChanged),
            1,
            "the recompute must be attributable to the expression edit"
        );

        // …and an unchanged expression still caches, so the miss above is the
        // edit rather than an identity that never matches itself.
        ev.evaluate(&expression_graph("frame * 3"), NodeId::new(1), &ctx_at(3))
            .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn an_expression_off_the_time_axis_is_reused_across_frames() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingValueEcho {
                calls: calls.clone(),
            }),
        );
        let g = expression_graph("res.width / 4");

        let first = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        let later = ev.evaluate(&g, NodeId::new(1), &ctx_at(9)).unwrap();

        assert_eq!(scalar(&first), 480.0);
        assert_eq!(scalar(&later), 480.0);
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "an expression that never reads the clock must not be re-run per frame"
        );
        assert_eq!(ev.cache_stats().misses_for(CacheMiss::FrameAdvanced), 0);
    }

    #[test]
    fn an_expression_on_the_time_axis_is_re_evaluated_per_frame() {
        for source in ["frame * 2", "time * 60"] {
            let calls = Arc::new(AtomicUsize::new(0));
            let mut ev = Evaluator::new();
            ev.register(
                NodeId::new(1),
                Arc::new(CountingValueEcho {
                    calls: calls.clone(),
                }),
            );
            let g = expression_graph(source);

            let first = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
            let later = ev.evaluate(&g, NodeId::new(1), &ctx_at(5)).unwrap();

            assert_eq!(scalar(&first), 0.0, "`{source}` at frame 0");
            assert_eq!(scalar(&later), 10.0, "`{source}` at frame 5");
            assert_eq!(calls.load(Ordering::Relaxed), 2, "`{source}`");
            assert_eq!(
                ev.cache_stats().misses_for(CacheMiss::FrameAdvanced),
                1,
                "`{source}` must miss because the position moved"
            );
        }
    }

    #[test]
    fn editing_an_expression_reaches_the_downstream_node() {
        let downstream = Node::new(NodeId::new(2), "test")
            .with_input("a", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR);
        let graph = |source: &str| {
            Graph::new()
                .add_node(expression_node(1, source))
                .unwrap()
                .add_node(downstream.clone())
                .unwrap()
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap()
        };

        let consumer_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingValueEcho {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: consumer_calls.clone(),
            }),
        );

        let before = ev
            .evaluate(&graph("frame * 2"), NodeId::new(2), &ctx_at(3))
            .unwrap();
        assert_eq!(scalar(&before), 7.0);
        assert_eq!(consumer_calls.load(Ordering::Relaxed), 1);

        // Deliberately *without* `mark_dirty`. An editor does mark, and that
        // path is covered by `dirty_propagates_downstream_only`; asserting it
        // here would pass with none of this unit's wiring in place. What has
        // to hold is that the edited expression reaches the consumer on its
        // own — the node recomputes on its changed identity, and the consumer
        // recomputes because its input came back fresh.
        let after = ev
            .evaluate(&graph("frame * 4"), NodeId::new(2), &ctx_at(3))
            .unwrap();

        assert_eq!(scalar(&after), 13.0, "the consumer must see the new value");
        assert_eq!(
            consumer_calls.load(Ordering::Relaxed),
            2,
            "the downstream node must recompute after an upstream expression edit"
        );
        assert_eq!(ev.cache_stats().misses_for(CacheMiss::InputFresh), 1);
    }

    // ---- parameter ports (param-input-ports-plan Phase 2) -------------------

    /// Echoes `value` (Float), `count` (Int), and `enabled` (Bool) into a
    /// Scalar, and asserts parameter-port inputs were stripped.
    struct MultiParamEcho;
    impl NodeProcessor for MultiParamEcho {
        fn process(
            &self,
            node: &Node,
            _ctx: &EvalContext,
            inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            for (index, port) in node.inputs.iter().enumerate() {
                if port.is_param {
                    anyhow::ensure!(
                        inputs[index].is_none(),
                        "param port input must be stripped before process"
                    );
                }
            }
            let value = params.f32_or("value", -1.0);
            let count = params.i32_or("count", -1) as f32;
            let enabled = if params.bool_or("enabled", false) {
                100.0
            } else {
                0.0
            };
            Ok(Arc::new(Scalar(value + count * 10.0 + enabled)))
        }
    }

    #[test]
    fn connected_param_ports_drive_and_convert_values() {
        // Scalar 2.6 drives: value (Float → 2.6), count (Int → round 3),
        // enabled (Bool → 2.6 > 0.5 → true).
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(0.0))
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let mut g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "value")
            .unwrap()
            .expose_param_port(NodeId::new(2), "count")
            .unwrap()
            .expose_param_port(NodeId::new(2), "enabled")
            .unwrap();
        for (edge, port) in [(1u64, 0u32), (2, 1), (3, 2)] {
            g = g
                .add_edge(
                    EdgeId::new(edge),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(port),
                )
                .unwrap();
        }

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 2.6,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(MultiParamEcho));

        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        // 2.6 + 3*10 + 100 = 132.6
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 132.6).abs() < 1e-4);
    }

    /// A wire into an **animatable** int port converts the same way a wire
    /// into a constant `Int` does. The parameter's own channel is not read
    /// while a wire drives it, but the port has to accept the reading in the
    /// first place: without `IntChannel` in `param_port_overlay`, the wire is
    /// silently ignored and the processor sees the keyframed value instead.
    #[test]
    fn a_wire_into_an_int_channel_port_still_rounds() {
        use crate::animation::IntChannel;

        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(0.0))
            .with_param("count", ParameterValue::IntChannel(IntChannel::constant(7)))
            .with_param("enabled", ParameterValue::Bool(false));
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "count")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 2.6,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(MultiParamEcho));

        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        // value 0.0 + count 3 (2.6 rounded, from the wire — not the channel's
        // 7) * 10 + enabled false = 30.0
        assert!(
            (out.downcast_ref::<Scalar>().unwrap().0 - 30.0).abs() < 1e-4,
            "the wire drove the port, rounded: {}",
            out.downcast_ref::<Scalar>().unwrap().0
        );
    }

    #[test]
    fn vec2_and_color_param_ports_convert_componentwise() {
        struct Vec2Source;
        impl NodeProcessor for Vec2Source {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(crate::types::Vec2(3.0, -4.0)))
            }
        }
        struct Vec2Echo;
        impl NodeProcessor for Vec2Echo {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                let [x, y] = params.vec2_or("center", [0.0, 0.0]);
                Ok(Arc::new(Scalar(x * 100.0 + y)))
            }
        }
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::VEC2);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "center",
                ParameterValue::Channel2([
                    AnimationChannel::constant(0.0),
                    AnimationChannel::constant(0.0),
                ]),
            );
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "center")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Vec2Source));
        ev.register(NodeId::new(2), Arc::new(Vec2Echo));
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 296.0).abs() < 1e-4);
    }

    /// A `Channel4` parameter takes either reading of its four floats, so a
    /// `Vec4` output drives it just like a `Color` one. Without this, folding
    /// four scalar component parameters into one `Channel4` would leave it
    /// undrivable by `vector.construct.vec4`.
    #[test]
    fn vec4_and_color_both_drive_a_channel4_param_port() {
        struct Emit<T: crate::types::NodeData + Clone>(T);
        impl<T: crate::types::NodeData + Clone> NodeProcessor for Emit<T> {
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
        struct Vec4Echo;
        impl NodeProcessor for Vec4Echo {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                let [x, y, z, w] = params.vec4_or("tint", [0.0; 4]);
                Ok(Arc::new(Scalar(x * 1000.0 + y * 100.0 + z * 10.0 + w)))
            }
        }

        let run = |source: Node, processor: Arc<dyn NodeProcessor>| {
            let target = Node::new(NodeId::new(2), "test")
                .with_output("out", DataTypeId::SCALAR)
                .with_param(
                    "tint",
                    ParameterValue::Channel4([
                        AnimationChannel::constant(0.0),
                        AnimationChannel::constant(0.0),
                        AnimationChannel::constant(0.0),
                        AnimationChannel::constant(0.0),
                    ]),
                );
            let g = Graph::new()
                .add_node(source)
                .unwrap()
                .add_node(target)
                .unwrap()
                .expose_param_port(NodeId::new(2), "tint")
                .unwrap();
            assert_eq!(
                g.node(NodeId::new(2)).unwrap().inputs[0].accepted_types,
                vec![DataTypeId::COLOR, DataTypeId::VEC4],
                "a 4-component parameter port accepts both"
            );
            let g = g
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap();
            let mut ev = Evaluator::new();
            ev.register(NodeId::new(1), processor);
            ev.register(NodeId::new(2), Arc::new(Vec4Echo));
            ev.evaluate(&g, NodeId::new(2), &ctx_at(0))
                .unwrap()
                .downcast_ref::<Scalar>()
                .unwrap()
                .0
        };

        let from_vec4 = run(
            Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::VEC4),
            Arc::new(Emit(crate::types::Vec4(1.0, 2.0, 3.0, 4.0))),
        );
        assert!((from_vec4 - 1234.0).abs() < 1e-3);

        let from_color = run(
            Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::COLOR),
            Arc::new(Emit(crate::types::Color::new(1.0, 2.0, 3.0, 4.0))),
        );
        assert!((from_color - 1234.0).abs() < 1e-3);
    }

    // ---- identifier parameters ---------------------------------------------

    use crate::composition::validate::{LAYER_REF_LAYER_PARAM, LAYER_REF_TYPE_KEY};

    /// Echoes the identifier a `layer.ref` node resolved to.
    struct LayerTargetEcho;
    impl NodeProcessor for LayerTargetEcho {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(Scalar(
                params.i32_or(LAYER_REF_LAYER_PARAM, -1) as f32
            )))
        }
    }

    /// Evaluate a `layer.ref` whose `layer` parameter holds `value`, with a
    /// Scalar `wire` driving its parameter port when one is given.
    fn resolved_layer_target(value: ParameterValue, wire: Option<f32>) -> f32 {
        let target = Node::new(NodeId::new(2), LAYER_REF_TYPE_KEY)
            .with_output("out", DataTypeId::SCALAR)
            .with_param(LAYER_REF_LAYER_PARAM, value);
        let mut g = Graph::new()
            .add_node(Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR))
            .unwrap()
            .add_node(target)
            .unwrap();
        let mut ev = Evaluator::new();
        if let Some(wire) = wire {
            g = g
                .expose_param_port(NodeId::new(2), LAYER_REF_LAYER_PARAM)
                .expect("an identifier parameter still exposes a port")
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap();
            ev.register(
                NodeId::new(1),
                Arc::new(CountingConst {
                    value: wire,
                    calls: Arc::new(AtomicUsize::new(0)),
                }),
            );
        }
        ev.register(NodeId::new(2), Arc::new(LayerTargetEcho));
        ev.evaluate(&g, NodeId::new(2), &ctx_at(0))
            .unwrap()
            .downcast_ref::<Scalar>()
            .unwrap()
            .0
    }

    /// A wire into an identifier parameter is ignored: the stored value is
    /// what the reference resolves to. Driving it per frame would name ids
    /// `Document::id_watermarks` never reserved, and the next allocation
    /// would reconnect the reference to an unrelated layer (REQ-LAYER-009).
    #[test]
    fn a_wire_into_an_identifier_parameter_is_ignored() {
        assert_eq!(
            resolved_layer_target(ParameterValue::Int(5), Some(9.0)),
            5.0,
            "the wire's 9 must not become the referenced layer"
        );
        // And with no wire at all, the same stored value comes through.
        assert_eq!(resolved_layer_target(ParameterValue::Int(5), None), 5.0);
    }

    /// Keyframes on an identifier resolve to **no reference** rather than to
    /// a per-frame id, whether or not a port is exposed. A hand-edited
    /// document holding this shape has to evaluate, not fail.
    #[test]
    fn a_keyframed_identifier_resolves_to_no_reference() {
        use crate::animation::{IntChannel, IntKeyframeCurve};
        let mut curve = IntKeyframeCurve::new();
        curve.insert(0, 5, Interpolation::Linear);
        curve.insert(10, 12, Interpolation::Linear);
        let keyed = ParameterValue::IntChannel(IntChannel::keyframes(curve));
        assert_eq!(resolved_layer_target(keyed.clone(), None), -1.0);
        assert_eq!(resolved_layer_target(keyed, Some(9.0)), -1.0);
        // A constant channel is still a static value, so it still resolves.
        assert_eq!(
            resolved_layer_target(ParameterValue::IntChannel(IntChannel::constant(7)), None),
            7.0
        );
    }

    /// A `media` node whose `asset_id` is a step curve is **offline**: the
    /// reference resolves to `AssetId::UNSET`, which no asset table can hold,
    /// so the processor takes its ordinary offline path instead of seeing a
    /// different asset on every frame.
    #[test]
    fn a_step_curve_asset_reference_resolves_to_unset() {
        use crate::animation::step::StepCurve;
        use crate::composition::{MEDIA_ASSET_PARAM_KEY, MEDIA_TYPE_KEYS};

        struct AssetEcho;
        impl NodeProcessor for AssetEcho {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(Scalar(
                    params
                        .str_or(MEDIA_ASSET_PARAM_KEY, "")
                        .parse::<f32>()
                        .unwrap_or(f32::NAN),
                )))
            }
        }

        let run = |value: ParameterValue| {
            let node = Node::new(NodeId::new(1), MEDIA_TYPE_KEYS[0])
                .with_output("out", DataTypeId::SCALAR)
                .with_param(MEDIA_ASSET_PARAM_KEY, value);
            let g = Graph::new().add_node(node).unwrap();
            let mut ev = Evaluator::new();
            ev.register(NodeId::new(1), Arc::new(AssetEcho));
            ev.evaluate(&g, NodeId::new(1), &ctx_at(0))
                .unwrap()
                .downcast_ref::<Scalar>()
                .unwrap()
                .0
        };

        // Two keys with different values: the reference moves, so it is none.
        let mut steps = StepCurve::new("4".to_string());
        steps.insert(0, "4".to_string());
        steps.insert(10, "5".to_string());
        assert_eq!(
            run(ParameterValue::StringSteps(steps)),
            crate::id::AssetId::UNSET.raw() as f32
        );
        // The shape the keyframe toggle produces — one key agreeing with the
        // default — still names its asset: it samples to one value forever.
        assert_eq!(
            run(ParameterValue::StringSteps(StepCurve::keyed(
                0,
                "4".to_string()
            ))),
            4.0
        );
        assert_eq!(run(ParameterValue::String("4".to_string())), 4.0);
    }

    /// The set of ids evaluation can see and the set
    /// [`Document::id_watermarks`](crate::composition::Document::id_watermarks)
    /// reserves are the same set, read from one document. That is the whole
    /// point of one read mouth: an id evaluation resolves that the watermark
    /// scan did not see would be handed out again by the next allocation.
    #[test]
    fn every_identifier_evaluation_can_see_is_reserved() {
        use crate::animation::step::StepCurve;
        use crate::composition::{
            Composition, Document, Layer, MEDIA_ASSET_PARAM_KEY, MEDIA_TYPE_KEYS,
        };

        // The layer target is text (`.ravprj` v13), so both halves have to read
        // it through the text mouth: `identifier_overlay` for what evaluation
        // sees, `static_text_identifier` for what the watermark reserves. One
        // of them reading the numeric spelling instead is exactly the
        // disagreement this test exists to catch.
        let mut moving_layer = StepCurve::new("900".to_string());
        moving_layer.insert(0, "900".to_string());
        moving_layer.insert(10, "901".to_string());
        let mut moving_asset = StepCurve::new("700".to_string());
        moving_asset.insert(0, "700".to_string());
        moving_asset.insert(5, "701".to_string());

        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10), LAYER_REF_TYPE_KEY)
                    .with_param(LAYER_REF_LAYER_PARAM, ParameterValue::String("3".into())),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(11), LAYER_REF_TYPE_KEY).with_param(
                LAYER_REF_LAYER_PARAM,
                ParameterValue::StringSteps(moving_layer),
            ))
            .unwrap()
            .add_node(
                Node::new(NodeId::new(12), MEDIA_TYPE_KEYS[0])
                    .with_param(MEDIA_ASSET_PARAM_KEY, ParameterValue::String("6".into())),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(13), MEDIA_TYPE_KEYS[0]).with_param(
                MEDIA_ASSET_PARAM_KEY,
                ParameterValue::StringSteps(moving_asset),
            ))
            .unwrap();
        let comp = Composition::new(CompId::new(1), "C", (16, 16), FPS, 100).add_layer(Layer::new(
            LayerId::new(3),
            "L",
            network.clone(),
        ));
        let document = Document::new().with_composition(comp);
        assert!(
            document.validate().is_ok(),
            "a hand-edited identifier must not make the document unopenable"
        );

        let watermarks = document.id_watermarks();
        let mut visible = Vec::new();
        for node in network.nodes() {
            for param in &node.parameters {
                if !crate::composition::validate::is_identifier_parameter(
                    &node.type_key,
                    &param.key,
                ) {
                    continue;
                }
                // Exactly what evaluation hands the processor.
                let seen = match identifier_overlay(&param.value) {
                    ResolvedValue::Int(v) => u64::try_from(v).ok(),
                    ResolvedValue::Str(text) => text
                        .parse::<u64>()
                        .ok()
                        .filter(|raw| *raw != crate::id::AssetId::UNSET.raw()),
                    other => panic!("an identifier resolved to {other:?}"),
                };
                if let Some(raw) = seen {
                    visible.push((node.type_key.clone(), raw));
                }
            }
        }
        visible.sort();
        assert_eq!(
            visible,
            vec![
                (MEDIA_TYPE_KEYS[0].to_string(), 6),
                (LAYER_REF_TYPE_KEY.to_string(), 3),
            ]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
            "only the static references are visible to evaluation"
        );
        for (type_key, raw) in &visible {
            let reserved = if type_key == LAYER_REF_TYPE_KEY {
                watermarks.layer
            } else {
                watermarks.asset
            };
            assert!(
                *raw <= reserved,
                "evaluation sees {type_key} id {raw} but the watermark reserves only {reserved}"
            );
        }
        // And the ids only the dynamic values name are reserved by nobody,
        // which is safe exactly because nothing can resolve them.
        assert!(watermarks.layer < 900, "a keyframed target is not reserved");
        assert!(watermarks.asset < 700, "a moving asset is not reserved");
    }

    /// A `Channel3` parameter exposes a VEC3 port and is driven by a Vec3
    /// output. Without this, folding `translate_x` / `translate_y` into one
    /// `Channel3` would take away the scalar ports they used to expose.
    #[test]
    fn vec3_param_ports_convert_componentwise() {
        struct Vec3Source;
        impl NodeProcessor for Vec3Source {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(crate::types::Vec3(3.0, -4.0, 5.0)))
            }
        }
        struct Vec3Echo;
        impl NodeProcessor for Vec3Echo {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                let [x, y, z] = params.vec3_or("translate", [0.0, 0.0, 0.0]);
                Ok(Arc::new(Scalar(x * 100.0 + y * 10.0 + z)))
            }
        }
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::VEC3);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "translate",
                ParameterValue::Channel3([
                    AnimationChannel::constant(0.0),
                    AnimationChannel::constant(0.0),
                    AnimationChannel::constant(0.0),
                ]),
            );
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "translate")
            .unwrap();
        assert_eq!(
            g.node(NodeId::new(2)).unwrap().inputs[0].accepted_types,
            vec![DataTypeId::VEC3]
        );
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Vec3Source));
        ev.register(NodeId::new(2), Arc::new(Vec3Echo));
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 265.0).abs() < 1e-4);
    }

    #[test]
    fn unconnected_param_port_falls_back_to_stored_value() {
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(7.5))
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let g = Graph::new()
            .add_node(node)
            .unwrap()
            .expose_param_port(NodeId::new(1), "value")
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(MultiParamEcho));
        let out = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 7.5).abs() < 1e-4);
    }

    #[test]
    fn param_port_change_recomputes_downstream() {
        // The driving edge is a real edge, so dirty propagation reaches the
        // consumer when the source is marked dirty (Params-style edit).
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(0.0))
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "value")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(MultiParamEcho));
        let first = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((first.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < 1e-4);

        // Source value change: swap the processor and dirty the source —
        // the consumer must recompute through the edge.
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 4.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.mark_dirty(&g, NodeId::new(1));
        let second = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((second.downcast_ref::<Scalar>().unwrap().0 - 4.0).abs() < 1e-4);
    }

    #[test]
    fn connected_port_shields_a_broken_stored_binding() {
        // The stored parameter carries a NodeOutput binding to a missing
        // node; with the port connected the stored source must never be
        // resolved (its error would otherwise fail the whole node).
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel {
                    source: ChannelSource::NodeOutput(NodeId::new(999), OutputPortIndex(0)),
                }),
            )
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "value")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(MultiParamEcho));
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < 1e-4);
    }

    #[test]
    fn overridden_keyframed_param_does_not_disable_caching() {
        // A keyframed stored parameter would normally make the node
        // time-dependent; overridden by a constant-driving port, the frame
        // change must not force a recompute.
        let mut curve = KeyframeCurve::new();
        curve.insert(0, 0.0, Interpolation::Linear);
        curve.insert(10, 10.0, Interpolation::Linear);
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::keyframes(curve)),
            )
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "value")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 2.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        struct CountingParamEcho {
            calls: Arc<AtomicUsize>,
        }
        impl NodeProcessor for CountingParamEcho {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(Scalar(params.f32_or("value", -1.0))))
            }
        }
        ev.register(
            NodeId::new(2),
            Arc::new(CountingParamEcho {
                calls: calls.clone(),
            }),
        );

        let first = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((first.downcast_ref::<Scalar>().unwrap().0 - 2.0).abs() < 1e-4);
        let second = ev.evaluate(&g, NodeId::new(2), &ctx_at(5)).unwrap();
        assert!((second.downcast_ref::<Scalar>().unwrap().0 - 2.0).abs() < 1e-4);
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "same overlaid params across frames stay cached"
        );
    }

    #[test]
    fn unconvertible_param_port_value_falls_back_with_warning() {
        // A FrameBuffer wired into a Float parameter port cannot convert;
        // the stored parameter value must win.
        struct FrameBufferSource;
        impl NodeProcessor for FrameBufferSource {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(crate::types::FrameBuffer::from_f32(
                    1,
                    1,
                    vec![0.0; 4],
                )))
            }
        }
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::FRAME_BUFFER);
        let target = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(7.5))
            .with_param("count", ParameterValue::Int(0))
            .with_param("enabled", ParameterValue::Bool(false));
        let mut g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "value")
            .unwrap();
        // Force the mismatched edge in (bypassing UI type filtering).
        g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(FrameBufferSource));
        ev.register(NodeId::new(2), Arc::new(MultiParamEcho));
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 7.5).abs() < 1e-4);
    }

    #[test]
    fn node_output_binding_pulls_source_value() {
        // node 1 (source scalar 4) ──binding──▶ param of node 2
        let source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let bound = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                    NodeId::new(1),
                    OutputPortIndex(0),
                ))),
            );
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(bound)
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 4.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(ParamEcho));

        let v = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 4.0).abs() < f32::EPSILON);
    }

    // ---- scoped evaluation (REQ-LAYER-007) ---------------------------------

    /// Pulls `output` of `inner` via the scope with a rewritten frame
    /// (mimics a network boundary evaluating a layer-local context).
    struct ScopedSource {
        inner: Graph,
        inner_output: NodeId,
        segment: PathSegment,
        frame_offset: u64,
    }

    impl NodeProcessor for ScopedSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            let mut local = *ctx;
            local.frame += self.frame_offset;
            let value = scope.evaluate_sub(
                self.segment,
                &self.inner,
                self.inner_output,
                &local,
                Bindings::default(),
            )?;
            Ok(Arc::new(ScopeWrap(value)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    /// Like `ScopedSource` but cacheable (not time-dependent) and counting its
    /// own invocations, so a test can tell whether the boundary re-entered the
    /// scope or answered from its own cache.
    struct CountingScopedSource {
        inner: Graph,
        inner_output: NodeId,
        segment: PathSegment,
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for CountingScopedSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let value = scope.evaluate_sub(
                self.segment,
                &self.inner,
                self.inner_output,
                ctx,
                Bindings::default(),
            )?;
            Ok(Arc::new(ScopeWrap(value)))
        }
    }

    /// Marker wrapper so the outer value differs from the inner one.
    struct ScopeWrap(Arc<dyn NodeData>);
    impl NodeData for ScopeWrap {
        fn data_type_id(&self) -> DataTypeId {
            DataTypeId::SCALAR
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn byte_size(&self) -> u64 {
            size_of::<Self>() as u64 + self.0.byte_size()
        }
    }

    #[test]
    fn evaluate_sub_uses_rewritten_context_and_path_cache() {
        // Inner graph: a single time-dependent node reading ctx.frame.
        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let inner_calls = Arc::new(AtomicUsize::new(0));

        let outer_node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(outer_node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(7),
                segment,
                frame_offset: 100,
            }),
        );
        ev.register(
            NodeId::new(7),
            Arc::new(FrameSource {
                calls: inner_calls.clone(),
            }),
        );

        // First pull: inner node evaluates with local frame 100.
        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        let wrap = out.downcast_ref::<ScopeWrap>().unwrap();
        assert!((wrap.0.downcast_ref::<Scalar>().unwrap().0 - 100.0).abs() < f32::EPSILON);
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Same outer frame again: outer is time-dependent and re-runs, but the
        // inner node sees the same local frame → served from path cache.
        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        let wrap = out.downcast_ref::<ScopeWrap>().unwrap();
        assert!((wrap.0.downcast_ref::<Scalar>().unwrap().0 - 100.0).abs() < f32::EPSILON);
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Advance the outer frame: local frame changes → re-evaluation.
        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(1)).unwrap();
        let wrap = out.downcast_ref::<ScopeWrap>().unwrap();
        assert!((wrap.0.downcast_ref::<Scalar>().unwrap().0 - 101.0).abs() < f32::EPSILON);
        assert_eq!(inner_calls.load(Ordering::Relaxed), 2);
    }

    /// Subnet recursion looks at a *different* graph one level down, so the
    /// adjacency index has to be kept per scope. One shared index would serve
    /// the outer graph's adjacency inside the network and hide the inner
    /// node's input edge entirely.
    #[test]
    fn graph_index_is_kept_per_scope_across_subnet_recursion() {
        // Inner: const(21) = 5 wired into sum(20). `CountingSum` adds 1, so a
        // node that sees its edge returns 6 — and one served the outer
        // graph's (edgeless) adjacency returns 1.
        let inner = Graph::new()
            .add_node(scalar_node(20))
            .unwrap()
            .add_node(scalar_node(21))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(21),
                OutputPortIndex(0),
                NodeId::new(20),
                InputPortIndex(0),
            )
            .unwrap();

        // Outer: the boundary node on its own, with no edges at all.
        let outer_node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(outer_node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(20),
                segment,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(20),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(21),
            Arc::new(CountingConst {
                value: 5.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        let inner_value = out
            .downcast_ref::<ScopeWrap>()
            .unwrap()
            .0
            .downcast_ref::<Scalar>()
            .unwrap()
            .0;
        assert!(
            (inner_value - 6.0).abs() < f32::EPSILON,
            "inner node was evaluated against the wrong graph's adjacency: {inner_value}"
        );

        // And the two scopes really do hold their own index.
        let root: Vec<PathSegment> = Vec::new();
        let index_of = |path: &[PathSegment]| {
            ev.graph_index[&ev.paths.id_of(path).expect("scope was entered")].clone()
        };
        assert!(index_of(&root).graph.ptr_eq(&outer));
        assert!(index_of(&[segment]).graph.ptr_eq(&inner));
    }

    #[test]
    fn recursive_scope_reentry_is_a_cycle() {
        struct Reentrant;
        impl NodeProcessor for Reentrant {
            fn process(
                &self,
                node: &Node,
                ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                // Re-enter the same segment → must be rejected.
                let segment = PathSegment::Layer(CompId::new(1), LayerId::new(1));
                let value =
                    scope.evaluate_sub(segment, &Graph::new(), node.id, ctx, Bindings::default());
                match value {
                    Err(EvalError::CycleDetected(_)) => Ok(Arc::new(Scalar(1.0))),
                    other => anyhow::bail!("expected cycle error, got {:?}", other.is_ok()),
                }
            }
        }

        let node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(1));
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Reentrant));
        ev.register(
            NodeId::new(9),
            Arc::new(CountingConst {
                value: 0.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        // Wrap the outer node in a scope push via evaluate_sub directly.
        let result = ev.evaluate_sub(
            segment,
            &outer,
            NodeId::new(1),
            &ctx_at(0),
            Bindings::default(),
        );
        // The inner Reentrant node re-enters the same segment → CycleDetected
        // is produced inside and converted to Scalar(1.0) by the processor.
        let v = result.unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn invalidate_scope_drops_only_matching_prefix() {
        // Populate a path-scoped cache entry through evaluate_sub, then
        // invalidate and confirm re-evaluation.
        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let inner_calls = Arc::new(AtomicUsize::new(0));

        let outer_node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(outer_node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(7),
                segment,
                frame_offset: 0,
            }),
        );
        ev.register(
            NodeId::new(7),
            Arc::new(FrameSource {
                calls: inner_calls.clone(),
            }),
        );

        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Invalidate an unrelated scope: cache kept.
        ev.invalidate_scope(&[PathSegment::Layer(CompId::new(9), LayerId::new(9))]);
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Invalidate the actual scope: re-evaluated.
        ev.invalidate_scope(&[segment]);
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 2);
    }

    // ---- binding-scoped invalidation (MED-CORE-02) -------------------------

    /// Stands in for `net.in`: one value per declared output port, taken from
    /// the scope's bindings when the name matches and derived from the
    /// context otherwise. Time-dependent, like the real interface node.
    struct TestNetIn;

    impl NodeProcessor for TestNetIn {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            let mut record: Vec<Arc<dyn NodeData>> = Vec::with_capacity(node.outputs.len());
            for port in &node.outputs {
                let bound = scope
                    .bindings()
                    .iter()
                    .find(|(name, _)| *name == port.name)
                    .map(|(_, value)| value.clone());
                record.push(bound.unwrap_or_else(|| Arc::new(Scalar(ctx.frame as f32))));
            }
            Ok(Arc::new(PortRecord(record)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    /// Stands in for `comp.network` above an adjustment layer: enters the
    /// layer scope with a freshly allocated `source` binding, which is what a
    /// composited lower stack delivers as soon as anything below it varies.
    struct AdjustmentBoundary {
        inner: Graph,
        inner_output: NodeId,
        segment: PathSegment,
        source: Arc<AtomicUsize>,
    }

    impl NodeProcessor for AdjustmentBoundary {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            let value = self.source.load(Ordering::Relaxed) as f32;
            let bindings: Bindings = vec![(
                network::PORT_SOURCE.to_string(),
                Arc::new(Scalar(value)) as Arc<dyn NodeData>,
            )]
            .into();
            let produced =
                scope.evaluate_sub(self.segment, &self.inner, self.inner_output, ctx, bindings)?;
            Ok(Arc::new(ScopeWrap(produced)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    /// Process counts of the adjustment-layer fixture, by role.
    struct AdjustmentCalls {
        /// Consumes the interface node's `source` port.
        source_consumer: Arc<AtomicUsize>,
        /// Consumes the interface node's `t` port.
        time_consumer: Arc<AtomicUsize>,
        /// Connected to nothing — a static generator inside the layer.
        standalone: Arc<AtomicUsize>,
        /// The network's output, fed by all three.
        collector: Arc<AtomicUsize>,
    }

    /// Layer network for the MED-CORE-02 tests:
    ///
    /// ```text
    /// net.in ─[source]─▶ 11 ─┐
    ///        ─[t]──────▶ 12 ─┼─▶ 14 (output)
    ///              13 ───────┘
    /// ```
    ///
    /// Only node 11 is downstream of the `source` port; 12 hangs off `t` and
    /// 13 off nothing at all.
    fn adjustment_network() -> Graph {
        let interface = Node::new(NodeId::new(10), network::NET_IN_TYPE_KEY)
            .with_output(network::PORT_SOURCE, DataTypeId::SCALAR)
            .with_output(network::PORT_TIME, DataTypeId::SCALAR);
        let one_input = |id: u64| {
            Node::new(NodeId::new(id), "test")
                .with_input("a", &[DataTypeId::SCALAR])
                .with_output("out", DataTypeId::SCALAR)
        };
        let standalone = Node::new(NodeId::new(13), "test").with_output("out", DataTypeId::SCALAR);
        let collector = Node::new(NodeId::new(14), "test")
            .with_input("a", &[DataTypeId::SCALAR])
            .with_input("b", &[DataTypeId::SCALAR])
            .with_input("c", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR);
        Graph::new()
            .add_node(interface)
            .unwrap()
            .add_node(one_input(11))
            .unwrap()
            .add_node(one_input(12))
            .unwrap()
            .add_node(standalone)
            .unwrap()
            .add_node(collector)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(10),
                OutputPortIndex(0),
                NodeId::new(11),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(10),
                OutputPortIndex(1),
                NodeId::new(12),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(11),
                OutputPortIndex(0),
                NodeId::new(14),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(4),
                NodeId::new(12),
                OutputPortIndex(0),
                NodeId::new(14),
                InputPortIndex(1),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(5),
                NodeId::new(13),
                OutputPortIndex(0),
                NodeId::new(14),
                InputPortIndex(2),
            )
            .unwrap()
    }

    /// Register the network's processors on `ev` and return the counters.
    fn register_adjustment_network(ev: &mut Evaluator) -> AdjustmentCalls {
        let calls = AdjustmentCalls {
            source_consumer: Arc::new(AtomicUsize::new(0)),
            time_consumer: Arc::new(AtomicUsize::new(0)),
            standalone: Arc::new(AtomicUsize::new(0)),
            collector: Arc::new(AtomicUsize::new(0)),
        };
        ev.register(NodeId::new(10), Arc::new(TestNetIn));
        ev.register(
            NodeId::new(11),
            Arc::new(CountingSum {
                calls: calls.source_consumer.clone(),
            }),
        );
        ev.register(
            NodeId::new(12),
            Arc::new(CountingSum {
                calls: calls.time_consumer.clone(),
            }),
        );
        ev.register(
            NodeId::new(13),
            Arc::new(CountingConst {
                value: 2.0,
                calls: calls.standalone.clone(),
            }),
        );
        ev.register(
            NodeId::new(14),
            Arc::new(CountingSum {
                calls: calls.collector.clone(),
            }),
        );
        calls
    }

    /// The outer graph and boundary registration driving the layer scope.
    fn register_adjustment_boundary(ev: &mut Evaluator, source: Arc<AtomicUsize>) -> Graph {
        let boundary = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        ev.register(
            NodeId::new(1),
            Arc::new(AdjustmentBoundary {
                inner: adjustment_network(),
                inner_output: NodeId::new(14),
                segment: PathSegment::Layer(CompId::new(1), LayerId::new(2)),
                source,
            }),
        );
        Graph::new().add_node(boundary).unwrap()
    }

    /// MED-CORE-02, the playback case: an adjustment layer's lower stack
    /// composites to a new `Arc` on every frame, which used to drop *every*
    /// cached value in the layer's scope. A static generator inside the layer
    /// depends on neither time nor the binding and must survive the whole
    /// pass.
    #[test]
    fn adjustment_scope_keeps_its_static_nodes_across_frames() {
        let mut ev = Evaluator::new();
        let calls = register_adjustment_network(&mut ev);
        let source = Arc::new(AtomicUsize::new(5));
        let outer = register_adjustment_boundary(&mut ev, source.clone());

        for frame in 0..8 {
            source.store(5 + frame as usize, Ordering::Relaxed);
            ev.evaluate(&outer, NodeId::new(1), &ctx_at(frame)).unwrap();
        }
        assert_eq!(
            calls.standalone.load(Ordering::Relaxed),
            1,
            "a static node the changed binding cannot reach must keep its cache"
        );
        assert_eq!(
            calls.source_consumer.load(Ordering::Relaxed),
            8,
            "the `source` branch is time-dependent through the interface node"
        );
    }

    /// MED-CORE-02, the same-frame case: an edit below the adjustment layer
    /// rebinds `source` without moving time. Only the `source` port carries a
    /// new value, so the `t` branch and the static generator keep theirs.
    #[test]
    fn changed_binding_spares_the_ports_it_does_not_back() {
        let mut ev = Evaluator::new();
        let calls = register_adjustment_network(&mut ev);
        let source = Arc::new(AtomicUsize::new(5));
        let outer = register_adjustment_boundary(&mut ev, source.clone());

        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(calls.time_consumer.load(Ordering::Relaxed), 1);

        for value in 6..10 {
            source.store(value, Ordering::Relaxed);
            // Re-run the boundary at the same frame, as an edit to the lower
            // stack would.
            ev.invalidate_node(NodeId::new(1));
            ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        }
        assert_eq!(
            calls.standalone.load(Ordering::Relaxed),
            1,
            "a node the changed binding cannot reach must keep its cache"
        );
        assert_eq!(
            calls.time_consumer.load(Ordering::Relaxed),
            1,
            "the interface node's other output ports did not change value"
        );
    }

    /// The reverse regression: everything the rebound port actually feeds is
    /// recomputed, and the new value reaches the network output.
    #[test]
    fn changed_binding_recomputes_the_nodes_its_port_reaches() {
        let mut ev = Evaluator::new();
        let calls = register_adjustment_network(&mut ev);
        let source = Arc::new(AtomicUsize::new(5));
        let outer = register_adjustment_boundary(&mut ev, source.clone());

        let read = |ev: &mut Evaluator| -> f32 {
            let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
            out.downcast_ref::<ScopeWrap>()
                .unwrap()
                .0
                .downcast_ref::<Scalar>()
                .unwrap()
                .0
        };

        // 11 = source + 1, 12 = frame + 1 = 1, 13 = 2, 14 = 11 + 12 + 13 + 1.
        assert!((read(&mut ev) - 10.0).abs() < f32::EPSILON);
        assert_eq!(calls.source_consumer.load(Ordering::Relaxed), 1);
        assert_eq!(calls.collector.load(Ordering::Relaxed), 1);

        source.store(6, Ordering::Relaxed);
        ev.invalidate_node(NodeId::new(1));
        assert!((read(&mut ev) - 11.0).abs() < f32::EPSILON);
        assert_eq!(
            calls.source_consumer.load(Ordering::Relaxed),
            2,
            "the `source` consumer must see the rebound value"
        );
        assert_eq!(
            calls.collector.load(Ordering::Relaxed),
            2,
            "and its downstream must follow"
        );
    }

    /// Re-evaluating a scope whose content is identical — the lower stack is
    /// itself cached, so the binding is the same `Arc` — must not miss at all,
    /// which drives the hit rate to 1 as the repeats accumulate.
    #[test]
    fn repeating_an_unchanged_scope_drives_the_hit_rate_to_one() {
        let mut ev = Evaluator::new();
        let calls = register_adjustment_network(&mut ev);
        let inner = adjustment_network();
        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let stable: Arc<dyn NodeData> = Arc::new(Scalar(5.0));
        let bindings = || -> Bindings {
            vec![(
                network::PORT_SOURCE.to_string(),
                stable.clone() as Arc<dyn NodeData>,
            )]
            .into()
        };

        ev.evaluate_sub(segment, &inner, NodeId::new(14), &ctx_at(0), bindings())
            .unwrap();
        let warm_misses = ev.cache_stats().misses();

        const REPEATS: usize = 64;
        for _ in 0..REPEATS {
            ev.evaluate_sub(segment, &inner, NodeId::new(14), &ctx_at(0), bindings())
                .unwrap();
        }
        let stats = ev.cache_stats();
        assert_eq!(
            stats.misses(),
            warm_misses,
            "a repeat with identical bindings must not miss"
        );
        let rate = stats.hit_rate().expect("pulls were recorded");
        assert!(rate > 0.98, "hit rate {rate} should approach 1");
        assert_eq!(calls.standalone.load(Ordering::Relaxed), 1);
        assert_eq!(calls.collector.load(Ordering::Relaxed), 1);
    }

    /// A binding no interface output port claims cannot be traced, so the
    /// scope is dropped wholesale rather than silently kept.
    #[test]
    fn unclaimed_binding_name_falls_back_to_dropping_the_scope() {
        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let inner_calls = Arc::new(AtomicUsize::new(0));
        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(7),
            Arc::new(CountingConst {
                value: 1.0,
                calls: inner_calls.clone(),
            }),
        );

        let bound = |value: f32| -> Bindings {
            vec![(
                "nowhere".to_string(),
                Arc::new(Scalar(value)) as Arc<dyn NodeData>,
            )]
            .into()
        };
        ev.evaluate_sub(segment, &inner, NodeId::new(7), &ctx_at(0), bound(1.0))
            .unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Same binding value but a new `Arc`: unclaimed, hence conservative.
        ev.evaluate_sub(segment, &inner, NodeId::new(7), &ctx_at(0), bound(1.0))
            .unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 2);
    }

    /// One node id, two scopes, two different values — each scope must keep
    /// its own.
    ///
    /// Cache keys name a scope by an interned [`PathId`], so this is what
    /// fails first if an id ever stops distinguishing the scope it was issued
    /// for: the second scope's value would land on the first scope's entry
    /// and be served back to it.
    #[test]
    fn the_same_node_caches_separately_in_two_scopes() {
        let node = NodeId::new(7);
        let graph = Graph::new().add_node(scalar_node(node.raw())).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            node,
            Arc::new(FrameSource {
                calls: calls.clone(),
            }),
        );

        let scope_a = [PathSegment::Layer(CompId::new(1), LayerId::new(1))];
        let scope_b = [PathSegment::Layer(CompId::new(1), LayerId::new(2))];
        let value_at = |ev: &mut Evaluator, scope: &[PathSegment], frame: u64| {
            ev.evaluate_at(scope, &graph, node, &ctx_at(frame))
                .unwrap()
                .downcast_ref::<Scalar>()
                .unwrap()
                .0
        };

        // `FrameSource` is time-dependent, so the two scopes hold genuinely
        // different values.
        assert_eq!(value_at(&mut ev, &scope_a, 0), 0.0);
        assert_eq!(value_at(&mut ev, &scope_b, 5), 5.0);
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        // Re-asking each scope for what it already computed: the values must
        // still be its own, and neither may have been recomputed.
        assert_eq!(
            value_at(&mut ev, &scope_a, 0),
            0.0,
            "scope A was served scope B's value"
        );
        assert_eq!(
            value_at(&mut ev, &scope_b, 5),
            5.0,
            "scope B was served scope A's value"
        );
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "a scope's cached value was evicted by the other scope"
        );
        assert!(ev.store.index_is_consistent());
    }

    #[test]
    fn iteration_and_time_shift_paths_keep_distinct_cache_entries() {
        let node = NodeId::new(7);
        let graph = Graph::new().add_node(scalar_node(node.raw())).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            node,
            Arc::new(CountingConst {
                value: 1.0,
                calls: calls.clone(),
            }),
        );

        let paths = [
            vec![PathSegment::Iteration(NodeId::new(10), 0)],
            vec![PathSegment::Iteration(NodeId::new(10), 1)],
            vec![PathSegment::TimeShift(NodeId::new(20), 10)],
            vec![PathSegment::TimeShift(NodeId::new(20), 20)],
        ];

        for path in &paths {
            ev.evaluate_at(path, &graph, node, &ctx_at(0)).unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 4);

        for path in &paths {
            ev.evaluate_at(path, &graph, node, &ctx_at(0)).unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 4);
        assert!(paths.iter().all(|path| ev.cache_contains(path, node)));
    }

    #[test]
    fn iteration_and_time_shift_scope_invalidation_uses_path_prefixes() {
        let node = NodeId::new(7);
        let graph = Graph::new().add_node(scalar_node(node.raw())).unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            node,
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let iteration_zero = vec![
            PathSegment::Iteration(NodeId::new(10), 0),
            PathSegment::Subnet(NodeId::new(11)),
        ];
        let iteration_one = vec![
            PathSegment::Iteration(NodeId::new(10), 1),
            PathSegment::Subnet(NodeId::new(11)),
        ];
        let shift_ten = vec![
            PathSegment::TimeShift(NodeId::new(20), 10),
            PathSegment::Subnet(NodeId::new(21)),
        ];
        let shift_twenty = vec![
            PathSegment::TimeShift(NodeId::new(20), 20),
            PathSegment::Subnet(NodeId::new(21)),
        ];

        for path in [&iteration_zero, &iteration_one, &shift_ten, &shift_twenty] {
            ev.evaluate_at(path, &graph, node, &ctx_at(0)).unwrap();
        }

        ev.invalidate_scope(&[PathSegment::Iteration(NodeId::new(10), 0)]);
        ev.invalidate_scope(&[PathSegment::TimeShift(NodeId::new(20), 10)]);

        assert!(!ev.cache_contains(&iteration_zero, node));
        assert!(ev.cache_contains(&iteration_one, node));
        assert!(!ev.cache_contains(&shift_ten, node));
        assert!(ev.cache_contains(&shift_twenty, node));
    }

    // ---- per-piece iteration scopes (evaluation-scope unit 3) --------------

    /// Pulls `inner_output` of `inner` once per iteration scope, the way an
    /// iterate node does, and sums the answers.
    struct Fan {
        inner: Graph,
        inner_output: NodeId,
        count: u32,
    }

    impl NodeProcessor for Fan {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            let mut sum = 0.0;
            for i in 0..self.count {
                let value = scope.evaluate_sub(
                    PathSegment::Iteration(node.id, i),
                    &self.inner,
                    self.inner_output,
                    ctx,
                    Bindings::default(),
                )?;
                sum += value.downcast_ref::<Scalar>().unwrap().0;
            }
            Ok(Arc::new(Scalar(sum)))
        }
    }

    /// An edit upstream of an iteration node drops the cache under **every**
    /// one of its iteration scopes. The inner node is a constant that reads no
    /// binding, so nothing but the owner's dirtying can be what drops it.
    #[test]
    fn dirtying_the_upstream_of_an_iteration_node_drops_every_iteration_scope() {
        let (upstream, fan, inner_node) = (NodeId::new(1), NodeId::new(2), NodeId::new(7));
        let graph = Graph::new()
            .add_node(scalar_node(upstream.raw()))
            .unwrap()
            .add_node(scalar_node(fan.raw()))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                upstream,
                OutputPortIndex(0),
                fan,
                InputPortIndex(0),
            )
            .unwrap();
        let inner = Graph::new()
            .add_node(scalar_node(inner_node.raw()))
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            upstream,
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            inner_node,
            Arc::new(CountingConst {
                value: 1.0,
                calls: calls.clone(),
            }),
        );
        ev.register(
            fan,
            Arc::new(Fan {
                inner,
                inner_output: inner_node,
                count: 3,
            }),
        );
        let scope = |i: u32| vec![PathSegment::Iteration(fan, i)];

        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert!((0..3).all(|i| ev.cache_contains(&scope(i), inner_node)));

        ev.mark_dirty(&graph, upstream);

        for i in 0..3 {
            assert!(
                !ev.cache_contains(&scope(i), inner_node),
                "iteration {i} survived an upstream edit"
            );
        }
        assert!(ev.store.index_is_consistent());
        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 6, "every iteration reran");
    }

    /// The owner index holds exactly the live iteration scopes: dropping the
    /// scopes (dirty, scope invalidation, full invalidation) leaves no stale id.
    #[test]
    fn the_iteration_scope_index_is_pruned_with_the_scopes() {
        let (fan, inner_node) = (NodeId::new(2), NodeId::new(7));
        let graph = Graph::new().add_node(scalar_node(fan.raw())).unwrap();
        let inner = Graph::new()
            .add_node(scalar_node(inner_node.raw()))
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            inner_node,
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            fan,
            Arc::new(Fan {
                inner,
                inner_output: inner_node,
                count: 3,
            }),
        );
        let indexed = |ev: &Evaluator| ev.iteration_scopes.values().map(Vec::len).sum::<usize>();

        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();
        assert_eq!(indexed(&ev), 3);
        // Entering the same scopes again does not duplicate ids.
        ev.invalidate_node(fan);
        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();
        assert_eq!(indexed(&ev), 3);

        ev.mark_dirty(&graph, fan);
        assert_eq!(indexed(&ev), 0, "dirtying left stale ids");
        assert!(ev.iteration_scopes.is_empty());

        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();
        assert_eq!(indexed(&ev), 3);
        ev.invalidate_scope(&[PathSegment::Iteration(fan, 1)]);
        assert_eq!(indexed(&ev), 2, "scope invalidation left a stale id");
        ev.invalidate_all();
        assert!(ev.iteration_scopes.is_empty());
    }

    /// Dirtying an unrelated node in the same graph leaves the iterations alone.
    #[test]
    fn dirtying_an_unrelated_node_keeps_the_iteration_scopes() {
        let (fan, other, inner_node) = (NodeId::new(2), NodeId::new(3), NodeId::new(7));
        let graph = Graph::new()
            .add_node(scalar_node(fan.raw()))
            .unwrap()
            .add_node(scalar_node(other.raw()))
            .unwrap();
        let inner = Graph::new()
            .add_node(scalar_node(inner_node.raw()))
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            inner_node,
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            fan,
            Arc::new(Fan {
                inner,
                inner_output: inner_node,
                count: 2,
            }),
        );
        ev.evaluate(&graph, fan, &ctx_at(0)).unwrap();

        ev.mark_dirty(&graph, other);

        for i in 0..2 {
            assert!(ev.cache_contains(&[PathSegment::Iteration(fan, i)], inner_node));
        }
    }

    // ---- time-shift evaluation (evaluation-scope unit 2) -------------------

    /// Time-shifts its connected input: pulls `upstream` of `graph` at a
    /// fixed `target` frame through [`EvalScope::evaluate_time_shifted`].
    struct TestTimeShift {
        graph: Graph,
        upstream: NodeId,
        target: u64,
    }

    impl NodeProcessor for TestTimeShift {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(scope.evaluate_time_shifted(
                node.id,
                self.target,
                &self.graph,
                self.upstream,
                ctx,
            )?)
        }
    }

    /// Shifts to `ctx.frame + 1000`, so every pull opens a new scope.
    struct Follow {
        graph: Graph,
    }
    impl NodeProcessor for Follow {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(scope.evaluate_time_shifted(
                node.id,
                ctx.frame + 1000,
                &self.graph,
                upstream(),
                ctx,
            )?)
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    fn shift() -> NodeId {
        NodeId::new(1)
    }
    fn upstream() -> NodeId {
        NodeId::new(7)
    }

    /// `upstream()` (a frame source) wired into `shift()`, which pulls `upstream()`
    /// again at `target`. Returns the evaluator, the graph and the source's
    /// call counter.
    fn time_shift_setup(target: u64) -> (Evaluator, Graph, Arc<AtomicUsize>) {
        let graph = Graph::new()
            .add_node(scalar_node(shift().raw()))
            .unwrap()
            .add_node(scalar_node(upstream().raw()))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                upstream(),
                OutputPortIndex(0),
                shift(),
                InputPortIndex(0),
            )
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            upstream(),
            Arc::new(FrameSource {
                calls: calls.clone(),
            }),
        );
        ev.register(
            shift(),
            Arc::new(TestTimeShift {
                graph: graph.clone(),
                upstream: upstream(),
                target,
            }),
        );
        (ev, graph, calls)
    }

    fn scalar_of(value: &Arc<dyn NodeData>) -> f32 {
        value.downcast_ref::<Scalar>().unwrap().0
    }

    fn shift_scope(frame: u64) -> Vec<PathSegment> {
        vec![PathSegment::TimeShift(shift(), frame)]
    }

    // ---- self-pulling time nodes (`pulls_inputs_itself`) --------------------

    /// Records every frame it is evaluated at.
    struct RecordingSource {
        seen: Arc<std::sync::Mutex<Vec<u64>>>,
    }
    impl NodeProcessor for RecordingSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.seen.lock().unwrap().push(ctx.frame);
            Ok(Arc::new(Scalar(ctx.frame as f32)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    /// Pulls its input itself at `ctx.frame + 10`, or at a fixed frame when
    /// `freeze` is set (then it is time-independent).
    struct LazyShift {
        freeze: Option<u64>,
        /// Also pulls the next frame and returns the sum (a blend's two taps).
        pair: bool,
    }
    impl NodeProcessor for LazyShift {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            assert!(inputs[0].is_none(), "the evaluator pulled a lazy input");
            let frame = self.freeze.unwrap_or(ctx.frame + 10);
            let first = scope
                .evaluate_input_at(node, 0, frame, ctx)?
                .expect("input is wired");
            if !self.pair {
                return Ok(first);
            }
            let second = scope
                .evaluate_input_at(node, 0, frame + 1, ctx)?
                .expect("input is wired");
            let sum = first.downcast_ref::<Scalar>().unwrap().0
                + second.downcast_ref::<Scalar>().unwrap().0;
            Ok(Arc::new(Scalar(sum)))
        }
        fn pulls_inputs_itself(&self) -> bool {
            true
        }
        fn is_time_dependent(&self) -> bool {
            self.freeze.is_none()
        }
    }

    /// `RecordingSource(7)` -> `LazyShift(1)` -> `CountingSum(2)`.
    fn lazy_setup(
        freeze: Option<u64>,
    ) -> (
        Evaluator,
        Graph,
        Arc<std::sync::Mutex<Vec<u64>>>,
        Arc<AtomicUsize>,
    ) {
        lazy_setup_with(LazyShift {
            freeze,
            pair: false,
        })
    }

    fn lazy_setup_with(
        processor: LazyShift,
    ) -> (
        Evaluator,
        Graph,
        Arc<std::sync::Mutex<Vec<u64>>>,
        Arc<AtomicUsize>,
    ) {
        let edge = |id, from: NodeId, to: NodeId| (EdgeId::new(id), from, to);
        let mut graph = Graph::new();
        for id in [1, 2, 7] {
            graph = graph.add_node(scalar_node(id)).unwrap();
        }
        for (id, from, to) in [
            edge(1, upstream(), shift()),
            edge(2, shift(), NodeId::new(2)),
        ] {
            graph = graph
                .add_edge(id, from, OutputPortIndex(0), to, InputPortIndex(0))
                .unwrap();
        }
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sum_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(upstream(), Arc::new(RecordingSource { seen: seen.clone() }));
        ev.register(shift(), Arc::new(processor));
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );
        (ev, graph, seen, sum_calls)
    }

    #[test]
    fn a_self_pulling_node_never_evaluates_its_input_at_the_unshifted_frame() {
        let (mut ev, graph, seen, _) = lazy_setup(None);
        let out = ev.evaluate(&graph, NodeId::new(2), &ctx_at(3)).unwrap();
        assert_eq!(scalar_of(&out), 14.0, "13 from the shifted pull, plus 1");
        assert_eq!(*seen.lock().unwrap(), vec![13], "frame 3 was evaluated");
        assert!(!ev.cache_contains(&[], upstream()));
    }

    /// The regression the cache key exists for: a consumer downstream of a time
    /// node must follow the frame, and revisiting a frame must be a hit.
    #[test]
    fn downstream_of_a_time_node_never_serves_another_frames_value() {
        let (mut ev, graph, seen, sum_calls) = lazy_setup(None);
        let at = |ev: &mut Evaluator, f| {
            scalar_of(&ev.evaluate(&graph, NodeId::new(2), &ctx_at(f)).unwrap())
        };
        assert_eq!(at(&mut ev, 3), 14.0);
        assert_eq!(at(&mut ev, 4), 15.0, "frame 4 was served frame 3's value");
        assert_eq!(at(&mut ev, 3), 14.0);
        // Frame 3's shifted entry survived frame 4: no third source pull.
        assert_eq!(*seen.lock().unwrap(), vec![13, 14]);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_freeze_downstream_is_one_pull_for_every_frame() {
        let (mut ev, graph, seen, sum_calls) = lazy_setup(Some(9));
        for frame in 0..6 {
            let out = ev.evaluate(&graph, NodeId::new(2), &ctx_at(frame)).unwrap();
            assert_eq!(scalar_of(&out), 10.0, "frame {frame}");
        }
        assert_eq!(*seen.lock().unwrap(), vec![9]);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 1);
    }

    /// Production edits go through `invalidate_node` (the GPU hook's sync),
    /// which drops the edited node's entries but dirties nothing downstream: a
    /// self-pulling node must still notice that its source changed. With the
    /// source's shifted entry present, the scope-owner drop covers it; once the
    /// budget has evicted that entry `invalidate_node` finds nothing to drop
    /// and only the replayed pulls (`pull_log`) can tell. `evict` simulates it.
    fn assert_source_edit_reaches(
        processor: LazyShift,
        frame: u64,
        shifted: &[u64],
        first: f32,
        evict: bool,
    ) {
        let (mut ev, graph, seen, _) = lazy_setup_with(processor);
        let out = ev.evaluate(&graph, NodeId::new(2), &ctx_at(frame)).unwrap();
        assert_eq!(scalar_of(&out), first);
        if evict {
            for f in shifted {
                let path = ev.paths.id_of(&shift_scope(*f)).expect("scope entered");
                ev.store.remove(&NodeKey {
                    path,
                    node: upstream(),
                });
            }
        }
        let pulled = seen.lock().unwrap().len();
        ev.invalidate_node(upstream());
        ev.evaluate(&graph, NodeId::new(2), &ctx_at(frame)).unwrap();
        assert_eq!(
            seen.lock().unwrap().len(),
            pulled + shifted.len(),
            "the edited source was not pulled again: stale output (evict = {evict})"
        );
    }

    #[test]
    fn invalidating_the_source_reaches_a_self_pulling_remap() {
        for evict in [false, true] {
            let remap = LazyShift {
                freeze: None,
                pair: false,
            };
            assert_source_edit_reaches(remap, 3, &[13], 14.0, evict);
        }
    }

    #[test]
    fn invalidating_the_source_reaches_a_self_pulling_freeze() {
        for evict in [false, true] {
            let freeze = LazyShift {
                freeze: Some(9),
                pair: false,
            };
            assert_source_edit_reaches(freeze, 3, &[9], 10.0, evict);
        }
    }

    #[test]
    fn invalidating_the_source_reaches_a_self_pulling_blend() {
        for evict in [false, true] {
            let blend = LazyShift {
                freeze: None,
                pair: true,
            };
            // Frames 13 and 14 sum to 27, plus the consumer's 1.
            assert_source_edit_reaches(blend, 3, &[13, 14], 28.0, evict);
        }
    }

    /// Asks for an input port nothing is wired to.
    struct Unwired {
        calls: Arc<AtomicUsize>,
    }
    impl NodeProcessor for Unwired {
        fn process(
            &self,
            node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            assert!(scope.evaluate_input_at(node, 0, 5, ctx)?.is_none());
            Ok(Arc::new(Scalar(1.0)))
        }
        fn pulls_inputs_itself(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_self_pulling_node_with_an_unwired_port_is_a_cache_hit() {
        let graph = Graph::new().add_node(scalar_node(1)).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            shift(),
            Arc::new(Unwired {
                calls: calls.clone(),
            }),
        );
        for _ in 0..3 {
            ev.evaluate(&graph, shift(), &ctx_at(3)).unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1, "recomputed on every pull");
    }

    #[test]
    fn the_pull_log_does_not_outlive_a_dropped_scope() {
        // source(7) <- A(1) <- B(3): evaluating B runs A inside TimeShift(B, 13).
        let b = NodeId::new(3);
        let mut graph = Graph::new();
        for id in [1, 3, 7] {
            graph = graph.add_node(scalar_node(id)).unwrap();
        }
        for (id, from, to) in [(1, upstream(), shift()), (2, shift(), b)] {
            graph = graph
                .add_edge(
                    EdgeId::new(id),
                    from,
                    OutputPortIndex(0),
                    to,
                    InputPortIndex(0),
                )
                .unwrap();
        }
        let mut ev = Evaluator::new();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        ev.register(upstream(), Arc::new(RecordingSource { seen }));
        ev.register(
            shift(),
            Arc::new(LazyShift {
                freeze: None,
                pair: false,
            }),
        );
        ev.register(
            b,
            Arc::new(LazyShift {
                freeze: None,
                pair: false,
            }),
        );
        ev.evaluate(&graph, b, &ctx_at(3)).unwrap();
        let inner = ev
            .paths
            .id_of(&[PathSegment::TimeShift(b, 13)])
            .expect("A ran in B's shifted scope");
        assert!(
            ev.pull_log.keys().any(|k| k.path == inner),
            "A logged nothing"
        );

        ev.invalidate_scope(&[PathSegment::TimeShift(b, 13)]);
        assert!(
            ev.pull_log.keys().all(|k| k.path != inner),
            "the log kept an entry for a dropped scope"
        );
        ev.invalidate_node(b);
        assert!(ev.pull_log.keys().all(|k| k.node != b));
    }

    #[test]
    fn an_upstream_edit_reaches_a_self_pulling_freeze() {
        let (mut ev, graph, seen, _) = lazy_setup(Some(9));
        ev.evaluate(&graph, NodeId::new(2), &ctx_at(0)).unwrap();
        ev.mark_dirty(&graph, upstream());
        ev.evaluate(&graph, NodeId::new(2), &ctx_at(0)).unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![9, 9], "the edit was ignored");
    }

    #[test]
    fn one_upstream_node_is_cached_at_both_f_and_shifted_f() {
        let (mut ev, graph, calls) = time_shift_setup(9);

        // The shift node reads `upstream()` at 3 (its input) and at 9.
        let out = ev.evaluate(&graph, shift(), &ctx_at(3)).unwrap();
        assert_eq!(scalar_of(&out), 9.0, "shifted pull did not see frame 9");
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        assert!(ev.cache_contains(&[], upstream()), "frame f entry missing");
        assert!(
            ev.cache_contains(&shift_scope(9), upstream()),
            "frame f' entry missing"
        );
        assert_eq!(
            scalar_of(&ev.evaluate(&graph, upstream(), &ctx_at(3)).unwrap()),
            3.0
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2, "f entry was recomputed");
    }

    #[test]
    fn pulling_f_does_not_break_the_shifted_entry() {
        let (mut ev, graph, calls) = time_shift_setup(9);
        ev.evaluate(&graph, shift(), &ctx_at(3)).unwrap();

        // Move the unshifted side around; the shifted entry must survive.
        for frame in [4, 5, 3] {
            ev.evaluate(&graph, upstream(), &ctx_at(frame)).unwrap();
        }
        assert!(ev.cache_contains(&shift_scope(9), upstream()));

        let before = calls.load(Ordering::Relaxed);
        let value = ev
            .evaluate_at(&shift_scope(9), &graph, upstream(), &ctx_at(9))
            .unwrap();
        assert_eq!(scalar_of(&value), 9.0);
        assert_eq!(calls.load(Ordering::Relaxed), before, "f' entry recomputed");
        assert!(ev.store.index_is_consistent());
    }

    #[test]
    fn dirtying_the_shift_node_drops_all_its_scopes() {
        let (mut ev, graph, _) = time_shift_setup(0);
        ev.register(
            shift(),
            Arc::new(Follow {
                graph: graph.clone(),
            }),
        );
        // Two taps under one owner.
        for frame in [3, 4] {
            ev.evaluate(&graph, shift(), &ctx_at(frame)).unwrap();
        }
        assert!(ev.cache_contains(&shift_scope(1003), upstream()));
        assert!(ev.cache_contains(&shift_scope(1004), upstream()));

        ev.mark_dirty(&graph, shift());

        assert!(!ev.cache_contains(&shift_scope(1003), upstream()));
        assert!(!ev.cache_contains(&shift_scope(1004), upstream()));
        assert!(ev.store.index_is_consistent());
    }

    #[test]
    fn dirtying_the_upstream_drops_the_shifted_copies_downstream_of_it() {
        let (mut ev, graph, _) = time_shift_setup(9);
        ev.evaluate(&graph, shift(), &ctx_at(3)).unwrap();
        assert!(ev.cache_contains(&shift_scope(9), upstream()));

        // `shift()` is downstream of `upstream()`, so an edit there reaches it.
        ev.mark_dirty(&graph, upstream());

        assert!(!ev.cache_contains(&shift_scope(9), upstream()));
    }

    #[test]
    fn dirtying_the_owner_in_one_parent_keeps_the_other_parents_shifted_copies() {
        let (mut ev, graph, _) = time_shift_setup(0);
        ev.register(
            shift(),
            Arc::new(Follow {
                graph: graph.clone(),
            }),
        );
        let subnet = PathSegment::Subnet(NodeId::new(50));

        // The same owner shifts under the root and under a subnet scope.
        ev.evaluate(&graph, shift(), &ctx_at(3)).unwrap();
        ev.evaluate_at(&[subnet], &graph, shift(), &ctx_at(3))
            .unwrap();
        let in_root = shift_scope(1003);
        let in_subnet = vec![subnet, PathSegment::TimeShift(shift(), 1003)];
        assert!(ev.cache_contains(&in_root, upstream()));
        assert!(ev.cache_contains(&in_subnet, upstream()));

        ev.mark_dirty(&graph, shift());

        assert!(!ev.cache_contains(&in_root, upstream()));
        assert!(
            ev.cache_contains(&in_subnet, upstream()),
            "dirtying in the root dropped another parent's shifted copy"
        );
    }

    #[test]
    fn scrubbing_shifted_frames_keeps_the_cache_and_path_table_bounded() {
        let (mut ev, graph, calls) = time_shift_setup(0);
        ev.register(
            shift(),
            Arc::new(Follow {
                graph: graph.clone(),
            }),
        );

        let scrubbed = (MAX_TIME_SHIFT_SCOPES_PER_OWNER * 20) as u64;
        for frame in 0..scrubbed {
            let out = ev.evaluate(&graph, shift(), &ctx_at(frame)).unwrap();
            assert_eq!(scalar_of(&out), (frame + 1000) as f32);
        }
        assert_eq!(calls.load(Ordering::Relaxed) as u64, scrubbed * 2);

        // Root + the `shift()` scopes of one owner (plus one pull's slack).
        let bound = 2 + MAX_TIME_SHIFT_SCOPES_PER_OWNER + 1;
        assert!(
            ev.paths.paths.len() <= bound,
            "path table grew to {}",
            ev.paths.paths.len()
        );
        assert!(ev.paths.ids.len() <= bound);
        assert!(
            ev.store.len() <= 2 * bound,
            "{} live entries",
            ev.store.len()
        );
        assert!(ev.store.index_is_consistent());

        // The most recent scope is still a cache hit; an evicted one is gone.
        let last = scrubbed - 1;
        assert!(ev.cache_contains(&shift_scope(last + 1000), upstream()));
        assert!(!ev.cache_contains(&shift_scope(1000), upstream()));
    }

    // ---- regression: hidden/stale dependency fixes -------------------------

    /// A scalar source whose value can be swapped between pulls.
    struct MutableSource {
        value: Arc<std::sync::Mutex<f32>>,
    }

    impl NodeProcessor for MutableSource {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(Scalar(*self.value.lock().unwrap())))
        }
    }

    #[test]
    fn node_output_binding_tracks_same_frame_source_changes() {
        // A (mutable scalar) ──NodeOutput binding──▶ param of B
        let a = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let b = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                    NodeId::new(1),
                    OutputPortIndex(0),
                ))),
            );
        let g = Graph::new().add_node(a).unwrap().add_node(b).unwrap();

        let shared = Arc::new(std::sync::Mutex::new(1.0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(MutableSource {
                value: shared.clone(),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(ParamEcho));

        let v = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);

        // Same frame: A changes. The binding must observe the fresh value.
        *shared.lock().unwrap() = 2.0;
        ev.mark_dirty(&g, NodeId::new(1));
        let v = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn edge_from_invalid_port_is_an_error() {
        // node 1 has a single output; wiring from port 1 must fail loudly.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let result = ev.evaluate(&g, NodeId::new(2), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::ProcessFailed { .. })));
    }

    #[test]
    fn mark_dirty_at_cascades_to_scope_owner() {
        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let inner_calls = Arc::new(AtomicUsize::new(0));

        let outer_node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(outer_node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(7),
                segment,
                frame_offset: 0,
            }),
        );
        ev.register(
            NodeId::new(7),
            Arc::new(FrameSource {
                calls: inner_calls.clone(),
            }),
        );

        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 1);

        // Dirty an inner node: the boundary's same-frame cache must not hide it.
        ev.mark_dirty_at(&inner, &[segment], NodeId::new(7));
        ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(inner_calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn set_document_invalidates_changed_layer_networks() {
        use crate::composition::{Composition, Document, Layer};

        let inner1 = Graph::new().add_node(scalar_node(7)).unwrap();
        let inner2 = Graph::new().add_node(scalar_node(8)).unwrap();

        let make_doc =
            |network: Graph| {
                Document::default().with_composition(
                    Composition::new(CompId::new(1), "C", (16, 16), FPS, 100)
                        .add_layer(Layer::new(LayerId::new(1), "L", network)),
                )
            };
        let doc1 = Arc::new(make_doc(inner1.clone()));
        let doc2 = Arc::new(make_doc(inner2.clone()));

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(1));
        let calls7 = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(7),
            Arc::new(CountingConst {
                value: 1.0,
                calls: calls7.clone(),
            }),
        );
        ev.register(
            NodeId::new(8),
            Arc::new(CountingConst {
                value: 2.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        ev.set_document(doc1.clone());
        ev.evaluate_sub(
            segment,
            &inner1,
            NodeId::new(7),
            &ctx_at(0),
            Bindings::default(),
        )
        .unwrap();
        assert_eq!(calls7.load(Ordering::Relaxed), 1);

        // Same snapshot again: nothing changed → cache kept.
        ev.set_document(doc1.clone());
        ev.evaluate_sub(
            segment,
            &inner1,
            NodeId::new(7),
            &ctx_at(0),
            Bindings::default(),
        )
        .unwrap();
        assert_eq!(calls7.load(Ordering::Relaxed), 1);

        // Changed layer network: scope invalidated and re-evaluated.
        ev.set_document(doc2);
        let v = ev
            .evaluate_sub(
                segment,
                &inner2,
                NodeId::new(8),
                &ctx_at(0),
                Bindings::default(),
            )
            .unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn time_remap_and_track_matte_edits_count_as_shell_changes() {
        use crate::animation::channel::AnimationChannel;
        use crate::composition::{Layer, TrackMatte, TrackMatteKind};

        let before = Layer::new(LayerId::new(1), "L", Graph::new());
        let mut after = before.clone();
        assert!(!layer_shell_changed(&after, &before));
        after.time_remap = Some(AnimationChannel::constant(3.0));
        assert!(layer_shell_changed(&after, &before));

        let mut matted = before.clone();
        matted.track_matte = Some(TrackMatte {
            layer: LayerId::new(2),
            kind: TrackMatteKind::Alpha,
        });
        assert!(layer_shell_changed(&matted, &before));
        let mut inverted = matted.clone();
        inverted.track_matte = Some(TrackMatte {
            layer: LayerId::new(2),
            kind: TrackMatteKind::AlphaInverted,
        });
        assert!(layer_shell_changed(&inverted, &matted));
    }

    /// A layer's rendered frame folds in its ancestors' transforms, so a shell
    /// edit anywhere up the parent chain has to drop the descendants' cached
    /// frames. A muted parent is never compiled, so no `parent_transform` edge
    /// exists to carry the freshness — without this the child kept drawing at
    /// the old parent position until something else invalidated the cache.
    #[test]
    fn shell_edit_invalidates_descendant_layers() {
        use crate::animation::channel::AnimationChannel;
        use crate::composition::compile::deterministic_node_id;
        use crate::composition::{Composition, Document, Layer};

        let comp_id = CompId::new(1);
        let parent_id = LayerId::new(1);
        let child_id = LayerId::new(2);
        let sibling_id = LayerId::new(3);
        let document = |parent_x: f32| {
            let mut parent = Layer::new(parent_id, "P", Graph::new());
            parent.muted = true;
            parent.transform.position[0] = AnimationChannel::constant(parent_x);
            Arc::new(
                Document::default().with_composition(
                    Composition::new(comp_id, "C", (16, 16), FPS, 100)
                        .add_layer(parent)
                        .add_layer(Layer::new(child_id, "C", Graph::new()).with_parent(parent_id))
                        .add_layer(Layer::new(sibling_id, "S", Graph::new())),
                ),
            )
        };

        // Deleting a layer leaves its children's `parent` dangling: the child's
        // own shell is untouched, yet its world matrix loses the ancestor.
        let without_parent = || {
            Arc::new(
                Document::default().with_composition(
                    Composition::new(comp_id, "C", (16, 16), FPS, 100)
                        .add_layer(Layer::new(child_id, "C", Graph::new()).with_parent(parent_id))
                        .add_layer(Layer::new(sibling_id, "S", Graph::new())),
                ),
            )
        };

        let cached = |layer: LayerId| deterministic_node_id(comp_id, layer, NodeRole::Transform);
        let seed = |ev: &mut Evaluator| {
            for layer in [child_id, sibling_id] {
                ev.seed_cache(
                    &[],
                    cached(layer),
                    CacheIdentity::of(&ctx_at(0), true, false, 0),
                    Arc::new(Scalar(1.0)),
                );
            }
        };
        let mut ev = Evaluator::new();
        ev.set_document(document(0.0));
        seed(&mut ev);

        ev.set_document(document(50.0));
        assert!(
            !ev.cache_contains(&[], cached(child_id)),
            "the child inherits the moved parent's transform"
        );
        assert!(
            ev.cache_contains(&[], cached(sibling_id)),
            "an unrelated layer keeps its cached frame"
        );

        seed(&mut ev);
        ev.set_document(without_parent());
        assert!(
            !ev.cache_contains(&[], cached(child_id)),
            "the child's chain lost an ancestor"
        );
        assert!(
            ev.cache_contains(&[], cached(sibling_id)),
            "an unrelated layer keeps its cached frame"
        );
    }

    // ---- regression: round-2 review fixes ----------------------------------

    /// Emits the evaluation resolution's width; time-independent.
    struct ResolutionSource {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for ResolutionSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(Scalar(ctx.resolution.0 as f32)))
        }
    }

    #[test]
    fn context_change_invalidates_cache_at_same_frame() {
        let g = Graph::new().add_node(scalar_node(1)).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ResolutionSource {
                calls: calls.clone(),
            }),
        );

        let v = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 1920.0).abs() < f32::EPSILON);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Same frame, different resolution: must recompute.
        let ctx_small = EvalContext::new(0, FPS, (64, 64));
        let v = ev.evaluate(&g, NodeId::new(1), &ctx_small).unwrap();
        assert!((v.downcast_ref::<Scalar>().unwrap().0 - 64.0).abs() < f32::EPSILON);
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        // Same frame, different FPS: must recompute.
        let ctx_fps = EvalContext::new(0, FrameRate::new(24, 1), (64, 64));
        ev.evaluate(&g, NodeId::new(1), &ctx_fps).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn register_replacement_inside_scope_recomputes() {
        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let outer_node = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        let outer = Graph::new().add_node(outer_node).unwrap();

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(2));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ScopedSource {
                inner: inner.clone(),
                inner_output: NodeId::new(7),
                segment,
                frame_offset: 0,
            }),
        );
        ev.register(
            NodeId::new(7),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        let wrap = out.downcast_ref::<ScopeWrap>().unwrap();
        assert!((wrap.0.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);

        // Replace the inner processor: the boundary must not hide it.
        ev.register(
            NodeId::new(7),
            Arc::new(CountingConst {
                value: 2.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        let out = ev.evaluate(&outer, NodeId::new(1), &ctx_at(0)).unwrap();
        let wrap = out.downcast_ref::<ScopeWrap>().unwrap();
        assert!((wrap.0.downcast_ref::<Scalar>().unwrap().0 - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn target_port_out_of_range_is_an_error() {
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(9),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let result = ev.evaluate(&g, NodeId::new(2), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::ProcessFailed { .. })));
    }

    #[test]
    fn zero_output_source_edge_is_an_error() {
        // Node with no declared outputs used as an edge source.
        let no_outputs = Node::new(NodeId::new(1), "test");
        let g = Graph::new()
            .add_node(no_outputs)
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let result = ev.evaluate(&g, NodeId::new(2), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::ProcessFailed { .. })));
    }

    /// Emits a Vec2 (non-scalar) value.
    struct Vec2Source;
    impl NodeProcessor for Vec2Source {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(crate::types::Vec2(1.0, 2.0)))
        }
    }

    #[test]
    fn node_output_binding_rejects_non_scalar() {
        let a = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::VEC2);
        let b = Node::new(NodeId::new(2), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param(
                "value",
                ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                    NodeId::new(1),
                    OutputPortIndex(0),
                ))),
            );
        let g = Graph::new().add_node(a).unwrap().add_node(b).unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Vec2Source));
        ev.register(NodeId::new(2), Arc::new(ParamEcho));

        let result = ev.evaluate(&g, NodeId::new(2), &ctx_at(0));
        assert!(matches!(result, Err(EvalError::ProcessFailed { .. })));
    }

    #[test]
    fn removed_layer_scope_is_dropped() {
        use crate::composition::{Composition, Document, Layer};

        let inner = Graph::new().add_node(scalar_node(7)).unwrap();
        let make_doc = |with_layer: bool| {
            let comp = Composition::new(CompId::new(1), "C", (16, 16), FPS, 100);
            let comp = if with_layer {
                comp.add_layer(Layer::new(LayerId::new(1), "L", inner.clone()))
            } else {
                comp
            };
            Document::default().with_composition(comp)
        };

        let segment = PathSegment::Layer(CompId::new(1), LayerId::new(1));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(7),
            Arc::new(FrameSource {
                calls: calls.clone(),
            }),
        );

        ev.set_document(Arc::new(make_doc(true)));
        ev.evaluate_sub(
            segment,
            &inner,
            NodeId::new(7),
            &ctx_at(0),
            Bindings::default(),
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Layer removed in the new snapshot: the scope cache is dropped.
        ev.set_document(Arc::new(make_doc(false)));
        ev.evaluate_sub(
            segment,
            &inner,
            NodeId::new(7),
            &ctx_at(0),
            Bindings::default(),
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    // ---- bypass (NodeMetadata::bypassed pass-through) -----------------------

    fn bypassed_scalar_node(id: u64) -> Node {
        let mut node = scalar_node(id);
        node.metadata.bypassed = true;
        node
    }

    /// A processor that always fails; counts invocations so tests can prove
    /// it never ran.
    struct Failing {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for Failing {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Err(anyhow::anyhow!("evaluation failed"))
        }
    }

    #[test]
    fn bypassed_node_passes_through_input_without_processing() {
        // 1 → 2 where 2 is bypassed: output is input 1's value, unchanged,
        // and node 2's processor never runs.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(bypassed_scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let sum_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        // Pass-through: 5.0, not the processed 1 + 5 = 6.
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < f32::EPSILON);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn bypass_passes_through_first_matching_input_in_port_order() {
        // Two same-type inputs: the first port's value wins.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(bypassed_scalar_node(3))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingConst {
                value: 2.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn bypass_ignores_failing_unused_input() {
        // 1 → 3.a (healthy), 2 → 3.b (fails upstream): the bypass passes
        // the FIRST matching input through, so the unused second input is
        // never evaluated and cannot fail the pass-through (previously the
        // whole evaluation failed).
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(bypassed_scalar_node(3))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();

        let fail_calls = Arc::new(AtomicUsize::new(0));
        let sum_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(Failing {
                calls: fail_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < f32::EPSILON);
        assert_eq!(fail_calls.load(Ordering::Relaxed), 0);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn bypass_ignores_failing_node_output_parameter_source() {
        // 1 → 2 (healthy), parameter of 2 ──NodeOutput binding──▶ 3
        // (fails): parameters are not resolved on the pass-through path,
        // so the binding's failing source cannot fail the bypass
        // (previously the whole evaluation failed).
        let mut bound = bypassed_scalar_node(2);
        bound.parameters.push(crate::graph::Parameter {
            key: "drive".to_string(),
            value: ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(3),
                OutputPortIndex(0),
            ))),
        });
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(bound)
            .unwrap()
            .add_node(scalar_node(3))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let fail_calls = Arc::new(AtomicUsize::new(0));
        let sum_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 7.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(Failing {
                calls: fail_calls.clone(),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 7.0).abs() < f32::EPSILON);
        assert_eq!(fail_calls.load(Ordering::Relaxed), 0);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn bypass_matches_input_by_output_data_type() {
        // Inputs of different types: the output port's type selects which
        // input passes through (the Vec2 on port 0 must be skipped).
        let vec_source = Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::VEC2);
        let mut mixer = Node::new(NodeId::new(3), "test")
            .with_input("v", &[DataTypeId::VEC2])
            .with_input("s", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR);
        mixer.metadata.bypassed = true;
        let g = Graph::new()
            .add_node(vec_source)
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_node(mixer)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Vec2Source));
        ev.register(
            NodeId::new(2),
            Arc::new(CountingConst {
                value: 7.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 7.0).abs() < f32::EPSILON);
    }

    #[test]
    fn bypassed_multi_output_node_yields_port_record_in_output_order() {
        // Multi-output bypass: one matched input per output port, wrapped in
        // a PortRecord so downstream edges extract by source_port.
        let vec_source = Node::new(NodeId::new(2), "test").with_output("out", DataTypeId::VEC2);
        let mut multi = Node::new(NodeId::new(3), "test")
            .with_input("s", &[DataTypeId::SCALAR])
            .with_input("v", &[DataTypeId::VEC2])
            .with_output("x", DataTypeId::VEC2)
            .with_output("y", DataTypeId::SCALAR);
        multi.metadata.bypassed = true;
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(vec_source)
            .unwrap()
            .add_node(multi)
            .unwrap()
            .add_node(scalar_node(4))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(3),
                OutputPortIndex(1),
                NodeId::new(4),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 3.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(NodeId::new(2), Arc::new(Vec2Source));
        ev.register(
            NodeId::new(3),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(4),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        // Pulled directly: a PortRecord in output-port order.
        let out = ev.evaluate(&g, NodeId::new(3), &ctx_at(0)).unwrap();
        let record = out.downcast_ref::<PortRecord>().unwrap();
        assert_eq!(record.0.len(), 2);
        let x = record.0[0].downcast_ref::<crate::types::Vec2>().unwrap();
        assert!((x.0 - 1.0).abs() < f32::EPSILON && (x.1 - 2.0).abs() < f32::EPSILON);
        assert!((record.0[1].downcast_ref::<Scalar>().unwrap().0 - 3.0).abs() < f32::EPSILON);

        // Pulled through a downstream edge on port 1: extraction works.
        let down = ev.evaluate(&g, NodeId::new(4), &ctx_at(0)).unwrap();
        // CountingSum adds 1: 1 + 3 = 4.
        assert!((down.downcast_ref::<Scalar>().unwrap().0 - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn bypassed_pure_generator_is_processed_normally() {
        // A node with no inputs cannot pass anything through: bypass is
        // ignored and the processor runs (the UI disables bypass for such
        // nodes; a stale/hand-edited flag must not fail evaluation).
        let mut generator =
            Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR);
        generator.metadata.bypassed = true;
        let g = Graph::new().add_node(generator).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 9.0,
                calls: calls.clone(),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 9.0).abs() < f32::EPSILON);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn bypassed_node_with_unconnected_input_is_processed_normally() {
        // A type-matching input port exists but is not connected: nothing to
        // pass through, so the processor runs as if not bypassed.
        let g = Graph::new().add_node(bypassed_scalar_node(1)).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingSum {
                calls: calls.clone(),
            }),
        );

        let out = ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        // CountingSum with no inputs yields its base 1.0.
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 1.0).abs() < f32::EPSILON);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn toggling_bypass_invalidates_the_cached_result() {
        // 1 → 2. Toggling bypass is a metadata edit via Graph::replace_node;
        // the cached processed value must not be served afterwards, and
        // toggling back must restore processing — all without any dirty
        // marking (the flag is part of cache validity).
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let sum_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: sum_calls.clone(),
            }),
        );

        let with_bypass = |g: &Graph, bypassed: bool| {
            let mut node = (**g.node(NodeId::new(2)).unwrap()).clone();
            node.metadata.bypassed = bypassed;
            g.clone().replace_node(Arc::new(node))
        };

        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 6.0).abs() < f32::EPSILON);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 1);

        // Bypass on, same frame, no invalidation: pass-through, no process.
        let g = with_bypass(&g, true);
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < f32::EPSILON);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 1);

        // Bypass off again: the original processed result is restored.
        let g = with_bypass(&g, false);
        let out = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out.downcast_ref::<Scalar>().unwrap().0 - 6.0).abs() < f32::EPSILON);
        assert_eq!(sum_calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn bypassed_node_caches_its_pass_through() {
        // A clean bypassed node is served from cache like any other node:
        // the upstream is not re-pulled and the same Arc comes back.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(bypassed_scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let const_calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 5.0,
                calls: const_calls.clone(),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let first = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        let second = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert_eq!(const_calls.load(Ordering::Relaxed), 1);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn bypassed_node_tracks_fresh_input_across_frames() {
        // A time-dependent upstream invalidates the bypassed node's cached
        // pass-through through input freshness, not the frame check.
        let g = Graph::new()
            .add_node(scalar_node(1))
            .unwrap()
            .add_node(bypassed_scalar_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(FrameSource {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSum {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        let out0 = ev.evaluate(&g, NodeId::new(2), &ctx_at(0)).unwrap();
        assert!((out0.downcast_ref::<Scalar>().unwrap().0 - 0.0).abs() < f32::EPSILON);
        let out5 = ev.evaluate(&g, NodeId::new(2), &ctx_at(5)).unwrap();
        assert!((out5.downcast_ref::<Scalar>().unwrap().0 - 5.0).abs() < f32::EPSILON);
    }

    // ---- TimeKey quantisation ---------------------------------------------

    #[test]
    fn time_key_quantises_a_frame_position_to_ticks() {
        assert_eq!(TimeKey::from_frame_position(0.0).ticks(), 0);
        assert_eq!(TimeKey::from_frame_position(1.0).ticks(), 4096);
        assert_eq!(TimeKey::from_frame_position(10.5).ticks(), 43008);
        // Positions closer than half a tick collapse onto one key.
        assert_eq!(
            TimeKey::from_frame_position(1.0),
            TimeKey::from_frame_position(1.0 + 0.4 / TimeKey::SUBFRAME_SCALE)
        );
        // A whole tick apart stays distinguishable.
        assert_ne!(
            TimeKey::from_frame_position(1.0),
            TimeKey::from_frame_position(1.0 + 1.0 / TimeKey::SUBFRAME_SCALE)
        );
    }

    #[test]
    fn time_key_never_collides_with_the_timeless_sentinel() {
        assert!(TimeKey::TIMELESS.is_timeless());
        assert!(!TimeKey::from_frame_position(0.0).is_timeless());
        // Saturating conversions must not land on the sentinel either.
        assert!(!TimeKey::from_frame_position(f64::NEG_INFINITY).is_timeless());
        assert!(!TimeKey::from_frame_position(f64::MIN).is_timeless());
        assert_eq!(TimeKey::from_frame_position(f64::NAN).ticks(), 0);
    }

    #[test]
    fn time_key_agrees_across_arithmetic_routes() {
        // One instant reached by `frame / fps` and by a shutter offset added
        // to a frame's time must land on one key. At 30000/1001 the two
        // routes disagree in the last bits of the continuous position; the
        // quantum absorbs that instead of missing the cache silently.
        const NTSC: FrameRate = FrameRate {
            num: 30000,
            den: 1001,
        };
        let fps = NTSC.as_f64();
        let offset = 1.0 / 32.0; // an 11.25° shutter, expressed in frames

        // Route A: the sub-frame offset is converted to seconds and added.
        let mut shuttered = EvalContext::new(10, NTSC, (16, 16));
        shuttered.time += offset / fps;
        // Route B: the continuous frame position is divided by the frame rate.
        let mut divided = EvalContext::new(10, NTSC, (16, 16));
        divided.time = (10.0 + offset) / fps;

        assert_ne!(
            shuttered.sample_frame(),
            divided.sample_frame(),
            "the routes are expected to disagree in the last bits; without \
             that this test proves nothing"
        );
        assert_eq!(
            TimeKey::from_frame_position(shuttered.sample_frame()),
            TimeKey::from_frame_position(divided.sample_frame())
        );
    }

    // ---- cache identity: the time axis -------------------------------------

    /// A time-dependent source emitting the continuous frame position.
    struct SampleFrameSource {
        calls: Arc<AtomicUsize>,
    }

    impl NodeProcessor for SampleFrameSource {
        fn process(
            &self,
            _node: &Node,
            ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(Scalar(ctx.sample_frame() as f32)))
        }
        fn is_time_dependent(&self) -> bool {
            true
        }
    }

    fn sub_frame_ctx(frame: u64, offset: f64) -> EvalContext {
        let mut ctx = ctx_at(frame);
        ctx.time += offset / FPS.as_f64();
        ctx
    }

    fn single_source_graph() -> Graph {
        Graph::new()
            .add_node(Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR))
            .unwrap()
    }

    fn time_source() -> (Graph, Evaluator, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(SampleFrameSource {
                calls: calls.clone(),
            }),
        );
        (single_source_graph(), ev, calls)
    }

    #[test]
    fn the_same_time_key_is_served_from_cache() {
        let (g, mut ev, calls) = time_source();
        let ctx = sub_frame_ctx(10, 0.25);
        let first = ev.evaluate(&g, NodeId::new(1), &ctx).unwrap();
        let second = ev.evaluate(&g, NodeId::new(1), &ctx).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1, "a re-request must hit");
        assert!(Arc::ptr_eq(&first, &second));

        // A position inside the same tick is the same request.
        let nudged = sub_frame_ctx(10, 0.25 + 0.4 / TimeKey::SUBFRAME_SCALE);
        ev.evaluate(&g, NodeId::new(1), &nudged).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn integer_frame_stepping_keeps_its_cache_behaviour() {
        // The pre-CACHE-2 behaviour, unchanged: a time-dependent node
        // recomputes once per frame and is served from cache within it.
        let (g, mut ev, calls) = time_source();
        for frame in 0..4u64 {
            let value = ev.evaluate(&g, NodeId::new(1), &ctx_at(frame)).unwrap();
            assert_eq!(value.downcast_ref::<Scalar>().unwrap().0, frame as f32);
            ev.evaluate(&g, NodeId::new(1), &ctx_at(frame)).unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn sub_frame_positions_within_one_frame_are_evaluated_separately() {
        // MED-CORE-03 and the old BLUR-2: a shutter interval varies `time`
        // while `frame` stands still. Keying validity on the integer frame
        // served every sample from the first one's cache, which is the
        // "motion blur is implemented but nothing blurs" failure.
        let (g, mut ev, calls) = time_source();
        let mut seen = Vec::new();
        for step in 0..4 {
            let ctx = sub_frame_ctx(10, f64::from(step) * 0.25);
            let value = ev.evaluate(&g, NodeId::new(1), &ctx).unwrap();
            seen.push(value.downcast_ref::<Scalar>().unwrap().0);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 4, "each sample recomputes");
        assert_eq!(seen, vec![10.0, 10.25, 10.5, 10.75]);
    }

    #[test]
    fn a_time_independent_node_still_spans_frames() {
        // TimeKey::TIMELESS: constants keep being served across frames, and
        // across sub-frame positions too.
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 3.0,
                calls: calls.clone(),
            }),
        );
        let g = single_source_graph();
        for frame in 0..5u64 {
            ev.evaluate(&g, NodeId::new(1), &ctx_at(frame)).unwrap();
        }
        ev.evaluate(&g, NodeId::new(1), &sub_frame_ctx(2, 0.5))
            .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    // ---- cache identity: the precision axis --------------------------------

    fn const_source() -> (Graph, Evaluator, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: calls.clone(),
            }),
        );
        (single_source_graph(), ev, calls)
    }

    #[test]
    fn a_reduced_entry_does_not_answer_a_full_precision_request() {
        // What keeps an export from inheriting a preview's reduced value.
        let (g, mut ev, calls) = const_source();
        ev.evaluate(
            &g,
            NodeId::new(1),
            &ctx_at(0).with_min_precision(Precision::F16),
        )
        .unwrap();
        ev.evaluate(
            &g,
            NodeId::new(1),
            &ctx_at(0).with_min_precision(Precision::F32),
        )
        .unwrap();
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "an F32 request must not be served an F16 entry"
        );
    }

    #[test]
    fn a_full_precision_entry_answers_a_reduced_request_unchanged() {
        // Precision is the one ordered axis, and reuse is verbatim: the
        // stored value is handed over as it is, never converted down.
        let (g, mut ev, calls) = const_source();
        let stored = ev
            .evaluate(
                &g,
                NodeId::new(1),
                &ctx_at(0).with_min_precision(Precision::F32),
            )
            .unwrap();
        for floor in [Precision::F16, Precision::U8] {
            let served = ev
                .evaluate(&g, NodeId::new(1), &ctx_at(0).with_min_precision(floor))
                .unwrap();
            assert!(
                Arc::ptr_eq(&stored, &served),
                "the stored value is served as-is, with no conversion"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    // ---- cache identity: the quality axis ----------------------------------

    #[test]
    fn a_context_asks_for_final_quality_unless_it_says_otherwise() {
        // The default is the safe end of the axis, mirroring `Precision::F32`:
        // an evaluation path that has never heard of `Quality` — the export
        // worker `EXPORT-2` will add, a headless tool, an audio mixdown —
        // cannot silently ship a preview-grade picture. Only a path that
        // deliberately opts down gets `Preview`.
        assert_eq!(ctx_at(0).quality, Quality::Final);
        assert_eq!(Quality::default(), Quality::Final);
        assert_eq!(
            ctx_at(0).with_quality(Quality::Preview).quality,
            Quality::Preview
        );
    }

    #[test]
    fn switching_quality_invalidates_the_cached_value() {
        // Symmetric, unlike precision: neither stage answers the other. The
        // `Preview -> Final` direction is what protects an export from
        // inheriting a two-sample blur; the `Final -> Preview` direction is
        // the claim that the stages are different images rather than two
        // grades of one, so it must miss as well.
        for [first, second] in [
            [Quality::Preview, Quality::Final],
            [Quality::Final, Quality::Preview],
        ] {
            let (g, mut ev, calls) = const_source();
            ev.evaluate(&g, NodeId::new(1), &ctx_at(0).with_quality(first))
                .unwrap();
            ev.evaluate(&g, NodeId::new(1), &ctx_at(0).with_quality(second))
                .unwrap();

            assert_eq!(
                calls.load(Ordering::Relaxed),
                2,
                "{first:?} -> {second:?} reused the other stage's value"
            );
            assert_eq!(
                ev.cache_stats().misses_for(CacheMiss::QualityChanged),
                1,
                "{first:?} -> {second:?} missed for the wrong reason"
            );

            // The same stage twice is a hit, so the recompute above is
            // attributable to the stage and not to a cache that never stores.
            ev.evaluate(&g, NodeId::new(1), &ctx_at(0).with_quality(second))
                .unwrap();
            assert_eq!(calls.load(Ordering::Relaxed), 2);
        }
    }

    /// `EXPORT-2` has not landed, so no production caller asks for `Final`
    /// explicitly yet. What can be pinned today is the wiring an export will
    /// rely on: the request it will build reaches [`CacheIdentity`] and is
    /// refused a preview entry. Without this the axis could be added, left
    /// unread by `CacheIdentity::of`, and pass every other test.
    #[test]
    fn an_export_shaped_request_is_not_served_a_preview_entry() {
        let (g, mut ev, calls) = const_source();
        let preview = ev
            .evaluate(
                &g,
                NodeId::new(1),
                &EvalContext::new(0, FPS, (1920, 1080)).with_quality(Quality::Preview),
            )
            .unwrap();
        let exported = ev
            .evaluate(
                &g,
                NodeId::new(1),
                &EvalContext::new(0, FPS, (1920, 1080)).with_quality(Quality::Final),
            )
            .unwrap();

        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert!(
            !Arc::ptr_eq(&preview, &exported),
            "the export request was handed the preview's value"
        );
    }

    #[test]
    fn quality_and_resolution_are_independent_axes() {
        // The `ViewerResolution` factor scales `resolution`; `quality` counts
        // samples. Every combination is its own cache entry, and neither axis
        // shadows the other: switching stage at a fixed resolution misses, and
        // switching resolution at a fixed stage misses.
        let (g, mut ev, calls) = const_source();
        let ctx = |resolution, quality| {
            EvalContext::new(0, FPS, resolution)
                .with_comp_resolution((1920, 1080))
                .with_quality(quality)
        };
        let combinations = [
            ((1920, 1080), Quality::Preview),
            ((1920, 1080), Quality::Final),
            ((480, 270), Quality::Preview),
            ((480, 270), Quality::Final),
        ];

        for (i, &(resolution, quality)) in combinations.iter().enumerate() {
            ev.evaluate(&g, NodeId::new(1), &ctx(resolution, quality))
                .unwrap();
            assert_eq!(
                calls.load(Ordering::Relaxed),
                i + 1,
                "{resolution:?} x {quality:?} reused another combination"
            );
            // Both `Full x Preview` and `Quarter x Final` evaluate and cache
            // in their own right: the repeat is a hit.
            ev.evaluate(&g, NodeId::new(1), &ctx(resolution, quality))
                .unwrap();
            assert_eq!(calls.load(Ordering::Relaxed), i + 1);
        }
    }

    // ---- deferred parameter materialisation (HIGH-03) ----------------------

    fn path_point(x: f32) -> crate::graph::PathPoint {
        crate::graph::PathPoint {
            p: crate::types::Vec2(x, 0.0),
            in_tan: crate::types::Vec2(0.0, 0.0),
            out_tan: crate::types::Vec2(0.0, 0.0),
        }
    }

    #[test]
    fn a_cache_hit_does_not_materialise_parameters() {
        // HIGH-03: materialisation is where a hand-drawn path gets cloned.
        // A pull served from cache must never reach it.
        let points: Vec<_> = (0..256).map(|i| path_point(i as f32)).collect();
        let g = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test")
                    .with_output("out", DataTypeId::SCALAR)
                    .with_param("path", ParameterValue::PathPoints(points))
                    .with_param("label", ParameterValue::String("hello".into())),
            )
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: calls.clone(),
            }),
        );

        ev.evaluate(&g, NodeId::new(1), &ctx_at(0)).unwrap();
        assert_eq!(ev.param_materializations, 1, "the first pull processes");
        for frame in 0..8u64 {
            ev.evaluate(&g, NodeId::new(1), &ctx_at(frame)).unwrap();
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            ev.param_materializations, 1,
            "cached pulls must not rebuild the parameters"
        );
    }

    /// Records the parameters it was handed.
    struct ParamRecorder {
        seen: Arc<std::sync::Mutex<Vec<(String, ResolvedValue)>>>,
    }

    impl NodeProcessor for ParamRecorder {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            *self.seen.lock().unwrap() = params
                .values
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            Ok(Arc::new(Scalar(0.0)))
        }
    }

    #[test]
    fn materialised_parameters_keep_every_key_and_value() {
        // Resolving in two passes must not drop or corrupt any constant or
        // channel parameter; `ResolvedParams` stores keys sorted for binary
        // search.
        let mut curve = KeyframeCurve::new();
        curve.insert(0, 1.0, Interpolation::Linear);
        curve.insert(10, 11.0, Interpolation::Linear);
        let g = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test")
                    .with_output("out", DataTypeId::SCALAR)
                    .with_param("first", ParameterValue::Int(7))
                    .with_param(
                        "second",
                        ParameterValue::Channel(AnimationChannel::keyframes(curve)),
                    )
                    .with_param("third", ParameterValue::String("x".into()))
                    .with_param("fourth", ParameterValue::Bool(true)),
            )
            .unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(ParamRecorder { seen: seen.clone() }),
        );
        ev.evaluate(&g, NodeId::new(1), &ctx_at(5)).unwrap();

        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            vec![
                ("first".to_string(), ResolvedValue::Int(7)),
                ("fourth".to_string(), ResolvedValue::Bool(true)),
                ("second".to_string(), ResolvedValue::Float(6.0)),
                ("third".to_string(), ResolvedValue::Str("x".into())),
            ]
        );
    }

    // ---- CACHE-3: budget, eviction, pruning and statistics -----------------

    /// Emits a frame buffer of a fixed size, so a test can state the cache
    /// budget in whole entries.
    struct FrameSized {
        width: u32,
        height: u32,
    }

    impl NodeProcessor for FrameSized {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(Arc::new(crate::types::FrameBuffer::new_zeroed(
                self.width,
                self.height,
            )))
        }
    }

    /// A graph of `count` unconnected frame-buffer sources, all registered.
    fn frame_source_graph(ev: &mut Evaluator, count: u64, size: u32) -> Graph {
        let mut graph = Graph::new();
        for index in 0..count {
            let id = NodeId::new(100 + index);
            graph = graph
                .add_node(Node::new(id, "test").with_output("out", DataTypeId::FRAME_BUFFER))
                .unwrap();
            ev.register(
                id,
                Arc::new(FrameSized {
                    width: size,
                    height: size,
                }),
            );
        }
        graph
    }

    fn budget_of(ram_bytes: u64) -> crate::cache_budget::SharedCacheBudget {
        crate::cache_budget::SharedCacheBudget::new(crate::cache_budget::CacheBudgetConfig {
            vram_bytes: 0,
            ram_bytes,
            disk_bytes: 0,
            sim_reserve_ratio: 0.0,
        })
    }

    #[test]
    fn an_unbudgeted_evaluator_caches_without_a_limit() {
        // The pre-CACHE-3 behaviour every test and example still relies on.
        let mut ev = Evaluator::new();
        let graph = frame_source_graph(&mut ev, 32, 64);
        for index in 0..32u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        assert_eq!(ev.cache_stats().entries, 32);
    }

    #[test]
    fn the_budget_evicts_the_oldest_entry_and_holds_the_line() {
        // 64x64 RGBA f32 is 16 KiB of pixels; allow four entries' worth.
        let entry_bytes = 64u64 * 64 * 16;
        let limit = entry_bytes * 4 + 4 * 1024;
        let mut ev = Evaluator::with_budget(budget_of(limit));
        let graph = frame_source_graph(&mut ev, 16, 64);

        for index in 0..16u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }

        let stats = ev.cache_stats();
        assert!(
            stats.bytes(Tier::Ram) <= limit,
            "cached bytes {} exceed the budget {limit}",
            stats.bytes(Tier::Ram)
        );
        assert!(stats.entries < 16, "nothing was evicted");
        // Oldest first: the earliest nodes are gone, the newest are kept.
        assert!(!ev.cache_contains(&[], NodeId::new(100)));
        assert!(ev.cache_contains(&[], NodeId::new(115)));
        assert!(ev.store.index_is_consistent());
    }

    /// `CACHE-9`: a read-ahead pull gives way before it spends anything.
    ///
    /// The check sits immediately before `process()`, so nothing is computed
    /// and nothing is cached — the request simply goes unanswered.
    #[test]
    fn a_read_ahead_pull_yields_before_processing() {
        let mut ev = Evaluator::new();
        let graph = frame_source_graph(&mut ev, 1, 8);
        ev.set_read_ahead(Some(Arc::new(|| true)));

        let result = ev.evaluate(&graph, NodeId::new(100), &ctx_at(0));
        assert!(
            matches!(&result, Err(EvalError::Cancelled(node)) if *node == NodeId::new(100)),
            "a refused pull must end as Cancelled"
        );
        assert_eq!(
            ev.cache_stats().entries,
            0,
            "a cancelled pull cached a value"
        );
    }

    /// `CACHE-9`: the node results of a read-ahead pull are ranked
    /// speculative too, not just the finished frame — otherwise budget
    /// pressure lets a frame nobody asked for evict one a user waited for.
    ///
    /// The interactive entry is produced **first**, so plain
    /// least-recently-used order would pick it; the speculative rank is the
    /// only thing that spares it.
    #[test]
    fn a_read_ahead_node_result_is_evicted_before_an_interactive_one() {
        let entry_bytes = 64u64 * 64 * 16;
        let mut ev = Evaluator::with_budget(budget_of(entry_bytes * 2 + 4 * 1024));
        let graph = frame_source_graph(&mut ev, 3, 64);
        let key = |index: u64| NodeId::new(100 + index);

        ev.evaluate(&graph, NodeId::new(100), &ctx_at(0)).unwrap();
        ev.set_read_ahead(Some(Arc::new(|| false)));
        ev.evaluate(&graph, NodeId::new(101), &ctx_at(0)).unwrap();
        ev.set_read_ahead(None);
        ev.evaluate(&graph, NodeId::new(102), &ctx_at(0)).unwrap();

        assert!(
            ev.cache_contains(&[], key(0)),
            "the interactive result went before the speculative one"
        );
        assert!(
            !ev.cache_contains(&[], key(1)),
            "the speculative result survived the pressure"
        );
    }

    #[test]
    fn a_re_read_entry_outlives_an_untouched_one() {
        let entry_bytes = 64u64 * 64 * 16;
        let mut ev = Evaluator::with_budget(budget_of(entry_bytes * 2 + 4 * 1024));
        let graph = frame_source_graph(&mut ev, 3, 64);
        let key = |index: u64| NodeId::new(100 + index);

        ev.evaluate(&graph, NodeId::new(100), &ctx_at(0)).unwrap();
        ev.evaluate(&graph, NodeId::new(101), &ctx_at(0)).unwrap();
        // Serve node 100 from cache: it is now the most recently used.
        ev.evaluate(&graph, NodeId::new(100), &ctx_at(0)).unwrap();
        ev.evaluate(&graph, NodeId::new(102), &ctx_at(0)).unwrap();

        assert!(
            ev.cache_contains(&[], key(0)),
            "the re-read entry was evicted"
        );
        assert!(!ev.cache_contains(&[], key(1)), "the idle entry survived");
    }

    #[test]
    fn evicting_a_value_releases_its_bytes_to_the_budget() {
        let entry_bytes = 64u64 * 64 * 16;
        let budget = budget_of(entry_bytes * 2 + 4 * 1024);
        let mut ev = Evaluator::with_budget(budget.clone());
        let graph = frame_source_graph(&mut ev, 8, 64);
        for index in 0..8u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        // The store and the budget agree, so nothing leaked a reservation.
        assert_eq!(
            budget.stats().used(Tier::Ram),
            ev.cache_stats().bytes(Tier::Ram)
        );
        ev.invalidate_all();
        assert_eq!(budget.stats().used(Tier::Ram), 0);
        assert_eq!(budget.stats().entries, 0);
    }

    #[test]
    fn reset_clears_the_state_and_keeps_the_budget() {
        let entry_bytes = 64u64 * 64 * 16;
        let budget = budget_of(entry_bytes * 4 + 4 * 1024);
        let mut ev = Evaluator::with_budget(budget.clone());
        let graph = frame_source_graph(&mut ev, 2, 64);
        for index in 0..2u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        assert!(ev.cache_stats().entries > 0);
        assert!(budget.stats().used(Tier::Ram) > 0);

        ev.reset();

        // Everything rebuilt from the graph is gone...
        assert_eq!(ev.cache_stats().entries, 0);
        assert_eq!(budget.stats().used(Tier::Ram), 0);
        assert!(ev.processor(NodeId::new(100)).is_none());
        // ...but the budget is not, so the rebuilt evaluator is still bounded.
        let graph = frame_source_graph(&mut ev, 2, 64);
        ev.evaluate(&graph, NodeId::new(100), &ctx_at(0)).unwrap();
        assert!(
            budget.stats().entries > 0,
            "a reset evaluator stopped reporting to the budget"
        );
    }

    #[test]
    fn removing_a_layer_leaves_no_scope_state_behind() {
        let comp_id = CompId::new(1);
        let layer_id = LayerId::new(2);
        let inner = adjustment_network();
        let mut ev = Evaluator::new();
        register_adjustment_network(&mut ev);
        let segment = PathSegment::Layer(comp_id, layer_id);
        let source: Arc<dyn NodeData> = Arc::new(Scalar(5.0));

        ev.evaluate_sub(
            segment,
            &inner,
            NodeId::new(14),
            &ctx_at(0),
            vec![(network::PORT_SOURCE.to_string(), source)].into(),
        )
        .unwrap();
        let scope = ev.paths.id_of(&[segment]).expect("the scope was entered");
        assert!(ev.scope_bindings.contains_key(&scope));
        assert!(ev.scope_reach.contains_key(&scope));

        // What `set_document` does for a layer present only in the old
        // snapshot.
        ev.invalidate_scope(&[segment]);

        assert!(
            !ev.scope_bindings.contains_key(&scope),
            "the deleted layer's bindings still hold its source frame"
        );
        assert!(
            !ev.scope_reach.contains_key(&scope),
            "the deleted layer's reach still holds a Graph clone"
        );
        assert!(
            !ev.scope_owners.contains_key(&scope),
            "the deleted layer's owner record survived"
        );
    }

    #[test]
    fn deleting_a_layer_through_the_document_prunes_its_scope_state() {
        use crate::composition::Composition;
        let comp_id = CompId::new(1);
        let layer_id = LayerId::new(2);
        let network = adjustment_network();
        let with_layer = Arc::new(Document::default().with_composition(
            Composition::new(comp_id, "C", (16, 16), FPS, 100).add_layer(Layer::new(
                layer_id,
                "L",
                network.clone(),
            )),
        ));
        let without_layer = Arc::new(Document::default().with_composition(Composition::new(
            comp_id,
            "C",
            (16, 16),
            FPS,
            100,
        )));

        let mut ev = Evaluator::new();
        register_adjustment_network(&mut ev);
        ev.set_document(with_layer);
        let segment = PathSegment::Layer(comp_id, layer_id);
        ev.evaluate_sub(
            segment,
            &network,
            NodeId::new(14),
            &ctx_at(0),
            vec![(
                network::PORT_SOURCE.to_string(),
                Arc::new(Scalar(1.0)) as Arc<dyn NodeData>,
            )]
            .into(),
        )
        .unwrap();
        assert!(!ev.scope_bindings.is_empty());

        ev.set_document(without_layer);
        assert!(
            ev.scope_bindings.is_empty(),
            "a removed layer's bindings leaked past the document swap"
        );
        assert!(ev.scope_reach.is_empty());
    }

    #[test]
    fn register_does_not_walk_the_cache() {
        // The MED-CORE-07 regression: `register()` used to iterate the whole
        // cache and the whole dirty set to find a node's paths. Measured in
        // entries examined, not in time — a timing assertion would be flaky
        // and would not say what broke.
        let examined_for = |others: u64| -> usize {
            let mut ev = Evaluator::new();
            let graph = frame_source_graph(&mut ev, others + 1, 8);
            let target = NodeId::new(100 + others);
            for index in 0..=others {
                ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                    .unwrap();
            }
            let before = ev.store.entries_examined();
            ev.register(
                target,
                Arc::new(FrameSized {
                    width: 8,
                    height: 8,
                }),
            );
            ev.store.entries_examined() - before
        };

        let small = examined_for(10);
        let large = examined_for(100);
        assert_eq!(
            small, large,
            "register() examined {small} entries with 11 cached and {large} with 101"
        );
    }

    #[test]
    fn binding_invalidation_does_not_walk_unrelated_cache_entries() {
        // MED-CORE-20 regression: re-entering a nested scope with changed
        // bindings must only touch entries in that scope (and affected
        // descendants), never scanning unrelated sibling scopes or the full
        // cache.
        let examined_for = |sibling_scopes: u64| -> usize {
            let mut ev = Evaluator::new();
            let graph = frame_source_graph(&mut ev, 4, 8);
            for s in 0..sibling_scopes {
                let sibling = vec![PathSegment::Subnet(NodeId::new(500 + s))];
                for n in 0..4u64 {
                    ev.evaluate_at(&sibling, &graph, NodeId::new(100 + n), &ctx_at(0))
                        .unwrap();
                }
            }
            let target_scope = vec![PathSegment::Subnet(NodeId::new(999))];
            ev.evaluate_at(&target_scope, &graph, NodeId::new(100), &ctx_at(0))
                .unwrap();
            assert!(ev.store.index_is_consistent());

            ev.path = target_scope.clone();
            ev.path_id = ev.paths.intern(&target_scope);
            let before = ev.store.entries_examined();
            ev.invalidate_changed_bindings(&graph, &["source".to_string()]);
            let examined = ev.store.entries_examined() - before;
            assert!(ev.store.index_is_consistent());
            examined
        };

        let small = examined_for(5);
        let large = examined_for(60);
        assert_eq!(
            small, large,
            "invalidate_changed_bindings examined {small} entries with 5 sibling scopes and {large} with 60"
        );
    }

    #[test]
    fn the_reverse_index_survives_every_kind_of_invalidation() {
        let mut ev = Evaluator::new();
        let graph = frame_source_graph(&mut ev, 6, 8);
        let scope = vec![PathSegment::Subnet(NodeId::new(9))];
        for index in 0..6u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
            ev.evaluate_at(&scope, &graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        assert!(ev.store.index_is_consistent());

        ev.mark_dirty(&graph, NodeId::new(101));
        assert!(ev.store.index_is_consistent());

        ev.invalidate_node(NodeId::new(102));
        assert!(ev.store.index_is_consistent());

        ev.invalidate_scope(&scope);
        assert!(ev.store.index_is_consistent());

        // Re-caching after the scope drop, then a full flush.
        ev.evaluate_at(&scope, &graph, NodeId::new(103), &ctx_at(0))
            .unwrap();
        assert!(ev.store.index_is_consistent());
        ev.invalidate_all();
        assert!(ev.store.index_is_consistent());
        assert_eq!(ev.cache_stats().entries, 0);
        assert_eq!(ev.cache_stats().bytes(Tier::Ram), 0);
    }

    #[test]
    fn cache_stats_counts_every_pull_exactly_once() {
        let mut ev = Evaluator::new();
        let graph = frame_source_graph(&mut ev, 4, 8);

        // Cold: four pulls, four misses. Registration marks each node dirty,
        // so that — and not the absent entry — is the reason reported.
        for index in 0..4u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        let cold = ev.cache_stats();
        assert_eq!(cold.pulls(), 4);
        assert_eq!(cold.hits, 0);
        assert_eq!(cold.misses_for(CacheMiss::Dirty), 4);

        // Warm: the same four pulls are hits and nothing else moves.
        ev.reset_cache_stats();
        for index in 0..4u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        let warm = ev.cache_stats();
        assert_eq!(warm.hits, 4);
        assert_eq!(warm.misses(), 0);
        assert_eq!(warm.hit_rate(), Some(1.0));

        // An edit shows up as its own reason.
        ev.reset_cache_stats();
        ev.mark_dirty(&graph, NodeId::new(101));
        ev.evaluate(&graph, NodeId::new(101), &ctx_at(0)).unwrap();
        let dirtied = ev.cache_stats();
        assert_eq!(dirtied.misses_for(CacheMiss::Dirty), 1);
        assert_eq!(dirtied.pulls(), 1);
    }

    #[test]
    fn cache_stats_bytes_track_what_is_held() {
        let mut ev = Evaluator::new();
        let graph = frame_source_graph(&mut ev, 3, 64);
        assert_eq!(ev.cache_stats().bytes(Tier::Ram), 0);
        for index in 0..3u64 {
            ev.evaluate(&graph, NodeId::new(100 + index), &ctx_at(0))
                .unwrap();
        }
        let stats = ev.cache_stats();
        assert_eq!(stats.entries, 3);
        assert!(stats.bytes(Tier::Ram) >= 3 * 64 * 64 * 16);
        // A CPU buffer is not VRAM.
        assert_eq!(stats.bytes(Tier::Vram), 0);
    }

    #[test]
    fn a_bypass_pass_through_is_counted_like_any_other_pull() {
        let mut bypassed = Node::new(NodeId::new(2), "test")
            .with_input("a", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR);
        bypassed.metadata.bypassed = true;
        let graph = Graph::new()
            .add_node(Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR))
            .unwrap()
            .add_node(bypassed)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingConst {
                value: 1.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingConst {
                value: 2.0,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );

        ev.evaluate(&graph, NodeId::new(2), &ctx_at(0)).unwrap();
        ev.reset_cache_stats();
        ev.evaluate(&graph, NodeId::new(2), &ctx_at(0)).unwrap();
        let stats = ev.cache_stats();
        // Two nodes, two pulls, both hits — the pass-through included.
        assert_eq!(stats.pulls(), 2);
        assert_eq!(stats.hits, 2);
    }

    #[test]
    fn processor_error_downcasts_through_nested_process_failed_frames() {
        let leaf = EvalError::ProcessFailed {
            node: NodeId::new(10),
            source: anyhow::Error::new(ProcessorError::GpuOutOfMemory {
                detail: "texture pool exhausted".into(),
            }),
        };
        let outer = EvalError::ProcessFailed {
            node: NodeId::new(99),
            source: anyhow::Error::new(leaf),
        };
        assert!(matches!(
            outer.processor_error(),
            Some(ProcessorError::GpuOutOfMemory { detail }) if detail == "texture pool exhausted"
        ));
        assert!(
            outer.to_string().contains("texture pool exhausted"),
            "Display must include chained cause: {outer}"
        );
    }

    #[test]
    fn describe_in_document_resolves_layer_name_node_type_and_root_cause() {
        let comp_id = CompId::new(1);
        let layer_id = LayerId::new(2);
        let merge_id = NodeId::new(42);
        let net = Graph::new()
            .add_node(Node::new(merge_id, "geometry.merge"))
            .unwrap();
        let layer = crate::composition::Layer::new(layer_id, "Two Scatters", net);
        let comp = crate::composition::Composition::new(
            comp_id,
            "Main",
            (64, 64),
            FrameRate::new(24, 1),
            100,
        )
        .add_layer(layer);
        let doc = Document::default().with_composition(comp.clone());

        let inner = EvalError::ProcessFailed {
            node: merge_id,
            source: anyhow::Error::new(ProcessorError::InvalidParameter {
                param: "geometry".into(),
                detail: "geometry.merge: merging two distinct instance sources is unsupported"
                    .into(),
            }),
        };
        let shell_node = crate::composition::compile::deterministic_node_id(
            comp_id,
            layer_id,
            crate::composition::compile::NodeRole::Network,
        );
        let outer = EvalError::ProcessFailed {
            node: shell_node,
            source: anyhow::Error::new(inner),
        };

        let described = outer.describe_in_document(&doc, Some(&comp), None);
        assert!(
            described.contains("Two Scatters"),
            "must name the failing layer: {described}"
        );
        assert!(
            described.contains("geometry.merge"),
            "must name the failing node type: {described}"
        );
        assert!(
            described.contains("merging two distinct instance sources is unsupported"),
            "must include the root cause message: {described}"
        );
    }

    #[test]
    fn deeply_nested_eval_error_display_stays_linear() {
        let mut err = EvalError::ProcessFailed {
            node: NodeId::new(1),
            source: anyhow::anyhow!("leaf failure"),
        };
        for depth in 2..=16u64 {
            err = EvalError::ProcessFailed {
                node: NodeId::new(depth),
                source: anyhow::Error::new(err),
            };
        }
        let formatted = err.to_string();
        assert_eq!(
            formatted.matches("leaf failure").count(),
            1,
            "leaf cause must appear once, not exponentially: len={}",
            formatted.len()
        );
        assert!(
            formatted.len() < 2048,
            "nested Display must remain linear in depth, got {} bytes",
            formatted.len()
        );
    }

    #[test]
    fn multiple_scope_consumers_are_all_invalidated_on_scope_edit() {
        let comp_id = CompId::new(1);
        let layer_id = LayerId::new(2);
        let inner_node = NodeId::new(10);
        let mut inner = Graph::new()
            .add_node(Node::new(inner_node, "test.value"))
            .unwrap();
        let owner_network = NodeId::new(100);
        let owner_shell = NodeId::new(101);
        let outer = Graph::new()
            .add_node(Node::new(owner_network, "test.pull_sub"))
            .unwrap()
            .add_node(Node::new(owner_shell, "test.pull_sub"))
            .unwrap();

        struct ValueProc(std::sync::Arc<std::sync::atomic::AtomicU32>);
        impl NodeProcessor for ValueProc {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(Scalar(
                    self.0.load(std::sync::atomic::Ordering::SeqCst) as f32,
                )))
            }
        }

        struct PullSubProc {
            segment: PathSegment,
            target: NodeId,
            sub: std::sync::Arc<std::sync::Mutex<Graph>>,
        }
        impl NodeProcessor for PullSubProc {
            fn process(
                &self,
                _node: &Node,
                ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                let graph = self.sub.lock().unwrap().clone();
                Ok(scope.evaluate_sub(
                    self.segment,
                    &graph,
                    self.target,
                    ctx,
                    Bindings::default(),
                )?)
            }
        }

        let counter = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(1));
        let sub_holder = std::sync::Arc::new(std::sync::Mutex::new(inner.clone()));
        let segment = PathSegment::Layer(comp_id, layer_id);

        let mut ev = Evaluator::new();
        ev.register(inner_node, Arc::new(ValueProc(counter.clone())));
        let pull_proc = Arc::new(PullSubProc {
            segment,
            target: inner_node,
            sub: sub_holder.clone(),
        });
        ev.register(owner_network, pull_proc.clone());
        ev.register(owner_shell, pull_proc);

        let ctx = EvalContext::new(0, FPS, (16, 16));
        let r1 = ev.evaluate(&outer, owner_network, &ctx).unwrap();
        assert_eq!(r1.downcast_ref::<Scalar>().unwrap().0, 1.0);
        // Second consumer enters the same layer scope after `owner_network`.
        let r2 = ev.evaluate(&outer, owner_shell, &ctx).unwrap();
        assert_eq!(r2.downcast_ref::<Scalar>().unwrap().0, 1.0);

        // Simulate a network edit: invalidate the layer scope and bump the value.
        counter.store(2, std::sync::atomic::Ordering::SeqCst);
        inner = inner
            .add_node(Node::new(NodeId::new(11), "test.value"))
            .unwrap();
        *sub_holder.lock().unwrap() = inner;
        ev.invalidate_scope(&[segment]);

        // Both the first owner (`comp.network`) and the second (`comp.transform`)
        // must recompute rather than serving stale cached results.
        let after_net = ev.evaluate(&outer, owner_network, &ctx).unwrap();
        let after_shell = ev.evaluate(&outer, owner_shell, &ctx).unwrap();
        assert_eq!(after_net.downcast_ref::<Scalar>().unwrap().0, 2.0);
        assert_eq!(after_shell.downcast_ref::<Scalar>().unwrap().0, 2.0);
    }

    #[test]
    fn set_document_invalidation_skips_unencodable_muted_layer() {
        use crate::composition::Composition;
        let comp_id = CompId::new(1);
        let unencodable_id = LayerId::new(crate::composition::compile::MAX_ENCODABLE_LAYER_ID + 1);
        let mut layer_a = Layer::new(unencodable_id, "Muted High ID", Graph::new());
        layer_a.muted = true;
        layer_a.opacity = crate::animation::channel::AnimationChannel::constant(0.5);

        let mut layer_b = layer_a.clone();
        layer_b.opacity = crate::animation::channel::AnimationChannel::constant(0.8);

        let doc_a = Arc::new(Document::default().with_composition(
            Composition::new(comp_id, "C", (16, 16), FPS, 100).add_layer(layer_a),
        ));
        let doc_b = Arc::new(Document::default().with_composition(
            Composition::new(comp_id, "C", (16, 16), FPS, 100).add_layer(layer_b),
        ));

        let mut ev = Evaluator::new();
        ev.set_document(doc_a);
        // Must not panic in debug builds when invalidating opacity on an
        // unencodable muted layer.
        ev.set_document(doc_b);
    }
}
