# Ravel API reference for coding agents

A compact map of the public API surface an agent needs when extending Ravel.
Code is authoritative; when this document and the code disagree, trust the
code and fix this file in the same change. Paths are workspace-relative.

## Cross-cutting conventions

- **Immutability**: `Graph` mutations return a new `Graph` (`im` + `Arc`
  structural sharing). Never mutate a graph in place.
- **Undo**: `UndoStack<T>` snapshots whole states. Graph/composition edits
  must stay atomic per snapshot.
- **Data flow**: everything crossing a node port implements `NodeData` and is
  matched by `DataTypeId`.
- **Compositing**: FrameBuffers are straight (unpremultiplied) alpha, RGBA
  f32. Porter-Duff over divides by out-alpha (see `merge.wgsl`, rasterize).
- **Time**: animation keyframes live in layer-local frames; the network
  boundary node (`comp.network`) rewrites the `EvalContext` to
  `comp_frame - start_frame + in_frame`. UI or shell processors that
  evaluate channels directly must convert comp frame → layer-local first.
- **i18n**: user-visible text goes through `t!` / `ravel_i18n::translate`
  with entries in `assets/locales/{en,ja}.toml`. Headless layers emit locale
  keys (e.g. `properties.section.*`), the GPUI layer translates at render.
- **Verification**: `mise run check` = fmt + pattern lint + clippy
  (`-D warnings`) + workspace tests. `scripts/review-gate.sh --mark` records
  the pre-PR review marker (required by the `gh pr create` hook).

## ravel-core

### `id` — typed identifiers

```rust
NodeId / EdgeId / CompId / LayerId   // u64 newtypes; ::new(raw), ::next(), .raw()
AssetId                               // same shape; ::UNSET (0) = references nothing
    // Identity of one Document::media_assets entry, NEVER reused (v9,
    // asset-identity-plan). Its own Deserialize also accepts a pre-v9 asset
    // key STRING and mints an id for it (composition::asset_legacy), which is
    // what the v8 -> v9 upgrade runs on.
    // .to_param_value() -> bare decimal, the spelling a media node's
    // `asset_id` ParameterValue::String holds; ::from_param_value(&str) reads
    // it back (None = not a reference).
DataTypeId(u32)                       // port type tag; ::new(raw), .raw()
InputPortIndex(pub u32) / OutputPortIndex(pub u32)
```

Well-known `DataTypeId` constants: `FRAME_BUFFER=1`, `SCALAR=10`, `VEC2=11`,
`VEC3=12`, `VEC4=13`, `COLOR=14`, `TIME_CODE=20`, `AUDIO_BUFFER=30`,
`PLAIN_TEXT=40`, `FONT=41`, `GEOMETRY=50`, `FIELD=51`, `SCENE=52`.

### `types` — data types and category traits

```rust
trait NodeData: Send + Sync + 'static {
    fn data_type_id(&self) -> DataTypeId;
    fn as_any(&self) -> &dyn Any;
    fn is_gpu_resident(&self) -> bool { false }  // true for ravel-gpu's GpuFrameBuffer
    fn byte_size(&self) -> u64;                  // NO default — see below
}
// dyn NodeData::downcast_ref::<T>() for concrete access.

trait BufferData: NodeData    { width/height/pixel_format }
trait TemporalData: NodeData  { duration/frame_rate }
trait GeometricData: NodeData { bounds() -> Rect; transform() -> Transform2D }
trait NumericData: NodeData   { components() -> usize }
```

Concrete types: `FrameBuffer { width, height, format: PixelFormat, data:
Arc<[u8]> }` (row-major RGBA bytes; `PixelFormat::{RgbaF32, RgbaF16, Rgba8,
MonoF32}`. Read pixels through `fb.as_f32() -> Cow<[f32]>` — borrowed for
float formats, expanded for reduced precision; direct `.data[...]` indexing
is lint-banned. **Code that indexes four channels per pixel (compositing,
GPU/encoder upload) uses `fb.as_rgba_f32() -> Result<Cow<[f32]>,
FrameFormatError>`**, which refuses a single-channel buffer and a length that
disagrees with `width * height * 4`. **One pixel** is
`fb.sample_rgba(x, y) -> Option<[f32; 4]>` — decoded per format without
expanding the whole buffer, `None` outside it, and a `MonoF32` buffer reads as
grey with an opaque alpha (the viewer's pixel readout, `INSP-3`). Constructors: `FrameBuffer::new_zeroed(w, h)` (RgbaF32),
`FrameBuffer::from_f32(w, h, Vec<f32>)`, `FrameBuffer::with_format(w, h,
fmt)`), `Scalar(f32)`, `Vec2(f32, f32)`,
`Vec3`, `Vec4`, `Color { r, g, b, a }` (`Color::new`, `Color::WHITE`),
`Rect { x, y, width, height }`, `Transform2D { m: [f32; 6] }`
(`Transform2D::IDENTITY`), `FrameRate::new(num, den)`.

`byte_size()` is the cache budget's accounting unit and deliberately has
**no default implementation**: a default `0` would silently under-account a
new type and the symptom (a budget that never evicts) is invisible, so a
missing implementation is a compile error. It counts the heap (or VRAM)
behind the handle — `FrameBuffer` returns `data.len()`, `PortRecord` sums its
children, `Geometry` sums its attribute columns and instance sources,
`GpuFrameBuffer` reads its texture key. Approximate is fine; the order of
magnitude is not.

### `color` — colour spaces, transfer functions, the one quantiser (`CM-1`)

Pure: no I/O, no state. Spec:
`docs/specifications/color-management.md`.

```rust
enum Primaries { Rec709, Rec2020, ApOne }          // ::ALL
    .rgb_to_xyz() / .xyz_to_rgb() -> Mat3          // [[f64; 3]; 3]
enum Transfer { Linear, Srgb, Rec709, Pq }         // ::ALL
    .decode(f32) -> f32                            // encoded -> linear light
    .encode(f32) -> f32                            // linear light -> encoded
struct ColorSpace { primaries: Primaries, transfer: Transfer }
    ::SRGB / ::LINEAR_REC709 / ::REC709 / ::ACES_CG / ::REC2020_PQ
    ::WORKING   // == LINEAR_REC709; the space compositing happens in
    ::DISPLAY   // == SRGB;          the space every 8-bit exit targets
    ::NAMED / ::from_name(&str) -> Option<Self> / .name() -> Option<&'static str>
    .is_linear() / .to_linear([f32; 3]) / .from_linear([f32; 3])
convert(rgb: [f32; 3], from: ColorSpace, to: ColorSpace) -> [f32; 3]
primaries_matrix(from, to) -> Mat3      // IDENTITY when they agree
multiply / apply / invert                // 3x3 helpers, IDENTITY

// The two ends of the pipeline. Alpha is quantised, never encoded.
ingest_rgba8([u8; 4], input: ColorSpace) -> [f32; 4]   // normalise + decode
ingest_rgba16([u16; 4], input: ColorSpace) -> [f32; 4] // deep-integer sources
ingest_rgbaf32([f32; 4], input: ColorSpace) -> [f32; 4] // float sources; no clamp
to_display_rgba8([f32; 4]) -> [u8; 4]                  // encode + quantise
to_display_rgba16([f32; 4]) -> [u16; 4]
quantize_u8(f32) -> u8 / quantize_u16(f32) -> u16      // round to nearest

// Which channel the viewer shows (INSP-2). Display only: no evaluation and
// no cache identity sees it. The discriminants are the wire values the
// display_transform.wgsl uniform and the host-to-worker AtomicU32 carry.
enum DisplayChannel { Rgb = 0, Red, Green, Blue, Alpha, AlphaMatte }
    ::ALL / ::default() == Rgb
    .to_u32() -> u32 / ::from_u32(u32) -> Self      // unknown -> Rgb
to_display_rgba8_channel([f32; 4], DisplayChannel) -> [u8; 4]
                                        // grey + opaque for one channel;
                                        // AlphaMatte multiplies in linear light

struct CubeLut                            // .cube 3D LUT, trilinear
    ::parse(&str) -> Result<Self, CubeError>   // text, not a path
    .size() / .domain() / .sample([f32; 3]) -> [f32; 3]
    .entries() -> &[[f32; 3]]              // grid, red fastest (CM-7 uploads it)
```

Transfer functions accept the whole real line: negatives use the odd
extension, values above 1.0 extrapolate, nothing panics and nothing clamps.
Round trips are exact to 1e-6. **Never hand-roll `* 255.0`** —
`scripts/lint-patterns.sh` (`raw-pixel-quantisation`) rejects it.

### `cache_budget` — the single memory authority (`CACHE-3`)

```rust
enum Tier { Vram, Ram, Disk }                     // Tier::ALL is the array order
enum CacheKind { NodeResult(Tier), Frame(Tier), MediaFrame, Sim }
CacheBudgetConfig { vram_bytes, ram_bytes, disk_bytes, sim_reserve_ratio }
    // Default = 1 GiB VRAM / 2 GiB RAM / 4 GiB disk / 25% sim reserve.
    // CacheBudgetConfig::DEFAULT_* are the canonical constants; the
    // settings layer resolves onto them instead of restating numbers.

SharedCacheBudget::new(config)                    // the ONLY public constructor
    .reserve(kind, bytes)             -> (Reservation, Vec<Evicted>)
    .reserve_speculative(kind, bytes) -> (Reservation, Vec<Evicted>)  // CACHE-9 read-ahead
    .headroom(Tier) -> u64            // tier limit minus what is held
    .touch(ReservationId)             // a hit: keeps eviction least-recently-*used*
    .stats() -> CacheStats            // limits / used / sim_used / sim_reserved / entries
    .reconfigure(config)              // a settings change; live claims are untouched
```

A `Reservation` releases its bytes on drop, so a cache entry that owns one
cannot leak accounting through `remove` / `retain` / `clear`. Over the limit
`reserve` returns the entries to drop, ordered `speculative → ordinary
(least recently used)`, and **never a `CacheKind::Sim` reservation under
ordinary pressure** — a share of each tier is held back for simulation state,
whose re-computation is `O(frames)` rather than one node. Protection is not
exemption: once sim alone exceeds the tier total, sim is trimmed by sim,
least recently used first.

**Acting on the returned list is mandatory.** The budget releases an evicted
entry's bytes before returning it, so a consumer that does not drop the value
leaves the budget counting *fewer* bytes than the process holds — the limit
stops being a limit. Unreachable today (the evaluator's cache is the only
`reserve` caller; `TexturePool` only reads `headroom`), and first reachable
in `CACHE-5` / `CACHE-8`.

There is no `Default` and no public `CacheBudget::new`: a second budget is a
second authority. The application builds one in `ProjectState::new` and hands
it to both `GpuEvalHooks::with_budget` and `EvalService::spawn_with_budget`.
A structural resync must go through `Evaluator::reset()`, never
`*evaluator = Evaluator::new()` — the latter would drop the budget, and
`ProcessorSync` exists so it cannot be written.

**Lock order is pool → budget.** `TexturePool::release` reads the budget while
the pool is locked; nothing may call into the pool while holding the budget.

### `graph` — immutable DAG

```rust
Node::new(id, type_key)
    .with_input(name, &[DataTypeId]) .with_output(name, DataTypeId)
    .with_param(key, ParameterValue) .with_label(..) .with_position(x, y)
    .with_subnet(Graph)     // subnet node: owns a nested graph (REQ-LAYER-003)
node.subnet: Option<Arc<Graph>>   // None for non-subnet nodes
ParameterValue::{Float, Int, Bool, String, Channel..Channel4,
    PathPoints(Vec<PathPoint>),   // PathPoint { p, in_tan, out_tan } (pen, REQ-UI-011)
    Curve(CurveParam),            // scalar transfer curve (see `param_curve`)
    Ramp(RampParam),              // colour ramp (see `param_ramp`)
    IntChannel(AnimationChannel),  // animatable int: an f32 channel, round()ed
                                   // on read. `Int` is its constant spelling,
                                   // as `Float` is `Channel`'s
    StringSteps(StepCurve<String>)}// animatable string: held keys, never
                                   // interpolated (a string has no midpoint).
                                   // `String` is its constant spelling.
                                   // channels() stays None, so the curve
                                   // editor never sees one
    // PathPoints, Curve, Ramp, IntChannel and StringSteps are appended LAST on
    // purpose: bincode indexes variants positionally, so a new one may only go
    // at the end, and every addition bumps JOURNAL_FORMAT_VERSION (an old
    // binary meeting the new index is what the version discards). IntChannel
    // also bumped the .ravprj format (v10) and StringSteps bumped it again
    // (v11): an old build cannot parse them out of document/main.ron, and that
    // failure looks like corruption, so load_with_backup would open a stale
    // .bak instead of refusing.
ParameterValue::vec2(x, y) / ::vec3(x, y, z)   // constant vector parameters
    // Geometric vectors are ONE Channel2/Channel3, never a `_x` / `_y` pair of
    // Floats: `shape.*` `center`, `shape.ellipse` `radius`, `scatter.grid`
    // `spacing`, `geometry.transform` `translate` / `rotation` (Euler degrees,
    // Z is the 2D angle) / `scale` / `pivot`, `transform` `translate`,
    // `field.falloff` `center` / `direction`, `scatter.scatter` `area`. Read
    // with `params.vec2_or(key, ..)` / `vec3_or`. `attribute.set`'s `value`
    // is one parameter whose arity follows its `type`. Int pairs
    // (`scatter.grid` `count_x` / `count_y`) stay separate.
ParameterValue::channels() -> Option<Vec<AnimationChannel>>   // 1..=4 components
    // Some for Float / Channel..Channel4 / IntChannel; None for a constant Int
    // and for StringSteps (a step curve has no float components)
ParameterValue::from_channels(Option<&ParameterValue>, Vec<AnimationChannel>)
    // Rebuild from components, re-typed after the value being replaced: one
    // channel over an Int / IntChannel stays an IntChannel, everything else
    // follows the count (Float -> Channel). None outside 1..=4.
ParameterValue::identifier() -> Identifier   // THE read mouth for references
    // Identifier::{Static(u64), Unset, Dynamic(DynamicIdentifier)}; helpers
    // .static_raw() -> Option<u64> and .dynamic() -> Option<DynamicIdentifier>.
    // ::static_identifier() is .identifier().static_raw().
    // Reads BOTH spellings of an identifier: Int / constant IntChannel (a raw
    // CompId) and String / a StringSteps no key can move (an AssetId's or a
    // LayerId's decimal form). ::static_identifier() answers for the numeric
    // spelling only and ::static_text_identifier() for the text one — they do
    // NOT stand in for each other, because each processor reads back one of
    // them (precomp with i32_or, layer.ref and media with str_or).
    // Everything else is Dynamic — keyframes,
    // expression, blend, node output — and Dynamic names
    // NOTHING: a reference that changed per frame could not be reserved by
    // Document::id_watermarks, and the next allocation would land on it.
    // A StringSteps is Dynamic only when it CAN move: one whose every key
    // equals its default samples to one value forever, so it still names an
    // id (that is the shape the keyframe toggle produces). The Properties
    // row refuses a picker on the animatable spelling all the same, because
    // an edit inserts a key and would make it move.
    // Which parameters are identifiers is composition::validate::
    // is_identifier_parameter (layer.ref / layer.info `layer`, comp.info
    // `comp`, precomp `comp_id`, media `asset_id`); what one names is this. Evaluation goes through it too, so
    // a wire into an identifier port is IGNORED (the port stays, and stays
    // disconnectable) and node_asset_reference agrees with the render.
    // DynamicIdentifier::as_str() is the untranslated shape word the CLI
    // warning carries.

Graph::new()
    .add_node(Node) -> Result<Graph, GraphError>      // consumes self
    .add_edge(..) / .remove_node(id) / .remove_edge(id)
    .expose_param_port(node_id, key)   // parameter → is_param InputPort (appended)
    .remove_param_port(node_id, key)   // atomic: drops edges + re-indexes later ports
    .remove_output_port(node_id, OutputPortIndex)     // the output-side mirror
    .insert_output_port(node_id, index, OutputPort)   // append = index == outputs.len()
    .remove_input_port(node_id, InputPortIndex)       // index-keyed sibling of
    .insert_input_port(node_id, index, InputPort)     // remove_param_port
    // For input ports that are neither exposed parameters nor variadic slots —
    // `net.out`'s custom ports. Raw with respect to the input-list conventions
    // (variadic contiguity, parameter ports last), like `reorder_ports`.
    // Output ports are addressed from THREE places: `Edge::source_port`, the
    // `ChannelSource::NodeOutput(node, port)` bindings of node PARAMETERS, and
    // the same bindings on LAYER SHELL channels (transform / opacity / audio
    // gain — see `composition::remap_layer_channel_node_outputs`). These calls
    // follow the first two; a removed port's edge is deleted and a binding to
    // it collapses to `ChannelSource::Constant` (an irreversible loss, undone
    // by the caller's Document commit). Shell channels they do NOT follow —
    // `Graph` cannot see `Composition`, so that is the Document layer's job.
    // Harmless today (`AnimationChannel::evaluate` treats `NodeOutput` as a
    // placeholder), real once shell channels resolve against a graph.
    // Never edit `node.outputs` through `replace_node` — that leaves every one
    // of the three silently pointing one slot off.
    .rename_port(node_id, PortSide, old_name, new_name)   // pub(crate)!
    // Edges are index-addressed, so a rename moves nothing; the point is the
    // NAME pairing, and only TWO mechanisms create one: an `is_param` input
    // port (`expose_param_port`) and a `net.in` output port's same-named
    // parameter fallback (REQ-LAYER-002). Those rename the parameter too.
    // A coincidental match is NOT a pairing and is left alone — `constant`
    // has an output `value` and a parameter `value` that its processor reads
    // by literal key.
    // CRATE-INTERNAL on purpose: renaming a parameter key breaks any exposed
    // parameter declaration bound to it, and a graph cannot reach one. Call
    // `network::rename_custom_port` instead — it hands back the `KeyRename`
    // the document commit owes `exposed::apply::follow_key_rename`.
    .reorder_ports(node_id, PortSide, &[String])   // the new order, by port name
    // Must be a permutation of the side's current names. Raw on inputs: the
    // variadic group's contiguity is the caller's to preserve.
    .set_params(node_id, &[Parameter]) // set values + follow their port types
    // A parameter whose ACCEPTANCE SET changes cannot keep its exposed port:
    // the port is re-created with the new set and its incoming edges are
    // dropped (a Scalar source cannot drive a VEC3 port). An unchanged set
    // keeps the port and its edges, so `vec4` <-> `color` costs nothing.
    // One call = one consistent graph, so the caller's
    // Document commit stays one undo step. Pair it with
    // `registry::builtin::dependent_param_updates(node, &changed)`, which
    // returns the updates a change forces — today only `attribute.set`'s
    // `value`, reshaped when its `type` changes.
    .set_params_and_output_types(node_id, &[Parameter], &[PortRetype])
    // The same, plus the OUTPUT ports those values decide. PortRetype
    // { port, data_type }: the port keeps its slot (no Edge::source_port and
    // no ChannelSource::NodeOutput binding moves) and the edges the new type
    // cannot travel are dropped by the same rule
    // `network::set_custom_port_type` uses — an edge whose other end accepts
    // the new type is KEPT. A retype to the type already declared, or one
    // naming a port the node does not have, costs nothing.
    // A separate entry point rather than a fourth argument on `set_params`
    // because only a caller holding the document can resolve such a type:
    // `layer.ref`'s output carries what the referenced port carries, and that
    // port lives in ANOTHER LAYER's network, which a `Graph` cannot see.
    // Pair it with `registry::builtin::dependent_port_updates(node, &changed,
    // Option<&Composition>)` — today only `layer.ref`, whose output follows
    // `port` AND `layer` (the same port name can carry something else on
    // another layer). An unresolvable reference (no layer picked, a layer the
    // composition does not hold, no `net.out`, an absent port, no `comp`)
    // retypes NOTHING: falling back to the default would drop every edge the
    // output feeds the moment a reference broke mid-edit.
graph.replace_node(Arc<Node>) -> Graph                // parameter edits
node.param_port_index(key) / node.supports_param_ports()
PortSide::{Input, Output}   // which port list a name-keyed edit means
node.is_bypassable()   // EVERY output port has a type-matching non-param input
    // NodeMetadata.bypassed (serde(default), persisted): evaluator pass-through
param_value.port_data_type()       // PRINCIPAL type: port colour, nominal type
    // Float/Int/Bool/Channel→SCALAR, Channel2→VEC2, Channel3→VEC3,
    // Channel4→COLOR; String/PathPoints/Curve→None
param_value.port_accepted_types()  // ACCEPTANCE set, principal type first
    // Same as above except Channel4→[COLOR, VEC4]: the two are readings
    // of the same four floats, so `vector.construct.vec4` can drive a
    // 4-component parameter. Use this to decide whether a connection is
    // legal and whether a value change invalidates a port; use
    // `port_data_type()` only where one type has to stand for the value.
    // `expose_param_port` writes this set into `InputPort.accepted_types`,
    // and load-time `normalize_param_ports` re-derives it so an older
    // project accepts what an identical new one does.
graph.node(id) / .nodes() / .edges() / .inputs_of(id) / .outputs_of(id)
graph.topological_sort() -> Result<Vec<NodeId>, GraphError>
node.parameter_sources() -> Vec<(NodeId, OutputPortIndex)>
    // The `ChannelSource::NodeOutput` pulls a node's parameters make. Real
    // dependencies that the edge list does NOT carry — include them in any
    // "what does a change here reach" walk.
graph.downstream_adjacency() -> HashMap<NodeId, Vec<NodeId>>
    // One pass, spanning edges AND parameter_sources. For flooding from
    // several seeds without re-walking the graph per seed.
graph.find_nested_node(id) -> Option<&Arc<Node>>     // this graph OR any
graph.replace_nested_node(Arc<Node>) -> Option<Graph>  // subnet inside it
    // `node` / `replace_node` see ONE graph. These walk the subnet hierarchy,
    // which a NodeId can address on its own because ids are globally unique
    // (REQ-LAYER-009). `replace_nested_node` re-wraps only the owning chain
    // and does NOT re-derive pins — it cannot move one. A caller editing an
    // inner In / Out PORT goes through `network::*_custom_port` and
    // `document::replace_network` instead.
graph.duplicate_with_fresh_ids() -> (Graph, HashMap<NodeId, NodeId>)
Graph::duplicate_nodes_with_fresh_ids(iter of &Node)
    -> (Vec<Node>, HashMap<NodeId, NodeId>)   // copies in the given order
    // The clipboard holds NODES, not a graph, and a subnet node clones its
    // inner `Arc<Graph>` wholesale — so a copy made by hand keeps the inner
    // ids and the original and the copy then share one `Evaluator` processor
    // entry. Both entry points run the same recursion over the same
    // hierarchy; do NOT mint ids per node beside them. The map covers every
    // depth, so the caller re-points its own edges through it.
graph.ptr_eq(&other) -> bool          // O(1) structural-sharing check
    // true PROVES identical content (same persistent-map roots), so a
    // derived index may be reused; false is inconclusive. Lets a caller
    // cache a graph-derived index across frames without hashing.
// Graph is serde-capable: id-sorted {nodes, edges} lists, re-validated
// through Graph::from_parts on load (nested subnet graphs included).
```

### `eval` — Hybrid Pull + Dirty Notification (scoped, REQ-LAYER-007)

```rust
EvalContext::new(frame: u64, fps: FrameRate, resolution: (u32, u32))
    // fields: ctx.frame, ctx.time, ctx.fps, ctx.resolution,
    //         ctx.comp_resolution, ctx.min_precision, ctx.quality
    .with_comp_resolution((u32, u32))   // geometry coordinate basis
    .with_min_precision(Precision)      // lowest storage precision accepted
    .with_quality(Quality)              // sample-count stage; viewer opts down
ctx.sample_frame() -> f64               // continuous comp frame position

TimeKey::from_frame_position(frames: f64) -> TimeKey  // the only rounding site
TimeKey::SUBFRAME_SCALE: f64 = 4096.0   // ticks per frame
TimeKey::TIMELESS                       // key of a time-independent value
enum Precision { U8, F16, F32 }         // ordered; F32 is the default
enum Quality { Preview, Final }         // equality only, no order; Final is
                                        // the default, so a path that never
                                        // mentions quality cannot ship a
                                        // preview-grade picture. Orthogonal to
                                        // ViewerResolution: that scales the
                                        // buffer, this counts samples

trait NodeProcessor: Send + Sync {
    fn process(
        &self,
        node: &Node,                              // ports/metadata/type_key
        ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],     // per-input-port slots; None = unconnected
        params: &ResolvedParams,                  // per-frame values
            // f32_or / i32_or / bool_or / str_or / vec2_or / vec3_or / vec4_or,
            // plus path_points(key) and curve(key) for the structural kinds
            // (ResolvedValue::{PathPoints, Curve} pass through unresolved)
        scope: &mut dyn EvalScope,                // nested evaluation / document access
    ) -> anyhow::Result<Arc<dyn NodeData>>;

    fn is_time_dependent(&self) -> bool { false }
    fn pulls_inputs_itself(&self) -> bool { false }    // true = the evaluator does
        // not pull the ordinary (non-param) inputs; the processor calls
        // scope.evaluate_input_at (time nodes). Slots arrive as None
    fn rebuild_on_node_change(&self) -> bool { true }  // false = construction
        // captured nothing off the node, so a node change only needs
        // Evaluator::invalidate_node (the GPU processors override it)
}

trait EvalScope {                                 // implemented by Evaluator
    fn evaluate_sub(&mut self, segment: PathSegment, graph: &Graph,
        output: NodeId, ctx: &EvalContext,
        bindings: Bindings) -> Result<Arc<dyn NodeData>, EvalError>;
        // Bindings = values + an optional Rebind (how to produce them at another
        // frame). Bindings::new(vec) / Vec.into() = plain values;
        // Bindings::rebindable(vec, Arc<dyn Rebind>) = re-pullable. Call inside process
    fn evaluate_time_shifted(&mut self, shift_node: NodeId, frame: u64, graph: &Graph,
        upstream: NodeId, ctx: &EvalContext) -> Result<Arc<dyn NodeData>, EvalError>;
        // `upstream` at `frame` as TimeShift(shift_node, frame): own cache entries.
        // The scope's bindings are read AT `frame` (bindings_at), not carried over
    fn evaluate_input_at(&mut self, node: &Node, port: usize, frame: u64,
        ctx: &EvalContext) -> Result<Option<Arc<dyn NodeData>>, EvalError>;
        // the same for "what is wired into my input `port`" (None = unwired); the
        // scope resolves the edge, a processor holds no Graph. Only inside process
    fn sim_state(&mut self, node: &Node, ctx: &EvalContext,
        stepper: &dyn SimStepper) -> Result<SimState, EvalError>;
        // the state of a stateful node at ctx.frame, filling its track; only
        // StatefulAdapter calls it. The default refuses (no sim cache)
    fn bindings(&self) -> &[(String, Arc<dyn NodeData>)];   // as of the entry frame
    fn bindings_at(&mut self, at: &EvalContext) -> Result<Bindings, EvalError>;
        // the same scope's bindings for `at`: a Rebind re-pulls them in the scope
        // that produced them (stacks cut back to its Anchor), cached under
        // TimeShift(producer, frame); without a Rebind the values carry over
    fn process_args_at(&mut self, at: &EvalContext) -> Result<ProcessArgs, EvalError>;
        // the node being processed: Arc<Node> + inputs + ResolvedParams for `at`.
        // What a Rebind::rebind calls; default refuses
    fn document(&self) -> Option<Arc<Document>>;
    fn path(&self) -> &[PathSegment];   // current ownership path (layer.ref
                                        // finds its enclosing layer here)
}

trait Rebind: Send + Sync {                       // implemented by the scope's producer
    fn rebind(&self, scope: &mut dyn EvalScope, at: &EvalContext)
        -> Result<BindingValues, EvalError>;
        // `at` is in the INNER scope's time (a layer network maps it back to comp
        // time itself). Build the values with the same fn process used. The four
        // producers: SubnetPins (subnet.rs), PieceAt (iterate.rs), LowerStack
        // (comp/mod.rs, adjustment `source`); layer.ref binds nothing
}

// Stateful nodes (REQ-CORE-011, ravel-core/src/eval/sim.rs): a value that is
// a function of the previous frame's. Register with `stateful_processor(p)`,
// never `Arc::new(p)` — the adapter is a NodeProcessor and downstream cannot
// tell the difference.
trait StatefulProcessor: Send + Sync + 'static {
    type State: Send + Sync + 'static;
    fn initial(&self, ctx: &EvalContext, inputs: &SimInputs) -> Self::State;
    fn step(&self, prev: &Self::State, ctx: &EvalContext, inputs: &SimInputs) -> Self::State;
    fn output(&self, state: &Self::State) -> Arc<dyn NodeData>;
    fn byte_size(&self, state: &Self::State) -> u64 { size_of::<Self::State>() as u64 }
}
SimInputs { node: &Node, inputs: &[Option<Arc<dyn NodeData>>], params: &ResolvedParams }
    // all three are the values AT THE FRAME BEING STEPPED, not the requested
    // one. step may read only ctx.frame / ctx.fps, prev and these (no clock,
    // no rand; no resolution or quality — they are not part of a track's premise)
stateful_processor(p) -> Arc<dyn NodeProcessor>
Evaluator
    .sim_cached_frames(&[PathSegment], NodeId) -> Option<Range<u64>>  // frames the
        // track COVERS; .sim_stored_states(..) = how many it stores (it thins to
        // checkpoints past its share; a thinned frame re-steps < stride frames)
        // Keyed by the scope minus TimeShift segments
    .sim_track_count() -> usize
    .set_sim_provisional(Option<u64>)   // jumps longer than N answer with the
        // last held state; must be followed by settle_provisional()
    .has_provisional_sim() / .settle_provisional()
    .set_sim_cancel(Option<CancelCheck>)  // a fill gives way between frames
    // A track is dropped when its upstream premise hash changes (checked on
    // every pull; the hash also covers what the upstream reads outside its scope:
    // a net.in's producing scope, layer.ref targets, shell readers; and per-node invalidation epochs, bumped by invalidate_node / register), by invalidate_all / reset (and the node's own track by invalidate_node), and — for a
    // deleted node or layer — by set_document. A sim downstream of a sim is
    // an EvalError::ProcessFailed.

enum PathSegment { Layer(CompId, LayerId), Subnet(NodeId), Comp(CompId) }

Evaluator::new()                                // unbounded cache (tests, examples)
Evaluator::with_budget(SharedCacheBudget)       // cache bounded + LRU-evicted
    .reset()                                    // drop all state, KEEP the budget
                                                // (what a structural resync uses)
    .cache_stats() -> EvalCacheStats            // hits, misses_by_reason, entries,
                                                // bytes_by_tier; readable in release
    .reset_cache_stats()                        // "measure from here"
trait ProcessorRegistry { register / processor / invalidate_node }
    // implemented by Evaluator and by runtime::ProcessorSync, so
    // registration helpers take `&mut impl ProcessorRegistry`
    .register(node_id, Arc<dyn NodeProcessor>)  // also invalidates the node
    .processor(node_id) -> Option<&Arc<dyn NodeProcessor>>
    .invalidate_node(node_id)                   // register's invalidation alone,
                                                // keeping the registration
    .evaluate(&graph, node_id, &ctx) -> Result<..>    // pulls upstream only
    .evaluate_at(&[segments], &graph, node_id, &ctx)  // seeded ownership path
    .mark_dirty(&graph, node_id) / .mark_dirty_at(&graph, &[segments], node_id)
    .is_dirty(id) / .invalidate_all() / .invalidate_scope(&[segments])
    .set_document(Arc<Document>)                // required by comp.network / Layer Ref
    .invalidate_shell_readers(&[ShellScope])    // drops the layer scopes whose
        // networks hold a node reading shell fields off the Document. Called by
        // the worker for an InvalidationHint::Shell, AFTER set_document (which
        // removes store entries). The reader types are eval.rs's private
        // SHELL_READER_TYPE_KEYS — `layer.info` and `comp.info`; a type not
        // listed there reads a stale shell. A reader is dropped when a scope
        // names the composition it SITS IN, or — comp.info only, the one type
        // that can point outside its own — when its `comp` parameter names a
        // scope's composition. That target is read only after the type key
        // matches, so a network with no reader costs one string compare per
        // node, subnets included
    .set_read_ahead(Option<CancelCheck>)        // CACHE-9; Some = this pull is
        // read-ahead: node results reserve at the speculative rank, and the
        // check is asked before EVERY process(); true ends the pull with
        // EvalError::Cancelled. Values already computed stay cached — each is
        // complete — so only the answer is lost. None = ordinary evaluation
    .take_timings() -> Vec<(NodeId, Duration)>  // process() durations of the last pull
CancelCheck = Arc<dyn Fn() -> bool + Send + Sync>
```

Evaluation rejects a pull branch deeper than `MAX_EVALUATION_DEPTH` (256) with
`EvalError::DepthLimitExceeded`. A thread that runs an `Evaluator` must be
spawned with `EVAL_THREAD_STACK_SIZE` (16 MiB; the `EvalService` and
`RenderQueue` workers are) — the depth limit only holds if that depth fits
the stack. Persisted documents reject subnet nesting
deeper than `MAX_SUBNET_DEPTH` (16) — on the save path as well as before
recursive load normalization, because a document that writes must read back
(`RON_RECURSION_LIMIT`; see `docs/dev/persistence.md`).

Cache/dirty are keyed by ownership path + NodeId; animated (keyframed or
node-output-bound) parameters make a node time-varying automatically.
Multi-output nodes yield a `PortRecord` indexed by the edge's `source_port`.

Cached values, dirty flags, per-tier byte totals and a `NodeId → paths`
reverse index live behind one private module, so no code path can update one
and forget another. The index is what makes `register()` / `invalidate_node`
cost the node's own paths instead of a walk over the whole cache
(MED-CORE-07). With a budget attached, each entry holds a `Reservation`;
exceeding a tier evicts least-recently-used first, GPU-resident values being
charged to `Tier::Vram` and everything else to `Tier::Ram`. Without one the
cache is unbounded, exactly as before `CACHE-3`.

`cache_stats()` counts every node pull exactly once, hits and misses alike,
with the miss classified by `CacheMiss` (`dirty`, `input_fresh`,
`params_fresh`, `bypass_toggled`, `resolution_changed`, `fps_changed`,
`frame_advanced`, `quality_changed`, `precision_insufficient`,
`bindings_changed`, `expression_changed`, `no_entry`).
It is compiled into release builds so a "the cache stopped working"
regression can be asserted in CI rather than timed.

A cached value additionally carries the identity it is specific to: the
quantised position (`TimeKey`, `TimeKey::TIMELESS` for a time-independent
node), `resolution`, `comp_resolution`, `fps`, `min_precision`, `quality` and
the bypass flag. Every axis is matched by equality except precision, which is
matched by order — a stored value at or above the requested floor is served
verbatim, never converted, and a lower one misses with
`precision_insufficient`. `quality` is equality in both directions and never
downgrades: a `Preview` entry cannot answer a `Final` request, and a `Final`
entry cannot answer a `Preview` one either, because differing sample counts
make different images rather than two grades of one. Two
positions inside one 1/4096-frame tick are the same request, so sub-frame
pulls within a frame (motion blur, time remapping) re-evaluate while integer
frame stepping behaves exactly as before. Constant parameters are cloned only
when the node is actually processed; a cache hit resolves nothing but the
channel-backed parameters it needs to detect a fresh source.

Scope bindings are *not* part of that identity — they are values, not
context. A scope re-entered with a different `Arc` bound to a name drops only
the cached values that name's interface output port feeds (the reach is
computed once per scope and reused while the network's `Graph` is the same
object), and the interface node recomputes with `bindings_changed`, reporting
freshness **per output port**. An adjustment layer's re-composited `source`
therefore no longer invalidates the layer's static generators or the
consumers of `t` / `base_geometry`. A bound name that matches no interface
output port cannot be traced and conservatively drops the whole scope.

Bypass (`NodeMetadata.bypassed`): the evaluator skips `process` and yields,
per output port, the value of the first connected non-param input port that
accepts the port's data type — single-output nodes yield it directly,
multi-output nodes a `PortRecord` in output-port order. Only the used inputs
are pulled (their freshness drives cache validity); unused inputs, parameter
resolution, and the processor are never touched, so a failing unused input
or NodeOutput-bound parameter source cannot fail the bypass. A node with no
type-matching connected input for some output port is processed normally —
bypass is ignored, never an error (`is_bypassable` therefore requires every
output port to match). The flag is part of cache validity, so toggling it
(a `Graph::replace_node` metadata edit) recomputes the node even without
explicit invalidation.

### `animation`

```rust
KeyframeCurve::new(); curve.insert(frame, value, Interpolation::Linear);
curve.sample(frame: f64) -> f32   // keyframes sit on integer frames,
    // sampling is continuous: sub-frame contexts (motion blur, time
    // remapping) interpolate instead of repeating the frame's value.
    // Step segments are half-open: [left.frame, right.frame).
AnimationChannel::keyframes(curve) | ChannelSource::Constant(v)
channel.evaluate(frame: f64, &ctx) -> f32   // frame is layer-local
    // Derive it with ctx.sample_frame() (continuous comp frame) and
    // Layer::local_frame_continuous; the u64 Layer::local_frame stays for
    // keyframe display and keyframe writes.
ChannelSource::Expression(ParameterExpression::new("100 * sin(frame * 0.25)"))
    // Compiles on construction and on deserialization; only the source text
    // is persisted. .source() / .program() / .error() / .is_time_varying().
    // Evaluates through crate::expression; a source that does not compile and
    // a non-finite result both yield ChannelSource::DEFAULT_VALUE.
// ChannelSource::AudioReactive is still a placeholder.
// ChannelSource::NodeOutput(node, port) resolves inside the evaluator
// (parameter bindings only, same graph/scope).
// ParameterValue::{Channel, Channel2, Channel3, Channel4, IntChannel} put
// channels on node parameters (REQ-LAYER-004). IntChannel carries the same
// f32 channel and rounds on read, so the curve editor and the keyframe model
// see a float curve and the processor sees an i32.
// ParameterValue::StringSteps is the exception: animation::StepCurve<String>,
// not a channel. sample(frame) -> &T answers with the last key at or before
// the frame (before the first key: the first key; no keys: the default), and
// the processor still reads it with str_or.
```

### `expression`

Spelling and semantics are fixed by
[`specifications/expression-language.md`](specifications/expression-language.md);
this is the map of the types.

```rust
expression::compile(source: &str, &Scope) -> Result<Program, ExpressionError>
Scope::parameter_context()   // frame time fps res.* comp.*        (`@` refused)
Scope::field_context()       // …plus elem.count and `@attribute`
expression::parameter_values(frame: f64, &ctx) -> [f64; N]
expression::field_values(frame, &ctx, FieldContext { element_count })
    // Both fill the slice by walking the same &[&str] the Scope was built
    // from. Never hand-index a slot: the order is the contract.
program.evaluate(&variables) -> f64            // binds no attributes
program.evaluate_with(&variables, &attributes) // one value per attribute_refs()
program.attribute_refs() -> &[AttributeRef]    // name + component chain
program.reads_attributes() / .is_empty() / .as_constant() / .byte_size()
program.dependencies().variables() / .attributes()
program.dependencies().references_time_axis()
    // `frame` and `time` are ONE axis. This is the only predicate a caller
    // may use to decide time dependence; testing for `frame` alone caches a
    // moving picture under TimeKey::TIMELESS.
ExpressionError { kind, span, line, column }   // Display already says where.
    // Editor text, not a locale key: it quotes what the author typed.
expression::highlight_tokens(source) -> Vec<(Span, TokenClass)>
    // Editor colouring. Never stops on a broken source; every byte is in
    // exactly one run (whitespace included); an unknown char or bad number is
    // TokenClass::Error. Same scanning rules as the compiler's lexer. No
    // comment class: the language has no comments.
expression::vocabulary(&Scope) -> Vocabulary
    // { functions (name + Arity), constants, variables, attributes } for
    // completion. Dotted variables (`res.width`) stay whole. The MCP edit text
    // is checked against vocabulary(&Scope::parameter_context()) by a test.
```

Editing helpers, in `ravel-ui` so the Properties panel stays testable headless
(`ravel_ui::properties::expression`):

```rust
channel_count(&ParameterValue) -> Option<usize>
component_expression(&ParameterValue, component) -> Option<&ParameterExpression>
has_expression(&ParameterValue) -> bool                 // row badge
attach(&ParameterValue, frame, &ctx) -> Option<ParameterValue>
    // seeds every component with its current value as a literal, so
    // attaching does not move the picture
set_source(&ParameterValue, component, source) -> Option<ParameterValue>
    // stores the source WHETHER OR NOT IT COMPILES
compile_error(source) -> Option<String>                // draft message
compile_diagnostic(source) -> Option<(String, Span)>   // + the compiler's own byte span
detach(&ParameterValue, frame, &ctx) -> Option<ParameterValue>
    // freezes each driven component; leaves the others' keyframes alone
```

### `param_curve` — scalar transfer curves

```rust
CurveParam::identity()                      // 0→0, 1→1, linear (the default)
CurveParam::linear([(x, y), ..])            // linear points, sorted on the way in
CurveParam::from_points([CurvePoint, ..])   // full control, sorted on the way in
CurvePoint::new(x, y, Interpolation).with_tangents(in, out)
curve.evaluate(x: f32) -> f32
curve.points() / .len() / .is_empty()
curve.insert_point(CurvePoint) / .remove_point(x) / .move_point(from_x, to_x, y)
```

Same interpolation modes, tangent convention and segment rules as
`KeyframeCurve` (both go through `animation::interpolation::{linear_at,
bezier_at}`); the axis is an arbitrary `f32` input rather than an integer
frame. **Out of `[first.x, last.x]` the curve clamps** to the end outputs, and
an **empty curve is the identity** (`evaluate(x) == x`) so a remap with no
points cannot erase its input. Repeat / extrapolate belong to the node that
reads the curve, not to the type.

Points are **sorted by input, unique, and finite** — `evaluate` and the CRUD
methods binary-search them. Every entry point enforces that, **including
`Deserialize`**, which is hand-written for exactly this reason: it drops
non-finite points (`CurvePoint::is_finite`), sorts the rest, and collapses a
repeated input to the **last** point, so a hand-edited `.ravprj` yields a
defined curve instead of silently wrong samples. `insert_point` and the v5 → v6
upgrade collapse a repeat the same way.

Consumed through `ParameterValue::Curve` (`field.curve_remap` today) and read
in a processor with `params.curve(key)`. Properties renders it as a
`PropertyField::Curve` row — a thumbnail that expands
`widgets::param_curve_editor` inline.

### `param_ramp` — colour ramps

```rust
RampParam::black_to_white()                 // 0 → black, 1 → white (the default)
RampParam::linear([(position, Color), ..])  // linear stops, sorted on the way in
RampParam::new([RampStop, ..], RampInterpolation)
RampStop::new(position, Color)
ramp.with_interpolation(RampInterpolation::{Linear, Smooth, Constant})
ramp.evaluate(position: f32) -> Color
ramp.stops() / .len() / .interpolation()
ramp.insert_stop(RampStop) / .remove_stop(position) / .move_stop(from, to)
ramp.set_stop_color(position, Color) / .set_interpolation(RampInterpolation)
```

The same shape of type as `CurveParam`, and for the same reasons: stops are
**sorted by position, unique, and finite**, enforced by every constructor and
by a hand-written `Deserialize` that drops non-finite stops, sorts the rest and
collapses a repeated position to the **last** one. Outside
`[first.position, last.position]` the ramp **clamps** to the end colours.

Two differences from a curve. Interpolation is a property of the **whole ramp**
(a ramp has no tangents), and a ramp is **never empty**: an empty curve is the
identity, which is a meaningful answer, but an empty ramp has no colour to
give, so every path that would produce one falls back to `black_to_white()`.
`Constant` holds the left stop's colour until the next stop, making the ramp a
set of hard bands.

`remove_stop` is where "never empty" is enforced from the mutating side: it
refuses the **last** stop and answers `None`, so a one-stop ramp (one flat
colour) is the floor rather than an empty one. `insert_stop`, `move_stop` and
`set_stop_color` refuse non-finite input for the same reason `Deserialize`
drops it.

Consumed through `ParameterValue::Ramp` (`field.ramp` in the field domain,
`color.ramp` in the value domain) and read in a
processor with `params.ramp(key)`. Properties renders it as a
`PropertyField::Ramp` row — a gradient band that expands
`widgets::param_ramp_editor` inline, the same shape a curve row has.

### `edit` — Typed edit operations

`ravel_core::edit` (`docs/implementation/M8-platform/edit-operations.md`). A closed,
serde-serializable `EditOp` applied to a `Document` without a UI; the pure
transforms it is built from (`NetworkPath`, `CompositionSettings`,
`add_composition`, `add_layer_from_template`, …) live in `edit::document` and
`ravel-ui::document` re-exports them.

```rust
// Operations so far: AddComposition / RemoveComposition / AddLayer / RemoveLayer,
// and in a network (`path: NetworkRef` = `NetworkPath` whose parts may be aliases;
// `NetworkPath::into()`; subnets included): AddNode / RemoveNode /
// Connect / Disconnect / SetParameter. AddNode takes `params` (written with
// SetParameter's rules, after creation).
// JSON: {"op":"add_layer","comp":"shot","template":"solid","as":"bg"}
// (a number is an id, a string an alias defined earlier in the same batch).
// {"op":"add_node","path":{"comp":"shot","layer":"bg"},"type_key":"shape.rect"}
// (`path` parts take aliases too, so one batch can create a layer and fill it).
// {"op":"connect","path":{..},"from":{"node":"n","port":0},"to":{"node":5,"port":"geometry"}}
// (a port is a number or a name; Connect checks port numbers and types, replaces
// an edge on the input and keeps one free variadic slot).
// {"op":"set_parameter","path":{..},"node":"n","key":"width","value":{"type":"float","value":2.0}}
// (`ParamInput`: float / int / bool / string / color / vector / curve / ramp, adjacently
// tagged because a bare number cannot tell an int from a float; it is also the UI's
// `ravel_ui::properties::PropertyValue`). The value is clamped by the registry range;
// an animated parameter is keyed at `EditContext::local_frame` and is
// `AnimatedParameter` without one; `attribute.set`'s `value` and `layer.ref`'s
// output port follow in the same step. A parameter driven by an expression, a node
// output or a blend is `DrivenParameter` ("driven-parameter") unless
// `EditContext::allow_driven_overwrite` (only the Properties scrub sets it).
// Animation: SetKeyframes / ClearAnimation take a `ChannelTarget` (`Parameter {path, node, key}`
// or `Shell {comp, layer, property: ShellProperty}`, flattened into the op's JSON), a `component`
// and, for SetKeyframes, `keys: [KeyInput {frame (COMPOSITION frame), value, interpolation}]`;
// SetLayer sets only the fields it is given (`parent: null` clears). Refusals: driven-parameter,
// animated-parameter (a constant on an animated shell channel), key-before-layer-start,
// invalid-keyframes, unknown-channel, invalid-layer-edit.
// {"op":"set_keyframes","comp":"c","layer":"l","property":"opacity","keys":[{"frame":0,"value":0,"interpolation":"linear"}]}
// SetExpression {target, component, expression: String}: the source goes through
// `ParameterExpression::new` (the evaluator's compile) and a source that does not
// compile is `InvalidExpression {line, column, message}` ("expression-error"), unlike
// the Properties panel, which stores it; replaces constant / keys / expression,
// `driven-parameter` on a node-output or blend channel.
// {"op":"set_expression","comp":"c","layer":"l","property":"rotation","expression":"frame * 2"}
edit::apply(&Document, &EditOp, &EditContext) -> Result<Applied, EditError>
edit::apply_batch(&Document, &[EditOp], &EditContext) -> Result<Applied, BatchError>
Applied { document, created: Vec<Created>, aliases: BTreeMap<String, Created> }
EditError::code() -> &'static str   // "layer-locked", "unknown-alias", ...
```

The input document is never touched, so a refused operation changes nothing; a
batch is all-or-nothing and `BatchError::index` names the failing operation.
Committing the result (one `commit_document` = one undo step) is the caller's;
the host entry is `ProjectState::commit_edit_ops(&[EditOp], cx) -> Result<Applied,
BatchError>` (`apply_batch` + one commit, nothing recorded when the document is
unchanged), and `edit_ops_skipping_refused` for a selection-wide write where one
refusal must not stop the rest (this one allows overwriting a driven parameter, as the scrub does). How to add an operation: `docs/dev/add-edit-operation.md`.
`edit::network` holds the graph-level wiring (`connect_edge_and_update_variadic_inputs`,
`remove_edge_and_compact`, `remove_node_and_compact`) for a caller wiring a network
it has not committed yet; `edit::apply` runs the same functions.
`edit::param` holds the parameter write rules: `set_parameter(Graph, NodeId, key,
&ParamInput, &EditContext, Option<&Composition>)` for a graph in hand, and the pure
`edited_param_value` / `edited_channel` / `edited_vector_param` / `edited_{float,int,string}_param`
the Viewer gizmos call for a gesture write (they fall back to a constant when an
animated parameter has no frame; the layer entry point refuses instead).
`ravel_core::animation::curve::set_curve_value` (re-exported by `ravel_ui::keyframes`)
writes a key keeping the interpolation of an existing one; `set_curve_interpolation` (same module, re-exported
the same way) switches a key's mode and seeds default bezier handles. `Layer::shell_channel_mut(ShellProperty, n)`,
`ParameterValue::channel_mut(n)` and `Layer::key_frame_for_comp` resolve a channel / a comp frame for the Timeline and the edit layer alike.

### `exposed` — Exposed parameter declarations (REQ-PROJ-006)

`ravel_core::exposed`. A project's **external parameter contract**: what a CLI
render, a template instantiation or a network interface may set by name,
without knowing the network behind it. Persisted on `Document`
(`.ravprj` v7).

```rust
ExposedParameter::new(name, ExposedType, ExposedValue, ExposedBinding)
    -> Result<_, ExposedParameterError>          // checks the default's type
ExposedParameter::inferred(name, ExposedValue, ExposedBinding)  // type from value
    .with_description(text)
declaration.name() / .value_type() / .default_value() / .description() / .binding()

ExposedBinding::new(NodeId, key)                 // node id + parameter key
ExposedType::{Float, Int, Bool, String, Vec2, Vec3, Vec4, Color, Media}
ExposedValue::{Float, Int, Bool, String, Vec2, Vec3, Vec4, Color, Media(AssetPath)}

ExposedParameters::{new, from_declarations([..]), insert(decl), get(name),
                    contains(name), iter, len, is_empty}

// Editing (EXPO-5). The uniqueness invariant lives here, not in the panel.
ExposedParameters::remove(name)             -> Option<ExposedParameter>
ExposedParameters::rename(from, to)         -> Result<(), ExposedParameterError>
    // trims `to`; EmptyName on blank, DuplicateName on a taken name (the set
    // is left unchanged — a colliding rename is REFUSED, never disambiguated),
    // UnknownName when `from` is not declared. Renaming to its own name is Ok.
ExposedParameters::set_description(name, text) -> Result<(), _>
ExposedParameters::shift(name, offset: i32) -> Result<bool, _>   // clamped
    // Ok(false) when nothing moved, so a no-op records no undo step.
ExposedParameters::position(name)           -> Option<usize>
ExposedParameters::bound_to(NodeId, key)    -> Option<&ExposedParameter>
    // "is this parameter already exposed?" — what a parameter row asks.
```

Three invariants, enforced by the constructors **and** by `Deserialize`: names
are unique (and stored trimmed, so whitespace cannot split one contract in
two), a declaration's default is a value of its declared type, and the default
is finite (`ExposedValue::is_finite` — a `NaN` default is not equal to itself,
so it would break the round trip the contract depends on).
`ExposedParameter`'s `Deserialize` is strict (a violation is a serde error);
`ExposedParameters`' is lenient in the way the rest of `.ravprj` loading is —
it drops a blank-named, contradictory, non-finite or duplicate declaration
(first occurrence of a name wins) with a `tracing::warn!` and keeps the
project loadable. That leniency is **semantic only**: an entry that fails to
parse at all (missing field, unknown variant, truncation) still fails the whole
document load, because `Vec<StoredParameter>` cannot skip an element and
resynchronize. Declaration order is data (the presentation order), so the
persisted form is the sequence itself and is never sorted.

`ExposedValue` is deliberately **not** `ParameterValue`: only constant-shaped
values belong in an external contract, so animation channels, `PathPoints` and
`Curve` have no counterpart, and `Media` — which `ParameterValue` has no
variant for — carries an `AssetPath` that binds to a media node's `asset_id`.

```rust
// ravel_core::exposed::apply — resolving a binding and applying a value
resolve(&Document) -> Vec<BindingIssue>          // contract check, no writes
apply(Document, &HashMap<String, ExposedValue>, AssetContext)
    -> Result<Applied { document, issues }, ExposedApplyError>
follow_key_rename(Document, &KeyRename) -> Document   // the rename follow-up

AssetContext::{default(), rooted(&Path), new(Option<&Path>, &HashMap<..>)}
    // where a media reference resolves: project root + ${VAR} table
BindingIssue { name, node, key, reason: BindingIssueReason }
BindingIssueReason::{NodeMissing, ParameterMissing,
                     KindMismatch { declared, parameter_kind },
                     AnimatedComponents { components },
                     NotAMediaNode { type_key },
                     NotAnAssetReference { expected }}
ExposedApplyError::{Undeclared, TypeMismatch, NonFiniteValue,
                    MediaUnresolved, MediaNotFound, AssetIdTaken}
KeyRename { node, from, to }   // produced by network::rename_custom_port
```

Four rules the module is built on:

- **once, before evaluation.** `apply` edits a document and hands back a plain
  document; nothing resolves a declaration during evaluation, so a declaration
  can never enter a cache key it is not part of.
- **a declaration stands where the constant is.** Applying a value replaces the
  constant a channel holds and leaves every other `ChannelSource` alone, per
  component. Rendering a template does not delete the keyframes on the
  parameter it sets; the unapplied components come back as
  `AnimatedComponents` — **including on a partial write**, where the constant
  components take the value and the animated ones are still reported, so a
  half-applied declaration never lists as `resolved`.
- **only the supplied names are written.** A default is what a caller may
  assume when it passes nothing, not a value the document is reset to.
- **a broken binding is reported, never fatal.** A deleted node, a missing key
  or a retyped parameter yields a `BindingIssue`; the declaration survives
  (the contract is not silently narrowed) and the document still evaluates.
  The one thing followed rather than reported is a parameter key rename —
  `network::rename_custom_port` returns the `KeyRename` and the caller's
  Document commit applies it (`follow_key_rename`), so the rename reaches the
  graph and the declarations in one undo step.

```rust
// ravel_core::exposed::listing — what a headless caller reads first
ExposedListing::of(&Document) -> ExposedListing { parameters: Vec<_> }
ExposedListing::of_declarations(&ExposedParameters)   // no document, resolved: false
ExposedListingEntry { name, value_type, default, description, resolved }
```

```rust
// ravel_core::exposed::apply — the other half of "expose this parameter"
seed_value(&Document, &ExposedBinding, frame: u64) -> Option<ExposedValue>
```

`seed_value` is the **one** mapping between a `ParameterValue` and the value
space of the external contract: it picks the type the private `assign` that
`apply` writes through would accept, so a declaration built from a seed is one
`apply` takes rather than refuses. `Float`/`Int`/`Bool`/`String` seed the same
constant; `Channel` seeds `Float`; `Channel2`/`Channel3` seed `Vec2`/`Vec3`;
`Channel4` seeds `Color` (what a four-channel parameter is presented as); a
media node's `asset_id` seeds `Media` with the asset table's current path.
`None` means the parameter has no place in a contract at all — node or key
gone, a `PathPoints`/`Curve`, or a media node naming an asset the document does
not hold. **Do not write a second such mapping in a panel** — the two would
drift and the second would mint declarations `apply` refuses.

It is **not** the inverse of `assign`, and nothing should be built on the
assumption that it is: a component driven by keyframes or an expression can be
read and cannot be written, so a seed taken over one produces a declaration
that lands partially or not at all, which `resolve` reports as
`AnimatedComponents`. Such a component is sampled at `frame` — the value the
render produces there, `ChannelSource::DEFAULT_VALUE` for a source with no
value yet — so the declaration's default is a number the document chose rather
than an unconditional `0.0` a caller omitting `--param` would inherit. Callers
pass the frame the user is looking at; the properties panel passes the
playhead's layer-local frame.

The listing is **not** the persisted form, deliberately: it drops the binding
(the internal detail the declaration exists to hide) and writes values
natively rather than as tagged Rust variants, so the JSON a CLI prints is
stable against changes to `ExposedValue`'s representation. `type` is spelled
the way `ExposedType`'s `Display` spells it — the spelling a caller types.
An entry whose binding no longer lands is listed with `resolved: false`
rather than hidden: "no such name" and "the project behind that name is
broken" are different answers. `ravel-project` loads a `.ravprj` without
`gpui`, so archive → `Document` → listing → JSON is a GUI-free path.

A **media** declaration is the one value that is not a parameter value: it
registers a `MediaAssetEntry` for the caller's `AssetPath`, stamped with
`exposed_owner: Some(<name>)` and named `exposed:<name>`, and points the bound
media node's `asset_id` at the `AssetId` minted for it, in one document.
**`exposed_owner` is the claim; the name is only a label**: re-applying the
same value finds the entry by owner and reuses its id — that is what makes the
call idempotent — while a name the user edited in the MediaBin survives the
re-apply, and an unrelated asset renamed to `exposed:<name>` is never taken
over. An entry the bound node no longer references is refused
(`AssetIdTaken`), and two entries claiming one declaration — which only a
hand-edited document can hold — are refused as `AssetOwnerAmbiguous` rather
than resolved by a coin toss. The path resolves through `AssetPath::resolve`
(absolute / `./relative` / `${VAR}`, REQ-PROJ-005) and **must exist** — an
absent file is `MediaNotFound` before anything is written, never a silently
blank render. The binding must name a `media` node **and its `asset_id` parameter**
(`NotAMediaNode` / `NotAnAssetReference` otherwise). Being a string is not
enough: an asset id written into some other string parameter — on a media node
or not — would report a swap the processor never reads, leaving the picture
unchanged and that parameter corrupt. The entry is written only when that name
is free or when the bound node already references the entry holding it
(re-application); anything else is `AssetIdTaken`, because reusing it would
swap the media under every other node and audio source reading that entry. A swap
changes the reference and nothing else — no composition resize, no duration
change, no metadata carried over (probing needs a decoder `ravel-core` does not
have), and an image **sequence** is not declarable because its `AssetKind`
fields come from the import probe.

### `subgraph_template` — Reusable subnets (REQ-PLUGIN-005 (2), EXPO-6)

`ravel_core::subgraph_template`. A subnet's inner graph plus the exposed
parameters it publishes — Ravel's HDA / Gizmo / Node Group. Persisted by
`ravel_project::subgraph_template` (see below); **no `.ravprj` change**, because
an instantiated template's declarations go into the v7
`Document.exposed_parameters` like any other.

```rust
SubgraphTemplate::capture(name, &Graph, subnet_id, &ExposedParameters)
    -> Result<SubgraphTemplate, SubgraphTemplateError>
    // EmptyName / NotASubnet(id) / NoInnerGraph(id). Keeps only the
    // declarations bound INSIDE the subnet — the rest are the containing
    // project's contract, not the template's.
template.name() / .declarations() -> &ExposedParameters / .inner() -> &Graph

template.instantiate()
    -> Result<Instantiated { node: Node, declarations: ExposedParameters }, _>
    // Fresh ids via Graph::duplicate_with_fresh_ids (nested subnets and
    // node-output parameter bindings included), and the declarations' bindings
    // rewritten through the SAME map. The two belong in ONE document commit.
    // UnboundDeclaration { name, node } when a declaration binds a node the
    // inner graph does not hold (a hand-edited or stale file — capture cannot
    // make one). Keeping the id would NOT leave it unresolvable: a NodeId is a
    // bare integer, so it very plausibly names a live node of the document
    // being stamped into, and the declaration would drive that stranger.
    // NestingTooDeep { limit } when the inner graph nests subnets past the
    // DOCUMENT's MAX_SUBNET_DEPTH — same limit, same walk
    // (composition::subnet_depth_exceeds), because a template is a graph on
    // its way into a document.
template.check_nesting() -> Result<(), SubgraphTemplateError>
instantiated_ids(&Instantiated) -> HashSet<NodeId>

add_declarations(Document, ExposedParameters) -> (Document, Vec<(String, String)>)
    // Merge, suffixing a taken name to the first free `<name>_<n>` from 2 and
    // reporting every rename. Renaming lives HERE, not in
    // `ExposedParameters::insert`: a colliding rename the USER made is refused
    // (see `exposed`), but a second stamp of a template is not a naming
    // decision they expressed, and failing it would make templates single-use.
```

The declarations field is `ExposedParameters` itself — **not** a template-side
look-alike — so a template file's entries pass the same checked `Deserialize`
a `.ravprj`'s do, and an instantiated template's declarations are
indistinguishable to `ExposedListing`, to `apply` and to the editing UI. There
is no second validation path to keep in step because there is no second type.

`network::adopt_subnet_inner(&mut Node, Graph)` is the one way to attach an
inner graph: it derives the node's pins from the inner In/Out and promotes the
inner In's parameters. Setting `Node.subnet` directly leaves a node the outer
graph cannot wire.

```rust
// ravel_project::subgraph_template — the file half (*.ravtpl)
to_ron(&SubgraphTemplate) / from_ron(&str) -> Result<_, SubgraphTemplateFileError>
template_path(dir, name) -> Result<PathBuf, _>    // dir + ONE checked component
save_new(&SubgraphTemplate, dir, name)  -> Result<PathBuf, _>  // create_new
replace(&SubgraphTemplate, dir, name)   -> Result<PathBuf, _>  // atomic, must exist
load(&Path) -> Result<SubgraphTemplate, _>
load_dir(&Path) -> Result<Vec<SubgraphTemplate>, _>
    // file-name order; an unreadable file is SKIPPED with a warning, a symlink
    // is skipped rather than followed, and a missing directory is an empty
    // library, not an error.
templates_dir() -> Option<PathBuf>                // <config>/ravel/subgraph-templates
TEMPLATE_EXTENSION = "ravtpl" / TEMPLATES_DIR = "subgraph-templates"
```

A template is named, not pathed: `save_new` / `replace` take a *name*, build the
path themselves from the library directory plus one checked component, and own
the extension. A user-typed name is user input, and passing one through as a
`Path` is how `../../keep.ravprj` becomes a write. The two write calls are
separate because "save a new template" and "overwrite that one" are separate
intentions — a single `save` doing whichever applies turns a typo into a
destroyed template.

Nothing in `ravel-app` calls this yet: EXPO-6 is headless and the save / load
UI is REQ-PLUGIN-005's own work.

### `composition` — Layer-network model (v3, REQ-LAYER-001)

```rust
Layer::new(id, name, network: Graph) .with_time(start, in, out)
    // shell: start_frame (i64, negative allowed), solo/muted/locked,
    // transform (rotation in DEGREES), opacity, blend_mode, adjustment,
    // parent, audio: Option<AudioSource>, time_remap (source-frame channel for the
    // network only), track_matte: Option<TrackMatte{layer = SOURCE id, kind}> on the TARGET;
    // see Composition::track_matte_of / matte_sources / can_be_matte_of
    // LayerSource is REMOVED — kinds are creation templates (REQ-LAYER-008)
AudioSource::new(asset_id: AssetId, stream_index)   // AssetId::UNSET = no asset
    // gain defaults to a constant 1.0; fade frames default to 0;
    // audio_muted defaults to false. gain is sampled in layer-local frames.
    // stream_index is the CONTAINER stream index (what the decoder seeks by),
    // not the ordinal among the audio streams: see
    // AssetMetadata::first_audio_stream_index().
layer.has_frame_output() -> bool   // false = frameless layer (Null or Audio)

Composition::new(id, name, (w, h), FrameRate, duration).add_layer(layer)
Document::{with_composition, get_composition, changed_network_paths(&old)}
Document::{with_media_asset(AssetId, path), with_media_asset_entry(AssetId, entry),
           get_media_asset(AssetId), media_asset_id_by_name(&str) -> Option<AssetId>}
    // media_assets: MediaAssets (= im::HashMap<AssetId, MediaAssetEntry>) —
    // the evaluation-time asset table the media node's asset_id indexes.
    // The alias exists so a crate that cannot spell `im::HashMap` can hold
    // the map on its own and answer "did the asset list change?" with
    // `ptr_eq`, instead of retaining a whole Document snapshot for it.
    // Keyed by AssetId since v9; MediaAssetEntry::name carries the display
    // string that used to be the key. NOTHING references an asset by name, so
    // a name may repeat and be edited — which is why
    // media_asset_id_by_name returns None for an ambiguous match instead of
    // picking one. A reference whose AssetId is absent from the table is
    // OFFLINE, not an error: the media node yields a transparent frame.
    // composition::node_asset_reference(&Node) -> Option<AssetId> reads a
    // media node's reference through ParameterValue::identifier, so a value
    // that does not stand still names no asset here and none at evaluation
    // time either; MEDIA_ASSET_PARAM_KEY / MEDIA_TYPE_KEYS name the
    // parameter and the node types that carry it. AudioSource::asset_id is a
    // typed AssetId, so a v8 document's audio reference is resolved by
    // AssetId's own deserializer and needs no upgrade step.
Document::upgrade_asset_references(&LegacyAssetKeys)   // v8 -> v9 typed pass
    // Names each asset after the key it had, then repoints all three
    // reference systems (media node parameter, AudioSource, the node an
    // exposed declaration binds) at ids. A reference naming an asset the
    // table lacks becomes AssetId::UNSET — permanently offline rather than
    // re-attaching to a later import. Gate on source_version < 9.
Document::upgrade_layer_ref_targets()   // v12 -> v13 typed pass
    // Holds a layer.ref `layer` target as the decimal LayerId in a String
    // instead of an Int (the Properties row that can carry named candidates
    // is the string row). The old -1, any other value naming no layer, and
    // an animated channel all become "". An exposed SCALAR port on `layer`
    // goes with its edge, because a String has no wire type. Idempotent.
Document::retype_layer_ref_outputs()   // v12 -> v13, the other half
    // Makes every layer.ref output declare the type of the port its `port`
    // parameter names, which before v13 followed only on the parameter-edit
    // path (registry::builtin::dependent_port_updates). Runs AFTER the pass
    // above — the target is read through the text spelling — and walks only
    // the compositions: the type comes from a SIBLING layer's net.out, so the
    // legacy flat graph has nothing to resolve against. Edges out of the
    // retyped output whose targets reject the new type are dropped and
    // warned; they were already broken, since evaluation had been handing
    // those targets the referenced port's value all along. An unresolvable
    // reference keeps the type it declares. Idempotent; mints no ids.
Document::with_exposed_parameters(ExposedParameters)
    // exposed_parameters: the project's external contract (`exposed` above);
    // #[serde(default)], so a pre-v7 document reads as zero declarations
// Layer/Composition/Document are serde-capable (deterministic: id/key-sorted
// adapters; network graphs re-validate through Graph::from_parts on load).
// A deserialized Document must pass `doc.validate()` (structural invariants:
// root/comp-id/frame-rate/layer-ref integrity, and no layer on the reserved
// id 0 — evaluation reads 0 as "names nothing", so such a layer could never
// be referenced; DocumentValidationError),
// then `doc.advance_id_counters()` (REQ-LAYER-009) moves every
// NodeId/EdgeId/CompId/LayerId/AssetId counter past `doc.id_watermarks()` so
// fresh ids never collide with loaded ones. The watermarks scan REFERENCES as
// well as definitions (layer.ref targets, media node asset_id, AudioSource):
// an AssetId no entry carries is a live offline reference, and minting it
// again would re-attach that reference to an unrelated import.
Document::dynamic_identifiers() -> Vec<DynamicIdentifierRef>
    // The complement of id_watermarks over the same traversal: every
    // identifier parameter whose value does not stand still, so it references
    // nothing. Fields: comp / layer (None for the legacy flat graph), node,
    // param, reason. A CONNECTED parameter port is reported too, as
    // DynamicIdentifier::ParameterPort, in preference to the stored value's
    // own shape. `ravel-cli render` turns these into `identifier-not-static`
    // notes; the two sets together partition the identifier parameters, which
    // is what makes a static scan enough to warn about a dead reference.
Document::sync_subnet_pins()   // load-time DRIFT REPAIR, not a format upgrade
    // Re-derives every subnet node's pins from its own inner In/Out
    // (`network::sync_subnet_pins`) in the flat graph, each layer network and
    // nested subnets, inner-most first via `graph_walk::map_subnets`. Runs
    // LAST in the load chain: the port normalizations above move the very
    // ports the derivation reads. Idempotent. MINTS NO IDS, so it cannot
    // repair a subnet whose `subnet` field is `None` (that needs two fresh
    // node ids, and the chain runs before `advance_id_counters`).
    // Diffs each subnet node's pins across the call and `tracing::warn!`s the
    // ones the repair DELETED, with the outer edges each one cost. This is the
    // only place that warning is emitted: the same removal reached through
    // `remove_custom_port` is what the user asked for and logs at debug.
Document::fold_component_params()   // .ravprj v4 → v5, run AFTER the counters
    // Folds `_x` / `_y` component parameters (the scalar
    // `geometry.transform` `rotation`, and `attribute.set`'s `value` family
    // at the arity its `type` reads) into channel values in every graph:
    // the flat graph, each layer network, and nested subnets. A missing
    // component takes the template default. Exposed component ports collapse
    // into one vector port; separately driven ones are preserved by an
    // inserted `vector.construct.vec2` / `.vec3` / `.vec4` (so the pass mints
    // node and edge ids). Idempotent.

compile_composition(&comp, graph) -> CompilationResult  // background + shell chain:
    // base:       comp.background(Composition.background_color)
    // normal:     boundary(comp.network) → Transform → Opacity → Merge(◂ bg)
    // adjustment: boundary(◂ bg) → Transform → Merge(adjustment)(◂ bg)
    // frameless layer: Transform only (Null can still parent; Audio is not composited)
deterministic_node_id(comp, layer, NodeRole) / decode_deterministic_node_id(id)
    // the compiled `parent_transform` edge is a dependency edge only (value
    // unread) and exists only for active parents — see transform::world_matrix

transform::{Affine, layer_matrix, world_matrix}   // the ONLY shell transform
    // math: `comp.transform` (pixels) and the viewer (bbox / hit test / path
    // overlay) both call world_matrix, so overlays cannot drift from pixels.
    // world_matrix walks the whole parent chain regardless of the ancestors'
    // solo/mute (parenting is independent of visibility, REQ-LAYER-001) and
    // samples each ancestor at *its own* local frame (REQ-LAYER-006).
    // Affine is row-major 2x3: mul (self ∘ other) / apply / inverse /
    // is_identity. Translation is scaled by ctx.comp_to_canvas_scale()
    // (1.0 for UI-side contexts).
Layer::local_frame(comp_frame: u64) -> u64          // keyframe addressing
Layer::local_frame_continuous(comp_frame: f64) -> f64   // channel sampling
    // Same formula; layer_matrix / world_matrix and the shell's opacity and
    // merge nodes take the continuous form so sub-frame contexts animate.
Composition::{ancestors(&layer) -> Vec<&Layer>, descends_from(&layer, id)}
Composition::composites(&layer) -> bool   // solo/mute: the ONE authority
    // muted out; once any layer is soloed the non-soloed ones are out too.
    // Time placement is not part of it (the shell handles that). The
    // compositor's pre-pass (compile.rs `active_layers`) and the Viewer's
    // hit-target fallback both ask this — a second copy of the rule would
    // mean only one of them ever gets fixed.

validate::{validate_precomp_cycles, validate_parenting_cycles,
    validate_layer_ref_cycles}   // layer.ref cycles incl. inside subnets

templates::LayerTemplate { key, display_name, nodes, edges }  // RON data
    .instantiate(&NodeRegistry) -> Result<Graph, TemplateError>
    // registry seeds ports/params; template extends/overrides; fresh
    // NodeId::next per instantiation
templates::{builtin_layer_templates(), builtin_layer_template(key)}
    // "solid" | "shape" | "media" | "audio" | "null" | "adjustment" from assets/layer-templates/
```

### `network` — In/Out interface conventions (REQ-LAYER-002)

```rust
NET_IN_TYPE_KEY = "net.in"   // outputs: base_geometry, t, f, [source], custom params
NET_OUT_TYPE_KEY = "net.out" // inputs: frame (+ custom ports for Layer Ref)
find_in_node(&graph) / find_out_node(&graph) / frame_port_index(node)
// net.in/net.out values are PortRecords in port order.

// --- custom port editing (the only supported way to grow an interface node)
NetworkContext::{LayerRoot, Subnet}   // `NetworkPath::subnets.is_empty()`,
    // collapsed by the caller: `NetworkPath` lives in `ravel-ui`.
CustomPortType::{Float, Int, Bool, Vec2, Vec3, Color,
                 Geometry, Field, FrameBuffer, Text}
    // NOT a DataTypeId: Float/Int/Bool all wire as SCALAR but are three
    // parameter kinds with three Properties widgets.
    ::allowed_for_in(context)  // LayerRoot = the six value types (the shell
                               // supplies values only); Subnet = all ten
    ::allowed_for_out()        // eight, context-independent: all ten MINUS
                               // Int/Bool. Those two are a parameter KIND, and
                               // an Out custom port is a bare input with no
                               // parameter to keep one in — all three scalar
                               // kinds become `[SCALAR]` and read back as
                               // Float. The set to OFFER; add/set_type do not
                               // reject them, they just cannot tell them apart.
    .data_type() / .accepted_types()   // Color also accepts VEC4
    .default_parameter()  // channel-backed for Float/Vec2/Vec3/Color (custom
                          // In params are keyframable), Int/Bool constant,
                          // None for the four wire-only types
add_custom_port(graph, node_id, name, CustomPortType, NetworkContext)
    // In: output port + same-named parameter, together. Out: input port only.
    // Refuses a name an existing PARAMETER already holds, for every type: an
    // In output falls back to the parameter of its own name, so a wire-only
    // port landing on an occupied key would answer with the wrong type.
remove_custom_port(graph, node_id, name, NetworkContext)  // drops the parameter
set_output_option(graph, node_id, name, present: bool, options: &[OutputPort])
    // The OTHER kind of user-shaped port: a node whose outputs are PICKED
    // from its template's `output_options` (`layer.info`, `comp.info`). No
    // rename, no retype, no parameter — the candidate carries the name and
    // the type, so the only edit is whether the port is there. A name the
    // candidate set does not hold is `NetworkError::NotOutputOption`, not a
    // port the processor could never fill. A picked port lands in CANDIDATE
    // order (after every present port offered before it), so re-checking a
    // candidate restores its slot; `Graph`'s insert/remove re-index the edges
    // that shift, and unchecking a wired port drops its own edges with it.
    // Asking for the state the node already has answers with the SAME graph,
    // so a caller committing on difference records no undo step.
rename_custom_port(graph, node_id, old, new, NetworkContext) -> PortEdit
    // A rename reaches TWO things the graph cannot: .graph() / .into_graph() /
    // .key_rename() -> Option<&KeyRename> / .pin_rename() -> Option<&PinRename>
    // / .into_parts() -> (Graph, Option<KeyRename>, Option<PinRename>).
    // KeyRename: a parameter key can be named from OUTSIDE the graph (an
    // exposed parameter declaration binds to node id + key), so the caller
    // hands it to `exposed::apply::follow_key_rename` in the SAME Document
    // commit. PinRename: an interface port IS a pin of the ENCLOSING subnet
    // node, so the caller hands it to `document::replace_network_renaming_pin`
    // — without it the name-matched pin sync reads the rename as a delete plus
    // an add and takes the outer edges with it. Every other port edit returns a
    // plain Graph and converts with `PortEdit::from`.
    // Both take the context because editing a legacy custom `f` away from a
    // LAYER-ROOT In re-appends the BUILTIN `f` in the same call — otherwise
    // the layer cannot read its frame index until `append_missing_in_ports`
    // repairs it on the next load. Inside a Subnet nothing is auto-added: the
    // inner In's ports are the enclosing node's pin interface.
is_fixed_port(node, PortSide, name)   // net.in base_geometry/t/f/source,
    // net.out frame. NOT removable, NOT renamable — the guard lives here, not
    // inside `Graph::rename_port`, which stays the general operation.
is_builtin_port_name(node, PortSide, name)   // the RESERVED-name question
    // The two differ for exactly one port: an `f` output carrying a same-named
    // parameter is a legacy custom port (the evaluator honours the same
    // exception), so it is editable — while `f` still cannot name a NEW port.
set_custom_port_type(graph, node_id, name, CustomPortType, NetworkContext)
    // The port KEEPS ITS SLOT: only its wire type (In) or acceptance set (Out)
    // and its paired parameter change, so nothing is re-indexed. Edges the new
    // type cannot carry are dropped, one by one — an edge whose other end
    // still accepts the new wire type survives, so `Float` -> `Int` (both
    // SCALAR) costs nothing, the same way `vec4` <-> `color` does in
    // `Graph::set_params`. The parameter takes the new type's
    // `default_parameter()`; the old VALUE is not carried over (no meaning-
    // preserving map between the kinds). Retyping to the current type is a
    // no-op that keeps the value. Refuses a fixed port, and refuses turning a
    // legacy custom `f` into a parameterless type (without its parameter the
    // port would become the built-in `f` and stop being editable).
set_custom_port_group(graph, node_id, name, group)   // In node ONLY: put the
    // custom parameter `name` in the Properties display group `group` (empty
    // or whitespace = no group). The ONLY writer of `Node::param_groups`; it
    // exists because an In node's parameters are added at run time and have no
    // TYPE to declare their groups (every other node reads
    // `NodeTemplate::param_groups`). The name is the user's own text, shown
    // literally — not a locale key. Trimmed. Refuses a non-In node and a port
    // with no parameter (fixed ports, wire-only types). Re-assigning the
    // current group is a no-op, so no undo step. A rename carries the group
    // (`Graph::rename_port`), a removal drops it (`remove_custom_port`).
move_custom_port(graph, node_id, name, offset)   // -1 = one slot earlier
    // Fixed ports neither move nor are crossed: a step onto one stops the
    // move (as a step past either end does) and the call still succeeds, so
    // `net.in`'s base_geometry/t/f/source stay the prologue of every network.
    // `Graph::reorder_ports` is the raw permutation and knows none of this.
custom_port_type(node, PortSide, name) -> Option<CustomPortType>
    // Reads a port's type back. On an In OUTPUT the parameter disambiguates
    // Float/Int/Bool behind the one SCALAR; on an Out INPUT there is no
    // parameter, so a SCALAR port always reads back as `Float`. Fixed ports
    // answer too (the Ports UI lists them read-only and needs a type to show).

// --- subnet pins: DERIVED, never edited directly (REQ-LAYER-003)
SUBNET_TYPE_KEY = "subnet"   // is_subnet_node(node)
subnet_pins(&inner) -> Option<(Vec<InputPort>, Vec<OutputPort>)>
    // The interface `inner` implies. ASYMMETRIC on purpose:
    //   inputs  = the inner In's CUSTOM outputs only. Its fixed ports
    //             (base_geometry / t / f / source) are answered from the
    //             EvalContext or the enclosing scope's bindings, so a pin for
    //             one would be a socket nothing reads.
    //   outputs = EVERY inner Out input, `frame` included. Nothing on that
    //             side has a source of its own — NetOutProcessor collects its
    //             inputs, SubnetProcessor maps them onto the pins BY NAME —
    //             so `frame` is a pin like any other. `is_fixed_port` calling
    //             both "fixed" is the EDIT-PROTECTION question, not this one.
    // Pin acceptance goes through CustomPortType, so a COLOR pin takes VEC4
    // exactly as a hand-made colour port does. `None` when `inner` has no In
    // or no Out: half a network is not a declaration.
sync_subnet_pins(graph, subnet_id) -> Result<Graph, NetworkError>
    // Re-derives the pins and remaps the outer wiring onto them, matching
    // pins to the inner declaration BY NAME: a surviving name keeps its edges
    // wherever its slot moved; a vanished one takes its edges (and its
    // `ChannelSource::NodeOutput` bindings) with it; a retyped one keeps its
    // slot and drops only the outer edges the new wire type cannot carry.
    // Promotion parameters follow the pins: the subnet node's parameter list
    // IS the promotion set (`supports_param_ports` excludes subnets), a new
    // one is seeded from the inner In's same-named parameter so promotion
    // does not change what the subnet evaluates to, and one whose kind no
    // longer fits the pin resets to the type default.
    // Call after EVERY inner-graph commit and on load. Unchanged input comes
    // back untouched, so it is idempotent and cheap. MINTS NO IDS — which is
    // why a subnet with `subnet: None` is left broken rather than repaired.
    // Errs on a missing node or a node that is not a subnet.
    // A pin REMOVAL logs at DEBUG here — after a deliberate `remove_custom_port`
    // the lost edges are what the user asked for. The load-time caller
    // (`Document::sync_subnet_pins`) diffs the pins across the call and WARNS
    // about what it lost, because there nobody asked.
rename_subnet_pin(graph, subnet_id, &PinRename) -> Graph   // the PRE-pass
    // Renames the pin (and, on the input side, its promotion parameter's KEY —
    // a pin is not an `is_param` port, so `Graph::rename_port` would not move
    // it and `promote_parameters` would re-seed the value, losing its
    // keyframes) so the sync that follows sees the two lists agreeing by name
    // and has nothing to remove. Anything that does not line up leaves the
    // graph alone and WARNS: the sync that runs next is the destructive one, so
    // a pre-pass that could not place the rename means outer edges are about to
    // go. Deliberately not an error — propagating it would abort the document
    // edit, turning "some edges are lost" into "the rename does nothing".
sync_subnet_pins_or_log(graph, subnet_id) -> Graph   // for callers that have
    // already established the node is a subnet; logs a refusal, returns the
    // graph unchanged. Used by `sync_subnet_pins_in` and `replace_network`.
sync_subnet_pins_in(&graph) -> Graph   // every subnet directly in `graph`,
    // ONE level. Nesting comes from composing it with `graph_walk::map_subnets`
    // (see `Document::sync_subnet_pins`), which rewrites inner graphs first.
new_subnet_inner_graph(in_id, out_id) -> Graph   // ids MUST differ
    // The pair a fresh subnet starts with. In carries `t` ONLY: base_geometry
    // and source are shell concepts a subnet is not, and `f` is auto-added at
    // the layer root only. Out carries `frame` — that is what makes a
    // just-created subnet evaluate (with no output pin at all the processor
    // has no name to resolve) and it answers with a transparent frame.
seed_subnet_node(&mut node)   // inner graph + the pins it implies.
    // MINTS TWO GLOBAL NodeIds, and SKIPS one equal to `node.id`: node ids are
    // unique globally, not per graph — `Evaluator`'s processor table is a flat
    // `HashMap<NodeId, _>` with no ownership path in the key, so a subnet and
    // its own inner net.in sharing an id would lose one processor.

// --- collapse / extract: a selection <-> a subnet node (REQ-LAYER-003)
collapsible_targets(&graph, selection) -> Vec<NodeId>   // deduped, in id order
    // Drops the In and Out nodes — a network has exactly one of each, so a
    // collapse taking one would leave the network without it and give the
    // subnet a second — and `NodeMetadata.synthetic` nodes, which the next
    // shell compile puts back where they were. Id order, not selection order,
    // so the same selection always yields the same inner graph.
can_collapse(&graph, selection) -> bool   // what a menu asks before offering it
    // The same two rules the transform applies (something survives
    // `collapsible_targets`, and no path leaves the selection and comes back),
    // answered without minting ids or building the graph a probe would.
collapse_to_subnet(graph, selection) -> Result<(Graph, NodeId), NetworkError>
    // ONE PIN PER OUTER ENDPOINT, not per crossing edge: input pins are keyed
    // by the `(node, output port)` the crossing edges LEAVE, output pins by
    // the same pair inside the selection. One outer wire stays one wire — a
    // source feeding three moved nodes arrives on a single pin and fans out
    // again inside. Keying by the input end would multiply one source into as
    // many pins as it had readers, which is a different graph, not a nested one.
    // A PIN IS NAMED AFTER THE INPUT PORT the crossing edge lands on (the moved
    // node's port for an input pin, the outer reader's for an output pin) —
    // the end that says what the value is FOR, and the reason a selection
    // feeding `net.out` collapses to a `frame` output pin, the same shape a
    // hand-built subnet has. A name already taken on its side (the In node's
    // built-in names included) gets a `_2`, `_3`, … suffix.
    // A selection NOTHING LEAVES still gets one `frame` output pin, for
    // `new_subnet_inner_graph`'s reason: with no output pin at all the subnet
    // cannot be asked for a value. When edges do cross, they are the pins and
    // no extra one is invented.
    // NODE IDS DO NOT CHANGE (they are document-unique, not per graph) and the
    // edges between moved nodes keep theirs; only the crossings are re-created,
    // one becoming two. So a collapse/extract round trip restores CONNECTIVITY
    // (node id + port name), never edge ids — compare graphs that way.
    // Errs `NothingToCollapse`, and `CollapseWouldCycle` when a path leaves the
    // selection and returns: the subnet node would feed itself and
    // `Graph::add_edge` refuses it.
extract_subnet(graph, subnet_id) -> Result<Graph, NetworkError>   // the inverse
    // Pin wiring is reconnected end to end — an edge into an input pin runs
    // from its outer source straight to whatever the inner In drove, an edge
    // out of an output pin from whatever fed the inner Out — and the In/Out
    // pair is dropped, because it WAS the boundary. The moved nodes are
    // translated so their centroid lands where the subnet node stood (collapse
    // moves it the other way, so the round trip keeps positions too).
    // An inner edge from a FIXED In port is re-pointed at the ENCLOSING In
    // node: `t` (and `f` / `base_geometry` / `source`, where the inner In has
    // them) are EvalContext values rather than pins, so the same port one level
    // up is the same value, and not reconnecting would cost an extracted node
    // its time. A CUSTOM pin with nothing wired outside is not treated that
    // way — its value came from the promotion parameter, which has no home in
    // the parent, so the input becomes unconnected and falls back to the moved
    // node's own parameter.
    // A moved node whose id the parent already uses is renumbered, and the
    // edges and `ChannelSource::NodeOutput` bindings AMONG THE MOVED NODES
    // follow it (`graph::remap_parameter_node_outputs`); the renumbering does
    // not reach inside a moved subnet node's own inner graph. Document-built
    // graphs never hit this — hand-assembled ones do.
    // Errs on a missing node, a node that is not a subnet, and `NoInnerGraph`.
// KNOWN GAP, both directions: a `ChannelSource::NodeOutput` binding that
// CROSSES the boundary is not followed (collapse splits it across the
// boundary, extract leaves it pointing at a dropped inner In). Same shape as
// the trap `remove_output_port` names. Unreachable today: nothing in
// `ravel-app` / `ravel-ui` / `ravel-project` constructs a `NodeOutput` source.
NetworkError::NotSubnetNode(NodeId)   // beside NotInterfaceNode / NoInnerGraph /
    // NothingToCollapse / CollapseWouldCycle / PortTypeNotAllowed /
    // ReservedPortName / FixedPort / Graph
```

### `geometry` — attributes, container, fields (procedural geometry spec)

```rust
type AttrName = SmolStr;
AttributeArray::{F32, Vec2, Vec3, Vec4, Color, I32, Bool, Str}(Vec<..>)
    .len() / .attr_type() / .as_f32(name)? / .as_vec2_mut(name)? / ...
AttributeSet    // HashMap<AttrName, Arc<AttributeArray>>, uniform length
    .insert(name, column)?      // validates length against existing columns
    .make_mut(name)?            // CoW via Arc::make_mut; must not change len
    .get(name) / .element_count() / .iter() / .describe()

Geometry        // domains: points / primitives+attrs / instances / detail
    ::new() / ::from_points(Vec<Vec2>) / ::from_points3(Vec<Vec3>) // P + index
    .validate()?           // P:Vec2|Vec3, prim + index ranges, detail len 1
    .positions(Domain) -> Option<Result<Positions<'_>>>   // the P column
    .points()/.points_mut() (+ primitive_attrs, instances, detail variants)
    .push_primitive(Primitive::Path { verts: Range<usize>, closed })
    .push_mesh(verts: Range<usize>, triangles: &[u32])  // the only mesh builder
    .indices() -> &[u32]                  // shared triangle buffer (Arc CoW)
    .extend_indices(&[u32]) -> usize      // append, returns the start offset
    .mesh_indices(&Primitive) -> Option<&[u32]>
    .has_mesh() / .require_paths(operation)?  // => RequiresPathPrimitives
    .sources() -> &[InstanceSource]       // THE source list: images included,
        // in the order `source_index` addresses. Anything that indexes, counts
        // or must not drop a source reads this one
    .set_sources(Vec<InstanceSource>)
    .instance_source() -> Option<&Arc<Geometry>>   // first source when it is a
        // geometry; `None` for an image, rather than renumbering what follows
    .set_instance_source(Option<Arc<Geometry>>)    // geometry-only convenience
    .set_instance_sources(Vec<Arc<Geometry>>)      // replaces every source
    .summary() -> GeometrySummary         // counts + attribute listings
    // implements NodeData (GEOMETRY) + GeometricData; bounds() is the xy
    // extent of what it draws (ops::drawn_bounds), zeroed when empty

Primitive::Path { verts: Range<usize>, closed }
Primitive::Mesh { verts: Range<usize>, indices: Range<usize> }
    // `indices` ranges into Geometry::indices(), 3 per triangle; each value is
    // an offset RELATIVE to verts.start, so merge shifts ranges and appends
    // the blob instead of remapping every triangle.
    .verts() -> &Range<usize>            // both variants; kind-agnostic walks
    .is_mesh() / .shifted(points, indices) -> Primitive   // relocate for concat

InstanceSource::Geometry(Arc<Geometry>) | ::Image(InstanceImage)
    .geometry() / .image() -> Option<..>  // `None` for the other kind
    .ptr_eq(&Self)                        // identity, without looking inside;
        // what `geometry.merge` compares when it decides two instance domains
        // agree on their sources

InstanceImage       // a frame buffer stamped by the instance domain
    ::new(Arc<dyn NodeData>, width, height)?   // => NotAFrameBuffer / EmptyImage
    .frame() -> &Arc<dyn NodeData>   // the representation it arrived in: a CPU
        // FrameBuffer or a GpuFrameBuffer, held so a resident frame stamps
        // without a readback (image-instancing-plan.md decision 6)
    .width() / .height() / .aspect_ratio() / .rect()   // pixel size = comp units

Positions::{D2(&[Vec2]), D3(&[Vec3])}   // P at the dimension a domain carries
    ::from_column(&AttributeArray)?      // rejects non-position columns
    .len() / .is_empty() / .attr_type() / .dimension()
    .planar() -> Option<&[Vec2]>         // zero-copy 2D fast path
    .require_planar(operation)?          // 3D => GeometryError::RequiresPlanarP
    .projected() -> Cow<[Vec2]>          // xy; documented planar consumers only
    .get3(i) / .iter3()                  // Vec3 with z = 0 for a 2D column

geometry::names // reserved attribute names: P (Vec2|Vec3), INDEX, ID, ROT,
                // SCALE, CD, ALPHA, PSCALE, AGE, LIFE, VELOCITY, IN_TAN,
                // OUT_TAN, ANCHOR, SOURCE_INDEX, and 3D-only ORIENT (Vec4
                // quaternion), SCALE3 (Vec3), N (Vec3 normal); ALL lists every
                // reserved name

geometry::absent // what a reserved attribute reads as when its column is absent
                 // (the one source every row-filling site and rasterize's
                 // defaults use; spec: procedural-geometry.md "欠けた列の埋め方")
Absent::{Value(AttributeValue), Inherited}
absent(Domain, name) -> Option<Absent>
    // None = no reading of its own (unreserved, other domain, P / index / id /
    // 3D / Detail names). Value = a constant (alpha 1, Instance scale (1, 1),
    // pscale 2, Instance Cd white, rot / shear / source_index / stroke_align /
    // in_tan / out_tan 0). Inherited = fill / stroke_width / Primitive|Point Cd /
    // stroke_color, which have no constant
absent_value(Domain, name, AttributeType) -> AttributeValue
    // one row, no geometry needed: the constant, the rasterize template default
    // for an Inherited name (fill true, stroke_width 0, colours white), else the
    // typed zero (also when the type is not the reserved one)
absent_column(&Geometry, Domain, name, AttributeType, len) -> AttributeArray
    // the column the geometry would resolve `name` to if it carried one; reads
    // the geometry for the fallbacks (stroke_color <- the same domain's Cd, a
    // Point Cd <- its path's stroke colour). Typed zero for unreserved names
DEFAULT_ALPHA / DEFAULT_PSCALE / DEFAULT_FILL / DEFAULT_STROKE_WIDTH /
DEFAULT_COLOR     // the constants rasterize, style and the fills share
AttributeValue::zero(AttributeType) / .attr_type()

geometry::rotation   // owns rotation math: radians, ZYX euler (Rx * Ry * Rz,
                     // so Z applies first), right-handed, no 4x4 type here
Quat(x, y, z, w)     // from_vec4/to_vec4 match the `orient` column component
                     // for component; from_euler_zyx/to_euler_zyx,
                     // from_axis_angle, mul_quat (`*`, rhs first), dot, length,
                     // normalized, conjugate, inverse, negated, rotate,
                     // slerp (short arc), to_mat3
Mat3([f32; 9])       // row-major, column vectors (mul_vec3 = m * v); from_rows,
                     // rows, as_array, get, from_euler_zyx, to_euler_zyx (at
                     // |Y| = 90° X is 0 and the coupling lands on Z), to_quat,
                     // mul_mat3, transposed

trait Field: Send + Sync {
    fn sample(&self, input: &FieldSample<'_>) -> AttributeArray;
    fn byte_size(&self) -> u64;   // NO default; combinators recurse into
                                  // their operands, same rule as NodeData
    fn wgsl(&self, b: &mut FieldWgsl<'_>) -> Option<WgslFn> { None }
        // WGSL version: ONE function `field_fn_N(p: vec2<f32>, i: u32) -> T`;
        // emit the operands' first. Parameters go through b.f32 / b.u32 /
        // b.block (data, never text, so the source depends on the tree's shape
        // only). Return None wherever `sample` would warn and fall back.
}
FieldProgram::compile(&dyn Field, &EvalContext, &dyn AttributeLookup, len) -> Option<FieldProgram>
    // None when ANY node of the tree has no WGSL version (field.expression never
    // has). .root_type() / .params() (u32 words, never empty) / .attributes()
    // (<= MAX_FIELD_ATTRIBUTES = 3, binding order) / .root_call("p", "i") /
    // .wgsl(first_binding) (prelude + `field_params` at first_binding + one
    // `field_attr_K` per attribute + the functions). THE ENTRY POINT a kernel
    // calls fields through — field.apply's kernel is the smallest user;
    // particle forces will be the next.
apply_kernel(&FieldProgram, &ApplyKernelSpec { position, target, combine, mask,
    group }) -> String   // field.apply as one kernel; bindings table in its docs;
                         // entry `main`, APPLY_WORKGROUP, APPLY_ROW_WIDTH
wgsl_element_type(AttributeType) -> Option<&str>   // the one column-layout table
                                                   // (ravel_gpu::column_wgsl_type delegates)
ComponentMask::{resolved_for(arity, target), bits()}
FieldSample { positions, attributes, ctx }   // whole domain, not just P
    ::new(positions, &AttributeSet, &ctx) / ::positions_only(positions, &ctx)
FieldValue(Arc<dyn Field>)   // NodeData (FIELD), lazy — consumers sample
ConstantField(f32)           // the same value everywhere; `ConstantField(0.0)`
    // is the typed zero of an unconnected FIELD port (a field's zero has to be
    // a field — consumers call `sample`, and a `Scalar` cannot answer that)
NoiseField { seed, frequency, octaves }      // deterministic simplex/fBm
FalloffField { center, inner_radius, outer_radius, shape }
CurveRemapField::new(source, points)         // piecewise-linear
AttributeField::new(name).with_component("y").with_normalize(true)
    // reads a column of the sampled domain (index/id/user), so modulation can
    // be driven by something other than position. F32/I32/Bool/vector columns;
    // normalize maps the column's own [min, max] onto [0, 1]. A missing,
    // non-numeric or wrong-length column warns and yields `default`.
AddField/MultiplyField/MaxField { left, right }, BlendField { .., amount }
FieldApply::new(Domain, target)              // + with_amount/combine/components/group/
                                             // create_if_missing (on by default)
CombineMode::{Set, Add, Multiply, Min, Max}  // result = lerp(existing, op, amount)
ComponentMask::parse("xy" | "rgb" | "a")     // empty or unusable => UNSPECIFIED: the target
                                             // type decides (rgb for Color/Vec4, so a scalar
                                             // field does not move alpha; every component
                                             // otherwise)
apply_field(&geo, &FieldApply, &field, &ctx) -> Result<Geometry>
    // dimension-agnostic; a 3D geometry samples the planar built-in fields at
    // the xy projection of P and P itself is only rewritten when it is target.
    // A target the domain does not carry is created first (unless
    // create_if_missing is off, which restores the AttributeNotFound error):
    // from geometry::absent: Cd / stroke_color / stroke_width / fill take their
    // declared type; reserved names whose absent reading is float / vector /
    // colour (alpha, scale, pscale, ...) take that type and start at it (alpha
    // 1, scale (1, 1), pscale 2); I32 / Bool readings (source_index,
    // stroke_align) and unreserved names take the sampled type, zeroed

geometry::ops
attribute_set / promote_attribute / attribute_transfer -> Result<Geometry>
attribute_delete(&geo, Domain, name) -> Result<Geometry>
    // drops one column; a name the domain does not carry is a no-op, not an
    // error. `P` on Point/Instance is refused (RequiredAttribute): validate
    // demands it, and it may be the column holding the element count
InstanceTransform { offset, rot, scale, shear }   // geometry::container
    // one instance's placement; linear part = R(rot) * S(scale) * H(shear),
    // H = [[1, shear], [0, 1]]. apply / apply_vector are that product exactly.
    // compose(outer, inner) is the EXACT composition (2x2 product, then ONE
    // decomposition back into rot / scale / shear), so
    // compose(o, i).apply(p) == o.apply(i.apply(p)) for every pair, singular
    // ones included. Where the old per-field formula was exact (outer scale
    // uniform or inner rot 0, no shear) the same rot / scale come back.
    // uniform_scale() is the stroke-width / sprite-radius mean and is NOT a
    // shear-aware measure
InstanceColumns::of(&AttributeSet) / ::lenient(&AttributeSet)
    // the ONE reader of the rot / scale / shear columns (`of` fails on a wrong
    // type, `lenient` reads it as absent); .placement(index, offset) builds the
    // InstanceTransform. `P` stays the caller's. Absent column = identity, so a
    // geometry without `shear` reads shear 0. A writer sets `shear` only when
    // the column exists or a value is non-zero
bounds_center(&geo) -> Option<Vec3>          // points, else instances; z = 0 in 2D
    // a PIVOT, not an extent: scatter / field / geometry read it as a centre,
    // so it does NOT include the ink drawn_bounds measures
drawn_bounds(&geo) -> Option<Rect>
    // what the geometry draws: point positions AND the path control hull
    // (P +- in_tan / out_tan, because a cubic leaves its anchors), each
    // instance's source placed
    // through the ACCUMULATED InstanceTransform (an image's rect(), a nested
    // geometry recursed to MAX_INSTANCE_DEPTH — the depth expand_instances
    // stops at), grown by the stroke_reach its `stroke_width` ATTRIBUTES ask
    // for. `GeometricData::bounds()` and the Viewer's `geometry_bounds` BOTH
    // delegate here — do not write a third walk.
    // The walk is `rasterize::flatten_geometry`'s, and carries what it
    // carries or it bounds less than the picture:
    //   - placement via InstanceTransform::compose, the EXACT affine product
    //     (2x2 product + one decomposition into rot / scale / shear), the
    //     same placement expand_instances and rasterize use
    //   - the inherited stroke_width, scaled by uniform_scale() at the level
    //     it strokes, widest-wins per level
    //   - the ROOT's `join` only; a source's own Detail join is not read
    // Does NOT see the `rasterize` node's base `stroke_width` parameter — a
    // geometry does not know which node draws it (open half of LOW-APP-33).
    // A source with no instance domain of its own is measured once however
    // many instances stamp it; one that nests further is re-walked per
    // instance. An instance domain with no sources stamps nothing, so only
    // its placements are measured
expand_instances(&geo) -> Result<Geometry>
    // FLATTENS an instance geometry into one: each instance's source is
    // copied with its InstanceTransform baked in, and the instance row's
    // non-placement columns descend onto the copy's Point/Primitive domains.
    // Idempotent on a flat geometry. An IMAGE instance is dropped (a picture
    // has no contours), and nesting stops at MAX_INSTANCE_DEPTH.
instance_pieces(&geo) -> Result<Vec<InstancePiece>>
    // the SIBLING that DIVIDES instead of flattening: one piece per
    // INSTANCE (never per `sources()` entry — that list is deduplicated, so
    // splitting it collapses "aa" into one piece and loses the order).
    // InstancePiece { source: InstanceSource, attributes: AttributeSet } —
    // the attributes are the originating instance's row, one element per
    // column, minus the placement. Each piece carries its instance's `rot`,
    // `scale` and `shear` BAKED IN and its `P` dropped: the caller is replacing the
    // layout, which is the point. A source with instances of its own keeps
    // them, with the outer placement composed onto each (inner applies
    // first), so a split adds no level and MAX_INSTANCE_DEPTH means the same
    // thing either side of it.
    // UNLIKE expand_instances an IMAGE instance becomes a piece — a split
    // only chooses what is dealt where. Nothing bakes into a picture, so an
    // image piece carries no turn of its own.
    // A geometry with no instances is one piece: itself.
split_by_piece(&geo, attribute) -> Result<Vec<Geometry>>
    // splits by the distinct values of an I32 PRIMITIVE column (`names::PIECE`
    // = "piece"), ordered by ASCENDING value, never by hash order. A piece owns
    // its primitives, their primitive attributes, the points they run over
    // (copied per primitive) and the detail; loose points belong to none. A
    // geometry with instances is `HasInstances`, one without primitives has no
    // pieces, a missing column is `AttributeNotFound`. `geometry.iterate`'s split
attach_piece_attributes(&mut geo, &[InstancePiece]) -> Result<()>
    // broadcasts each piece's row onto the output instances that stamp it,
    // selected by `source_index` with the rasterizer's clamping rule. **A
    // column the output already carries is left alone** — that one rule is
    // what protects `index` / `P` / `rot` / `scale` / `shear` / `source_index`, which
    // are the scatter's own answers. A piece missing a column contributes
    // that column's absent value (geometry::absent; a missing Instance
    // stroke_color follows the same row's Cd), the typed zero for unreserved
    // names. This is what lets a stagger read
    // `char_progress` after the characters have been dealt out
    // (REQ-MOGRAPH-004).
stroke_reach(width, miter) -> f32
    // how far past the path a stroke reaches: a miter spike runs to 4 half-
    // widths (zeno's default limit), plus one pixel for the antialiased edge.
    // `rasterize` sizes its coverage rectangle with this same function.
    // `width` must ALREADY be scaled by the placement it strokes at
path_sample(&geo, distance) -> Result<PathSample>   // planar only
PathArcTable                     // the same walk, held across many samples
    ::build(&geo, operation) -> Result<Self>   // first path primitive; a
                 // degenerate total length is InvalidPath, so the rest is
                 // infallible. `operation` names the caller in the errors
    .length() -> f32
    .sample(distance) -> PathSample            // clamped to 0..=length()
    // `path_sample` is ::build + .sample, and building walks every vertex —
    // sample the SAME path per element (text.on_path) through a held table,
    // not through path_sample in the loop

geometry::triangulate
Triangulator     // `earcut` (MIT OR Apache-2.0) behind a buffer-owning type;
    ::new()      // hold ONE per evaluation path — a fresh instance per frame
                 // throws away the scratch buffers that make it allocation-free
    .triangulate(&[Vec2], hole_starts: &[u32]) -> Result<&[u32], GeometryError>
    // Vertices are the outer ring followed by every hole ring in one slice,
    // each ring given once and never repeating its first vertex; hole_starts
    // is where each hole ring begins. Input is an ALREADY flattened polyline
    // (ravel_nodes::flatten::FLATTEN_TOLERANCE); this module has no tolerance
    // of its own. Output is 3 indices per triangle addressing the slice
    // directly, which is exactly push_mesh(verts, triangles)'s relative
    // encoding — no usize round trip. Degenerate rings (< 3 vertices, zero
    // area, duplicate vertices, self-intersection) are NOT errors: they yield
    // whatever triangles exist, possibly none.
    // OUTPUT IS ALWAYS COUNTER-CLOCKWISE, whatever the input's winding:
    // `earcut` normalises the outer ring, so index order carries no facing
    // from the input. Derive a facing yourself (FRAC-3's cut-plane N, 3D-8's
    // caps); do not read it back out.
    // Rejections: the two hole-index preconditions `earcut` documents as
    // panics, caught at the entry so they never reach it =>
    // GeometryError::HoleRingsOutOfOrder / HoleRingOutOfRange, plus
    // TooManyVertices past the u32 index bound. (`earcut` documents a third
    // panic, an internal capacity limit needing >1e8 vertices — above the
    // u32 bound already refused here.)
```

### `scene` — 3D scenes and cameras (REQ-3D-001 / REQ-3D-002)

Scene space is composition space extended with depth: `+X` right, `+Y` **down**
(the 2D pixel convention; the composition origin is its top-left corner), `+Z`
away from the viewer. Right-handed. `Mat4` is **column-major**
(`cols[col * 4 + row]`) and acts on column vectors from the left, so a
hierarchy composes as `parent * child`.

A `Scene` is **not persisted** — no `Serialize`/`Deserialize`. It is an
evaluated value on a port; `.ravprj` stores nodes, edges and parameters, which
is why the object model can grow without a file migration.

```rust
Mat4 { cols: [f32; 16] }               // column-major
    ::IDENTITY / ::from_rows([[f32;4];4]) / ::from_translation / ::from_scale
    ::from_euler_zyx_degrees([f32;3])   // extrinsic ZYX: fixed Z, then Y, then X
                                        // => Rx * Ry * Rz. Only lifts
                                        // geometry::rotation::Mat3 into affine
                                        // 4x4 — that module owns the order and
                                        // the trigonometry, here and for `orient`
    .element(row, col) / .mul(&rhs) / .transform_vec4 / .transform_point3

Transform3D { translate, rotate, scale, pivot }   // rotate = Euler degrees
    ::IDENTITY / ::from_translation([f32;3])
    .to_matrix()   // T(translate) · T(pivot) · R · S · T(-pivot)

SceneContent::{Geometry(Arc<Geometry>), Scene(Arc<Scene>)}
    // no image variant: a frame buffer reaches a scene as a Geometry that
    // carries it as an instance source (image-instancing-plan.md), so the
    // scene has one placement mechanism, not two
SceneObject { content, transform }
    ::new / ::geometry / ::scene

Scene   // NodeData (SCENE); im::Vector lists, so appending shares the spine
    ::new() / ::from_camera(Camera)
    .with_object(SceneObject) -> Scene   // returns a new value
    .with_camera(Camera) -> Scene
    .merged(&Scene) -> Scene             // self's objects+cameras, then other's
    .objects() / .cameras() / .object_count() / .camera_count()
    .primary_camera() -> Option<&Camera> // the first camera merged in
    .flatten() -> Vec<FlatObject>        // drawable leaves, nesting composed
    // is_gpu_resident() is true when ANY content it holds, at any depth, is
    // resident (a `Geometry` reports false today, so a scene does too): the
    // scene is then not wholly CPU-readable. byte_size() recurses
    // into content and nested scenes, like Geometry's instance_sources, and
    // saturates (an arbitrary NodeData supplies the estimate).
    // All three walks assume ACYCLIC nesting, which the API guarantees: a
    // Scene is immutable, so SceneContent::Scene can only wrap an
    // already-constructed value. There is no depth limit.
FlatObject { geometry: Arc<Geometry>, world_transform: Mat4 }
    // SceneContent minus the nesting case IS a geometry, so a leaf is a
    // geometry outright — there is no content enum to destructure

Camera { position, target, up, projection, near, far }
    // `up` is the scene direction mapping to the TOP of the image; scene space
    // is Y-down so the default is -Y
    ::default() / ::looking_at(position, target)
    .with_projection(Projection) / .with_clip_range(near, far)
    .view_matrix()                       // left-handed basis on the right-handed
                                         // world: view-space z is the distance
                                         // ahead. Degenerate inputs are
                                         // resolved, never NaN
    .clip_range() -> (near, far)         // `near` as authored, `far` forced at
                                         // least MIN_CLIP_SPAN beyond it:
                                         // `near`/`far` are independent params
                                         // so `near >= far` is reachable and
                                         // would invert the depth mapping
    .projection_matrix(aspect)           // wgpu clip space: xy in [-1,1] y-up,
                                         // depth in [0,1], near→0 far→1.
                                         // Total: every degenerate input
                                         // (aspect <= 0 or NaN, fov at 180°,
                                         // empty/inverted clip range) is
                                         // clamped, never propagated
    .projection_matrix_for(&EvalContext) / .view_projection_matrix(aspect)
    .view_projection_matrix_for(&EvalContext)
Projection::Perspective { fov_y_degrees } | Orthographic { height }
camera::aspect_ratio(&EvalContext) -> f32
    // from `comp_resolution`, NOT `resolution`: scene coordinates are
    // composition coordinates, so a half-size preview is a render scale
    // (`comp_to_canvas_scale`) rather than a reprojection
camera::PROJECTION_KINDS / PROJECTION_PERSPECTIVE / PROJECTION_ORTHOGRAPHIC
camera::DEFAULT_{DISTANCE, FOV_Y_DEGREES, ORTHOGRAPHIC_HEIGHT, NEAR, FAR}
camera::MIN_CLIP_SPAN
```

### `text` — font resolution and layout (REQ-MOGRAPH-004)

```rust
FontQuery::new(family: &str, weight: u16, italic: bool)   // family is case-folded
FontRef { family, weight, italic, data: Arc<Vec<u8>>, face_index, is_fallback }
          // NodeData, DataTypeId::FONT

FontLibrary::new(dirs: &[PathBuf])       // indexes the embedded face + those dirs
    .resolve(&FontQuery) -> Arc<FontRef> // INFALLIBLE, memoised per query
text::shared() -> &'static FontLibrary   // indexes the platform font dirs, once

text::DEFAULT_FAMILY / FONT_WEIGHTS / FONT_STYLES  // the `text.font` params
text::weight_from_name(&str) -> u16      // "semibold" -> 600, "350" -> 350, else 400
text::style_is_italic(&str) -> bool
```

Selection reads the `name` and `OS/2` tables with `ttf-parser` — **no platform
font API**, so `ravel-cli` links none (`AGENTS.md` on the two binaries). The
cost is a one-time index of every installed font file on the first `resolve`
(~1400 faces in a few hundred ms) and no family aliasing (`sans-serif`, a
user's `fonts.conf`).

```rust
LayoutParams { size, tracking, leading, align, wrap_width, anchor, writing_mode }
Align::{Left, Center, Right, Justify}    // ::from_name(&str), anything else Left
VerticalAnchor::{Baseline, Top, Center, Bottom}                 // ::from_name
WritingMode::{Horizontal, Vertical}      // ::from_name, ::is_vertical() -> bool
text::TEXT_ALIGNS / TEXT_ANCHORS / TEXT_WRITING_MODES / DEFAULT_SIZE

text::layout_text(&FontRef, &str, &LayoutParams) -> Result<Geometry, TextError>
text::layout_text_timed(..) -> Result<(Geometry, LayoutTiming), TextError>
LayoutTiming { shaping, outlines, placement }   // Durations; the perf harness
```

Layout is `rustybuzz` (shaping) + `unicode-linebreak` (wrapping) +
`unicode-bidi` (direction runs) + `ttf-parser` (outlines, reached through
`rustybuzz::Face`'s `Deref`) — **not** cosmic-text, whose layout layer hands
back coverage rather than outlines and cluster boundaries, and **not** swash
or zeno, which the plan named before it was clear the shaped face already
parses the contours. All pure Rust, all already in the tree: unit 2 added
three direct edges and **zero** packages to `Cargo.lock`.

One instance per **grapheme cluster**, not per `char`: `ﬁ` is one instance of
two codepoints. Whitespace is an instance except where it trails a line;
`\n` never is. Positions are composition pixels, so glyph outlines are
mirrored (font units are Y-up, composition space Y-down) and each cluster's
outline sits in `instance_sources` **once per distinct cluster**, addressed by
`source_index`. Outlines keep their curves as `in_tan` / `out_tan` cubics,
which `rasterize` already flattens.

Two ceilings, both stated in the module: bidi reordering is per paragraph
rather than per line (exact for single-direction paragraphs), and a paragraph
is shaped once with the lines cut out of that result (a kerning pair spanning
a break keeps its mid-line width; harfbuzz's `UNSAFE_TO_BREAK` is the upgrade
path). Costs are in `docs/dev/perf-baseline.md` — 0.28 ms for 1000
characters uncached, 1.7% of a 60 fps frame, so there is no glyph cache.

`resolve` never fails: a family that is not installed answers with the face
compiled into the binary, `is_fallback = true`, and one warning per distinct
query. The same query returns the **same `Arc`**, and two queries landing on
one file share its bytes — which is what keeps a per-frame graph from
reloading a 4.5 MB face.

### `registry` — node templates for the editor

```rust
NodeTemplate::new(type_key, display_name, NodeCategory)
    .with_input(InputPort { name, accepted_types })
    .with_output(OutputPort { name, data_type })
    .with_param(Parameter { key, value })
    .with_param_range(key, hard, ui)     // ParamRange: hard = clamp bound,
    // ui = default editing span (slider/scrub); ui must be within hard.
    // Every numeric default param MUST declare one (builtin test enforces).
    .with_param_options(key, options)    // FIXED closed option set for a
    // String param → Properties renders an enum dropdown (merge `operation`,
    // math.scalar `op`)
    .with_contextual_param_options(key, ContextualKind)   // the candidates
    // come from WHERE THE NODE SITS, not from the template. Closed enum
    // (SiblingLayer, CompLayer, LayerOutputPort), never a closure:
    // NodeTemplate is data that is cloned and compared, and the resolution
    // must stay in ravel-core.
    .with_output_options([OutputPort, ..])   // the CLOSED CANDIDATE SET for a
    // node whose output ports the USER picks (layer.info, comp.info). Empty for every
    // ordinary node. Name and type travel together, so a panel offering these
    // adds and removes whole ports and never decides what one carries — the
    // same division ParamOptions draws for parameters.
    .with_param_role(key, ParamRole)     // Position | Size: what a vector
    // param means on the canvas. The Viewer's ParamManipulator puts a handle
    // on it; Size is measured from the node's first Position param.
    // Channel2/Channel3 only, and a param driven by a connected port gets no
    // handle. Drag writes are clamped to the param's hard ParamRange.
    .with_derived_params(keys, on, equals, DerivedFrom)   // those `keys` are
    // RESOLVED BY THE NODE while its `on` parameter reads `equals`, so their
    // Properties rows are read-only (`1920 ← auto`) and the stored values are
    // an inert fallback — including a value a connected port is driving: the
    // derivation OUTRANKS the edge on a row that is both, because the
    // processor's derived branch reads no parameter at all. The rows also
    // lose their keyframe and expression toggles, and the deciding parameter
    // itself cannot be keyed. One call per derivation: the keys share the
    // condition. `shape.rect`'s center/width/height under `sizing = "auto"`
    // are the only ones today.
    .with_param_group(name, keys)        // one Properties section per group,
    // in declaration order (a Vec, not a map: the order IS the display
    // order). Heading = locale key `node.<type_key>.group.<name>`. Keys the
    // template does not have are dropped where the sections are built, and a
    // key named twice belongs to the first group. Params in no group stay in
    // one leading `properties.section.parameters` section, so a template that
    // declares nothing looks exactly as it did. Builtin tests enforce: real
    // keys, no repeats, and all-or-nothing coverage per template (the
    // transform section's group does not trigger the coverage rule — it is
    // one call, not the author sorting these rows).
    .with_transform_section()            // the node's geometry output is
    // moved, turned and scaled by parameters OF ITS OWN, applied after its
    // processor runs: translate/rotation/scale/use_centroid/pivot, spelled,
    // defaulted and ranged exactly as `geometry.transform` spells them, in
    // the `transform` group. No node is inserted and nothing is hidden from
    // the node editor. `translate` gets NO ParamRole::Position here — a node
    // with an intrinsic place of its own (`shape.rect`'s center,
    // `text.layout`'s position) keeps that one, and a node without declares
    // the role at its own call site, because two Positions on one node make
    // the drag target an accident of declaration order.
    // `builtin::has_transform_section(type_key) -> bool` is the single answer
    // to "does it" (backed by `builtin::TRANSFORM_SECTION_NODES`); a consumer
    // asks it instead of matching type keys, and a builtin test requires
    // every geometry-emitting template to be in one list or the other.
    // `registry::TRANSFORM_SECTION_PARAMS` / `TRANSFORM_SECTION_GROUP` name
    // the keys and the group.
registry.param_range(type_key, param_key) -> Option<&ParamRange>  // .clamp(v)
registry.param_options(type_key, param_key) -> Option<&[String]>
    // the FIXED values only; a contextual declaration answers None here
registry.output_options(type_key) -> &[OutputPort]
    // the candidate set, empty for a type whose template fixes its outputs.
    // template.output_option(name) turns one name back into its port
registry.param_option_source(type_key, param_key) -> Option<&ParamOptions>
    // ParamOptions::{Fixed(Vec<String>), Contextual(ContextualKind)} — the
    // declaration itself, for a reader that can supply a context
registry::contextual_options(ContextualKind, &Node, &Composition,
    Option<LayerId>) -> Vec<ParamOption>
    // ParamOption { value, label }: the value an edit writes and the text the
    // user reads, SEPARATE — a layer is addressed by LayerId and read by name.
    // `owner` is the layer owning the node's network; None means the node
    // belongs to no layer, and SiblingLayer then answers EMPTY (a node whose
    // own place in the stack is unknown must not be offered a self-reference).
    // A stale owner (a LayerId the composition no longer holds) is treated
    // as None, not as "every layer is a sibling".
    // SiblingLayer keeps `comp.layers` order, drops the owner, and labels
    // `"{row}. {name}"` where row is the TIMELINE ROW: `comp.layers` is
    // bottom-most first and the Timeline draws its last element first, so
    // row = comp.layers.len() - index. Never the layer id, never the index
    // itself, never the position in the candidate list. The conversion lives
    // only in `composition::timeline_row(index, total)`, which
    // `registry::layer_param_option(index, total, layer)` and `layer.info`'s
    // `index` port both call.
    // CompLayer is SiblingLayer WITHOUT the owner dropped, for a reader that
    // evaluates nothing and may therefore name its own layer (layer.info).
    // LayerOutputPort reads the NODE's own `layer` parameter — the candidates
    // are the ports of the layer that names, so neither the composition nor
    // the owner decides them. They are the target layer's `net.out` node's
    // INPUT ports (a layer's outputs, REQ-LAYER-002/003), each reading as
    // itself, and a reference that resolves to nothing offers nothing.
registry.param_role(type_key, param_key) -> Option<ParamRole>
ParamCondition { key, value }.holds_for(&Node) -> bool
    // "while the node's `key` parameter reads `value`" — the ONE predicate a
    // declaration may use to depend on another parameter of the same node.
    // Shared by ColorParam::When and DerivedParam; do not write a second one.
    // Reads the CONSTANT string spelling only (`ParameterValue::as_str`), so
    // an animated string decides nothing.
registry::derived_param(&NodeRegistry, &Node, key) -> Option<&DerivedParam>
    // DerivedParam { condition: ParamCondition, from: DerivedFrom } — the
    // declaration IF it holds for this node right now. The counterpart of
    // `is_color_parameter`: the template declares, the node's own parameters
    // decide. A Properties row asks this; it NEVER matches on type_key.
DerivedFrom::CompFrame       // the composition frame, (0,0)–(w,h)
registry::is_mode_parameter(&NodeRegistry, type_key, key) -> bool
    // `key` is a MODE: a parameter some DerivedParam condition reads. Not an
    // ordinary string — it decides the shape of other rows, so no reader may
    // offer to animate it or draw a sampled value.
registry::mode_param(&Node, key) -> Option<&str>
    // the one mouth every reader of a mode goes through, declarations and
    // processors alike. The CONSTANT spelling only: an animated mode decides
    // nothing, everywhere, so the panel (which cannot sample) and the
    // processor (which could) still agree. A String exposes no wire type, so
    // an edge cannot drive a mode either.
registry::comp_frame_rect(resolution) -> DerivedRect { center, width, height }
    // the typed derivation, for a processor. `shape.rect` under
    // `sizing = "auto"` answers exactly `net.in`'s base_quad, vertex for
    // vertex — which is what lets the Solid layer template sit on this node
    // without moving a pixel.
registry::derived_param_value(DerivedFrom, key, resolution) -> Option<Vec<f32>>
    // the same derivation for a reader that has only a parameter key (the
    // Properties row): one component for a scalar, two for a point. None for
    // a key the derivation does not name. Delegates to `comp_frame_rect`, so
    // the panel and the processor cannot drift (MED-APP-21).
PIECE_MODE_PARAM = "piece_mode" / PIECE_MODE_WHOLE = "whole"
    / PIECE_MODE_INSTANCES = "instances"
    // what a `scatter.*` deals out. A DIFFERENT AXIS from `source_mode`,
    // which the similar spelling makes worth repeating: this decides what
    // the pieces ARE, `source_mode` the ORDER they are handed out in.
    // `instances` splits EVERY connected wire (wire order, then instance
    // order) into one list — a mode that only worked on one wire would be a
    // control the user can pick and not get. **A processor falls back to
    // `whole`**: a node stored before the parameter existed loads without it.
SIZING_PARAM = "sizing" / SIZING_AUTO = "auto" / SIZING_FIXED = "fixed"
    // `auto` means "whatever this node can derive", NOT "the composition
    // resolution" — a node reading an input keeps the same word when RoD
    // lands. **A processor must fall back to `fixed`**: a node stored before
    // the parameter existed loads without it, and reading that as `auto`
    // would resize every saved rectangle. Nothing backfills the parameter,
    // so an older `shape.rect` has no mode row at all.
registry::position_param(&NodeRegistry, &Node) -> Option<&Parameter>
registry::position_param_key(&NodeRegistry, &Node) -> Option<&str>
    // the node's ParamRole::Position parameter — the FIRST declared one, the
    // convention ParamRole::Size measures against. The single answer to
    // "where does this node think it is": the Viewer's manipulator draws its
    // handle on it and the bbox drag writes the move into it. Do not spell a
    // parameter name into a move path — that literal was a second source of
    // truth, and a node declaring the role got a handle it could not be
    // dragged by (`text.layout`'s `position`). None = not movable by a drag.
    // Resolved from the TEMPLATE's default_params, NOT from node.parameters:
    // a node saved before the template declared the parameter does not carry
    // it and nothing backfills one at load (the `normalize_*` passes are
    // ports and type aliases only), so reading the node would answer None
    // for every older document. The lifetime says so — the result borrows
    // the registry, not the node. `position_param` hands back the whole
    // declaration because an edit needs the DEFAULT too: it is the origin an
    // older node's geometry was placed at AND the arity/channel shape the
    // write must produce (`geometry.sort`'s center and a transform section's
    // `translate` are Channel3, every other Position is Channel2). `position_param_key` is that read for its name
    // alone. A write to a parameter the node lacks INSERTS it, the way
    // `ravel_ui::document::bind_media_asset_id` does; undo restores the
    // document snapshot, so the inserted parameter leaves with it.
template.param_group_declarations() -> &[(String, Vec<String>)]
template.create_node(id) / registry.create_node(type_key, id) -> Node
    // NOT a pure function of the template for one type key: a `subnet`
    // template declares no ports, so this builds the inner net.in/net.out pair
    // (`network::seed_subnet_node`) and takes the pins from THAT — which MINTS
    // TWO GLOBAL NodeIds. Every other template is pure. Callers that probe
    // templates speculatively (the palette's connectability filter) therefore
    // burn ids; harmless, but do not assume creation is free.
register_builtins(&mut NodeRegistry)   // registry/builtin.rs — update the
    // count/category tests there when adding a template
registry.categories() -> Vec<NodeCategory>   // present categories, in
    // declaration order (the discriminant), which the add-node menu order in
    // `panels/node_editor.rs::node_category_order` mirrors
NodeCategory::{Geometry, Scene, Field, Image, Color, Time, Utility}
    // data-domain groupings, each 1:1 with the port colour of its domain's
    // data type (Scene => SCENE). Adding a variant touches the enum,
    // `port_colors::category_color`, `assets::RavelIcon::for_category`,
    // `node_category_order` / `node_category_label`, and the
    // `panel.node_graph_menu.category.*` locale keys
```

`NodeTemplate.label` is an English literal that seeds the created node's
`metadata.label` (and thereby detects user renames); the UI does not display
it directly — display labels come from the locale entry
`node.<type_key>.label` (see `ravel-ui` `node_locale` below), falling back
to the `type_key`.

### `undo`

```rust
UndoStack::<T: Clone>::new(initial).with_max_history(n)
    .push(state) / .undo() / .redo() / .current() / .can_undo() / .can_redo()

// Journal (crash recovery): length-prefixed entries behind an 8-byte header
// (magic "RVLJ" + u32 JOURNAL_FORMAT_VERSION). Legacy headerless files and
// mismatched versions are discarded (writer truncates on open, reader skips
// with UnsupportedVersion) — the bincode layout has no cross-version
// guarantees, and `Node` field additions must never use
// `skip_serializing_if` (it desyncs the journal's field layout).
```

`.ravprj` saves publish a fully written, synced same-directory temporary file
through an atomic replacement and retain the previous revision as `.bak`.
`ProjectFile::load_with_backup` validates and opens that backup when the main
archive is unreadable, except for `MigrationError::TooNew` (never silently
roll a newer project back to an older revision).

### `runtime::eval_service` — background evaluation (UI non-blocking)

```rust
InvalidationHint::{None, Params(Vec<NodeId>),
    Shell { scopes: Vec<ShellScope>, params: Vec<NodeId> }, Structural}
    // merge order: Structural > Shell > Params > None. Shell unions its
    // scopes (`ShellScope { comp, layer: Option<LayerId> }`; `layer: None`
    // = the whole composition, absorbing that comp's per-layer entries) and
    // KEEPS a merged Params in its own `params` rather than absorbing it.
    // Posted by shell edits (transform / timing / opacity / audio) so that
    // nodes reading shell fields off the Document can be dirtied
    // (`Evaluator::invalidate_shell_readers`) — deliberately *not*
    // Structural, which a scrub would pay per mouse move (RESP-3, #193)
InvalidationHint::shell(CompId, Option<LayerId>) -> InvalidationHint
trait EvalWorkerHooks: Send {          // host-supplied, runs on the worker
    fn sync(&mut self, &mut Evaluator, &Graph, Option<&Document>, &InvalidationHint);
    fn finalize(&mut self, &Arc<dyn NodeData>, &EvalContext)
        -> Option<Arc<dyn NodeData>>;   // None = failed: the raw value is
                                        // delivered but never cached
    fn reconcile_evictions(&mut self, Vec<Evicted>) -> Vec<Evicted>;
        // routes shared-budget evictions; default is the identity. A hooks
        // impl that owns a cache under the same CacheBudget MUST drop the
        // ids it owns and return the rest (plus anything it was holding for
        // someone else) — an id nobody drops leaves the budget counting
        // fewer bytes than the process holds (`cache_budget`). GpuEvalHooks
        // overrides it for the shared decode cache (CACHE-8)
}
EvalRequest { graph, nodes: Vec<NodeId>, comp: Option<CompId>,
    path: Vec<PathSegment>, ctx, document: Option<Arc<Document>>, hint }
    // document → Evaluator::set_document AFTER EvalWorkerHooks::sync
    // (scoped invalidation). A Structural hint resets the evaluator first,
    // and the reset drops any document installed beforehand, so installing
    // it earlier would lose it;
    // non-empty path evaluates via evaluate_at
    // comp: Some opts target 0 into the frame cache (CACHE-5). Ignored for a
    // non-empty path or a request without a document; None keeps the
    // pre-CACHE-5 behaviour (renders, benchmarks)
    // nodes are pulled in order through one Evaluator, so a target upstream
    // of an earlier one is a cache hit; a failing target does not stop the
    // rest. Coalescing is per request, so all targets survive or none do
EvalService::spawn(hooks, on_update)   // dedicated thread "ravel-eval-service"
EvalService::spawn_with_budget(hooks, SharedCacheBudget, on_update)
    // the application's form: the worker builds its Evaluator on its own
    // thread, so the budget has to be handed in at spawn
EvalService::spawn_with_config(hooks, EvalServiceConfig, on_update)
EvalServiceConfig { budget: Option<SharedCacheBudget>,
                    read_ahead: Option<ReadAhead>,
                    generation: u64,
                    sim_jump_frames: Option<u64> }
    // sim_jump_frames: a jump through a stateful node longer than this is
    // answered at once with EvalUpdate { provisional: true } and confirmed
    // (same generation, provisional: false) after the fill on the worker; a
    // newer request drops the fill's answer. None (default) = every update is
    // final. A consumer fences on (generation, provisional): the final
    // answer of a generation replaces its provisional one, never the reverse
    // (ravel-app: ProjectState::fence_at clears the provisional state)
    // generation is where `request` starts counting: 0 for a session's first
    // worker, the retiring worker's latest_generation() for one replacing it
    // on a new GPU device epoch (GPULOSS-2). A replacement restarting at 0
    // would have every frame of the new epoch dropped on the consumer's fence
ReadAhead { idle: Duration, frames: u64 }   // CACHE-9; ::DEFAULT_IDLE 250ms,
    // ::DEFAULT_FRAMES 24. Off in spawn/spawn_with_budget: a render, a
    // benchmark and a test counting process() calls evaluate only what they
    // asked for. On in ravel-app's viewer service and nowhere else
ProcessorSync<'a>            // what `sync` gets: register / processor /
    ::new(&mut Evaluator)    // invalidate_node, and nothing else

EvalService                  // the four below are EvalService, not ProcessorSync
    .request(EvalRequest) -> u64              // generation; latest-wins queue
    .request_speculative(EvalRequest)         // CACHE-9; &self, no generation,
        // no on_update, own queue that any interactive request discards.
        // The idle trigger posts through this same path. An in-flight
        // speculative evaluation also yields — see Evaluator::set_read_ahead
    .cancel_pending() / .latest_generation()
    .frame_cache() -> &SharedFrameCache       // shared with the worker
    .shutdown(self) -> Option<JoinHandle<()>> // same stop order as Drop
        // (closing the channels), plus the handle. Join it off the UI thread:
        // the worker's evaluator, hooks and texture pool are charged to the
        // shared budget until its thread returns, so a device epoch swap
        // builds the replacement only after this join (GPULOSS-2)
EvalOutput = Result<Arc<dyn NodeData>, EvalError>  // one target's outcome
EvalUpdate { generation, frame, timings,          // worker thread; timings
    provisional: bool,                            // stateful node showed an older state
    results: Vec<(NodeId, EvalOutput)> }
    // one entry per requested node, in EvalRequest::nodes order; timings are
    // aggregated over every target and feed the node editor's load readout
```

Consumers publish updates monotonically: any update newer than the last
published generation is shown (requiring `generation == latest_generation()`
starved the viewer whenever one evaluation outlived one playback tick);
`cancel_pending()` returns a fence generation that blocks in-flight results.
`ravel_nodes::GpuEvalHooks` (`crates/ravel-nodes/src/eval_hooks.rs`) owns
`GpuContext` + `ShaderManager` + the worker's `MediaFrameCache`, maps hints to
`register_all_processors` /
`processor_for_node` (searching the document's layer networks too), and
rasterizes `Geometry` outputs for the Viewer. `.with_display_transform()`
adds the viewer's display transform (`CM-7`): `finalize` then finishes the
frame on the GPU and yields a `ravel_nodes::DisplayFrame` (display-encoded
BGRA8, `width()` / `height()` / `bgra()` / `linear()`) instead of a linear
`FrameBuffer`,
which shrinks the readback to four bytes a pixel. **Only the interactive
viewer opts in** — the export worker and `ravel-cli` need the linear frame
their own `to_output_space` step encodes. `set_display_lut(Option<CubeLut>)`
installs a user `.cube` on the hooks that have one; there is no UI for it
until `CM-8`. `.with_display_channel(Arc<AtomicU32>)` points the transform at
a `DisplayChannel` cell the host writes (`INSP-2`) — read per dispatch, so a
switch reaches the next frame; order-independent with
`.with_display_surface_mode(Arc<AtomicBool>)`, which does the same for the
zero-copy surface flag, and with
`.with_display_pixel_readout(Arc<AtomicBool>)`, which makes every produced
`DisplayFrame` carry `linear()` — a CPU copy of the frame the display bytes
were made from, for the viewer's pixel readout (`INSP-3`). `None` whenever
that cell is clear, so a session that never asks for values pays nothing.
A `Params` hint whose node
already has a processor reporting `rebuild_on_node_change() == false` is
served by `Evaluator::invalidate_node` instead of a rebuild — a GPU
processor's construction compiles a shader and creates a pipeline.

### `runtime::frame_cache` — the output-stage frame cache (`CACHE-5`)

```rust
SharedFrameCache::new(Option<SharedCacheBudget>)   // EvalService builds one
    .cached_ranges(CompId, &EvalContext) -> Vec<Range<u64>>
        // half-open integer-frame spans; the timeline's cache band (CACHE-6).
        // Filters with CacheIdentity::mismatch itself — every axis, not a
        // subset — so a reported frame is always one a request would hit
    .stats() -> FrameCacheStats { hits, misses_by_reason, entries,
        bytes_by_tier }                            // .hit_rate() / .bytes(Tier)
    .invalidate_comp(CompId) / .clear()
    .version() -> u64            // moves only when the cached set changes;
                                 // read it before recomputing a band
```

Invalidation (`CACHE-7`) picks the compositions from the document diff and the
*frames* from the hint: an `InvalidationHint::Params` whose every node resolves
to an owning layer — and only when every coalesced request carried one — drops
that layer's `[start_frame, start_frame + duration)` (padded one frame each way
for shutter samples, plus the spans of any layer parented to it) instead of the
whole composition. Anything else keeps the whole-composition drop. A
composition placed in another through a `precomp` node also invalidates the
containing layer's span in the parent, which the diff cannot see on its own
because the parent's own `Arc` never moved.

The Timeline's band reads it through two hops that keep GPUI out of the
cache: `ProjectState::publish_cache_band` writes `panels::CacheBandState`
(a `BTreeMap<CompId, Vec<Range<u64>>>`) when an evaluation completes and the
ranges changed, and `TimelinePanel::cache_band_spans(&[Range<u64>], width)`
(ravel-ui) turns them into ruler pixels through `loop_range_span`. **Nothing
observes the global** — the panel reads it during a repaint it was already
making (`HIGH-21`).

Sits **outside** evaluation: the worker consults it before `evaluate_at` and
fills it with the finalized value, so a hit costs neither a `process()` call
nor the GPU→CPU readback `finalize` performs. Keyed by `(CompId, TimeKey)`
plus the evaluator's own `CacheIdentity` match — `precision` by order, every
other axis by equality, which is why an export's `F32` request can never be
served a reduced preview entry. Invalidation is per composition and driven by
the same document diff `Evaluator::set_document` reads (`Arc<Composition>`
identity), not by `InvalidationHint`: many document commits carry
`InvalidationHint::None`. Entries hold `CacheKind::Frame(Tier)` reservations,
tier chosen from the stored value's `is_gpu_resident()`.

### `runtime::render` — sequential render worker and queue

```rust
RenderJob { document: Arc<Document>, comp: CompId, range: Range<u64>,
    encoder: Box<dyn Encoder>, output: RenderOutput, overwrite }
    ::new(document, comp, range, encoder, output)   // OverwritePolicy::Refuse
    .with_overwrite(OverwritePolicy::Replace) / .frame_count()
RenderOutput::{Sequence(ImageSequenceOutput), Container(PathBuf)}
    .color_space() -> ColorSpace   // what the encoder is handed: the output
        // format decides, never the encoder (`CM-4`). Container -> DISPLAY.
    .occupied_paths(Range<u64>) -> Vec<PathBuf>    // one per frame, per name
    .conflicts(Range<u64>) -> Vec<PathBuf>         // the occupied subset; the
        // worker's own OverwritePolicy::Refuse check, callable by a front end
        // that wants to refuse earlier (ravel-cli, before it builds a GPU)
occupied(&Path) -> bool   // symlink_metadata, not exists: a link to nowhere
        // still occupies the name. What conflicts() filters by, and what a
        // front end asks about output the worker knows nothing about
        // (ravel-cli's companion WAV)
OverwritePolicy::{Refuse /* default */, Replace}
RenderQueue::spawn(hooks, on_event)      // thread "ravel-render-worker"
RenderQueue::spawn_with_budget(hooks, SharedCacheBudget, on_event)
    .submit(RenderJob) -> RenderJobId    // never blocks; jobs run in order
    .cancel(RenderJobId)                 // queued: before compile/begin;
                                         // running: next frame boundary
    .shutdown()                          // closes and joins; Drop does not
                                         // join — both drain what was queued
RenderJobId          // Copy + Ord + Hash; identifies a job in every event
    .raw() -> u64    // and Display — the form for logs and the CLI's output
    ::from_raw(u64)  // names an existing id; only `submit` issues them. For a
                     // caller reading one back off machine-readable output,
                     // and for a presenter's tests (the queue panel's rows)
RenderEvent::{Started, Progress, Completed, Cancelled, Failed}
    .job() -> RenderJobId / .is_terminal()
RenderError::{CompositionNotFound, EmptyRange, Compile, OutputExists,
    Eval, NotAFrame, Encode, WorkerGone}
CONFLICT_SAMPLE: usize    // paths OutputExists lists; its `total` is exact

JobProgress::started(&RenderEvent) -> Option<Self>   // Some for Started only
    .observe(&RenderEvent) -> bool   // false = another job's event, ignored
    .job() / .total_frames() / .rendered() / .last_frame() / .state()
    .is_finished() / .fraction() -> f32
JobState::{Running, Completed, Cancelled, Failed { message }}
```

`JobProgress` folds the event stream into "n of m frames, running" once, for
every consumer: `ravel-cli`'s progress line and the render queue panel
(`EXPORT-5`) read the same numbers. It holds no user-visible text — the
`Failed` message is `RenderError`'s own `Display`, a diagnostic; a localized
sentence is the caller's job through `t!`.

A second worker rather than a mode of `EvalService`, whose latest-wins queue
would drop frames. It runs its own `Evaluator` (`reset` per job, so the cache
budget survives), takes the same `EvalWorkerHooks` — pass a **separate
instance**; the `GpuContext` inside is what is meant to be shared — and
requests `Quality::Final` with `Precision::F32` for every frame, so no
preview-grade or reduced-precision cache entry can reach an export. Each job
emits `Started` and then exactly one terminal event; a failed one does not
stop the queue.

Every abandoned job calls `Encoder::abort`, **including one whose `begin` or
`finish` returned `Err`** — the trait requires both to leave the encoder
abortable, because a container can fail partway through its header or trailer
and `Drop` is not obliged to notice. A cancellation is discarded once the job
has terminated, so the queue's cancellation state is bounded by the jobs
outstanding rather than by the jobs ever submitted.

`submit` never blocks and never silently drops a job: if the worker thread is
gone (a hook or an event callback panicked) the job is reported as
`WorkerGone` on the caller's thread before `submit` returns, so a returned
`RenderJobId` always reports a terminal event.

Before evaluating anything, a job whose `output` names files that already
exist fails with `OutputExists` unless it opted into `Replace`: `abort` keeps
files it did not create, so a cancelled re-render would otherwise leave a
sequence that is part new and part old. The check is per file name, which is
what lets several processes write disjoint `--range` slices into one
directory. `output` must describe what `encoder` writes — build both from one
`ImageSequenceOutput`.

### `runtime::playback` — frame-accurate transport clock

```rust
PlaybackClock::new(fps: FrameRate, duration_frames: u64)   // stopped at 0
    .play(now: Instant) / .pause(now) / .toggle(now) / .stop()
    .seek(frame, now) / .step(±delta, now) -> u64          // step pauses
    .current_frame(now) -> u64   // closed-form from play origin: jitter
                                 // drops frames but never drifts the clock
    .set_loop_range(Option<LoopRange>, now)  // re-anchors at the shown frame
LoopRange::new(a, b)             // inclusive, ends ordered
    .contains(frame) / .frame_count() / .wrap(frame) / .clamped_to(duration)
PlaybackState::{Stopped, Playing, Paused}
```

The time source is an argument; `ravel-app`'s `Transport` wraps it with
`ClockSource::Wall(Instant)` / `ClockSource::Audio(&SyncClock)` (audio-plan
unit 3): the audio device clock is the master while the active composition
has audio tracks and an engine runs, otherwise playback falls back to the
wall clock. Reaching the end pauses on the last frame — unless a `LoopRange`
is set, in which case `current_frame` folds the position back to the in point
instead (refactor-plan-0808 unit 9). See
`docs/implementation/M0-foundation/playback-foundation.md` and
`docs/implementation/M1-correctness/audio.md`.

### `media::encode` — render output and encoder availability

```rust
trait Encoder: Send {                        // beside MediaWriter, not on it
    fn begin(&mut self) -> MediaResult<()>;
    fn write_frame(&mut self, frame: &FrameBuffer, index: u64) -> MediaResult<()>;
    fn finish(&mut self) -> MediaResult<()>;
    fn abort(&mut self) -> MediaResult<()>;   // removes only what it created
}
enum PngDepth { Eight, Sixteen }          // Default::default() == Eight
    .bits() / .max_value()                // 8 → 255, 16 → 65535
enum SequenceCodec { Png(PngDepth), Exr }
    .image_format() -> ImageFormat
    .color_space() -> ColorSpace      // Png -> DISPLAY, Exr -> WORKING
    .from_image_format(ImageFormat, PngDepth) -> Option<Self>   // None: TIFF/DPX

// The stage in front of Encoder (`CM-4`). The trait knows nothing about
// colour; the render worker converts once, then hands the frame over.
// Borrowed unchanged for the working space, so an EXR costs no copy.
to_output_space(&FrameBuffer, ColorSpace) -> Cow<'_, FrameBuffer>
ImageSequenceOutput::new(directory, prefix, suffix, codec, padding)
    -> MediaResult<Self>              // Err: prefix/suffix could escape the dir
    .directory() / .prefix() / .suffix() / .codec() / .padding()
    .frame_path(frame: u64) -> PathBuf   // always inside .directory()
    .audio_path(Range<u64>) -> PathBuf   // the companion WAV: same directory,
        // prefix, suffix and padding, named for the absolute *inclusive*
        // range — `frame_0100-0199.wav` beside `frame_0100.png …`
remove_partial_output(paths) -> MediaResult<()>   // shared abort helper
```

`ImageSequenceOutput`'s fields are private and its name components validated:
they are pasted into a file name joined onto `directory`, so a `../` would move
both the write and the `abort` cleanup outside it. A named `PlatformApi` is
always one the build target can have — when a target's only routes belong to
other systems the reason is `NoPlatformRouteOnThisOs`.

`SequenceCodec` rather than an `ImageFormat` plus loose options: the bit depth
only means something for PNG, and formats Ravel cannot write have no variant,
so `ImageSequenceEncoder::new` cannot fail. The depth is chosen by
`ravel-cli render --png-depth 8|16` (`EXPORT-3`); the export dialog picks it up
in `EXPORT-5`.

`.with_overwrite(OverwritePolicy::Refuse)` makes the final placement itself refuse
to replace (`hard_link`, atomic; filesystems without hard links fall back to a
fresh existence check before `rename`). The default is `Replace`; the app and
CLI pass the job's policy.

`MediaWriter` writes one container with interleaved streams; `Encoder` is the
render worker's contract and also covers the `n`-files case. `index` is the
**absolute** frame number, so a split range names files consistently. After
`abort` — or a drop between `begin` and either terminator — nothing the
encoder created remains on disk, and nothing it did **not** create is removed:
a frame that replaced an existing file stays off the cleanup list, so aborting
a re-render never deletes the previous output.

```rust
enum EncodeTarget { ImageSequence(ImageFormat), Video(VideoCodec) }
enum EncodeRoute  { Native,
                    FfmpegSoftware { encoder: &'static str },
                    Platform { api: PlatformApi, encoder: &'static str } }
enum UnavailableReason { FfmpegNotLinked,
                         FfmpegEncoderMissing { candidates: Vec<&'static str> },
                         PlatformApiUnavailable { api: PlatformApi },
                         NoPlatformRouteOnThisOs,   // e.g. ProRes off macOS
                         NotOffered }
enum Availability { Available(EncodeRoute), Unavailable(UnavailableReason) }
EncoderAvailability { target, availability }.is_available() / .route() / .reason()
enum PlatformApi { VideoToolbox, MediaFoundation, Vaapi }
    .id() -> &'static str          // locale key / machine-readable
    .is_native_to_build_target() -> bool

trait EncoderProbe { ffmpeg_linked / has_ffmpeg_encoder(name) /
                     platform_api_available(api) }
enumerate_encoders(&dyn EncoderProbe) -> Vec<EncoderAvailability>   // pure
```

Codec support cannot be compiled in: it depends on the linked FFmpeg build and
the host platform. `enumerate_encoders` returns **every** target in a fixed
order, each with a route or a structured reason, so the UI shows a disabled row
that explains itself. Reasons carry no prose — the caller renders them with
`t!`. Implementations live in `ravel_media::encode`: `ImageSequenceEncoder`
(PNG / EXR, no FFmpeg, so it works in every build) and `available_encoders()`
= `enumerate_encoders(&RuntimeProbe)`. `docs/implementation/M3-responsiveness/render-export.md`
unit `EXPORT-1`.

An image sequence carries no sound, so the same module holds
`WavWriter::create(path, sample_rate, channels)` / `.write_samples(&[f32])` /
`.finish()` — 32-bit float (`WAVE_FORMAT_IEEE_FLOAT`), FFmpeg-free for the
same reason the sequence writer is, and **removed on drop unless `finish` ran
to completion**, so neither an abandoned render nor a `finish` that dies
partway through the length fields leaves a soundtrack. Float rather than
16-bit PCM: `Mixer::mix` produces `f32`, so the delivered file neither
quantises nor clips, matching the precision argument EXR rests on. RIFF sizes
are `u32`, so past ~4 GiB it refuses rather than wrapping; a rate or channel
count whose byte rate or block align does not fit its header field is refused
by `create` for the same reason (`EXPORT-4`).

**The transfer function is applied in front of the encoder, not inside it**
(`CM-4`): `to_output_space` converts the frame once, so a PNG or a video
carries display-encoded values while **an EXR is written in the working space
— linear, the precision argument EXR rests on made true**. See
`docs/specifications/color-management.md` for the norm and the
`encode::sequence` module docs for the writer side.

## ravel-nodes — built-in processors

`register_all_processors(&mut Evaluator, &Graph, &GpuContext, &mut ShaderManager, &Arc<Mutex<TexturePool>>, &MediaFrameCache)`
maps `Node::type_key` → processor and recurses into subnet inner graphs;
`processor_for_node(&Node, &GpuContext, &mut ShaderManager, &Arc<Mutex<TexturePool>>, &MediaFrameCache)`
builds one node's processor (processors never capture parameter values —
edits only require dirty marking, not a rebuild; the GPU ones say so via
`NodeProcessor::rebuild_on_node_change() == false`) and returns it wrapped by
`transform_section::wrap(&Node, Arc<dyn NodeProcessor>) -> Arc<dyn NodeProcessor>`,
a no-op unless `registry::builtin::has_transform_section` says the type
declares one — one site, so no consumer repeats the type-key match. The
wrapper reads its values off the `ResolvedParams` of **every** `process`
(capturing them would strand a processor that opts out of rebuilding at its
pre-edit transform, since `GpuEvalHooks::sync` answers such an edit with
`invalidate_node` alone) and delegates `rebuild_on_node_change` /
`is_time_dependent` to the inner processor. The applying code is
`geometry::apply_transform(&Geometry, &ResolvedParams) -> Result<Cow<'_, Geometry>>`,
`geometry.transform`'s own body, shared the way `ops::stroke_reach` is:
`Cow::Borrowed` is the identity answer, so both callers hand their input
`Arc` straight back instead of cloning a geometry that would come back
unchanged. A non-`Geometry` output passes through untouched;
`shared_texture_pool(&GpuContext)` makes a standalone per-eval-worker pool
with a fixed 512 MiB idle budget (tests, examples).
`shared_texture_pool_with_budget(&GpuContext, SharedCacheBudget)` is the
application's form: the pool then holds no limit of its own and its idle
allowance is the VRAM the budget has left after the resident textures,
re-read on release (an approximation that follows, not a hard instant cap).
The last argument is the shared decode cache
(`ravel_media::frame_cache::MediaFrameCache`, `CACHE-8`): one per evaluation
worker, keyed by `(resolved path, input ColorSpace, stream index, frame)` so
two layers on one clip decode it once and a relinked asset cannot hit the old
path's frame. `MediaFrameCache::new(SharedCacheBudget)` is the application
form (`CacheKind::MediaFrame`, LRU by the budget alone);
`MediaFrameCache::standalone()` is the fixed-budget one for tests and
examples, mirroring `shared_texture_pool`.

A GPU processor gets its pipeline from
`ShaderManager::compute_pipeline(name, source, entry_point, layout, workgroup_size)
-> GpuResult<Arc<ComputePipeline>>`, which compiles (cached by source hash,
validated once per distinct source) and builds the pipeline (cached by shader
hash + entry point + layout + workgroup size) in one call — N nodes of a type
share one pipeline. `created_pipeline_count()` / `cached_module_count()` /
`validated_count()` expose the counters for tests.

The same WGSL reaches a non-wgpu backend through `ravel_gpu::translate`:
`translate_wgsl(name, source, ShaderTarget) -> GpuResult<TranslatedShader>`,
plus `ShaderManager::translate(name, target)` for a source the manager already
holds (a built-in embedded with `include_str!` or one registered at runtime).
`ShaderTarget::{Msl, Hlsl, SpirV}` (`ShaderTarget::ALL` is the array tests
iterate) names the language; `TranslatedShader` carries `as_text()` for MSL /
HLSL, `spirv_words() -> Option<&[u32]>` for SPIR-V, `to_bytes()` for either, and
`entry_points()` — **the names in the artifact**, which a writer renames when the
WGSL name is a keyword of the target (MSL rewrites `main`; the replacement
spelling is naga's choice, not a contract), so a backend must read them here
rather than reuse the WGSL name. No naga or wgpu type
appears in the signatures. Translation needs no device, parses and validates
through the same code as `validate_wgsl`, so invalid WGSL fails as
`GpuError::ShaderCompile` exactly as compilation would; valid WGSL that has no
expression in the target fails as `GpuError::ShaderTranslate { name, target,
message }`. One module may hold several pipelines whose `@binding` numbers
overlap (`rasterize.wgsl`) — for different reasons per target: MSL slots are
assigned **per entry point**, from the globals that entry point reaches, while
HLSL keeps one module-wide identity map because a register class per resource
kind (`b` / `t` / `u` / `s`) already separates them. A writer that cannot place
a binding drops the entry point instead of failing, so translation checks that
every entry point survived.

**No `wgpu` type appears in `ravel-gpu`'s public API** outside `interop`
(GPUBK-4), and the `gpu-facade-wgpu` lint keeps it that way. `GpuContext` has
no `device()` / `queue()` / `adapter()`; `ComputePipeline` and `RasterPipeline`
expose neither their raw pipeline nor their bind-group layout;
`PooledTexture` and `GpuFrameBuffer` hand out a `binding()`, not a texture;
`CompiledShader` keeps its module. Work is described (`ComputeDispatch`,
`QuadDraw`, `BindingDesc`, `TextureKey`) and the crate converts it once.
`GpuContext::adapter_info() -> &AdapterInfo { name, vendor, device,
device_type: DeviceType, driver, driver_info, backend: GpuBackend }` is the
crate's own descriptor — `GpuBackend` is "what is executing" (`Vulkan` /
`Metal` / `Dx12` / `Gl` / `BrowserWebGpu` / `Noop`) and is not
`interop::NativeApi`, which is the narrower "whose objects can be handed out".
Device-loss observation is also expressed without backend types:
`GpuContext::device_state() -> GpuDeviceState`, `GpuContext::epoch() -> u64`,
`GpuContext::lost() -> bool`, and `GpuContext::inject_device_loss(GpuLossReason)
-> bool` (the headless/test injection path). `GpuDeviceState` exposes the same
`epoch()` / `lost()` pair and `snapshot() -> GpuDeviceSnapshot`; its
`record_loss(GpuLossReason) -> bool` coalesces repeated callbacks and ignores
`GpuLossReason::Destroyed`. `GpuEvalHooks::device_state()`,
`TexturePool::device_state()`, and `GpuFrameBuffer::device_state()` observe the
same `Arc`-backed state. A self-created context registers the wgpu callback;
`interop::context_from_wgpu` deliberately does not replace the host callback.

`ravel_gpu::interop` is the **only** place a backend-native handle leaves the
crate, and exists for the OpenFX host (REQ-PLUGIN-001) and hardware decode
(REQ-GPU-001) alone: `native_api(&GpuContext) -> Option<NativeApi>` (safe,
`Metal` / `Direct3D12`, `None` on any other backend) says whether the two
`unsafe` accessors will answer, `native_device(&GpuContext) ->
Option<NativeDevice<'_>>` yields `id<MTLDevice>` / `ID3D12Device*` and
`native_texture(&GpuFrameBuffer) -> Option<NativeTexture<'_>>` yields
`id<MTLTexture>` / `ID3D12Resource*`, both as a borrowed non-null
`NativeHandle<'a>` (`api()` / `as_ptr()`) that owns nothing and must not be
released — under D3D12 it carries no `AddRef`. The types are deliberately not
re-exported from the crate root so every use site spells `ravel_gpu::interop`;
the `gpu-native-handle-escape` lint greps for the handle symbols themselves, so
an alias does not launder them: only `ravel-gpu`, `ravel-media` and the future
OFX crate may name them (`native_api` is exempt — it reads the adapter
description and hands out no pointer). A node processor must not — it would pin
the node to one backend and bypass dispatch batching and the pool's lifetime
bookkeeping. Work submitted straight to a native handle runs on a timeline the
dispatch batch knows nothing about, and `flush()` only *submits* the batch —
ordering the two needs `GpuContext::wait()` or a fence shared with the native
queue, not a flush.
The same module holds the device-sharing pair, which trades in wgpu objects
rather than platform ones and is judged by its own rule (`GPUBK-9`):
`interop::context_from_wgpu(instance, adapter, device, queue) -> GpuContext`
builds a context on a device someone else created (REQ-GPU-001's "UI and
compute share one device"), and `interop::wgpu_instance(&GpuContext) ->
&wgpu::Instance` is its counterpart — a toolkit that shares its device creates
its surfaces on that same instance. Receiving a device is not the escape handing
a pointer out is: it happens once at startup and bypasses neither dispatch
batching nor the pool. What it does decide is which device the whole pipeline
runs on, so the `gpu-device-sharing` lint limits the callers to `ravel-gpu` and
`ravel-app`. `crates/ravel-gpu/tests/device_sharing.rs` pins the behaviour.

GPU nodes exchange `ravel_gpu::GpuFrameBuffer` (VRAM-resident, shares
`DataTypeId::FRAME_BUFFER`; `.to_frame_buffer()` reads back, `Drop` returns
the texture to the pool). Helpers re-exported from `ravel_nodes`:
`ensure_gpu` / `ensure_cpu` / `clone_frame_value` (pass-throughs).
`ensure_gpu` deduplicates uploads inside an **upload scope**: one CPU frame
feeding N GPU nodes is transferred once, not N times. `GpuEvalHooks::finalize`
rotates the scope with `ravel_nodes::begin_upload_scope(&pool)` once per
evaluated output — the one hook *both* workers run per evaluation, where
`sync` is per request for the interactive service but per **job** for a
render, which would pin every frame's source texture for the whole export.
The memo lives in the pool
(`TexturePool::begin_upload_scope` / `memoized_upload` / `memoize_upload`),
which holds the lease for as long as the scope does. Outside a scope
nothing is remembered and every call uploads.
**Resident geometry** (`M8-platform/gpu-resident-geometry.md` unit 1).
`ravel_gpu::BufferPool::{new, with_shared_budget}` is the `TexturePool` of
buffers: `acquire(bytes, BufferUsage) -> PooledBuffer` /
`release(PooledBuffer)`, keyed by `BufferKey { capacity, usage }` where
`capacity` is the power-of-two size class (floor 256), so a column that grows
or shrinks a little reuses its buffer; contents of a reused buffer are
unspecified. `BufferUsage` (`STORAGE` / `UNIFORM` / `VERTEX` / `INDEX` /
`COPY_SRC` / `COPY_DST`, plus `COLUMN`) is this crate's vocabulary, like
`TextureUsage`. A lease that is simply *kept* is the long-lived case (a static
mesh buffer): the pool never recycles what a holder still owns.
`upload_buffer` / `begin_read_buffer` / `read_buffer` transfer through the
same counters as textures (`GpuContext::transfer_stats()`). `GpuGeometry`
(`from_geometry(ctx, &Arc<Mutex<BufferPool>>, &Geometry)`, `to_geometry()`)
holds one storage buffer per numeric `(Domain, name)` column of the point,
primitive and instance domains; topology (primitives, mesh indices, instance
sources) and the `Str` / `Detail` columns stay on a CPU `Geometry`
(`host_attribute`, `primitives`, `indices`, `sources`). It shares
`DataTypeId::GEOMETRY` with the CPU `Geometry`, so a consumer downcasts to
`GpuGeometry` first and falls back to `Geometry`. Element layout:
`column_stride` / `column_wgsl_type` (`Vec3` is a 16-byte `vec3<f32>`,
`Color` a `vec4<f32>`, `Bool` a `u32`); the buffer is larger than the data,
so `GpuColumn::len()` is the element count. In `ravel-nodes`,
`gpu_util::ensure_gpu_geometry(ctx, &pool, &dyn NodeData) -> GpuGeometryInput`
(`Resident` borrows with no transfer, `Uploaded` owns buffers that return to
the pool on drop) and `ensure_cpu_geometry` mirror `ensure_gpu` /
`ensure_cpu`. A pass that binds a pooled buffer calls
`GpuContext::mark_buffer_in_flight(&PooledBuffer, written)`: until the batch
is submitted `BufferPool::acquire` skips that buffer, `upload_buffer` flushes
before overwriting it and a readback flushes before copying a written one
(the buffer counterpart of the texture pending-use rules). `dispatch_compute` binds no pooled
buffer; `dispatch_buffers` (below) does. The first production `BufferPool` is
`scene.render`'s static mesh cache (see `ScenePass` below); a pool is built with
`BufferPool::with_vram_allowance` over the **same** `VramAllowance` as its
`TexturePool` (`TexturePool::with_vram_allowance`) so idle textures and idle
buffers together stay inside the budget's headroom.
**Buffer dispatch** (unit 2): `GpuContext::dispatch_buffers(&BufferDispatch {
label, pipeline, uniform, buffers: &[BufferBinding { buffer, written }], width,
height })` — the uniform binds at `@binding(0)`, the buffers at `@binding(1..)`
(`BindingKind::StorageBuffer` is the read-write slot, `ReadOnlyStorageBuffer` the
read-only one), the bind group is not cached, and **recording marks every bound
buffer in flight itself**, so a scratch buffer may be `release`d to its pool right
after recording. `GpuColumn::{upload(ctx, &pool, &AttributeArray), adopt(&pool,
buffer, ty, len), read(ctx)}`, `GpuGeometry::{with_column, attribute_info}`.
The production pools come from `ravel_nodes::shared_pools_with_budget(ctx,
budget) -> (texture pool, buffer pool)`, built over **one** `VramAllowance`
(`GpuEvalHooks` does); `shared_buffer_pool(ctx)` is the standalone one for tests.
`ravel_nodes::register_all_processors_with_fields` /
`processor_for_node_with_fields` take the `GpuFieldBackend` (`None` = CPU
`field.apply`); the unsuffixed functions delegate with `None`.
A GPU node's per-frame work is one
`GpuContext::dispatch_compute(&ComputeDispatch { pipeline, inputs, output,
uniform, width, height, .. })` call: inputs are `TextureBinding`s from
`PooledTexture::binding()` / `GpuFrameBuffer::binding()` (N sampled inputs
bind at `@binding(0..N)`, the output storage texture at `@binding(N)`, the
uniform block at `@binding(N+1)`), uniform buffers are reused by content
key, bind groups by (pipeline, textures, uniform) identity, and all
dispatches record into one frame-shared encoder. The batch submits only at
a flush point — a readback of a texture the batch writes, an upload into a
texture the batch uses, `GpuContext::wait`, an explicit `flush()`, or the
64-dispatch cap. In the app the viewer readback is the per-frame flush:
one submit per frame, never one per node.
`GpuContext::transfer_stats()` counts per-context uploads/readbacks and
readback staging buffers created; `GpuContext::dispatch_stats()` counts batched
submits, recorded passes (`dispatches`, one per `ComputeDispatch` or `QuadDraw`
— a different quantity from `submits`, which batching drove below one per
evaluation), and uniform-buffer / bind-group creations.
Transfers take the pool lease itself, never a texture handle:
`upload_texture(&GpuContext, &PooledTexture, &[u8])` reads the layout from the
lease's own `key`, so the copy and the allocation cannot disagree.
Readback (`ravel_gpu::transfer`) borrows its mappable buffer from a size-keyed
staging pool, waits for its own submission index rather than the whole device,
and lands the bytes in whichever container the caller keeps:
`read_texture(&GpuContext, &PooledTexture) -> Vec<u8>`,
`read_texture_shared -> Arc<[u8]>` (what
`GpuFrameBuffer::to_frame_buffer` builds the `FrameBuffer` from, with no second
copy). `begin_read_texture` / `GpuFrameBuffer::begin_readback` return a
`PendingReadback` — the backend-agnostic stand-in for an in-flight copy (no
`map_async`, no `MapMode`): `wait_timeout(d)` waits up to `d` and reports
whether the copy landed, `is_complete()` is the zero-timeout form (a real device
query, so ask for the bytes rather than spinning on it), and
`wait_into_vec()` / `wait_shared()` block until they can return them. Every
variant waits only on this readback's own submission.
A `ComputeDispatch` with an empty `uniform` declares no slot at
`@binding(N + 1)` — the parameterless case, used by the rasterizer's
unpremultiply pass.
`ravel_gpu::RasterPipeline` is the one render pipeline, built with a
`ColorTarget { format: TextureFormat, blend: BlendMode }` (no wgpu type in the
signature). Drawing is declarative like compute:
`GpuContext::draw_quads(&QuadDraw { pipeline, uniform, storage, target,
runs, .. })` — the uniform binds at `@binding(0)`, `storage[0..N]`
(read-only storage buffers, each non-empty) at `@binding(1..N + 1)`, the run's
texture at `@binding(N + 1)`, and the pass clears `target` before drawing six
vertices per instance. `runs: &[QuadRun]` is how one draw samples more than one
texture without leaving painter's order: `QuadRun { texture, instances:
Range<u32> }` records into a **single** render pass in slice order, so quad
`i + 1` still blends over quad `i` across a run boundary. Every run binds a
texture because the layout is fixed at pipeline creation — a run that samples
nothing binds the caller's placeholder. It records into
the same frame-shared encoder as compute, and `target` joins the batch's
pending-use set, so the attachment may be released to the pool immediately
after recording. The draw's storage buffers are rebuilt every draw (the
geometry differs frame to frame) and one bind group per run is created and
counted in `bind_groups_created`. Rasterize draws analytic-AA path/point quads into a
premultiplied RGBA16Float attachment, then converts to straight-alpha
RGBA32Float without a CPU transfer.

`ravel_gpu::ScenePass` (`GpuContext::draw_scene`) is the triangle pipeline
`scene.render` draws with, in `scene_pass.rs`: one render pass, one colour
attachment (the rasterizer's premultiplied `Rgba16Float`), one `DepthBuffer`
(`Depth32Float`, cleared to 1 each pass, so a held one is reusable), calls in
slice order. A `SceneCall::Mesh { buffers, object, texture, class }` draws a
`MeshBuffers` as instance `object` of the pass's per-object record array;
`DrawClass::Opaque` tests and writes depth and `Blended` only tests it.
`SceneCall::Quads` draws a run of a `QuadBatch` (the rasterizer's three storage
buffers, a pipeline from `RasterPipeline::new_depth_tested`, a per-call uniform
that carries the object's depth). **`MeshBuffers` are the only long-lived
buffers and the pass never rebuilds one** — whether one is stale is the
caller's judgement (`StaticMeshCache` in `scene_render/gpu.rs`; one private
`allocate` is the whole allocation seam). `MeshBuffers::new(ctx, &Arc<Mutex<BufferPool>>, ..)`
leases its vertex / index / colour buffers from the pool (`VERTEX | COPY_DST`,
`INDEX | COPY_DST`, `STORAGE | COPY_DST`) and returns them on drop;
`record_scene` marks them in flight. `MeshBuffers::id()` is unique per
allocation and `lease_ids()` are the three `PooledBuffer::id`s, so reuse is a
comparison of numbers. `TexturePool::vram_allowance()` hands out the shared
`VramAllowance` (`None` for a fixed-budget pool). Shader contract: group 0
object records and (binding 1) the light records, group 1 vertex colours, group 2 the sampled texture, vertex
buffer 0 = `MeshVertex { position, normal, uv }`, entry points `mesh_vertex` /
`mesh_fragment`. Textures and the colour attachment join the batch's
pending-use sets like any other pass.
Current keys. A row marked **§** declares the transform section
(`NodeTemplate::with_transform_section`): its geometry output is put through
`geometry::apply_transform` with the node's own
`translate` / `rotation` / `scale` / `use_centroid` / `pivot` after the
processor runs, and **§P** means the section's `translate` also carries
`ParamRole::Position` because the node holds no place of its own.
`registry::builtin::has_transform_section` is the answer in code.

| type_key | processor | notes |
|----------|-----------|-------|
| `constant` | CPU | Scalar output |
| `constant.color` | CPU | animatable `color` param (Channel4) → `Color` output |
| `constant.vec2` / `.vec3` / `.vec4` | CPU | animatable `value` param (Channel2 / Channel3 / Channel4) → `Vec2` / `Vec3` / `Vec4` output. Arity is a separate `type_key`, like `vector.construct`, because the output port type is stored on each node instance |
| `math.scalar` | CPU | `op` enum (add/subtract/multiply/divide/min/max/mod/pow + unary abs/negate/floor/ceil/round/sqrt/sin/cos); `a`/`b` are Float params (drive via exposed param ports; `a` ships already exposed as a port, removable like any other); div/mod-by-zero and sqrt(<0) → 0; mod is `rem_euclid`; radians |
| `math.remap` | CPU | linear fit `value`: `[in_min,in_max]` → `[out_min,out_max]`, optional `clamp`; degenerate in-range → `out_min` |
| `math.curve` | CPU | normalizes `value` through `[in_min,in_max]`, evaluates the shared `CurveParam`, then maps to `[out_min,out_max]`; `extrapolation` is `clamp`, `repeat`, or endpoint-tangent `extend` |
| `color.ramp` | CPU | Scalar → `Color`. Normalizes `value` through `[in_min,in_max]` and looks it up in a `Ramp` parameter (`stops`) with the shared `RampParam::evaluate` — the value-domain twin of `field.ramp`, agreeing with it stop for stop, degenerate ranges included. Alpha rides in the same `Color`, so there is no second port. Out-of-range input clamps to the end stops and there is **no `extrapolation` parameter**: a ramp ends in a colour, not a slope |
| `vector.construct.vec2` / `.vec3` / `.vec4` | CPU | Scalar components → `Vec2` / `Vec3` / `Vec4` output. `x`/`y`/`z`/`w` are Float params (drive via exposed param ports, like `math.scalar`); unset components are 0. Arity is a separate `type_key`, not a `type` param, because port types live on the node instance (`VECTOR_CONSTRUCT_VEC2` and friends in `registry::builtin`) |
| `vector.split.vec2` / `.vec3` / `.vec4` | CPU | one vector input of that arity → one Scalar output per component (`x`/`y`/`z`/`w`). Multi-output, so the value is a `PortRecord` in output-port order (the `net.in` / `subnet` convention); an unconnected input splits into zeros. Arity is a separate `type_key` because the *number* of output ports follows it, and port lists live on the node instance — narrowing means `Graph::remove_output_port` (which drops that port's edges and re-indexes the rest), not a parameter edit |
| `vector.swizzle.vec2` / `.vec3` / `.vec4` | CPU | any vector arity in → a vector of *this* template's arity out, components picked by the `pattern` String param (`"xy"`, `"zyx"`, `"xxx"`). The `type_key` fixes the output arity — the output port type lives on the node instance — so `pattern` must name exactly that many components; naming a component the wired vector lacks, or a name outside `x`/`y`/`z`/`w`, is an evaluation error. An unconnected input reads as a zero Vec4, so a fresh node evaluates |
| `vector.length` | CPU | any vector arity → Scalar magnitude. One `type_key` for every arity, since the output type does not follow the input |
| `vector.normalize.vec2` / `.vec3` / `.vec4` | CPU | the input scaled to unit length, same arity out. **The zero vector normalizes to the zero vector** — dividing by a zero length would emit a NaN that spreads silently downstream; a non-finite length takes the same branch |
| `vector.dot` | CPU | two vectors of the same arity → Scalar. Both ports accept every arity (the output is a Scalar regardless), so a Vec2 × Vec3 pair is connectable and reported as an evaluation error. One connected side is not a mismatch: the other reads as that arity's zero |
| `vector.cross.vec2` / `.vec3` | CPU | 2D cross product → Scalar (`ax·by − ay·bx`), 3D cross product → `Vec3`. Two templates because the *output* type differs per arity; there is no 4-component form |
| `media` | CPU | decodes media via the document asset table (`asset_id`), branching on `AssetKind`: containers via `MediaReader` (layer-local seconds → media frame `floor(t·fps)`, clamped), stills via an injectable `ImageReaderFactory`, sequences by rebuilding the frame file name (`start + floor(t·seq_fps)` clamped to `start..=end`; seq_fps = `metadata.frame_rate` else comp fps); offline / decode failure → transparent frame at ctx resolution (warned once per asset); every decoded frame lands in the shared `MediaFrameCache` the processor was built with, the processor itself keeping only the open reader; FFmpeg backend behind the `ffmpeg` feature; `video` is a load-time alias normalized by `Document::normalize_node_type_aliases` |
| `layer.info` | CPU | reads a layer's **shell** off the Document without evaluating its network, so it can name its own layer and forms no cycle; `layer` is `-1` (the owning layer, the default) or the target `LayerId` as decimal text, picked through `ContextualKind::CompLayer`; outputs are picked from the template's `output_options` candidate set (17 of them, `name` / `index` / timing / `size` / `local_t` / `local_f` / local transform / `opacity` / `world_*`) and a new node starts with `index` / `size` / `local_t`; the shell is read at the target's own local time and every port is a typed zero outside the target's interval; `index` is the Timeline row and `rotation` / `world_rotation` are radians; the `world_*` ports come out of `composition::transform::world_matrix` at the **composition** frame (`Layer::comp_frame` converts the reading network's local time back out — `world_matrix` derives every ancestor's own local frame from the composition one), decomposed as basis lengths and the first basis vector's angle, which a non-uniform scale above a rotation shears so that the two do NOT compose back into the matrix (`world_position` is a point and stays exact); shell edits reach it through `InvalidationHint::Shell`, not through an edge |
| `comp.info` | CPU | reads a **composition's** own fields off the Document, evaluating nothing — so naming another composition costs none of `precomp`'s machinery (no `PathSegment::Comp`, no cycle detection); `comp` is `-1` (the owning composition, the default) or the target `CompId` as decimal text, refused rather than folded into `-1` when it is any other spelling, and reserved by `Document::id_watermarks` through `validate::comp_target_ids` so a deleted composition's id cannot be reallocated under it; outputs are picked from the template's `output_options` candidate set (`name` / `resolution` / `frame_rate` / `duration_frames` / `comp_t` / `comp_f` / `background` / `layer_count`) and a new node starts with `resolution` / `frame_rate` / `comp_t`; **`comp_t` / `comp_f` are the COMPOSITION's clock, not the reading layer's local one** (`Layer::comp_frame` converts back out, the same conversion `layer.info`'s `world_*` needs), and across compositions the seconds are the authority — `comp_t` is that instant on the current composition's clock whatever the target is, and `comp_f` is that instant in the **target's** frames — the seconds times the target's frame rate — because a `FrameRate` is rational (30000/1001) and a frame number does not round-trip; a hint naming the **target** composition drops it even though it sits in another one (`eval::names_an_edited_composition` resolves the parameter, subnets included — `layer.ref` / `layer.info` need no such thing, since they can only name a layer of their own composition); there is no `ContextualKind` for the target yet, since `contextual_options` resolves against one `Composition` and cannot see the document's table |
| `layer.ref` | CPU | same-comp reference to another layer's `net.out` port; `layer` is the target `LayerId` as decimal text (`""` = unset, `.ravprj` v13 — a string so Properties can offer named sibling candidates through `ContextualKind::SiblingLayer`) and `port` the port name, picked from the target's own ports (`ContextualKind::LayerOutputPort`) with the node's **output type following it** (`registry::builtin::dependent_port_updates`; an unresolvable reference leaves the type alone); pre-transform output at the target's local time; typed zero outside its interval |
| `subnet` | CPU | evaluates `node.subnet` recursively (`PathSegment::Subnet`); connected pins bind the inner `net.in`, unconnected pins promote same-name node params |
| `blur`, `transform`, `merge`, `color_correct` | GPU (wgpu compute, WGSL in `src/shaders/`) | tests need an adapter |
| `comp.solid` | GPU | Image-category generator, no input: one colour (`color`, straight alpha, stored as given) over `ctx.resolution`. **User-placed, not a shell node** (no deterministic id, no `Document` read). `comp/solid.rs` |
| `comp.fill` / `comp.tint` | GPU (one shader, `comp_colorize.wgsl`) | RGB recoloured, alpha untouched (the colours' own alpha is ignored). `fill` = one `color`; `tint` maps Rec.709 luminance (clamped 0–1) from `map_black` to `map_white`. `comp.fill` is unrelated to the Geometry node `style.fill`. User-placed. `comp/colorize.rs` |
| `comp.alpha` | GPU | `mode` dropdown (`builtin::COMP_ALPHA_MODES`): `invert`, `luma_to_alpha` (`luma·a`), `alpha_to_luma` (opaque gray of `a`), `matte_alpha` / `matte_luma` (`a` × the optional `matte` input's alpha / premultiplied luminance). A matte of another size is resampled to the image grid (UV-centre, premultiplied bilinear, edge clamp); no matte or an unknown mode passes the image through. User-placed. `comp/alpha.rs` |
| `comp.directional_blur` / `comp.radial_blur` / `comp.sharpen` / `comp.warp` / `comp.lens_distortion` / `comp.ripple` | GPU (one shader, `comp_distort.wgsl`; one `DistortKind` per node) | Image-category blur / sharpen / distortion. Every tap is a **premultiplied bilinear** read; a tap outside the image is **clamped to the edge texel** (a uniform opaque image stays uniform to the border). Lengths (`length`, `radius`, `amplitude`, `wavelength`, warp `amount`) are **composition pixels** × `composition_scale`, so a half-resolution preview shows the same picture; `center` is a frame fraction (0.5, 0.5). `directional_blur`: box of `length` along `angle`° centred on the pixel (0° = horizontal only). `radial_blur`: `mode` dropdown (`builtin::COMP_RADIAL_BLUR_MODES`: `spin` by `angle`°, `zoom` by `zoom` 0–1); the centre point is fixed. `sharpen`: unsharp mask, blur = the existing `BlurProcessor` (`radius`), `p + amount·(p − blurred)` in premultiplied alpha, alpha kept. `warp`: displacement-**map** warp (not a mesh) — 2nd `map` input, stretched over the image, read over mid-gray; pixel shows image at `p + (map.rg − 0.5)·amount`; no map passes through. `lens_distortion`: sample at `c + (p − c)(1 + k r²)`, `r` over the half-diagonal, `amount` = `k`, 0 = identity. `ripple`: radial `amplitude·sin(2π(r/wavelength − phase))`, 0 amplitude = identity. User-placed. `comp/distort.rs` |
| `comp.mirror` / `comp.tile` | GPU (one shader, `comp_tile.wgsl`; one `TileKind` per node) | `mirror`: `mode` dropdown (`builtin::COMP_MIRROR_MODES`: `horizontal`, `vertical`, `both`), an exact texel flip about the frame centre, so twice is the input (a flip, not a half-reflect kaleidoscope). `tile`: `columns` × `rows` (Float, rounded, 1–256) copies of the whole image shrunk to fit, premultiplied bilinear with **wrap-around** taps (no seam; 1×1 is the input). User-placed. `comp/tile.rs` |
| `comp.mask` | GPU, composed from existing processors | `image` + `geometry` inputs. The geometry is drawn by **`RasterizeProcessor` itself** (GPU path, default params: fill, no stroke) and the result is the matte for **`CompAlphaProcessor`'s `matte_alpha`**; `invert` first inverts the matte with `comp.alpha`'s `invert`. No coverage code of its own; no feather / boolean ops. No geometry passes the image through. User-placed. `comp/mask.rs` |
| `comp.key` | GPU (`comp_key.wgsl`) | Chroma / luma key, alpha only (RGB kept; no spill / edge / garbage matte). `mode` dropdown (`builtin::COMP_KEY_MODES`), `key_color` (colour param), `tolerance`, `softness`, `invert`. `alpha·clamp((d − tolerance)/softness, 0, 1)` (step at `softness` 0); `d` = Rec.709 CbCr distance of the largest-channel-normalised colours (`chroma`, brightness-independent) or luminance distance (`luma`). User-placed. `comp/key.rs` |
| `comp.gradient` / `comp.noise` / `comp.fractal` / `comp.checkerboard` | GPU (one shader, `comp_generate.wgsl`; one `GenerateKind` per node) | Image-category **generators**: no input, frame = `ctx.resolution` (like `comp.solid`), colours written as given (straight alpha). Positions are frame fractions or composition px × `composition_scale`, so they are resolution independent. `gradient`: `type` dropdown (`builtin::COMP_GRADIENT_TYPES`: `linear` `start`→`end`, `radial` centred on `start` with radius `\|end - start\|`), `stops` is the shared `Ramp` parameter **baked on the CPU** by `RampParam::evaluate` into a 256-entry table (clamps outside 0–1; a step is softened over 1/255). `noise`: own WGSL gradient noise (not `field.noise`), `octaves` / `roughness` / `seed` (Float, rounded) / `offset`, mixed between `color_a` and `color_b`; one seed is one picture. `fractal`: `type` (`builtin::COMP_FRACTAL_TYPES`: `mandelbrot`, `julia`), `center` / `zoom` (1 = 3 plane units tall) / `iterations`, smoothed escape time → `stops`, never-escaping points = `inside`. `checkerboard`: `size`, `offset`, `color_a` / `color_b`. User-placed. `comp/generate.rs` |
| `comp.glow` / `comp.drop_shadow` / `comp.stroke` / `comp.emboss` | GPU (one shader, `comp_stylize.wgsl`; one `StylizeKind` per node) | Image-category stylize on **premultiplied** neighbours (tap outside the image clamps to the edge texel; the shadow's offset read is transparent outside). Lengths are composition px × `composition_scale`. `glow` / `drop_shadow` blur through the existing `BlurProcessor` (`radius` / `softness`). `glow`: `P + intensity·tint·blurred` (additive, HDR; `intensity` is a Float, `color` only tints; no brightness threshold). `drop_shadow`: blurred alpha shifted by `offset`, `color` drawn behind × `opacity` (colour alpha ignored). `stroke`: `position` dropdown (`builtin::COMP_STROKE_POSITIONS`: `outside` dilates and the alpha grows, `inside` recolours the rim, alpha kept); distance-weighted disc search capped at 48 device px; **width 0 is the input bit for bit**. `emboss`: height `luma(P.rgb) + alpha`, `rgb + amount·(h(p − dL) − h(p + dL))`, `angle` toward the light; `amount` 0 is the identity. Transparent input stays transparent for glow / shadow / stroke. User-placed. `comp/stylize.rs` |
| `comp.time_remap` / `comp.freeze_frame` / `comp.frame_blend` | GPU (mix: `comp_time_mix.wgsl`; one `TimeKind` per node) | **`NodeCategory::Time`**. `pulls_inputs_itself() = true`: the input is pulled only through `EvalScope::evaluate_input_at` at the frame the node wants (never at the rendered frame unless it asks). `time_remap`: `curve` (empty = identity) maps rendered frame → source frame; `interpolation` `nearest` (default) / `blend` (`builtin::COMP_TIME_REMAP_INTERPOLATIONS`). `freeze_frame`: `frame` (rounded), **time-independent** (cached across frames). `frame_blend`: `offset` frames (default 0.5), always mixes `floor` and `floor+1`. Fractional source frames are rounded or mixed in premultiplied alpha; negative reads 0. `comp/time.rs` |
| `color_correct` (all-in-one grading) | GPU (`color_correct.wgsl` prefixed with `grade_stages.wgsl`) | Four parameter groups (`basic` / `curves` / `wheels` / `creative`; Properties shows them as collapsible sections). `brightness` / `contrast` / `saturation` are the original three, unchanged (brightness is added before the contrast, so the shared stage gets `brightness * contrast`); every other param is neutral by default, so a saved `.ravprj` loads without a format bump. Stage order: white balance (`temperature`, `tint`: gains `2^(±t/2)`), `exposure` (stops), brightness / contrast, tonal (`highlights` / `shadows` / `whites` / `blacks`: smoothstep luminance bands, `+0.25·amount·weight` on every channel), saturation, `vibrance`, curves (`rgb` / `red` / `green` / `blue`), HSL curves, wheels (`lift` / `gamma` / `gain`, `Channel3`), `fade` (black lifted to `fade`), vignette (`vignette`, `vignette_midpoint`, `vignette_feather`; elliptical distance, 0 centre to 1 corner). A stage whose params are neutral is skipped (a bit flag), so the curve tables' 0–1 clamp never touches an untouched HDR pixel. The stages with a `comp.*` node are `grade_stages.wgsl`'s functions, prefixed into both shaders (`gpu_util::with_grade_stages`), and the curve tables come from `comp/grade.rs`'s `bake_curves` / `bake_hsl`, so a section alone equals that node. No LUT. `color_correct.rs` |
| `comp.brightness_contrast` / `comp.hue_saturation` / `comp.levels` / `comp.curves` / `comp.lift_gamma_gain` / `comp.hsl_curves` | GPU (one shader, `comp_grade.wgsl`; one `GradeKind` per node) | Image-category colour adjustment on the **straight** RGB, alpha untouched; Rec.709 luminance. User-placed, not shell nodes. `brightness_contrast`: `(x - pivot) * contrast + pivot + brightness`. `hue_saturation`: hue is a rotation about the gray axis (linear, HDR-safe; 120° maps red to green), then saturation about luminance. `levels`: input range → gamma (`>1` brightens) → output range, a degenerate input range is a threshold. `curves`: four `Curve` params (`rgb` first, then `red` / `green` / `blue`), **baked on the CPU** by `CurveParam::evaluate` into a 256-entry table the shader interpolates (one evaluation implementation; a step is quantised to 1/255; input outside 0–1 clamps). `lift_gamma_gain` doubles as the colour-wheel node: `lift` / `gamma` / `gain` are RGB `Channel3` parameters, deliberately not colour params (the picker clamps to 0–1, leaving only darkening reachable; no wheel widget); `lift + (gain - lift) * pow(max(x, 0), 1/gamma)`, so black is exactly `lift` and white exactly `gain` for any gamma (HDR input continues past the gain); neutral is 0 / 1 / 1. `hsl_curves`: `hue_vs_hue` / `hue_vs_sat` / `hue_vs_lum` over the **periodic** hue axis (table entry `i` = curve at `i/256`, circular interpolation; neutral is a flat 0.5; the luminance gain is chroma-weighted so grays stay). `comp/grade.rs` |
| `rasterize` | GPU render pass | Geometry → resident FrameBuffer; non-zero-winding paths, point sprites, nested instances. Paths with `in_tan`/`out_tan` point attributes are bezier-flattened first (shared `flatten::flatten_path`, CPU and GPU consume the same polyline). Element color: `Cd`/`alpha` attrs > `color` pin > `color` param (REQ-LAYER-008). Per-element style: `fill` (Bool), `stroke_width` (F32) and `stroke_color` (Color) on the Primitive domain override the node's parameters for one path; the same attributes on the Instance domain override them for everything that instance expands. An unset `stroke_color` strokes in the element's fill color. A path whose points carry a `Cd` / `stroke_color` column strokes in those colours (nearest segment's two ends mixed by `t`; Point `stroke_color` > Point `Cd` > primitive value; fills ignore them); the Primitive `stroke_align` (`names::STROKE_ALIGN`, 0 centre / 1 inside / 2 outside; open paths always centre) puts a closed path's stroke on one side of it and, for inside/outside, draws a round solid band by signed distance on both paths (`cap` / `join` / `dash` do not apply). Both go through the rasterizer's private per-pixel `path_sample(vertices, closed, p) -> PathSample { min_distance, winding, nearest_segment, segment_end, t_on_segment }` (`rasterize/sample.rs`, mirrored by `path_sample` in `rasterize.wgsl`; **not** `ravel_core::geometry::path_sample`, which samples a path by arc length). Synthetic Composition nodes remain on the CPU zeno reference path. Planar paths only: a `Vec3` `P` or a `Primitive::Mesh` anywhere in the geometry or its instance sources is an explicit error (`RequiresPlanarP` / `RequiresPathPrimitives`), since 3D and triangles are drawn through `scene.render`. An instance whose source is an `InstanceSource::Image` stamps a textured rectangle instead of expanding a geometry: sized by the image's own resolution, origin-centred, sampled bilinearly through the inverse of the composed placement, tinted by `Cd` x `alpha`, with **hard (un-antialiased) half-open edges** so abutting copies do not blend twice. Both paths draw it. The CPU reference reads texels, so a resident source is read back once **per source** at the node entry; the GPU path splits the draw where the sampled source changes and never reads back at all — that asymmetry is deliberate. Magnifying a copy blurs it: the network is evaluated once and the result stamped, never re-evaluated per copy. |
| `field.ramp` | CPU | the only field that turns a **number into a hue**. Normalizes its source field through `[in_min,in_max]` and looks the result up in a `Ramp` parameter (`stops`), answering an `AttributeArray::Color` — so it drops straight into `field.apply`'s Color targets (`Cd`, `stroke_color`), where a scalar field could only ever produce grey. `in_max == in_min` is a hard step at that value rather than a division by zero; `in_max < in_min` reverses the ramp |
| `field.noise` / `.falloff` / `.curve_remap` / `.expression` | CPU | emit `FieldValue`. `field.curve_remap`'s `points` is a `Curve` parameter (a `"0:0,1:1"` string before `.ravprj` v6). `field.expression` compiles its `expression` against `Scope::field_context()` when the node is built, never at sample time. It reads any attribute of the domain being sampled (`@P.x`, `@index`, `@N.y`, `@Cd.r`, a user column), bound once per `sample` call because which columns exist is not known while compiling. `@P` comes from the domain's own column at its real width, so `@P.z` is the height of a 3D point cloud, and falls back to the planar positions only when the domain carries no usable `P`. An unbindable reference (unknown name, `Str` column, wrong length, a component the column lacks) reads `0.0` and warns once per sample — except a position component the column lacks, which is zero silently because that is a planar position's actual third coordinate. Only the sampled domain is visible; there is no promotion between domains. **`sample` evaluates once per batch and broadcasts when the expression names no attribute, and once per element only when it does** — so `sin(time)` costs one evaluation for a million elements. The node reports `is_time_dependent()` when its source reads `frame`/`time`, which is what makes a field expression animate: a `FieldValue` is lazy, so without it the node — and every combinator and `field.apply` downstream — caches as `TimeKey::TIMELESS` |
| `field.attribute` | CPU | emit `FieldValue` reading a column of the sampled domain (`name` / `component` / `normalize` / `default`) |
| `field.time` | CPU | emit `FieldValue` answering the evaluation clock: `mode` is `frame` (continuous, `EvalContext::sample_frame`), `seconds` (the default) or `normalized` (frame ÷ `duration`), then `× scale + offset`. `duration` is stated on the node because a field is handed the frame, never the timeline's length; a non-positive one normalizes to `0.0` rather than an infinity. **Always `is_time_dependent()`** — a `FieldValue` is lazy, so this node's re-pull is the only thing that marks `field.apply` downstream as having a fresh input (the trap `field.expression` documents) |
| `field.constant` | CPU | emit `FieldValue` answering `value` everywhere (default `1.0`, the multiplicative identity — `0.0` is what an unconnected `FIELD` port already answers). How a field graph writes a subtraction or a division, there being no `field.subtract` |
| `field.add` / `.multiply` / `.max` / `.blend` | CPU | combine two field inputs |
| `field.apply` | CPU reference; GPU when it can (`GpuApplyFieldProcessor` over `GpuFieldBackend`) | Geometry + Field → Geometry; modulate a named attribute. **Fields have WGSL versions** (`Field::wgsl`) except `field.expression`, a `normalize`d `field.attribute`, and every configuration whose CPU answer is a warning + default: the whole tree is sampled on the CPU then (the CPU path is the reference and raises every error). On the GPU the field tree, the combine mode, the component mask and the group are **one dispatch**. A target the geometry lacks is created on the GPU path with the CPU's own rule (`created_column_type` / `created_column`, both public). A resident input (`GpuGeometry`) takes the GPU path whenever possible and comes back resident with only the target column replaced (no readback); a CPU `Geometry` goes to the GPU only from `GPU_MIN_ELEMENTS` (65 536) elements. `field/gpu.rs` |
| `text.font` | CPU | `family` / `weight` / `style` → `FontRef` (`DataTypeId::FONT`), through `ravel_core::text::shared()`. **Never fails**: a family this machine does not have yields the built-in face with `is_fallback` set plus one warning, so a project authored elsewhere renders in the wrong font rather than erroring. Stateless — the library owns the index and both caches |
| `text.layout` § | CPU | `FontRef` + `text` / `size` / `tracking` / `leading` / `align` / `wrap_width` / `anchor` / `writing_mode` / `position` → Geometry of one instance per grapheme cluster, glyph outlines in `instance_sources` (one per distinct cluster, addressed by `source_index`) — the same output shape `scatter.*` produces, so the existing instance path in `rasterize` draws it. Writes `index` / `P` / `rot` / `scale` plus `char_index` (per line) / `word_index` / `line_index` / `char_progress` (0..1) / `advance`; per-character animation is `field.attribute` → `field.curve_remap` → `field.apply`, not a parameter here. An unconnected `font` input resolves `DEFAULT_FAMILY` rather than failing. `writing_mode = vertical` is `vertical-rl`: it shapes with the `vert` / `vrt2` alternates, takes the column width from `vhea` and the step down the column from `vmtx` (a face with neither gets a column one em wide and rustybuzz's own `ascender - descender` step, so the two stay in proportion), and **swaps the axes** — `advance` becomes a Y step, `align` acts down the column, `anchor` across the columns leftwards, `wrap_width` limits a column's length. Line breaking pushes out (追い出し) at a cut that would begin a line with `。』」` or end one with `「（`, giving up rather than emptying a line; no hanging punctuation, no 縦中横. `position` (`ParamRole::Position`) offsets the instance `P` column after shaping, which is what makes a text block grabbable in the Viewer without a `geometry.transform` (REQ-UI-011's movement semantics): `layout_text` itself stays a pure shaping function whose origin is the origin, and `anchor` / `align` decide how the block sits against the point — hence `position` rather than `center`. **`text.on_path` rebuilds `P` from the path, so `position` has no effect downstream of it**; `text.to_path` bakes it in with the rest of the placement and keeps it |
| `geometry.transform` | CPU | scale→rotate→translate around a pivot (`use_centroid` default on = bbox center, else the `pivot` Channel3); `translate` / `scale` / `pivot` are Channel3 and `rotation` is a Channel3 of Euler degrees; a `Vec2` `P` uses only the xy/Z components (the rest are inert, identity fast path included), a `Vec3` `P` uses all three with the fixed ZYX Euler order; transforms point `P` and instance placement (`P`, then the node's linear part composed EXACTLY with each instance's own through `InstanceTransform::compose`, so a non-uniform scale over a turned instance writes a `shear` column; `rot` / `scale` / `shear` are written only when already present or changed); CoW columns |
| `geometry.from_image` §P | CPU | FrameBuffer → Geometry carrying it as one instance source: exactly one instance at `P = (0,0)` with `index = 0`, no points and no primitives. No parameters — the rectangle is the source's own pixel resolution centred on the origin, and placing or resizing a copy is the instance attributes the geometry operators already write. The frame is wrapped in whichever representation it arrived in, so a GPU-resident frame stays resident |
| `geometry.merge` §P | CPU | concatenates A then B: points, primitives (vertex ranges re-based; meshes also re-base their index ranges and the index buffers are concatenated), instances; attribute union, a missing column filled with its absent value (`geometry::absent`) and the typed zero for unreserved names; same-name type conflict and distinct instance sources are errors; empty/unconnected side passes the other through |
| `geometry.iterate` | CPU | per-piece loop (REQ-CORE-013): `ops::split_by_piece` on the `attribute` param (default `piece`), the body network once per piece through `EvalScope::evaluate_sub` under `PathSegment::Iteration(node, i)`, results merged with `geometry.merge`'s `merge_pair`. The body is the node's own `Node::subnet` (`net.in` outputs `geometry` + `index`, `net.out` takes `geometry`; seeded by `network::seed_iterate_node`), so the node editor dives in as for a subnet and `register_all_processors` recurses into it. More pieces than `max_iterations` (default `MAX_ITERATIONS_DEFAULT`) and a body that reaches another iteration are evaluation errors, never truncation. Dirtying the node drops every `Iteration` scope it owns (`Evaluator::drop_iteration_scopes`). Under a time shift the piece is re-cut from the input at the shifted frame (`PieceAt`); a piece that no longer exists there is an empty geometry |
| `scene.add` | CPU | places one value in a `Scene` with a `Transform3D`. `object` accepts GEOMETRY / SCENE — a scene on that port is the **nesting** case, which is how a transform hierarchy is built; `scene` is the scene to add into and may be unconnected, so a chain accumulates. A frame buffer is **not** placeable: an image reaches a scene as a geometry carrying it, and the processor fails with an error pointing at `geometry.from_image`. `translate` / `rotation` / `scale` / `pivot` are Channel3, same keys as `geometry.transform`; `rotation` is Euler degrees, extrinsic ZYX. Never touches `P` — projection is `scene.render`'s |
| `scene.merge` | CPU | union of two scenes, objects, cameras and lights alike; a missing side passes the other through |
| `mesh.import` | CPU | model file → two outputs: `scene` (the glTF node hierarchy as nested `Scene`s; OBJ objects flat) and `geometry` (every mesh baked into one `Primitive::Mesh` geometry in scene space, with `N`, for the geometry / field nodes). `asset_id` is a `media`-style `AssetId` (`ravel_core::composition::MEDIA_TYPE_KEYS` includes `mesh.import`), resolved through `MediaAssetEntry::resolved`, so the file is project-relative like footage. An unset id is an error; a missing / offline asset or a file that no longer parses gives empty outputs plus one warning. The parse is cached per `(resolved path, content_revision)`. Geometry and normals only — no materials, textures, animation or skinning; `TRIANGLES` primitives only. The basis change `(x, y, z) → (x, -y, -z)` (a half turn about X, det +1: winding is kept, normals map like positions) lives in `ravel_nodes::model` and nowhere else. `model::load` / `model::flatten_to_geometry` / `model::is_model_path`; the media import path (`probe_path`) calls `load` so an unreadable model is skipped with `ProjectEvent::MediaImportSkipped`. Normals of the flattened geometry follow the inverse transpose of the object's matrix |
| `scene.camera` | CPU | source node emitting a `Scene` with exactly one `Camera` and no objects, so `scene.merge` combines cameras and objects with one node. `position` / `target` are Channel3, `projection` is a `perspective`/`orthographic` enum, `fov` / `ortho_height` / `near` / `far` are Floats (an unknown `projection` falls back to perspective rather than failing). The aspect ratio is **not** baked in here — it is read from `comp_resolution` when a projection matrix is asked for |
| `scene.light` | CPU | source node emitting a `Scene` with exactly one `Light` (`ravel_core::scene::Light`, `LightKind::{Ambient, Directional, Point}`) and no objects, carried like a camera so `scene.merge` combines it with the rest. `type` is an `ambient`/`directional`/`point` enum (unknown → directional), `color` is a colour, `intensity` / `radius` are Floats, `direction` (direction of **travel**) / `position` are Channel3; the ones the chosen type does not read are kept so switching `type` loses nothing. Only the top-level scene's lights count — a nested scene's are not promoted, as with cameras. Shading is `scene.render`'s |
| `scene.render` | CPU reference + GPU | `Scene` → FrameBuffer through the **first** camera merged into the scene (none → `Camera::default()`); output is straight alpha and, on the GPU constructor, resident. `fill` / `stroke_width` / `color` are `rasterize`'s (element `Cd` / `alpha` > `color` pin > parameter) and style Path objects and tint meshes without their own `Cd`. Two passes, one `ravel_gpu::ScenePass`: **(1)** opaque `Primitive::Mesh` (alpha 1 everywhere) with depth test + write; **(2)** translucent meshes, image instances (textured unit quads, the rectangle's `uv` is an ordinary column) and Path objects (paths + point sprites projected to pixels, drawn by `rasterize`'s own flatten / fill code at one depth per object), sorted back to front by **view-space `z` of the object's centroid** (farthest bbox corner, then insertion order, break ties), depth test on and **write off**. Translucent objects are therefore ordered whole and crossing ones are wrong (REQ-3D-007's line, pinned by `two_crossing_translucent_quads_are_drawn_whole_in_centroid_order`). Nothing is back-face culled. The sampler reads the mesh's `uv` Point column (`names::UV`); a texture reaches a mesh only as an image instance today. The mesh's static buffers (`ravel_gpu::MeshBuffers`: vertices / normals / uvs / indices / vertex colours) are keyed by the identity of the geometry's columns and survive a changed transform, tint or camera; per-object matrices and tint are a 160-byte `ObjectRecord` per frame (`SceneRenderProcessor::static_buffer_allocations` counts uploads). **Lighting** (`ravel_core::scene::light`): Lambert, no material — a mesh with an `N` Point column is shaded per fragment as `Cd` / tint × Σ lights (ambient `c·i`; directional `c·i·max(N·L,0)` with `L` opposite the light's direction of travel; point `c·i·max(N·L,0) / (1 + (d/radius)²)`), the normal carried to scene space by the inverse transpose of the model matrix; a mesh without `N` and every Path are **not lit**. A scene with no light gets white ambient (`prepare::light_records`), so nothing goes dark; with any light there is no implicit ambient. Alpha is never changed. Only the top-level scene's lights count. The lights are `prepare::LightRecord`s in scene space (32 B each) that both renderers read; the GPU gets them as `ScenePass::lights` (`@group(0) @binding(1)`), the CPU reference as `cpu::light_factor` (twin of the shader's). No shadows, no specular. Path objects ignore cap / join / dash and stroke at one width measured at their centroid; Curves (`in_tan` / `out_tan`) are flattened in scene space first (`prepare::flatten_curves`, through `flatten::flatten_path_with_param`, tolerance 0.25 px at the nearest control point or handle, under the object's own scale), then clipped against the near plane (`prepare::clip_path`; CPU and GPU share both): only the part in front of the camera is drawn and a closed path crossing the plane is filled as one closed polygon per visible piece and stroked as open polylines without the edges along the plane (`Role::FillOnly` / `StrokeOnly`). `scene_render/{prepare,cpu,gpu}.rs`: `prepare` decides everything, the two renderers execute its list |
| `attribute.set` / `.promote` / `.transfer` | CPU | copy-on-write Geometry attribute operations, dimension-agnostic (`.transfer` measures distance in three components, so the two sides may differ in dimension). `attribute.set`'s `value` arity follows its `type` (`f32`→Channel … `vec4`/`color`→Channel4); `i32`/`bool`/`string` read `int_value`/`bool_value`/`string_value` |
| `text.on_path` | CPU | re-places a text layout's character instances along the `path` input: a character's arc length is the **running sum of its `advance` column** (the writing-axis step in either writing mode, so a vertical run spreads along the path instead of stacking), its `P` is the sampled position and its `rot` the tangent's angle. `offset` slides the run, `spacing` is tracking measured along the path (added after every character, the last included), `align` puts the run's `start` / `center` / `end` against the path's, and `flip` adds half a turn. **Only `P` and `rot` are rewritten**, so `instance_sources` / `source_index` and the per-character columns survive for a field to read. An unconnected `path` passes the text through unchanged; a run longer than the path clamps its overflow onto the last point; `text.layout`'s own `align` / `anchor` and its line separation drop out, a multi-line layout becoming one continuous run. Instances without an `advance` column are an explicit error, and a `Vec3` instance `P` is refused the way `path_sample` refuses a 3D path |
| `attribute.path_sample` | CPU | absolute arc length → one-point Geometry with P/tangent/normal; a `Vec3` `P` or a `Primitive::Mesh` is an explicit error (`GeometryError::RequiresPlanarP` / `RequiresPathPrimitives`) |
| `shape.rect` / `.ellipse` / `.polygon` / `.star` § | CPU | emit `Geometry` (closed path + P column) |
| `mesh.box` / `.sphere` / `.cylinder` / `.plane` § | CPU | emit one `Primitive::Mesh` with `P` (Vec3), `N` (unit, outward) and `uv` (top-left origin, `v` down) per point, built by `ravel_nodes::mesh_primitives` (`MeshBuilder`; `MAX_MESH_VERTICES` caps the division product). `center` is `ParamRole::Position`, with the transform section on top (`geometry.transform` turns `N` by the inverse-transpose and flips a mirror's winding). Sphere / cylinder axis is Y, plane faces the camera in XY; conventions in `procedural-geometry.md` "基本プリミティブ" |
| `shape.custom_path` § | CPU | pen-tool path: `points` (`PathPoints`) + `closed` params → Geometry with P + `in_tan`/`out_tan` point attributes; curves are flattened by rasterize (`ravel_nodes::flatten`, 0.25px tolerance), shared by the CPU/GPU paths |
| `particle.simulate` | CPU, stateful (`stateful_processor(ParticleSimulate)`, `particle.rs`) | `emitter` Geometry (optional) + variadic `force` Field group → Geometry of `Point`-domain particles (`P`, `velocity`, `id`, `index`, `age`, `life` + the emitter row's attributes). State is that Geometry plus the emission carry, next `id` and the once-per-episode warning flags; `byte_size` counts its columns. Forward Euler, `max_points` default `registry::builtin::PARTICLE_MAX_POINTS_DEFAULT`; scalar forces act along `force_direction`, `Vec2` forces are the acceleration. See `procedural-geometry.md` "パーティクル" |
| `scatter.points` (`scatter/points.rs`) | CPU | copy-to-points: `points` Geometry (input 0, required) + variadic `instance_source` → instance-domain Geometry, one instance per `Point` of the target. `P` / `rot` / `scale` come from the point (absent `rot` = 0, absent `scale` = (1,1)); **`pscale` multiplies `scale` uniformly** (absent = no factor, not the sprite default 2). Every other point attribute (`Cd`, `alpha`, `id`, `age`, …) is carried onto the instance domain. A `Vec3` `P` makes 3D instances (`orient` from the point or identity, `scale3` = the point's `scale3` or (1,1,1) times `pscale`, `rot` / `scale` carried for `InstanceColumns3` to compose); more than `MAX_POINT_INSTANCES` (1 000 000) points is an error, not a truncation. Source handling (`center_input`, `piece_mode`, `source_mode`) is the other `scatter.*` nodes'. Transform section like its siblings |
| `scatter.grid` / `.circular` / `.path_array` / `.scatter` § (`.path_array` is §P) | CPU | emit `Geometry` with instance domain. Planar by default (index / `P` Vec2 / `rot` / `scale`, unchanged); **3D when a 3D source is connected or the node asks for a third dimension** (`grid` `count_z > 1` + `spacing_z`, `circular` `axis` ≠ `z`, `scatter` `area_z > 0`, `path_array` along a `Vec3` path): index / `P` Vec3 / `orient` / `scale3`. `center_input` recentres a 3D source on its 3-axis bbox centre (no `anchor`). `path_array` walks 3D arc length and still rejects a `Primitive::Mesh`. More than `scatter::MAX_INSTANCES` (1,000,000) copies is an evaluation error. How the columns combine (`orient · Rz(rot)`, `scale3 ⊙ (scale, 1)`) is `ravel_core::geometry::InstanceColumns3` — `expand_instances` (and so `scene.render`) places `Vec3`-`P` instances by that rule: a `Vec2` source is lifted to z = 0, `N` takes the inverse-transpose, a mirror flips the winding, and a source with bezier tangents is `TangentsIn3D`; `geometry.transform` composes into `orient` / `scale3` (a non-uniform scale over a turned instance is an error, it would shear) |
| `comp.network` | CPU | layer network boundary: layer-local `EvalContext`, scoped evaluation of the layer's owned network |
| `comp.background` | CPU | fills the composition-sized RGBA f32 buffer from `Composition.background_color`; bottom of every compiled shell chain |
| `comp.transform` | CPU | layer transform channels (degrees) + parent chain, inverse-mapped premultiplied bilinear resample; identity passes through |
| `comp.opacity` | CPU | alpha × layer opacity (layer-local frame); 1.0 passes through |
| `comp.matte.{alpha,alpha_inverted,luma,luma_inverted}` | CPU | track-matte stage between Opacity and Merge: `a' = a * m` (RGB kept); `m` = matte alpha or Rec.709 luma(straight rgb) × alpha, `1 - m` when inverted; kind is in the type key; `matte.rs` |
| `comp.merge.*` | CPU | straight-alpha Porter-Duff over with W3C blend modes; `.adjustment` mixes bg/adjusted by layer opacity (effect strength) and bypasses outside the interval |
| `net.in` / `net.out` | CPU | network interface nodes (REQ-LAYER-002); produce `PortRecord`s (a single-output `net.in` yields the value directly); custom In ports prefer scope bindings over own params, then fall back to the **port's** typed zero |

`rasterize` selection is unchanged: synthetic-flagged nodes use
`RasterizeProcessor::from_node` (CPU zeno reference path) while normal graph
nodes use `RasterizeProcessor::new` and produce `GpuFrameBuffer` directly.
Viewer ad-hoc Geometry finalization also uses the CPU constructor until the
Viewer accepts GPU textures.

Unknown type keys are skipped silently (plugin space).

## ravel-ui — headless shell

- `node_locale` (node_locale.rs): locale *keys* for node types —
  `label_key(type_key)` (`node.<type_key>.label`), `description_key`,
  `param_key`; `user_label(node, &registry)` (a stored label that differs
  from the template default) and `label_or_key(node, &registry)` (rename →
  key → bare type key). This crate only builds keys; `ravel-app`'s
  `node_locale` translates them (`type_label`, `display_label`,
  `description`, `param_description`). Strings live in
  `assets/locales/{en,ja}.toml` under `[node."<type_key>"]`; a registry-scan
  test fails when a builtin template lacks a `label` in either locale.
- `node_search` (node_search.rs): pure filtering/ranking for the node search
  palette — `SearchCandidate { type_key, label, description, category }`
  (strings already locale-resolved by the host) and
  `filter_candidates(candidates, query, category, recents) -> Vec<usize>`,
  which matches the query case-insensitively against label and description
  and ranks label matches above description-only matches, recently used
  types first.
- `node_editor` (node_editor.rs): `FlowDirection { Horizontal, Vertical }`
  (default `Horizontal`, serialized `snake_case`; `settings.node_editor.flow_direction`,
  resolved as `ResolvedSettings::node_editor_flow_direction`) and
  `EdgeStyle { Bezier, Straight, Step }`
  (default `Bezier`, serialized `snake_case`). They live here rather than in
  `ravel-app` because `ravel-project` persists it as `settings.node_editor`
  and cannot see the GUI crate; `ravel-app`'s `node_editor::EdgeStyle` is a
  re-export, so there is one definition.
- `CommandId` (command.rs): every user command; string ids like
  `panel.reattach`, menu label keys via `menu_label_key()`.
  `LayerAdd{Solid,Shape,Video,Audio,Null,Adjustment}` map to builtin layer templates via
  `layer_template_key()` (REQ-LAYER-008; a test ties the two sets together).
- Keybindings (keybindings/): `KeyChord { modifiers, key }` (`FromStr` /
  `Display` round-trip `"Cmd+Shift+Z"`) and `KeyBindings { bind ->
  Result<(), ConflictError>, force_bind, resolve, iter, len }`, a chord → command
  map where one chord names one command. Definition files are sectioned
  `<section>.<action> = "<chord>"` documents (`keybindings/parser.rs`) read two
  ways: `parse_toml` / `parse_json` are strict, one bad entry failing the
  document, which is what `default_bindings()` (the embedded
  `assets/keybindings/default.toml`) needs; `overlay_user_toml(base, input,
  reserved) -> Result<UserOverlay { bindings, from_user, skipped },
  KeybindError>` is tolerant, laying a user file over `base` entry by entry — a
  rebound command loses its base chord, a claimed chord is taken from the base
  command that held it, entries are applied in ascending `<section>.<action>`
  order so the first to claim a contested chord keeps it, a command in
  `reserved` is refused with `KeybindError::PanelScoped`, and `Err` is reserved
  for a document that is not TOML at all. `KeyBindings::force_bind` is
  crate-private: outside callers use `bind` and handle `ConflictError`.
- `document` (document.rs): the app-wide document editing state.
  `DocumentStore { document(), apply(doc), commit(doc), undo(), redo() }` —
  the Document snapshot is the undo unit (REQ-LAYER-009); `apply` is the
  live mid-gesture update, `commit` records one step. `NetworkPath
  { comp, layer, subnets }` names a network by ownership path
  (`entered(subnet)` / `truncated(depth)` / `segments()`); free helpers:
  `default_document(frame_rate)` (one empty root composition; the rate is a
  parameter because it is the one field a setting decides —
  `ravel_app::app_settings::default_frame_rate`), `root_composition`,
  `update_composition`,
  `update_layer`, `add_layer`, `remove_layer`, `reorder_layer`,
  `add_layer_from_template(doc, comp, template, &registry)`,
  `add_media_layer(doc, comp, template, &registry, MediaLayerSpec {
  name_base, asset_id, start_frame, out_frame, audio_stream_index })` (the
  media template with `asset_id` bound, placed at `start_frame` — REQ-UI-010;
  `audio_stream_index: Some(i)` also gives the shell an `AudioSource` for the
  same asset id, which is how a video layer's sound is wired — audio-plan
  unit 4),
  `add_media_layers(doc, comp, &registry, &[AssetId], start_frame)
  -> (Document, Vec<LayerId>)` (the caller-facing one: template choice,
  length, and name derived from each already-imported asset; the whole batch
  is **one** document, so a multi-asset drop is one undo step. A model asset
  (`MediaAssetEntry::is_model`, by extension) gets
  `templates::model_layer_template()` — `mesh.import` → `scene.add` (scale
  `MODEL_UNIT_SCALE`) → `scene.merge` with a default `scene.camera` →
  `scene.render` — instead of the `media` one. Importing
  places nothing — `ProjectState::add_asset_layers` is the committing
  wrapper),
  `resolve_network(doc, &path)`, `replace_network(doc, &path, graph)`,
  `replace_network_renaming_pin(doc, &path, graph, Option<&PinRename>)` (the
  same, told that the edit renamed one of the network's own In / Out custom
  ports — it moves the enclosing subnet node's pin BEFORE the name-matched pin
  sync runs, and follows the promoted parameter's key into the exposed
  declarations in the same snapshot; `replace_network` is this with `None`).
- `AppShell::handle_command(CommandId) -> CommandOutcome` (shell.rs):
  the single headless command entry.
  `CommandOutcome::{Handled, OpenPanel { instance },
  DetachPanel { instance, window_id },
  ReattachPanel { window_id, instances }, ...}` — hosts act on outcomes.
  The shell owns the effective `WorkspaceLayout` (`layout()` /
  `layout_mut()`); panel visibility (`visibility()`) is derived from the
  main window's tree, and focus is tracked per `PanelInstanceId`
  (`set_focused_instance` is the only writer — the host calls it from the
  real focus global before every command; there is no by-kind setter
  outside tests). View toggles (`toggle_panel`) insert absent panels at their
  `PanelKind::default_slot() -> DockSlot` and remove present ones from
  their area — placement no longer depends on the active preset. An insert
  returns `OpenPanel`, and the host moves real GPUI focus to that pane
  (`window_host::focus_pane`): the shell never elects a focused panel
  itself, it only mirrors the host's focus through
  `set_focused_instance`.
- `WorkspaceLayout` (layout.rs): N windows, each one split/area tree;
  `windows[0]` is the main window. Operations: `split`, `close_area`,
  `move_tab`, `detach_to_window`, `close_window`, `duplicate_instance`,
  `insert_instance` (new instance at the kind's default slot),
  `activate_tab`, `remove_instance` (single tab, folding empty areas),
  `replace_main_tree` (preset switch; renumbers instance ids around
  detached windows), `absorb_window` (every instance of a detached window
  back to its default slot in main, ids preserved),
  `adopt(&incoming) -> Vec<WindowLayout>` (installs a layout from outside the
  session — restored or project-embedded — keeping the main window's id,
  renumbering everything else, and returning the windows the host must open),
  `absorb_window` also covers a window the platform refused to open.
  Invariants are enforced on construction and deserialization.
- `ViewStates<T>` (view_state.rs): per-instance view state (zoom, pan,
  display target) keyed by `PanelInstanceId`; `retain_instances(&layout)`
  drops state for destroyed instances.
- `WindowId` / `WindowPlacement` (window.rs): logical window ids and
  on-desktop placement records shared by the layout model and the host.
  `WindowPlacement::is_usable()` gates restoring a hand-editable record onto
  real window bounds.
- `layout_doc.rs`: the persisted layout wire format and the rule that picks a
  session's layout. `LayoutDocument { layout_version, embed_in_projects,
  custom_presets, layout }` (`to_toml` / `from_toml`, `LAYOUT_VERSION`) is
  shared by `<config>/ravel/layout.toml` and the `.ravprj` entry; every read
  failure is a `LayoutDocError` the caller turns into the default layout.
  `LayoutStore::{capture, layout_for_project, embed_in_projects}` holds the
  application default and refuses to overwrite it while a project's embedded
  layout owns the session.
- Named layouts (REQ-UI-005): `AppShell::{save_layout_as, apply_custom_layout,
  remove_custom_layout, restore_layout}` over
  `PresetLibrary::{save_custom, remove_custom, custom_presets}`.
- `panels/` holds per-panel headless state (e.g. `TimelinePanel`: playhead,
  scroll, zoom, expansion — property expansion is keyed by
  `keyframes::PropertyRowId` — solo/mute/lock toggles). `TimelinePanel`
  mirrors the active composition as `Option<Composition>` (`composition()`,
  `comp_id()`, `layer(id)`, `layers()`, `frame_rate()`, `duration_frames()`);
  the layer selection is NOT here — it lives in the host's `LayerSelection`
  global (REQ-UI-013). The AE-style reveal filters are panel state too:
  `apply_reveal(RevealFilter, additive)` (unmodified replaces and re-applying
  the sole active criterion clears it; `Shift` toggles membership),
  `reveal_filters()`, and `visible_property_rows(layer)` — **the** filtered
  row enumeration every layout derivation in the host walks (`MED-APP-13`).
  The offline media mark is panel state for the same reason the mirror is:
  `sync_offline_layers(&Document)` recomputes the marked set through
  `media_bin::offline_layers` and `is_layer_offline(LayerId)` answers per row,
  so the host's `render()` does a set lookup instead of an asset-table walk.
  `set_composition` clears the set — a switch reuses layer numbers — and the
  host calls the sync right after it (media-import plan unit 7).
- Composition management (REQ-UI-013) lives in `document.rs`:
  `CompositionSettings { name, resolution, frame_rate, duration_frames,
  background_color }` is the settings value (`from_composition`, `fallback`,
  `sanitized` — clamps to a constructible composition, `into_composition`,
  `apply_to` which keeps the layers), plus `add_composition` (adopts the model
  root when the document has none), `duplicate_composition` (fresh comp, layer,
  and node ids), `remove_composition` (moves a dangling `root_comp` to the
  neighbour), `compositions_in_order` / `neighbour_composition` (display order
  is by `CompId`), `unique_composition_name`, `next_composition_name`.
  Bulk layer editing (REQ-UI-013 unit 6) composes into ONE snapshot, so a whole
  selection is one undo step: `update_layers(doc, comp, &[LayerId], f)`,
  `remove_layers` (skips locked layers), `duplicate_layers` (returns the new
  document plus the copies in source order).
  `properties::composition` turns the same settings into `PropertyField`s
  (`sections_for_composition`, `composition_fields`, `apply_composition_field`,
  `frame_rate_from_fps` — keeps 29.97 as `30000/1001`).
- `panels::outliner` (panels/outliner.rs) flattens a whole `Document` into
  `Vec<OutlinerRow>` for the Outliner tree (REQ-UI-013):
  `OutlinerPanel::rows(document)`, with `OutlinerRow { depth, kind, label,
  expandable, expanded }` and `OutlinerRowKind::{Comp, Layer, Node { subnet,
  reference }, UnusedGroup { count }}`. Node rows walk upstream from
  `net.out` in input-port order; an already-emitted node becomes a
  `reference` leaf and unreachable nodes land in `UnusedGroup`. Expansion is
  keyed by `OutlinerKey::{Comp, Layer, Node, Unused}` and stored as the
  difference from per-kind defaults (comps and node chains open, layers and
  the unused bucket closed), so rows that do not exist yet already have the
  right state. `OutlinerRow::offline` marks a LAYER row whose network (or
  shell audio source) references offline media — `false` on every other kind,
  because the mark belongs on the layer the user relinks and not on each node
  under it (media-import plan unit 7). The panel holds no selection — that is
  the host's `LayerSelection` / `CanvasSelection`.
- `panels::media_bin` (panels/media_bin.rs) flattens `Document::media_assets`
  into `Vec<MediaBinRow>` for the MediaBin list (REQ-UI-008, media-import plan
  unit 4): `MediaBinPanel::rows(document)` applies the kind filter
  (`MediaBinFilter::{All, Video, Still, Audio}`) and a case-insensitive
  substring name search, sorted by name. `MediaBinRow { asset_id: AssetId,
  name, kind, duration, offline }` carries everything the row paints — the id
  is identity and is never shown; `name` is `MediaAssetEntry::name`, the
  editable display name (`AID-3`), falling back to the persisted path's file
  name only when it is blank (never the id, which names no file the user could
  recognise) — `ravel_ui::document::add_media_layers` names a media layer from
  the same string. `classify(entry)`
  decides the `MediaBinRowKind::{Video, Still, Audio}` category (a container
  is audio only with audio streams and no probed video stream; a sequence is
  video). `asset_references(document, AssetId)` lists every layer still
  using an asset (media node binding or shell audio source) for the delete
  confirmation, and `layer_is_offline(document, &Layer)` /
  `offline_layers(document, &Composition)` answer the reverse question for the
  Outliner and Timeline row marks (media-import plan unit 7). All three share
  one walk, so they cannot disagree about what a layer references: both
  reference paths, and nested subnets at any depth. Offline covers an
  `AssetId` the table no longer holds — a dangling reference produces no
  picture either — but NOT a file deleted under a path that still resolves:
  `is_offline()` reads `resolved`, which `AssetPath::resolve` fills in without
  touching the disk, and a row model must do no I/O. The panel holds no
  selection — that is the host's `MediaSelection`.
- `keyframes` (keyframes.rs): the timeline property-tree model and keyframe
  editing (REQ-LAYER-004). `PropertyRowId::{Shell(PropertyGroup), Network
  { node, key }}` identifies a channel group; `property_rows(layer)` lists
  the shell groups (`SHELL_GROUPS`, in After Effects' order: Anchor Point,
  Position, Scale, Rotation, Opacity, plus Gain on audio layers)
  plus every keyframed parameter of the layer's network
  **and of every subnet nested inside it, at any depth** — enumeration is
  recursive because evaluation is, and a flat list beside a recursive
  evaluator is what hid a collapsed node's keyframes while its animation kept
  running. Row labels are prefixed by the enclosing subnet names
  (`"Outer / Inner / blur · radius"`). A row is addressed by a bare `NodeId`,
  which suffices at any depth (ids are globally unique, REQ-LAYER-009), and
  `row_channels` / `mutate_channel` reach it through
  `Graph::find_nested_node` / `replace_nested_node`. The one exclusion: an
  inner In's custom parameter under a key its owning subnet node **promotes**
  gets no row — `SubnetProcessor` binds the promoted value and never reads the
  inner default, so the row would edit nothing. All edit frames are
  layer-local:
  `layer_local_frame(layer, comp_frame)` /
  `comp_frame_for_key(layer, local)`. Edits rebuild the layer immutably:
  `insert_keyframe` (converts a constant channel), `remove_keyframe` (the
  last key reverts to a constant), `move_keyframe`, `set_channel_value`
  (keys animated channels preserving interpolation/tangents),
  `set_keyframe_tangent`, `set_keyframe_interpolation`,
  (Bezier conversion seeds zero-length segment handles at one third while
  preserving the linear shape and any saved non-zero tangents),
  `set_curve_value` for the bare curve, `preview_keyframe_move` /
  `preview_keyframe_moves` / `preview_keyframe_moves_with_value_delta` /
  `preview_keyframe_tangent` (baseline-derived drag previews),
  `row_channels`, `has_keyframe_at`, `channel_value_at` (the read side of
  `set_channel_value`: `None` where that write path would refuse — an
  expression, a blend, a node-output binding — so a caller never offers an
  editing control over a value it cannot write).
  **Discrete rows** (`DISK-4`): a keyframed `ParameterValue::IntChannel`
  earns a row like any single-component float parameter (it *is* an f32
  channel), and a non-empty `ParameterValue::StringSteps` earns one lane of
  held keys even though it has no `AnimationChannel` at all. Hosts therefore
  enumerate keys through **`row_key_frames(layer, id, component)`** and count
  lanes through **`row_component_count(layer, id)`** rather than unwrapping
  `ChannelSource::Keyframes` themselves — the sites that peel the channel
  apart are exactly the sites that would silently drop a step row and
  desynchronize a painter from its hit test. `insert_keyframe` (re-keys the
  string the frame already holds), `remove_keyframe` (an emptied step curve
  re-types the parameter back to `ParameterValue::String` holding the curve's
  **default**, the same round trip the Properties toggle performs),
  `move_keyframe` and `has_keyframe_at` dispatch internally, so a gesture
  needs no branch. `row_value_kind(layer, id) -> RowValueKind::{Float,
  Integer, Steps}` answers the two things a channel cannot: `is_stepped()`
  closes the interpolation menu and tangent editing, `is_integral()` tells
  the curve editor to draw the staircase. Drag previews snapshot a lane as
  `row_keys(layer, id, component) -> RowKeys::{Curve, Steps}` and move it
  with `preview_row_key_moves`; `RowKeys::curve()` is `None` for a step row,
  which is what closes the value-axis and tangent gestures. An **identifier
  parameter** (`validate::is_identifier_parameter`) gets no row at all,
  matching the Properties toggle that refuses to key one.
  `RevealFilter::{Animated, Group,
  Modified, Expression}` with `matches(layer, row)` is the reveal predicate
  the Timeline filters rows by (`TimelinePanel::visible_property_rows`).
  `PropertyRow::channel_names` mixes two
  kinds: untranslated notation (`X` / `Y`, `R` / `G` / `B` / `A`) and locale
  keys for components named by a word (`shell_channel_names` returns
  `timeline.property.*`, a single-channel network parameter returns
  `CHANNEL_VALUE`); `panels::timeline::channel_name_label` resolves them at
  the display boundary and passes notation through.
  `document::duplicate_layer`
  deep-copies a layer above its source with fresh ids
  (`Graph::duplicate_with_fresh_ids` / `Layer::duplicate_with_fresh_ids`
  remap edges and `ChannelSource::NodeOutput` bindings — NodeIds are
  globally unique across the document).
- `properties/`: `PropertySection { title, fields }` where `title` is a
  locale key; `PropertyField::{Float, Int, Bool, String, Enum, Color, Vector,
  Curve, ReadOnly, PortList}` keyed by stable identifiers (`Enum` holds
  `value: String` plus `options: Vec<ParamOption>` — each option carries the
  value it writes AND its display text, so nothing derives one from the other
  or packs both into one string; a stored value no option carries stays the
  value and the row shows it verbatim. `panels::properties::enum_option_label`
  is the display boundary: a FIXED option, one whose label equals its value,
  goes through `read_only_value` so a state word such as `PARENT_NONE` is
  translated, while a DECLARED label — a layer name — is never translated.
  `enum_row_label(options, value)` is what the row itself calls: the label of
  the option carrying `value`, or `value` verbatim when no option carries it
  (a reference that travelled between projects), never blank.
  `Curve` carries a whole `CurveParam`; the panel renders it as a thumbnail
  row that expands
  `widgets::param_curve_editor` inline, and which rows are open is panel view
  state that never enters the Document). `PortPicker { key, candidates:
  Vec<PortCandidate { name, port_type, present }> }` is the same idea for a
  node whose outputs are PICKED from its type's `registry.output_options`
  candidate set (`layer.info`, `comp.info`): every candidate is a row whether
  picked or not, the host draws each as a checkbox, and the edit routes to
  `network::set_output_option`. Not a `PortList`, because none of that list's
  edits exist here — the candidate carries the name and the type. `PortList { key, side, rows:
  Vec<PortRow { name, port_type, fixed, group }>, options }` is the odd one out: it
  describes a network interface node's SHAPE, not a value, so it never travels
  through `PropertyValue` — the host routes its edits to
  `network::{add,remove,rename,move}_custom_port` and
  `network::{set_custom_port_type,set_custom_port_group}` instead of to a parameter write. Fixed ports are rows too (`fixed` marks them read-only), so
  the list matches the node on the canvas. `group` is `Some` only for a port
  that HAS a parameter to group, so the host draws the group cell for those
  rows alone. Node parameters split into ONE SECTION PER GROUP
  (`node_params_sections`, PGRP-1): the type's `NodeTemplate::param_groups`,
  or an In node's own `Node::param_groups` where it has any (the instance wins
  on that node; every other node ignores its own field). Params in no group
  come first under `properties.section.parameters`, so an ungrouped type is
  unchanged. `param_group_titles(node, &registry) -> Vec<(group, title)>` is
  the same split without the fields — the host keys the fold state on
  `(type_key, group)` in `ui_state.json` and shows `title`. Builders: `sections_for_node(node,
  &registry, frame, driven, NodeContext)` (samples animated channels at the
  layer-local frame). `properties::node::NodeContext { network: NetworkContext,
  comp: Option<&Composition>, owner: Option<LayerId> }` says where the node
  sits: `network` reaches only `node_ports_section`, which builds a `PortList`
  for `net.in` / `net.out`, a `PortPicker` for a type declaring
  `output_options`, and `None` for every other node (collapse a `NetworkPath`
  with `NetworkPath::context()`), while `comp` + `owner` resolve a
  `ParamOptions::Contextual` parameter's candidates. Feed them
  `document.get_composition(path.comp)` and `Some(path.layer)` — `path.layer`
  is the owner for a node inside a subnet too. `NodeContext::detached(network)`
  is the no-document form. Such a row with NO candidates becomes a read-only
  `properties::node::NO_SIBLING_LAYERS` rather than an empty dropdown, and a
  stored value the candidates do not offer is APPENDED to them so it stays
  selected (`enum_row_label` only fixes the display; the Select's index comes
  from the option list),
  `sections_for_layer(layer, comp, &ctx, audio_asset: Option<&AssetMetadata>)`
  (evaluates transform channels in layer-local time; includes the In node's
  custom parameters as `custom.<name>` fields, REQ-LAYER-002; `audio_asset`
  is the metadata of the asset the layer's `AudioSource` points at, resolved
  by the caller — it only feeds the Audio section's stream picker options,
  and `comp` is what the Transform section's Parent picker enumerates its
  candidates from, minus the layer itself and its descendants
  (`layer::parent_candidates`, labelled `"{row}. {name}"` by
  `registry::layer_param_option` — the row is the Timeline's row number,
  `comp.layers.len()` minus the position in `comp.layers`, because that vector
  is bottom-most first; not the position in the candidate list).
  The stream picker's option value is the bare container index and its label
  the probe's description, and nothing here ever probes a file),
  `sections_for_layers(&[&Layer], comp, &ctx)` for a multi-layer selection (count plus
  the shell fields, all `ReadOnly`, differing values shown as `MIXED_VALUE`, a
  merged boolean as the locale key `VALUE_ON` / `VALUE_OFF` which the panel
  translates — this crate has no i18n dependency; a one-element slice still
  renders the read-only multi view). Reverse mapping:
  `layer::apply_layer_field(&mut Layer, key, &PropertyValue, local_frame)`
  (shell attributes + `custom.*` In parameters; animated channels are keyed
  at `local_frame`, not flattened), `layer::toggle_layer_keyframe` /
  `layer::layer_field_keyframed` for the per-field key toggle,
  `layer::in_node_id`.
- `properties::media_asset` (properties/media_asset.rs) is the
  `PropertiesTarget::MediaAsset` half (REQ-UI-008, media-import plan unit 6):
  `sections_for_media_asset(&MediaAssetEntry)` builds a read-only probe
  section (`SECTION_ASSET`: name, kind, resolution, frame rate, duration,
  codec, audio stream count — absent metadata gets no row rather than a row
  saying nothing) and the reference section (`SECTION_FILE`: the resolved
  location or `VALUE_OFFLINE`, the path form as an `Enum`, and the persisted
  string), and
  `apply_media_asset_field(&mut MediaAssetEntry, key, &PropertyValue,
  project_root)` maps an edit back. `FIELD_PATH` rewrites the stored string
  and lets `AssetPath::parse` reclassify it; `FIELD_PATH_KIND` keeps the file
  and rewrites the form, refusing a form the current location cannot express
  rather than approximating it. The display name is read-only here — the
  MediaBin row owns that edit — and nothing in the module touches the disk, so
  "offline" means the reference does not resolve. `Relink…` is not a field: the
  host's `media::import::{prompt_relink, relink_asset, relink_asset_with}`
  probes the picked file on the background executor and replaces the path,
  kind and metadata in one undo step, refusing a file the probe cannot read.
- Read-only values that name a state rather than carrying data travel as
  locale keys the host resolves (`panels::properties::read_only_value`):
  `VALUE_ON` / `VALUE_OFF`, `PARENT_NONE`, and the Layer section's
  `SOURCE_NETWORK` / `SOURCE_AUDIO` / `SOURCE_NULL`. A phrase that swallows a
  number is written with `properties::counted_value(key, n)` (key + U+001F +
  the count) and read back with `properties::split_counted_value`; the host
  fills the catalog phrase's `{count}`, so word order around the number stays
  the translator's. The stored value is the key in every locale, so switching
  language never changes a comparison or an edit.

- `export` (export.rs): the export dialog's headless half (`EXPORT-5`).
  `ExportSettings { comp, duration, start, end, format, png_depth, directory,
  prefix, suffix, padding, overwrite, audio }` holds the widgets' raw strings —
  `for_composition(comp, name, duration, directory)` is the opening state —
  and `resolve() -> Result<ExportRequest, ExportError>` turns them into
  `ExportRequest { comp, range, output: ImageSequenceOutput, overwrite,
  audio }` with `render_output()`, `frame_count()` and `audio_path()`. The
  frame numbers are **inclusive on screen and half-open in the request**, as
  `ravel-cli`'s `--range START-END` is — an inclusive last frame of
  `u64::MAX` has no half-open end and is `ExportError::RangeOverflow` rather
  than an overflow. `duration` is the chosen composition's frame count rather
  than a typed field, and travels with the picker: zero is
  `ExportError::EmptyComposition`, the refusal `plan::plan_render` gives the
  same request, because the inclusive range of an empty composition reads as
  the single frame 0. `ExportError::message_key()` names the sentence; nothing
  here holds prose. The checks are pre-flight only — the worker's
  `check_preconditions` remains authoritative, and `available_encoders()` is
  the one authority on what can be written.
- `panels::render_queue` (panels/render_queue.rs): the queue panel's rows.
  `RenderQueueRows { submitted(job, composition, directory, total_frames),
  observe(&RenderEvent) -> bool, rows(), unfinished(), has_unfinished(),
  clear_finished() }` and `RenderQueueRow { job(), composition(),
  directory(), total_frames(), rendered(), fraction(), is_finished(),
  is_cancellable(), state_key(), failure() }`. A row exists from submission,
  before the worker picks the job up; the arithmetic is `JobProgress`'s.

## ravel-dock — docking UI

- `DockRoot` (dock.rs): GPUI entity rendering one window's `LayoutNode`
  tree — split containers with draggable separators, a `TabBar` per area
  with an overflow menu, an empty-area placeholder. Construct with
  `DockRoot::new(root, Rc<dyn PaneContent>, cx)`; replace the tree with
  `set_layout(root, cx)` after applying events. Owns no focus; drags cancel
  on Escape through a keystroke observer.
- `PaneContent` (content.rs): host-supplied pane contents —
  `tab_title(instance)`, `view(instance)` (must return a stable view per
  instance id), optional `tab_icon(instance)` (goes in the tab's prefix slot,
  since `Tab::icon` would replace the label) and `empty_state()`. ravel-dock
  never branches on `PanelKind` itself. `panels::PanelViews` is the
  implementation.
- `DockEvent` (dock.rs): `SplitRatioChanged { path, ratio }` (emitted once
  when a splitter drag ends), `TabActivated { instance }`,
  `TabDropped { instance, anchor, zone }`,
  `TabDetachRequested { instance, screen_position }` (a tab released outside
  the window; the host hit-tests `screen_position` against its open windows and
  either moves the tab into the window it lands on or opens a new one), and
  `AreaActionRequested { instance, action }`. The host applies them to its
  model and pushes the tree back.
- Appliers (path.rs): `set_ratio_at(&mut node, &path, ratio)` /
  `activate_tab(&mut node, id)` on one tree;
  `apply_tab_drop(&mut WorkspaceLayout, window, instance, anchor, zone)` and
  `apply_area_action(&mut WorkspaceLayout, window, instance, action)` on the
  workspace (all-or-nothing, `Result<_, LayoutError>`).
  `tab_drop_changes_layout` is the no-op predicate, `lead_split_child` the
  reordering a left/top drop needs.
- `AreaAction` (dock.rs): `SplitRight`, `SplitDown`, `DuplicateRight`
  (duplicates the instance first, so a lone tab can still split), `Close`.
  Labels come from `dock.area_menu.*` in the locale assets.
- `NodePath` / `SplitSide` (path.rs): split addressing from the root
  (`NodePath::root().child(SplitSide::First)`), `node_at` for lookups.
- `layout_math`: px conversion between ratios and container spans
  (`split_sizes`, `ratio_from_position`, `SPLITTER_PX`,
  `splitter_thickness`) plus drop-zone geometry (`DropZone`, `drop_zone`,
  `drop_highlight`, `DROP_EDGE_FRACTION`, `DEFAULT_SPLIT_RATIO`).
- `examples/gallery`: validation binary — four built-in presets over a real
  `WorkspaceLayout`, dummy panes, theme toggle. Run with
  `cargo run -p ravel-dock --example dock-gallery` (the binary is renamed so it does not collide with `ravel-widgets`'s own `examples/gallery`).

## ravel-widgets — design tokens and Ravel's own parts

- `tokens` (tokens.rs): the single source for colours, spacing, row heights,
  typography, motion and radii. Two forms — the **wire form** a user writes as
  JSON (`ThemeFile` → `ThemeSpec` → `ColorSpec` / `SpacingSpec` / `RowSpec` /
  `MotionSpec`, every field optional) and the **resolved form** the widgets read
  (`RavelTheme` → `Colors` / `Spacing` / `Rows` / `Typography` / `Motion` /
  `Radii`, no `Option`). `ThemeSpec::resolve()` bridges them, filling each gap
  from `Colors::for_mode` and the `Default` impls.
- `Colors`: the ten colours Ravel's own panels read — `background`,
  `foreground`, `border`, `muted_foreground`, `accent`, `primary`, `secondary`,
  `danger`, `info`, `drop_target`. `Colors::light()` / `Colors::dark()` are
  Ravel's built-in palettes and are what a theme file's gaps fall back to, per
  key.
- `Rows`: two heights by purpose (`compact` 20px for a row showing one value,
  `default` 24px for a list row) plus `header` 24px. `Spacing`: `xs` / `sm` /
  `md` / `lg` on a 4px step. `Motion`: `feedback_in` 120ms / `feedback_out`
  180ms, state feedback only.
- `parse_hex_color` / `hex_color_string`: `#RGB`, `#RGBA`, `#RRGGBB`,
  `#RRGGBBAA` ⇄ `Hsla`. **Alpha is last and two digits.** The formatter rounds
  rather than truncates, so the pair round-trips exactly.
- Broken values are handled **per key, not per file**: an unreadable colour
  string falls back to the built-in for that key, while malformed JSON (or a
  colour that is not a string) fails the file — which is what the loader wants,
  since it logs and skips a file it cannot read without harming the others.
- **Never depends on `gpui-component`** (`gpui`, `gpui-base`, `ravel-core`,
  `serde`). `ravel_app::theme_tokens` derives `gpui_component::ThemeConfig`
  from `RavelTheme` for the borrowed components; there is no conversion the
  other way.

### Reaching the tokens

```rust
// crates/ravel-widgets/src/theme.rs
ravel_widgets::set_active_tokens(RavelTheme, &mut App)  // install
ravel_widgets::ActiveTokens::tokens(&App) -> &RavelTheme  // `cx.tokens()`
```

`cx.tokens()` is the Ravel counterpart of gpui-component's `cx.theme()`, named
so both can be imported while the panels still borrow components. An app that
never installed a set reads the built-in light palette rather than panicking,
so a test or a headless view can build one widget. `ravel-app` installs it in
`app_settings::apply_resolved_appearance` from
`theme_tokens::apply_ravel_theme`, which looks the theme up by name and mode in
the `RavelThemes` global that `themes::load` fills — the Ravel form is kept as
the file is read, because the `ThemeConfig` derivation is one-way.

### Where theme files come from

```rust
// crates/ravel-app/src/themes.rs
themes::theme_dirs() -> Vec<PathBuf>   // bundled, then `<config>/ravel/themes`
themes::theme_dirs_from(Option<&Path>, Option<&Path>) -> Vec<PathBuf>
themes::theme_files(&[PathBuf]) -> Vec<PathBuf>  // `*.json`, in load order
themes::load(&[PathBuf], &mut App)     // startup *and* reload
themes::load_and_watch(&mut App)       // once, from `StartupStage::Themes`
```

Both directories are optional and neither is created. The user's is read
**last**, and `RavelThemes::insert_file` replaces on a name-and-mode clash, so
a user theme wins over a bundled one of the same name. A load builds a fresh
`RavelThemes` and installs it, which is what drops a theme whose file was
deleted; `ThemeRegistry` is handed a copy (`RavelThemes::registry_json`) for
the components and dialogs that read it directly, and takes insertions only —
so `app_settings::theme_named` resolves against `RavelThemes` first and the
registry second.

`load_and_watch` keeps a `notify` watcher and its drain `Task` in a private
global: dropping either stops the watch silently. It replaces
`ThemeRegistry::watch_dir`, which re-reads the directory with gpui-component's
own parser (dropping Ravel's schema out of the reload path), fires `on_load`
only once, and takes one directory.

### Derived state colours

`Colors` derives every state colour from the ten tokens; **no state colour is a
token and none of them branches on the mode**, because `foreground` is already
the opposite end of the ramp in both palettes.

```rust
colors.hover_surface()        // `accent`
colors.pressed_surface()      // one press step past hover
colors.disabled_foreground()  // `foreground` at 0.38
colors.focus_ring()           // `primary`
colors.raised_surface()       // `background` 3% toward black (a Tooltip)
colors.toward_foreground(base, amount)  // the one mix every surface uses
colors.readable_on(surface)   // `background` or `foreground`, by WCAG contrast
tokens::mix(base, toward, amount)       // opaque sRGB mix
```

`mix` exists because `gpui::ColorExt::blend` is **not** a mix: it discards an
opaque base and returns the overlay at the overlay's own alpha, which is
usable as a paint colour over the surface it came from but not as an opaque
state surface.

### Density

`Density::{Compact, Default}` are the two row heights, and
`Density::metrics(&RavelTheme) -> Metrics` gives `height` / `padding_x` (from
the row-height and spacing tokens) plus `gap` / `icon` (module constants —
Ravel's schema models neither). Compact is 20px / 4 / 4 / 12; default is
24px / 8 / 6 / 16. There is no 32px step.

### Icon / Button / Tooltip

```rust
// icon.rs — an SVG at a size. `Styled`; takes the ambient text colour.
trait IconPath { fn icon_path(self) -> SharedString; }   // `RavelIcon` impls it
UiIcon::{ChevronDown, .., TriangleAlert}    // the 14 shape-named glyphs
Icon::new(impl Into<Icon>) / Icon::from_path(..) / .size(Pixels) / .density(..)

// button.rs — `gpui_base::Button` dressed in tokens.
ButtonVariant::{Ghost, Solid, Primary}
button_layers(variant, selected, disabled, &Colors) -> ButtonLayers
    // the whole state machine, pure: `rest` plus `hover` / `pressed` /
    // `focus_ring` (all `None` while disabled, because GPUI resolves `hover`
    // after the element style) plus the `selected` / `disabled` layers
    // `gpui_base`'s `state_style` resolves last
Button::new(id).compact() / .ghost() / .solid() / .primary()
    .label(..) .icon(..) .tooltip(..) .selected(..) .disabled(..)
    .tab_index(..) .tab_stop(..) .on_click(..)

// tooltip.rs — one shared overlay per window, not a timer per trigger
SHOW_DELAY / GRACE_PERIOD        // 500ms / 300ms, recorded; `gpui-base` owns them
install_tooltip_overlay(window, cx) -> Entity<TooltipOverlay>
    // a host calls it once and renders what it returns
tooltip_overlay(window, cx) -> Option<Entity<TooltipOverlay>>
    // `None` in a window nobody installed one in: no tooltips, no panic
TooltipExt::ravel_tooltip(text)  // any stateful interactive element that takes a child
Tooltip::new(text).build(window, cx) -> AnyView
Tooltip::on_key(&Keystroke) -> bool  // a bare Escape dismisses the showing
```

**One overlay per window is what makes a toolbar usable.** GPUI's own
`.tooltip()` gives every element its own delay timer, so the pointer pays 500ms
again at every button; the shared overlay keeps a 300ms grace period after a
showing folds away, and a move inside it is instant. A trigger asks the overlay
to hide only while the overlay is still showing *its* tooltip — the two hover
callbacks of one frame can arrive in either order, and the entered trigger's
must win.

**Behaviour is borrowed and appearance is Ravel's.** `gpui_base::Button` routes
the pointer, Enter and Space through one `on_click`, which is how UX invariant
10 is held by construction — never add a parallel `on_key_down`. The focus ring
is a permanent transparent 1px border coloured under `focus_visible`, so it is
inside the control's bounds (no ancestor `overflow_hidden` can clip it), the
control never changes size, and GPUI's `last_input_was_keyboard` gate keeps it
off a mouse click. State feedback animates over `motion.feedback_in` through
`InteractiveElement::transitions`; nothing else animates.

### Input / NumberInput / ScrubInput

```rust
// input.rs — `gpui_base::InputBase` dressed in tokens, around the state.
input_layers(invalid, disabled, &Colors) -> InputLayers
    // pure: `rest` (surface / foreground / border) plus the `focused` and
    // `disabled` layers `gpui_base`'s `InputStyles` resolves. `focused` is
    // `None` while disabled **or invalid**, which is how those outrank focus
    // for the one border the frame has
frame_is_focused(&FocusHandle, disabled, &Window) -> bool
    // the predicate `render` feeds `InputBase::focused`
Input::new(&Entity<InputState>).compact() / .density(..)
    .invalid(..) .accessibility_label(..) .tab_index(..)   // `Styled`

// number_input.rs — `gpui_base::NumberInput` in the same frame.
NumberInput::new(&Entity<InputState>).compact() / .density(..) / .invalid(..)

// expression_editor.rs — `gpui_base::EditorState` (one row, no line numbers,
// Enter submits) in the same frame, coloured by `highlight_tokens`.
expression_editor_state(value, Vocabulary, &mut Window, &mut App) -> Entity<EditorState>
    // read with `.read(cx).value()`; subscribe to `InputEvent::{Change, PressEnter}`.
    // The `Vocabulary` is what completion offers (`vocabulary(&Scope::parameter_context())`
    // or `field_context()`); the caller decides, the widget only uses it.
ExpressionEditor::new(&Entity<EditorState>).compact() / .invalid(..)
    .accessibility_label(..) .tab_index(..)   // `Styled`
    // Completion menu: drawn under the field (`deferred(anchored())`, tokens, no
    // animation, no focus handle). Up/Down move, Tab/Enter accept as ONE undo
    // step, Escape closes — and with the menu closed every one of them is the
    // editor's own. No key is bound here: Tab, Shift+Enter and paste are the
    // kit's `IndentInline` / `Enter{shift}` / `Paste` actions caught in the
    // capture phase on the field; Shift+Enter inserts nothing, a paste with line
    // breaks is flattened by `single_line`. The rows take the pointer too: hover
    // moves the selection, a left click accepts the row through the same path as
    // Tab (one undo step) and focuses the editor, never blurring it.
set_expression_error(&Entity<EditorState>, Option<(Span, &str)>, &mut App)
    // Danger underline at the span (widened to one visible character when the
    // span is empty); `None` clears. Positions come from `Span::line_column`
    // (1-based there, the kit's `Position` is 0-based). The kit drops the
    // underline on any edit, so the host sets it again after each `Change`.
    // Writes the state: call from an event handler, not `render`.
underline_range(text, Span) -> Option<Range<usize>>  / diagnostic_positions(text, &Range<usize>) -> Range<Position>
diagnostic_colors(&Colors) -> DiagnosticColors   // error = danger; projected by `expression_editor_state`
expression_completion::complete(&Vocabulary, text, caret) -> Option<(Word, Vec<Candidate>)>
expression_completion::word_at(text, caret) -> Option<Word>   // { range, attribute }
    // Pure. After `@` only attributes; else functions, constants, variables.
    // Case-insensitive prefix; an exact match leads; `None` when the word is
    // already complete and nothing longer matches (so Enter still submits).
token_color(TokenClass, &Colors) -> Hsla      // pure, exhaustive `match`
style_runs(&[(Span, TokenClass)], &Range<usize>, &Colors) -> Vec<(Range<usize>, HighlightStyle)>
    // gapless cover of the range; what `InputHighlighter::styles` returns.
    // A palette switch: the host calls `refresh_expression_colours(&state, cx)`
    // after `set_active_tokens` (no observer; `observe-global` is linted).
    // In the app: `theme_tokens::track_expression_editor(&state, cx)` once per
    // state; `apply_ravel_theme` then refreshes every live one.
// ravel_ui::properties::expression: `ExpressionScope::{Parameter, Field}` (.scope() /
//   .vocabulary()), `string_parameter_scope(type_key, key) -> Option<ExpressionScope>`
//   (today only `field.expression` / `expression`), `compile_diagnostic_in(src, scope)`

// scrub_input.rs — the AE gesture: drag a label sideways to change a value.
ScrubInputState / ScrubInput / ScrubEvent::{Change, Commit}
    // `Change` fires live during the drag (apply, no undo); `Commit` fires
    // once on release or a typed commit (record undo). A drag returned to its
    // start emits no `Commit` — UX invariant 3

// The borrowed editing engine, re-exported so a host needs no `gpui-base`.
InputState / InputEvent::{Change, Focus, Blur, PressEnter}
Enter / Escape / MoveUp / MoveDown / Increment / Decrement / StepAction
```

**The state is read, never written, from `render`.** Everything about the
*value* — placeholder, default, `set_disabled`, read-only, step / min / max,
the validation pattern — lives on `InputState`, and both elements read it
(`presentation()`). That is why `Input` has no `disabled` builder: only the
state can actually refuse a keystroke, and a `render` that pushed a flag into
the state would be the state mutation the GPUI rules forbid. `invalid` *is* an
element builder, because it is appearance alone — a value mid-typing that will
not parse.

**The focus ring is `focus`, not `focus_visible` — the one place Ravel's own
parts disagree.** A Button's ring is keyboard-only because a clicked button is
already under the pointer; a text field's ring must appear on a click, because
clicking in is how typing starts and the pointer has moved on by the time you
type. `the_ring_follows_focus_from_the_pointer_too` and the Button's
`the_ring_follows_the_keyboard_and_not_the_pointer` are the pair that pins it.

`ravel_widgets::set_active_tokens` also projects the names that mean the same
thing onto `gpui_base::Theme`, because `InputState` paints its own glyphs,
caret and selection and resolves their colours from that global. `gpui-base`
derives the caret from `foreground` and the selection from `accent` at 40%
alpha, so Ravel's tokens reach the ink without this crate naming two colours
its schema does not model.

`NumberInput`'s two arrows and the `Increment` / `Decrement` actions all reach
**one** `on_step` closure inside `gpui-base`, so a value cannot be stepped two
different ways. The frame is drawn *around* base's three-part element rather
than on it: base routes `input(..)` into the middle slot, and a border around
the middle third would claim focus belongs to the text alone.

`ravel_dock::MenuButton::with_menu` wraps a `Button` so gpui-component's
`DropdownMenu` can be attached — the local type the orphan rule requires.

## ravel-project — the settings rules every front end shares

`crates/ravel-project`, GUI-free. The `.ravprj` container itself is described
under `ravel-app`'s persistence bullet; what lives here is the part **both**
binaries need, because `ravel-cli` resolves the same layers without linking
`gpui` and a second copy of a range is a second range.

```rust
// crates/ravel-project/src/settings.rs
settings::read_global_settings_at(Option<&Path>) -> SettingsLayer
    // `<config>/ravel/settings.toml` via `paths::global_settings_path()`;
    // missing / unreadable / malformed is no override, never an error.
    // `None` is "no global layer" — the shape a caller (and a test) passes
    // when it must not depend on the machine's own file
settings::MIN_CACHE_LIMIT_MB / MAX_CACHE_LIMIT_MB     // 1 MiB … 1 TiB
settings::cache_limit_mb(f64) -> Option<u64>          // the one range check
settings::cache_sim_reserve_ratio(f64) -> Option<f32> // finite, 0.0..=1.0:
    // `NaN` passes `CacheBudget`'s own `clamp` and would zero the reserve
settings::cache_root_setting(&str) -> Option<&str>    // absolute only; a
    // relative path would follow the working directory
settings::usable_cache_budget(&ResolvedSettings) -> CacheBudgetConfig
    // the apply boundary: anything the file may hold but the accounting
    // cannot use becomes the built-in default, with a warning
```

`ravel-app` applies the result through `app_settings::apply_cache_budget`, and
`ravel-cli` through `render_with_hooks`. `cache_root_setting`'s consumers are
both in `ravel-app` — the settings dialog's row and `cache_root(cx)` — because
the CLI builds no `DiskCache` yet (`CACHE-11`).

## ravel-app — GPUI host rules (see `.agents/rules/gpui.md`)

- One command path: KeyBinding/menu/button → GPUI Action → nearest
  `on_action` → unhandled falls through to App-level handlers →
  `RavelWorkspace::dispatch_command()`. Add commands ONLY by extending
  `CommandId` + the `for_each_command!` table in `workspace.rs`.
- Panels: constructors take `(instance: PanelInstanceId, window, cx)`; focus via
  `track_panel_focus(instance, &focus_handle, window, cx)` (panels/mod.rs) which
  syncs `FocusedPanelGlobal`. Never grab focus in mouse handlers or render.
  `panels::build_panel_view(&PanelInstance, window, cx) -> AnyView`
  (module-private) is the only place a pane view is created; `PanelViews`
  caches per `PanelInstanceId`, `view_id` exposes the entity id for tests, and
  `retain(&live)` drops the views of destroyed instances.
- Windows: `window_host::WindowHost` (window_host.rs) is the uniform host —
  title bar + `ravel_dock::DockRoot` for one logical `WindowId` + the dialog
  and notification layers. `window_host::{open, close, close_all_detached,
  set_detached_minimized, open_restored}` drive window lifecycle (`open` takes
  the window's `&WindowLayout`, so its `always_on_top` and its restored
  `placement` apply from the first frame; `open_restored` opens the windows a
  restored layout brought and absorbs any the platform refuses);
  `window_host::focus_pane(instance, cx)` gives one pane the real keyboard
  focus wherever it is docked (deferred, so it is safe to call from inside a
  window's update — this is how an opened panel gets the focus);
  `WindowRegistry` (Global)
  maps `WindowId` → `AnyWindowHandle` for every window, main included
  (`handle`, `window_id_of`, `main`, `detached`, `window_bounds`). Every host
  observes its own window's bounds and records them into the layout
  (`layout_persist::record_placement`) without any I/O.
- Startup: `main.rs` opens the splash (`splash::open`) after
  `gpui_component::init` + `fonts::init` + `cx.activate(true)`, then runs the
  disk-bound stages in `bootstrap`, an async task iterating
  `splash::StartupStage::ALL` (Themes → Settings → Keybindings → Layout) with
  `splash::stage_break(cx).await` before each so the frame carrying the new
  label is painted. `splash::hand_off_to_main(cx, open_main, dismiss, quit)`
  is the only place the main-window/splash order lives — with
  `QuitMode::LastWindowClosed`, dismissing the splash first quits during
  startup. The splash artwork is decoded to a `RenderImage` up front
  (`img("<path>")` would land a frame late) and the window carries no title
  bar, no session state, and no observers.
- Layout persistence: `layout_persist` (layout_persist.rs) owns the
  `LayoutPersistence` global around `ravel_ui::layout_doc::LayoutStore`.
  `install(cx)` reads `<config>/ravel/layout.toml` once during bootstrap and
  `restore_into(shell, doc)` installs it; `save` writes on the background
  executor after every command, `save_blocking` on teardown (a spawned task
  would never be polled). `layout_for_project` / `document_for_embedding` are
  the two ends of the `.ravprj` opt-in. Anything unreadable degrades to the
  default arrangement — a layout must never cost a launch.
  `workspace_layouts::WorkspaceLayoutsForm` is the Manage Layouts dialog body
  (named layouts + the embed toggle; the platform's own Save dialog cannot host
  the control).
- Window chrome: `title_bar::RavelTitleBar` (title_bar.rs) is the one title bar
  every window draws — `new(center_label)` plus `leading()` / `trailing()`
  slots over `gpui_component::TitleBar`. It owns the centering correction
  (`WINDOW_CONTROLS_INSET` and the trailing controls' width), so nothing else
  pads a bar by hand. The main window fills the leading slot
  (`title_bar::render_main_title_bar`), a detached window the trailing slot with
  the always-on-top pin, which writes `WindowLayout::always_on_top` through
  `AppShell` and mirrors it with `Window::set_always_on_top`.
- Durable globals only (`SelectedPropertiesTarget`, `FocusedPanelGlobal`,
  `WindowRegistry`, `ActiveComposition`, `LayerSelection`,
  `CanvasSelection`, `ToolState`, `MediaSelection`); component events use `EventEmitter` +
  retained `Subscription`s. Do not add one-shot event globals. Node parameter
  edits are the single-receiver exception: Properties defers a direct call to
  `NodeEditorPanel::apply_property_change` through the durable
  `NodeEditorHandle`, keeping cross-window Entity updates outside the source
  window's update.
- `ActiveComposition(Option<CompId>)` (panels/mod.rs) is what the UI shows —
  Timeline, viewer evaluation, the playback clock, and Properties all resolve
  through it, never through `Document::root_comp` (which stays the model root
  a reopened document starts on). `ProjectState` is its only writer:
  `set_active_composition(comp, cx)` switches, drops the compiled chain, and
  re-evaluates; `active_composition(&self, cx)` resolves it in the live
  document. `None` (composition 0) is a real state — every consumer draws an
  empty state (REQ-UI-013).
- `LayerSelection` (panels/mod.rs) holds the selected layers in selection order
  (the anchor first); `panels::{layer_selection, selected_layer,
  set_layer_selection, clear_layer_selection}` are the accessors. Invariant:
  `LayerSelection.comp == ActiveComposition` — the writers stamp the active
  composition and a switch resets the selection. A `PropertiesTarget::Layer` /
  `Layers` no longer matching the selection is dropped by the same writers; a
  `Nodes` target belongs to the node editor and is never stolen.
- `ProjectState::document_changed` prunes the layer selection after EVERY
  document change (`panels::prune_layer_selection`): selected layers the document
  has lost leave the selection, and a Properties target that was showing the
  selection is republished. No panel has to exist for that to hold — the `motion`
  and `node` workspaces have no Timeline.
- `MediaSelection` (panels/mod.rs) holds the selected media assets
  (`Vec<AssetId>`, click order) for the MediaBin (REQ-UI-008);
  `panels::{media_selection, set_media_selection}` are the accessors, and
  `set_media_selection` is the only writer — it also publishes the Properties
  subject (`PropertiesTarget::MediaAsset { id }` for one asset, `Empty`
  otherwise). `PropertiesTarget::MediaAsset` only identifies the subject; the
  Properties panel resolves the entry from the live document on every refresh
  and renders `properties::media_asset`'s two sections (media-import plan
  unit 6).
  `ProjectState::document_changed` also calls `panels::prune_media_selection`
  after every document change, dropping selected assets (and a stale
  `MediaAsset` target) the document has lost. The MediaBin panel
  (panels/media_bin.rs) rebuilds rows from `ravel_ui::panels::media_bin`
  outside `render()`, kicks `ThumbnailCache::get_or_request` on rebuild and
  decodes ready PNGs on cache notification (kind-icon fallback otherwise),
  and routes row operations through free functions:
  `add_asset_as_layer(AssetId, cx)` / `new_composition_from_asset(AssetId, cx)`
  (both reuse the unit-3 `ProjectState::import_media` path) and
  `request_delete_asset(AssetId, …)` / `delete_confirmation(&Document, AssetId)`
  (in-use assets confirm with the reference count). Deleting an asset leaves
  its references OFFLINE and can never be undone by re-importing the same file:
  the new import takes a fresh `AssetId` (v9). `ProjectState::import_media`
  mints one per newly registered path and keeps `unique_asset_id`'s `" 2"`
  numbering as a **display-name** uniquifier only; the rename UI is `AID-3`.
- Multi-selection (REQ-UI-013 unit 6): a modified click's meaning is headless in
  `ravel_ui::panels::layer_selection` —
  `LayerClickMode::from_modifiers(shift, platform)` (Shift ranges, the platform
  modifier toggles, Shift wins) and `layer_selection_after_click(current, order,
  clicked, mode)`, where `order` is the composition's stack order. Both writers
  (`TimelineGpuiPanel::select_layer_with_mode`,
  `OutlinerGpuiPanel::select_layer_with_mode`) compute through it and then call
  `panels::publish_layer_properties_target(cx)`, which publishes `Layer` for one
  and `Layers` for several. `LayerClickMode::is_additive()` suppresses the
  gestures a modified click must not start (bar move/trim, row reorder), and a
  right click keeps a selection that already holds the row
  (`select_layer_for_menu`). Bulk edits go through `operation_targets(row)` in
  both panels — the whole selection when the row is part of it, else that row —
  and the clicked row decides a flag's new value; the Timeline's S/M/L and
  disclosure controls `stop_propagation()` so a bulk toggle does not collapse the
  selection.
- Viewer selection overlay: a node selection draws bboxes with transform handles;
  a selection of two or more layers draws one handle-less bbox per layer
  (`layer_comp_rect` = union of the layer network's shape-node bounds, shell
  transformed — `None` for a layer with no measurable geometry). Dragging inside
  one of those bboxes moves every selected layer: `MoveDrag { targets }` holds one
  `MoveTarget` per network (each with its own layer-local frame), every target's
  edit lands in one document, and the gesture commits once (REQ-UI-013 unit 6).
  Layers whose shell transform is not identity keep their bbox but do not move —
  the drag writes comp-space deltas into the layer-local `center` vector.
- The node editor's open network FOLLOWS `LayerSelection` and opens only for a
  selection of exactly one layer: nothing selected and several layers selected
  are the same closed state (with different center messages), and closing clears
  `CanvasSelection` so no stale node — or Viewer bbox reading it — points into
  the abandoned network. It observes the global; no panel pushes at it.
  `open_network(path)` keeps a
  `CanvasSelection` that already names `path`, so a writer can select nodes of
  a not-yet-open network (the Outliner node rows) and the selection survives
  the switch; `center_on_node(path, node)`, `open_and_fit(path)`, and
  `enter_subnet_at(path, node)` are the view-movement entry points. With no
  node selected the editor only withdraws its own `Nodes` target — it never
  blanks a `Layer` target the selection writers own.
- Composition commands (`CompositionNew` / `CompositionSettings` /
  `CompositionDuplicate` / `CompositionDelete`) run in `RavelWorkspace`;
  `ProjectState::{create_composition, apply_composition_settings,
  duplicate_composition, delete_composition}` are the one-undo-step document
  operations (create and duplicate also switch the active composition; delete
  hands over to the neighbour). `panels::command_target_composition(cx)` is the
  single rule for *which* composition they act on: the Properties composition
  target (an Outliner composition row) else the active composition — so the
  menu, the Outliner header buttons, and the row context menu all dispatch the
  same Action. `ProjectState::new_composition_defaults(cx)` is the one place the
  initial values of `Composition ▸ New…` are decided, and therefore the one place
  the precedence lives: the active composition's format, else the resolved
  default frame rate over `CompositionSettings::fallback`. An active composition
  *hides* the setting — it decides `File ▸ New`'s root composition and the case
  with nothing active.
- Outliner layer operations (REQ-UI-013 unit 5, `panels/outliner.rs`): row
  `on_mouse_move` decides the reorder target (no coordinate math; a node or
  Unused row lands on its owning layer), the drag applies live and commits once
  on mouse-up, and the row context menu calls the panel's
  `begin_rename`/`duplicate_layer`/`delete_layer` directly — `EditDelete` and
  friends mean "the focused thing", which is not the row under the cursor.
  Operations are limited to the active composition's rows, and locked layers
  offer no Rename/Delete.
- Dialogs: `window.open_dialog` / `open_alert_dialog` need the host to render
  `Root::render_dialog_layer(window, cx)` (see `RavelWorkspace::render`) —
  without it a dialog is open and invisible. A plain `Dialog` also renders no
  buttons of its own: build the footer with `DialogFooter` + `Button`
  (`button_props` only reaches the footer `AlertDialog` builds).
  `composition_form::CompositionForm` is the shared New/Settings form; it
  returns edited settings on demand so nothing touches the document until the
  dialog is confirmed.
- `SelectedPropertiesTarget` only IDENTIFIES the Properties panel target
  (`PropertiesTarget::Layer { comp_id, layer_id }`,
  `PropertiesTarget::Layers { comp_id, layer_ids }` — read-only in v1,
  `PropertiesTarget::Nodes { network: NetworkPath, ids }`, or
  `PropertiesTarget::Composition { comp_id }` — plain fields, no keyframes) — it never
  carries value snapshots. The panel resolves live values from the
  `ProjectState` document (`resolve_network` for nodes, composition layer
  lookup + `PlaybackPosition` for the frame) and observes the `ProjectState`
  entity and `PlaybackPosition` directly, so any document change or
  playhead move refreshes displayed values in place without a republish.
  A layer with `audio.is_some()` additionally exposes the Audio section:
  keyframe-capable gain plus fade-in/out frames, audio mute, and stream index.
  Gain uses the same shell-channel preview/commit and local-frame path as opacity.
  Publishers: timeline layer selection, node editor selection
  (`notify_properties_selection`).
- Never `update()` another window from within a window update — defer with
  `cx.defer` (see `window_host::close`).
- Category tints: `port_colors::category_color` maps `NodeCategory` onto the
  port colour of its domain's data type, so a node's header matches the port
  dots of the data it deals with. A pair table in that file's tests pins the
  1:1 mapping.
- Flow direction (`NGR-5`): `painting::port_screen_center(node, node_screen,
  zoom, flow, is_output, index)` is the **one** port-geometry function;
  paint, `port_at_local_pos`, `find_snap_target` and the edge endpoints all call
  it. `compute_node_size(node, zoom, show_param_values, flow)` is the one size
  function and returns the **full extent**: horizontal as before; vertical is a
  small icon-only box (`vertical_box_size`, 72x24, widens to
  `ports * 2 * PORT_HIT_RADIUS`) plus the label column to its right
  (`paint_vertical_label` draws name and, under the values flag, muted
  values). The column width is measured: `NodeEditorPanel::measure_label_columns`
  fills `label_widths` (`painting::LabelWidths`, zoom 1.0, text-keyed cache) when
  the graph changes, and `compute_node_size_labeled` takes
  `LabelWidths::column(show_values)`; paint elides at extent minus box. Ports live on the box only, so `port_screen_center` takes no size;
  `node_size_or_default` is the extent fallback every node hit test and anchor
  shares. `step_points` / `flow_bezier` route edges
  for both axes. The panel mirrors the flow from the settings global (an
  `observe_global::<AppSettings>`), so `panels::set_node_flow_direction` /
  `toggle_node_flow_direction` (behind `CommandId::ViewToggleNodeFlowDirection`)
  are the only writers. `painting::paint_port_label` draws the name tag a
  vertical node shows on port hover and at a dragged wire's snapped target.
- Toolbar (`NGR-9`): `NodeEditorPanel::build_toolbar` renders flow direction,
  edge style, align, parameter values and fit as icon-only buttons (tooltip +
  accessibility label each; the stateful two pick their glyph from
  `toolbar_flow_face` / `toolbar_edge_face`; `RavelIcon::{FlowHorizontal,
  FlowVertical, AlignNodes, ParamValues}` were added for it). Each button's `on_click` is a
  plain closure (not `cx.listener`, which would hold the panel mid-update)
  that calls `focus_handle.dispatch_action(command_action(cmd))`, so the
  Action takes the same route a key or menu item does.
  `CommandId::ViewCycleNodeEdgeStyle` (`EdgeStyle::cycled`, written by
  `panels::cycle_node_edge_style`) exists for it; the context menu still sets a
  style directly through `set_edge_style`.
- Auto layout: `node_editor/layout.rs::auto_layout(&graph, &targets, &sizes,
  LayoutAxis) -> HashMap<NodeId, (f32, f32)>` (`NGR-1`) — a pure function that
  returns new positions and never touches the `Graph`. **Fewer than two usable
  targets means the whole network** — a one-node selection, or one that is all
  synthetic or all foreign ids, lays the network out rather than returning a
  single unmoved node. Ids the graph does not have are dropped and synthetic
  nodes are never moved, both *before* that count is taken; layering is the
  longest path over the subgraph the targets induce. `sizes` are network-coordinate sizes, so a caller holding
  the panel's zoomed `node_sizes` divides by the zoom first. Only
  `NodeEditorPanel::auto_layout_nodes` (behind `CommandId::NodeAutoLayout`)
  calls it, in one `commit_graph`; nothing runs it automatically.
- Port colors and silhouettes: `node_editor/port_colors.rs` maps `DataTypeId`
  → Hsla and → `PortShape` (`Circle`, `RoundedSquare` = FRAME_BUFFER,
  `Diamond` = GEOMETRY, `Triangle` = FIELD, `Hexagon` = SCENE); add an arm for
  a new data type or it falls back to a gray circle. A new `PortShape` variant
  also needs an arm in `painting.rs::paint_port_marker`.
- Hover popover: `node_editor/hover_popover.rs` holds the node info popover
  (DISC-2) — `HoverPopover` (dwell state machine, `HOVER_DWELL` = 500 ms,
  generation-countered so stale timers and gestures cannot open it),
  `hover_info(node, &registry, frame)` (document-derived content model;
  samples animated channels at the frame, never issues evaluation), and
  `hover_popover_element(...)` (gpui-component `Popover` in controlled mode,
  wrapped in a zero-size, absolutely positioned div — the popover resolves
  its anchor from the wrapper's prepaint bounds, so the wrapper sits at the
  node's screen position and canvas hit testing is untouched).
  `data_type_name` localizes port types via `node_graph.popover.port_type.*`;
  add a locale key for a new data type or it renders `#<raw>`.
- GPUI integration tests live in `crates/ravel-app/tests/` using
  `#[gpui::test]` + `TestAppContext` (see `command_dispatch_repro.rs` for
  the workspace harness and app-level action routing).
- Document state: `ProjectState` (`src/project_state.rs`) is the single
  owner of the live `Document`, the Document-level undo stack, and the
  background `EvalService`; the workspace creates it and registers the
  durable `ProjectStateHandle` global. All edits flow through
  `apply_document(doc, hint, cx)` (live) / `commit_document` (one undo
  step); `undo`/`redo` are routed here by the workspace when no panel
  intercepts `EditUndo`/`EditRedo`. The Viewer always evaluates the root
  composition output (`compile_composition` + Document-aware requests,
  REQ-LAYER-007); `request_viewer_eval(hint, cx)` posts one request at the
  shared `PlaybackPosition`. Eval results publish `ViewerFrame::{Blank {
  composition_resolution }, Frame { image, composition_resolution, linear },
  GpuFrame { frame, composition_resolution, linear }, Error
  { message, composition_resolution }}`; the full composition resolution is
  deliberately separate from the reduced evaluation buffer so Viewer viewport
  geometry remains exact. The evaluation buffer size is
  `ViewerResolution::apply(comp.resolution)`
  (`ravel_ui::panels::viewer::ViewerResolution::{Full, Half, Quarter}`,
  default `Half`, `div_ceil` per axis) — a factor of the composition
  resolution rather than an absolute cap (REQ-UI-004). `ProjectState::{
  viewer_resolution, set_viewer_resolution}` read and choose it; the setter
  re-evaluates with `InvalidationHint::None` because the evaluator's cache
  identity already carries the target resolution
  (`CacheMiss::ResolutionChanged`). It is view state and never reaches the
  `.ravprj`. `ProjectState::{display_channel, set_display_channel}` do the
  same for the channel the viewer isolates (`INSP-2`): the setter stores into
  the `AtomicU32` the worker's display transform reads, drops the active
  composition's entries from the output-stage frame cache (they hold finished
  display bytes, so a hit would serve the previous mode), and re-evaluates
  with `InvalidationHint::None` — the composite is unchanged, so no node
  result is thrown away. Session state only: it reaches neither the `.ravprj`
  nor `ui_state.json`. `ProjectState::{pixel_readout, set_pixel_readout}` are
  the same three steps for the viewer's pixel value readout (`INSP-3`); while
  it is on, the frame's `linear: Option<Arc<FrameBuffer>>` carries the
  evaluated frame the display bytes were made from, and the readout indexes it
  with `ravel_ui::panels::viewer::comp_to_buffer_index(comp, comp_res,
  buffer_res) -> Option<(u32, u32)>` — so a pointer move costs neither an
  evaluation nor a readback. The scale the values print on is the
  `panels::ViewerReadoutFormat` global wrapping
  `ravel_ui::panels::viewer::PixelReadoutFormat::{Float, Byte}`, a UI-side
  `format!` that deliberately does **not** live on `ProjectState`: it never
  reaches the worker. The `image` is a `panels::ViewerImage` — a
  straight-alpha BGRA `RenderImage` plus the evaluation buffer's dimensions —
  wrapped from the `ravel_nodes::DisplayFrame` the worker produced, by
  `ViewerImage::from_display_frame` **on the evaluation worker thread**
  (`EvalService` invokes its result callback there), so publishing a frame
  costs the UI thread an `Arc` move. The display transform itself ran on the
  GPU before the readback (`CM-7`), so no per-pixel colour arithmetic happens
  on either thread. Results also merge per-node durations into the
  `NodeEvalTimings` global (node editor load readout: muted < 8 ms, yellow <
  33 ms, red beyond; hidden while a node
  is bypassed — the pass-through records no timings). Only nodes the document
  still holds are kept: synthetic compositing nodes are never stored, a
  structural change drops what it deleted, and a document replacement clears
  the global (node ids are reused across documents), so the global never
  outgrows the document and no readout is inherited by a reused id.
  `disable_background_eval_for_tests()` keeps gpui tests deterministic.
  `ProjectState::restart_eval_on_gpu(GpuContext, cx)` rebuilds the whole
  evaluation pipeline on a replacement device (`GPULOSS-2`); obtaining that
  context is the caller's job, because where a replacement comes from is
  platform-specific (`GPULOSS-3` / `GPULOSS-4`). The order it enforces is the
  substance: move the fence to the retiring worker's `latest_generation()`,
  take and cancel the export queue, close the old worker's channels, stop both
  of those **off the UI thread**, only then build the new `GpuEvalHooks` +
  `EvalService` at that same generation, then post one `Structural` request for
  the unchanged document and playhead. It returns whether the swap started:
  `false` means one is already running, which is what a polling detector
  (`GPULOSS-3`) needs so it does not build a second replacement in the window
  where the first has given up the UI thread. The `SharedCacheBudget` is never rebuilt or zeroed —
  the retired caches returning their reservations as they drop is what brings
  the usage back down, which is also why the replacement is not built before
  the join.
  `ProjectState::recover_on_replacement_gpu(GpuContext, cx)` is what a
  platform detector calls instead (`GPULOSS-3`): the same swap with the
  zero-copy surface **off across it**. Off happens there; back on happens in
  the swap's completion, right after `install_eval_worker`, because
  `restart_eval_on_gpu` returning `true` only means the swap was *queued* —
  the retirement is joined after an await, and zero-copy enabled across that
  gap offers the renderer the retired device's frame at the moment the
  adopted-device global has already moved on, so the paint guard compares the
  new device with itself and permits it. The caller therefore records an intent
  (`restore_surface_after_swap`) that the completion consumes once; a refused
  swap records nothing and leaves the capability to the rebuild in flight. That
  field is not a second authority on "a swap is running" —
  `eval_restart_in_progress` stays the only one. The detector for the adopted-host platforms is in
  `workspace.rs` and is split in two on purpose. Reading the window needs the
  fork's `cfg(linux / freebsd / windows)` methods; deciding does not, so
  `workspace::host_recovery_step(HostDeviceObservation { adopted, lost,
  context }) -> HostRecoveryStep` is plain code with a plain test. `HostContext`
  is `Absent` (no context to report, including a shape the downcast cannot
  read), `Same` (the adopted device) or `Replaced` (any other, which is also
  what a session that adopted nothing and a window on a second GPU report).
  `HostRecoveryStep` is `Nothing`, `Suspend` (keep zero-copy off **and refresh
  the window** — GPUI rebuilds its renderer inside the platform draw, so an
  idle window never recovers) or `Readopt`. Adoption is not re-implemented for
  the recovery: startup's `host_gpu_context` and the platform arm both go
  through `adoptable_host_gpu(window)`, which downcasts the renderer's four
  objects and wraps them with `interop::context_from_wgpu` — but it *returns*
  the `AdoptedHostDevice` rather than setting it, because **only a swap that
  was accepted may claim the device**. The global is what the next poll
  compares against, so recording a device the pipeline did not move onto makes
  the next reading `Same` and ends the retry; leaving it alone makes the poll
  after a refusal read `Replaced` and try again. That comparison is itself out
  of the `cfg` as `workspace::host_context_for(reported, adopted) ->
  HostContext`, and `workspace::host_device_unchanged(window, cx)` — the
  viewer's per-paint identity guard — is
  `host_context(window, cx) == HostContext::Same`. The poll
  is a one-second timer on the window Ravel adopted from, and only that window:
  the identity change is a recovery *there*, while the same reading from a
  second window on another GPU is a second GPU.
  `ProjectState::report_gpu_device_loss(detected, cx)` is the single place the
  session observes a loss and acts on it. `detected` carries the adopted-host
  observation; a self-owned context needs no argument, because its own callback
  has already put the answer in the `GpuDeviceState` the project holds beside
  its context. The first observation emits `ProjectEvent::GpuDeviceLost` once
  per session and, for a self-owned loss, turns the zero-copy surface off for
  the rest of it — `configure_viewer_surface(true, cx)` is refused from then on
  (`GPULOSS-4`), so a later capability re-check cannot hand the worker a dead
  device. That is a CPU fallback and not a recovery: on macOS there is no route
  to a replacement device (`gpu_context_full()` exists on the fork's
  `PlatformWindow` only under `cfg(linux / freebsd / windows)`), so
  `restart_eval_on_gpu` is deliberately **not** called there, and a loss of
  GPUI's own Metal device is not detected at all (`MED-APP-40`).
- The viewer's playback status line (`INSP-4`) is one label, composed from
  three readings of "the picture on screen is not the truth".
  `panels::PlaybackStatus { playing, dropped_frames }` is a durable global
  written only by `PlaybackController::publish_position` (through
  `panels::set_playback_status`, which compares first) and read with
  `panels::playback_status(cx) -> PlaybackStatus`; nothing observes it, because
  a playing transport already repaints the viewer every frame (`HIGH-21`).
  Which readings are worth showing, and how they read as one line, is
  `ravel_ui::panels::viewer::playback_status_text(PlaybackStatusInputs {
  playing, dropped_frames, selected_factor, effective_factor, cached_frames,
  duration_frames }, tr) -> Option<String>`, where `tr` resolves a locale key
  (one key with one placeholder per element) and `None` means "draw nothing".
  The preview element compares the **two factors**, not the two pixel sizes:
  it reports `VRES-4`'s adaptive downgrade (`effective_factor` below
  `selected_factor`) and stays quiet at the factor the user chose, which the
  toolbar already names. The cached share comes from the Timeline's own band
  (`panels::cache_band(cx)`), so the two never disagree; the label sits in
  `LabelPlacement::CanvasTopRight`, the only viewer corner no other HUD holds.
- Settings apply path (`src/app_settings.rs`, `SET-1`): the one route from a
  settings file to running behaviour. `read_global_settings()` →
  `GlobalSettingsFile::resolved()` (before the GPUI app exists, so the locale is
  active before the first `t!`), `apply_startup_locale(locale_dir, requested) ->
  LocaleOutcome::{Applied, FellBack, Unavailable}` (`init` on `DEFAULT_LOCALE`
  = `"en"` then `set_locale`, so an unknown locale warns and falls back instead
  of leaving the app with no catalogs), then `install(file, cx)` publishes the
  durable `AppSettings` global. Read with `resolved(cx) -> ResolvedSettings` and
  `layer(scope, cx) -> SettingsLayer` (the per-layer overrides a dialog shows as
  "customized"), and `default_frame_rate(cx) -> FrameRate` (the resolved
  `playback.frame_rate` as a rate a composition can be built with;
  `parse_frame_rate(text)` is the notation — an fps number or an exact rational,
  `None` for anything else — exposed so a control never offers a value the reader
  would ignore). Write with `update(SettingsScope::{Global, Project}, |layer|
  …, cx)`: one field per call, `None` removes the override so the value falls
  back to the layers below, and only the edited layer is persisted — `Global`
  is written atomically off the UI thread to `<config>/ravel/settings.toml`
  (failure emits `ProjectEvent::SettingsSaveFailed`), `Project` travels in the
  `.ravprj` and marks the project dirty (`ProjectState::mark_settings_changed`).
  The `node_editor` section (`NGR-3`) rides the same path: the layer field is
  `SettingsLayer::node_editor.edge_style: Option<EdgeStyle>`, the resolved one
  is `ResolvedSettings::node_editor_edge_style` (default `Bezier`), and the
  node editor's context menu writes it to `Global` — it is a preference, not a
  property of a project or a window. `node_editor.flow_direction` (`NGR-5`)
  rides beside it. Nothing applies either centrally: each panel reads them when
  built and follows the settings global afterwards.
  Two more switches ride the same path and are likewise read where they act,
  not applied centrally: `playback.stop_returns_to_play_start`
  (`ResolvedSettings::stop_returns_to_play_start`, default `false`) is read by
  `PlaybackController::handle_command` and passed to
  `Transport::stop(now, return_to_play_start)`, and
  `startup.create_composition`
  (`ResolvedSettings::startup_creates_composition`, default `true`) is read by
  `project_state::fresh_document(cx)`, the one builder of the launch document
  and of `File ▸ New` — `ravel_ui::document::default_document` stays free of
  the settings layers and only receives the resolved frame rate. Both are on
  Preferences ▸ General as switches (`SET-16`).
  The `[cache]` section (`SET-8`) is applied centrally, unlike those:
  `apply_cache_budget(&SharedCacheBudget, cx)` puts the resolved limits on the
  session's budget (`ProjectState::cache_budget()`, which is unconditional —
  accounting needs no adapter), and `apply` schedules it with `cx.defer`
  because the project layer is adopted from inside a `ProjectState` update.
  `cache_root(cx) -> Option<PathBuf>` is the location a `DiskCache` is built on
  (the setting, else `paths::global_config_dir()`), read where a cache is
  *constructed* — so a change applies at the next construction, in practice the
  next launch. **The settings file is a writer the dialog is not**, so the
  range checks run on the apply path as well as in the rows — and they belong
  to `ravel_project::settings`, not to this module, because `ravel-cli` has to
  apply the same ones without linking `gpui` (see the `ravel-project` section).
  The rows and `apply_cache_budget` both call them; a value outside them falls
  back to the built-in default with a warning rather than reaching the budget.
  `set_project_layer(layer, cx)` is called only from the document replacement
  path, so a project's overrides start applying when it opens and stop when it
  is replaced. Resolution is `default → global → project`; the `user` layer has
  no store yet. Applying is per-subsystem and only for values that moved:
  `ravel_i18n::set_locale` plus one `cx.refresh_windows()` for the locale, and
  `apply_resolved_appearance(cx)` for the theme — the latter also run whenever
  `ThemeRegistry` changes (`install` observes it), because a theme the settings
  name may reach the registry after the settings are installed. A theme file
  edited while the application runs re-applies the appearance from `themes::load`
  itself rather than through that observer.
  It hands `Theme::{light_theme, dark_theme}` the `ThemeConfig`s named by
  `ResolvedSettings::{light_theme, dark_theme}` — from `RavelThemes` first
  (rebuilt on every reload) and from the registry second (**only the themes the registry
  owns itself** — gpui-component's built-in defaults. It takes insertions only,
  so its copy of a deleted or edited file theme would still be wearable and the
  two halves of the appearance would paint different palettes; once a Ravel set
  exists it is the authority on file themes. A host that loaded themes straight
  into the registry and installed no Ravel set — a test, a tool — keeps the
  registry as its only source) — and then `Theme::change` / `sync_system_appearance` per
  `theme_mode`. A theme name nothing carries — or one whose `mode` does not match
  the slot — falls back to the bundled theme for that mode, while the resolved
  settings keep the requested name so a theme file arriving later is still worn.
- Settings dialogs (`src/settings_dialog.rs`): `SettingsScope::{Preferences,
  Project}` is the *screen* (and therefore the layer written), not
  `app_settings::SettingsScope`. `SettingsPageKind::{General, Appearance,
  Language, Cache, Keybindings, Project}`; a page carries fields only once its
  settings apply, and `Settings` hides a page with no item.
  `fields_for(kind, cx) -> Vec<PageField>`
  is the rows a page shows (`title_key`, `description_key`, `field`) and the seam
  the dialog builds its groups from — a test can ask `PageField::field.any()` for
  `is_resettable(cx)` / `reset(window, cx)`, which a finished `SettingItem` no
  longer answers. `field` is a `FieldControl::{Text, Toggle, Number}`, because
  `SettingField` is generic over the value type and a page mixes string rows with
  boolean and numeric ones; `any()` is the `&dyn AnySettingField` view of any of
  them.
  `label_keys(kind)` is every i18n key a page's fields render.
  Fields bind `SettingField::on_reset(is_dirty, reset)` —
  `is_dirty` = this layer holds a value, `reset` = remove it — and never
  `default_value()`, which would write the default as an explicit override.
  Language options come from `ravel_i18n::available_locales()` (arbitrary order,
  so sort) labelled with `ravel_i18n::locale_display_name(code)`, each locale's
  own `language.name`. The Project page's default frame rate is a closed
  dropdown of the common rates plus whatever the file already holds *if it
  parses* (`app_settings::parse_frame_rate`), so no unreadable value can be
  written; it shows the rate **in force** (which may come from the global layer)
  while its reset follows the project layer alone — that difference is how
  "the project overrides the preference" is visible.
- `workspace::PANEL_BINDINGS` / `panel_bound_commands()`: the single table of
  bindings that exist only in code because the asset format cannot express a key
  context. `PanelBinding { command, chord, panel, context }`, in registration
  order. Two readers — `build_keybindings` registers it, `keybindings::rows`
  lists it — and it is also the reserved set a user file is refused, so adding a
  panel shortcut makes it un-overridable in the same edit. Never call
  `KeyBinding::new` for a panel shortcut outside this table.
- Keybinding load path (`src/keybindings.rs`, `SET-5`): the only reader of
  `<config>/ravel/keybindings.toml` (`paths::global_keybindings_path()`).
  `read_keybindings()` / `read_keybindings_at(Option<PathBuf>)` lay the user file
  over the embedded defaults and return `LoadedKeybindings { bindings(),
  user_file() }`; a missing file is silent, an unreadable one warns and yields
  the defaults, and a single bad entry warns and is skipped. `main` puts
  `bindings()` on the `AppShell` — never straight into `cx.bind_keys` — so
  `workspace::build_keybindings` gives user chords the same context every asset
  chord gets — `workspace_binding_context()`, which yields to a focused `Input`
  (`MED-APP-16`) and to an open `PopupMenu` / `AppMenuBar` (`MED-APP-31`) —
  then `install(loaded, cx)` publishes the
  durable global. `rows(&loaded)` / `current_row(command, cx)` produce
  `KeybindingRow { command, chord, panel_chords, origin }` with
  `KeybindingOrigin::{Default, User, Panel, Unassigned}` for the read-only
  Preferences list — `Panel` and `PanelChord { chord, panel }` come from
  `workspace::PANEL_BINDINGS`, so a Viewer-only shortcut reads as bound rather
  than unassigned. Editing is `SET-12`, so the global is written once at
  startup.
- Persistence: `.ravprj` format v7 — the format itself lives in the GUI-free
  `ravel-project` crate (`crates/ravel-project/`), and `ravel-app` only drives
  it from `ProjectState`. A zip of
  `manifest.json` (format_version drives the `migration` chain),
  `document/main.ron` (the full `Document`, deterministic RON),
  `settings.toml`, `ui_state.json`, `workspace_layout.toml`; saving writes a
  `.bak` of the previous revision. `ProjectFile::{new, from_document, to_archive,
  to_archive_for_root, from_archive, save, load}`; the layout is selected by the
  source version (v3+ requires `document/main.ron`), and a v1/v2 archive (flat
  `graph/main.ron` only) wraps the graph in a fresh Document (root comp
  from the manifest's resolution/frame rate). Every load runs
  `Document::validate()` (structural invariants: root presence, comp id
  consistency, non-zero frame rate, unique layer ids, resolved
  parent/track-matte refs) and advances the id counters (REQ-LAYER-009).
  An archive older than v5 additionally runs
  `Document::fold_component_params()` after the counters are advanced: v5
  folded the `_x` / `_y` component parameters into Channel2/Channel3, and that
  change lives in `document/main.ron`, which the untyped `migration` chain
  never sees. An archive older than v6 likewise runs
  `Document::upgrade_curve_params()`: v6 replaced the `"0:0,1:1"` string that
  held `field.curve_remap`'s control points with a `ParameterValue::Curve`.
  It reproduces the v5 reader — unreadable entries are dropped one at a time
  (only a string with *no* readable point becomes `CurveParam::identity()`),
  order does not matter, and a repeated input keeps its last point — logging
  whatever it drops.
  **v7 has no such typed pass**: it only adds `Document.exposed_parameters`
  (the exposed parameter declarations, REQ-PROJ-006), which `#[serde(default)]`
  reads as an empty set from any older document, so `migrate_v6_to_v7` and
  `from_archive` merely advance the stamp. The version was still raised because
  an older build would drop the declarations and write the document back
  without them — a contract other tools read by name, lost invisibly; the bump
  turns that into `MigrationError::TooNew`.
  Both walk every graph of the document (flat graph, layer networks, nested
  subnets) through the shared `composition::graph_walk` traversal.
  `Layer.audio: Option<AudioSource>` is an additive format-v4 field: it does
  not introduce a migration step. Missing `audio` reads as `None`, and
  all `AudioSource` fields have serde defaults. With `struct_names(true)`,
  the present form is `Some(AudioSource(...))`.
  `ui_state::UiState` (`ui_state.json`) holds UI state that must stay out of
  the undo history and the document diff — currently `active_comp`
  (REQ-UI-013), `bpm_grid` (the Timeline's beat grid, read back through
  `UiState::bpm_grid()`, which sanitizes a hand-edited tempo) and
  `loop_ranges: Vec<(CompId, LoopRange)>` (read back through
  `UiState::loop_ranges(&document)`, which drops compositions the document no
  longer has and clamps the rest to their duration). The entry is
  optional in both directions (missing entry →
  defaults, unknown fields ignored, unreadable content → defaults + a
  warning, never a failed load), which is why it does NOT bump
  `format_version`; add future UI state as `#[serde(default)]` fields.
  `UiState::initial_active_comp(&document)` is the single fallback rule
  (persisted id while it resolves, else `root_comp`).
  `ProjectFile.workspace_layout: Option<LayoutDocument>`
  (`workspace_layout.toml`) is the same kind of optional entry, and additionally
  **opt-in**: it is written only while the user turned the toggle on, so an
  ordinary save produces the archive it always did. Unreadable or
  future-versioned content reads as `None`.
  Asset references (REQ-PROJ-001): `Document.media_assets` maps `AssetId` to
  `ravel_core::composition::MediaAssetEntry { name: String, path: AssetPath,
  kind: AssetKind, metadata: AssetMetadata, color_space: Option<ColorSpace>,
  exposed_owner: Option<String>, #[serde(skip)] resolved: Option<PathBuf> }`
  (`exposed_owner` — which exposed declaration created the entry — was added
  after v9 as a `#[serde(default)]` field, so it cost no format bump). The key was the display string until v9, which split
  identity (`AssetId`, never reused) from the name (`name`, editable, not
  unique); `#[serde(default)]` on `name` plus a lenient `AssetId` deserializer
  is what lets a v8 document load at all, and
  `Document::upgrade_asset_references` then repoints its three reference
  systems. `AssetPath` (`Absolute`/`Relative`/`Variable`)
  persists as one string, so a v3 entry (`{ path: PathBuf }`) reads back as
  `Absolute` with its kind inferred from the extension — v4 needs no
  document rewrite, and it dropped `assets/refs.json` (always written
  empty; a leftover entry is ignored). `save` narrows each reference
  against the directory holding the `.ravprj`
  (`Document::with_relativized_assets`, driven by `resolved`) and `load`
  reverses it (`Document::with_resolved_assets`); `project_root_of(path)`
  is the shared anchor rule. Evaluation reads **only** `resolved` —
  `resolved == None` is offline. `from_archive` alone resolves just the
  absolute references, since it does not know where the archive lives.
  `ravel_project::timestamp::rfc3339_now()` supplies wall-clock stamps without a
  chrono dependency. `ProjectState` owns the open project:
  `project_path()`, `is_dirty()`, `new_document`, `save_project_to(path, cx)`,
  `save_project_to_then(path, completion, cx)`,
  `load_project_from(path, cx)` (file I/O on the background executor;
  loading replaces the document and undo history wholesale; generation /
  revision guards make an in-flight save or load harmless when the user
  edits or replaces the document meanwhile). Dirty state compares the live
  revision with the revision of the last completed save; the completion hook
  reports `Saved` only when no later edit remains, and remains attached to its
  own request through the FIFO save queue. New/load establish a clean baseline,
  including the startup document. The File menu commands (New/Open/Save/Save
  As) route through the workspace's `CommandOutcome::Delegate` arm with GPUI
  path prompts. Dirty New/Open/Quit/window-close actions use a Save / Discard /
  Cancel dialog; Save resumes the action only after `SaveOutcome::Saved`, while
  failure, supersession, or an edit made during the save preserves the document.
- Media import (REQ-UI-010): `CommandId::FileImport` (File ▸ Import…, Cmd+I,
  multi-select dialog) and OS file drag-and-drop both funnel into
  `media::import::import_paths(paths, cx)` (`src/media/import.rs`). The
  workspace root accepts gpui's `ExternalPaths` drops (`can_drop` + `on_drop`),
  which the platform file-drop events are translated into. Probing runs on
  the background executor through the injectable `MediaProber`
  (`ravel-media` `probe` + `detect_sequence` behind the `ffmpeg` feature);
  `probe_path` classifies each file into `AssetKind` (multi-frame sequence →
  `Sequence` with the composition frame rate as its metadata default, still
  extension → `Still`, otherwise a container that must probe or be skipped).
  A container's audio streams are recorded in
  `AssetMetadata.audio_streams` (container stream index + codec + rate +
  channels), which is what the Properties stream picker lists.
  `ProjectState::import_media(probed, skipped, cx)` then applies the whole
  batch as ONE `commit_document` (one undo step): assets are relativized
  against the project root and an already-registered absolute path reuses its
  asset id. **An import registers and nothing else** (refactor-plan-0808 unit
  10) — placing is `ProjectState::add_asset_layers(&asset_ids, start_frame,
  cx)`, its own undo step, with `out_frame = ceil(duration_secs × comp_fps)`
  falling back to the composition length. A run that registers no new asset
  leaves the document untouched and commits nothing, so re-importing a file
  already in the bin does not spend an undo step.
  Composition settings are never touched (decision 5).
  Audio (audio-plan unit 4): a file with audio also gets an `AudioSource` on
  the shell, bound to the same asset id with
  `metadata.first_audio_stream_index()` — silent media leaves `Layer::audio`
  as `None` (nothing ever scans a network for "an audible media node"), and a
  container with sound but no picture uses the frameless `audio` template
  instead of a `media` node with no video stream to decode. The audio source
  is part of the same commit, so the import stays one undo step.
- Node editor: edits one network at a time, addressed by
  `ravel_ui::document::NetworkPath` (REQ-LAYER-011): Timeline layer selection
  opens that layer's network via `NodeEditorPanel::open_network`,
  double-clicking a subnet node dives deeper, the breadcrumb bar returns to
  ancestors, and `NodeMetadata.synthetic` nodes are filtered from painting
  and every hit test. Graph edits are spliced into the document with
  `replace_network` and committed to `ProjectState`.
  `toggle_param_keyframe(node, key, cx)` adds/removes a key at
  `current_local_frame()` (the playhead in the owning layer's local time);
  parameter scrubs keep channel parameters animated (a keyframed channel
  gets a key at the current frame instead of flattening to a constant).
- Timeline: mirrors the document's root composition; layer add (menu or
  context-menu Add Layer submenu), duplicate (context menu,
  `document::duplicate_layer`), delete (`EditDelete` / context menu,
  locked layers protected), reorder (header drag), move/trim (bar drag
  with in/out handles), solo/mute/lock all commit Document undo steps.
  Layer selection publishes the Properties target and makes that layer's
  network active in the Node Editor; deselection closes the network. The
  property tree lists the shell channels (including Audio Gain when present) plus
  keyframed network parameters (`ravel_ui::keyframes::property_rows`);
  each property row carries a keyframe navigator (prev/toggle/next at the
  playhead). Keyframe selection is a multi-set (`Shift`-click toggles,
  rubber-band over channel rows selects, group drag moves all selected
  from per-channel baselines); diamonds are added by double-clicking a
  channel row (`add_keyframe_at`) or via the context menu, and
  `EditDelete` deletes the whole keyframe selection before falling back
  to the layer — all in layer-local frames converted with
  `comp_frame_for_key` (REQ-LAYER-004). Graph view reuses that channel and
  keyframe selection, paints a toggleable time/value grid with a value
  ruler, and exposes fit, add/select/delete, and Bezier/Linear/Step
  interpolation controls through both its toolbar and context menu — the
  interpolation controls close when the selection contains a step key
  (`keyframes::row_value_kind`), and an `IntChannel` row is plotted as the
  staircase evaluation resolves (`widgets::curve_editor::CurveSeries::integral`
  expands the sampled polyline through `curve_polyline_points`, while its
  control points stay on the float grid). A `StringSteps` row never enters the
  graph view at all: it has no float curve to plot. Graph
  points drag in time/value space (Shift constrains the dominant axis), and
  dragging one Bezier handle applies the same delta to the corresponding
  handle of every selected key (Shift snaps its screen angle to 45-degree
  increments; Alt separates the opposite handles); every gesture previews
  from immutable per-channel baselines and commits as one undo step. Dragging
  graph background rubber-band selects keyframe anchors, with Shift adding to
  the existing selection. The
  transport row above the ruler hosts an editable `HH:MM:SS:FF` timecode,
  transport buttons dispatching the playback Actions, and a logarithmic
  ppf zoom slider with fit.
- Playback: `PlaybackController` (`src/playback.rs`) wraps the headless
  `Transport` (PlaybackClock + drop counting) and handles the delegated
  transport commands (`PlaybackToggle`/`PlaybackStop`/`FrameStep*`/
  `PlaybackLoop{In,Out,Clear}`). The loop range itself lives in the
  `panels::LoopRangeState` global, keyed by composition; the controller
  adopts it before every command and writes back what the transport changed
  on its own (a seek out of the range drops it);
  `resync_from_active_composition(cx)` does the same from the tick loop, so a
  composition switch mid-playback moves the fold with it. While
  playing, a spawned task ticks once per frame interval, moves the Timeline
  playhead, records the shared `PlaybackPosition` global, and asks
  `ProjectState` to re-evaluate the root composition output at the new
  frame (`publish_position`). The Timeline ruler scrub calls
  `seek_from_timeline(frame, fps, duration, cx)`, which must never read or
  write the timeline entity (reentrancy).
- Audio playback (`src/audio/`, audio-plan units 3–4): `AudioService` (entity,
  registered as the `AudioServiceHandle` global, strongly owned by
  `RavelWorkspace`) owns the optional `AudioEngine` — started lazily on the
  first audio layer; a missing device is a fallback, not an error. Every
  document change reaches `AudioService::sync` through `ProjectState`'s
  document observer; `AudioMixdown::desired_tracks(document, comp, output_rate)`
  (`ravel_audio::mixdown`, moved out of `ravel-app` by `EXPORT-4` so a
  headless render shares it) maps audio-carrying layers to `TrackSpec`s in
  output-rate sample frames (start/gain-curve/fades are converted
  `frame / comp_fps × output_rate`; mute/solo follow the compositor's
  `active_layers` rule), and only diffs go out as `SetTrack`/`RemoveTrack`.
  The engine adopts the default device's supported sample rate, channel count,
  and sample format; `AudioService` rebuilds the first desired-track diff if
  that rate differs from its startup placeholder. Decode and output-rate SRC
  run together on the background executor, and the completed buffer enters a
  cache keyed on asset + stream + **the file the asset resolves to**
  (`TrackSpec::resolved`, read from the document), so a relink neither hits the
  previous file's buffer nor inherits its "offline" failure entry; the old
  file's entries — and its in-flight decode's claim on them — are dropped. `SetTrack` therefore always carries output-rate
  samples and the engine has no SRC worker; placement, trim, mute, solo, and
  fade edits reuse the cached asset instead of starting another full-track job.
  Decoding is full-length (`MAX_DECODE_BYTES` = 128 MiB cap → warn-and-skip); FFmpeg
  builds decode via `MediaReader::decode_audio_chunk`, non-FFmpeg builds
  skip tracks with a visible warning. The `ffmpeg` feature that gates
  `mixdown::decode_full_audio` is now `ravel-audio`'s, forwarded by
  `ravel-app/ffmpeg` and `ravel-cli/ffmpeg`. `TrackSpec::shares_build_with` keys the
  expensive rebuild on asset + stream + resolved file + trim + gain, so
  changing a layer's `stream_index` — or relinking its asset — re-decodes and
  re-sends the track (the other file or stream is what then plays) while a
  timeline drag only patches placement. A rebuild with no decoded audio yet
  removes the track first: the layer falls silent instead of playing the file
  it no longer references. Picture and sound
  read the same layer-local axis: the shell's
  `start_frame`/`in_frame`/`out_frame` drive both the `media` node's
  `media_frame_for(local_secs, stream)` and the track's
  `start_frame`/`source_in_frames`/`source_out_frames`.
  `AudioService` notifies Timeline and MediaBin while a requested asset is
  preparing (`is_asset_preparing(AssetId)`); both render a localized
  preparation label and preparation failures become non-auto-hiding workspace
  notifications. `CacheKey`/`TrackSpec`/`SkippedSource` carry the `AssetId`,
  never the name — but `AudioServiceEvent::PreparationFailed { asset, error }`
  carries the display name, resolved from the live document at emit time, so
  the notification names a file rather than a number.
- Export (`src/export.rs`, `src/export_dialog.rs`, `panels/render_queue.rs`,
  `EXPORT-5`): `RenderService` (entity, registered as the
  `RenderServiceHandle` global, strongly owned by `RavelWorkspace`, reached
  through `export::render_service(cx)`) owns the session's `RenderQueue`. It
  is spawned on the **first** submission with a *second* `GpuEvalHooks`
  instance built on `ProjectState::gpu_context()` and
  `ProjectState::cache_budget()` — separate caches, one device, one budget.
  The queue's callback runs on the worker thread and only pushes into an
  unbounded channel; a detached foreground task folds the events into the
  entity. `build_render_job(&ExportRequest, Arc<Document>) -> RenderJob` is
  the single place a request becomes work, and is the same construction
  `ravel-cli`'s `execute` performs (`ImageSequenceEncoder` plus the one
  `ImageSequenceOutput` cloned into the job's `output`). A soundtrack is
  mixed with `ravel_audio::offline::mix_range` and written with
  `ravel_media::encode::WavWriter` on the background executor **before** the
  frames are queued, to a `.part` name beside the destination that is renamed
  only when the job completes and deleted whenever it does not. Dropping the
  service cancels every unfinished job — the answer to the question
  `RenderQueue`'s `Drop` leaves to the export UI.
  `RenderService::take_queue_for_new_gpu() -> Option<RenderQueue>` is that same
  answer for a GPU device epoch change (`GPULOSS-2`): the unfinished jobs are
  cancelled and the queue is handed back for the caller to `shutdown()` — a
  drop would not join, leaving the retired export evaluator, hooks and texture
  pool charged to the shared budget while the replacement worker is built. The
  wait is one render **frame**, not one render, because `cancel` stops a
  running job at its next frame boundary. Nothing is resubmitted, and no queue
  is built here — `ensure_queue` builds one on the current device at the next
  submission. `RenderServiceEvent`
  (`Completed` / `Failed` / `Warning`) becomes a workspace notification.
  `Warning` is the GUI's answer to `ravel-cli`'s warning stream, and a render
  never drops sound quietly: `submit` asks
  `silent_render(&Document, CompId, audio_requested) -> Option<(SilentRender,
  usize)>` **before** anything can refuse the job (`SilentRender::NotAsked` /
  `NoDecoder`, the layer count for the sentence's `{count}`, and
  `message_key()` for the sentence), and every source the mix could not decode
  comes back as a `SkippedAudioSource { layer, asset, detail }` and becomes one
  more warning (`asset` is the asset's display **name**, resolved at the
  reporting site — a render report is read by a person, and an `AssetId` is a
  number they cannot connect to a file). The dialog's picker carries `CompChoice { id, name, has_audio
  }` per composition, so the soundtrack checkbox follows the *selected*
  composition rather than the one the dialog opened on; `ExportForm::new` takes
  `AUDIO_DECODE_AVAILABLE` and asks `audio_possible(cx)` at read time.
  `ravel-cli` is a **dev-dependency** of `ravel-app`: `tests/export_pipeline.rs`
  plans and runs the same export through `ravel_cli::plan::plan_render` and
  `ravel_cli::execute::execute` and compares the frames byte for byte. The
  edge is tests-only and one-way — `ravel-cli` never depends on `ravel-app`.
- Playback clock: `Transport::tick_with/toggle_with(&ClockSource)` where
  `ClockSource::Wall(Instant)` (the historical path, used by all existing
  tests) or `ClockSource::Audio(&SyncClock)`. The single switch decision is
  `audio::playback_clock(cx)`: audio clock iff the active composition has
  audio tracks AND an engine runs; zero tracks or no device ⇒ wall. The
  controller forwards play/pause/seek — and the loop span as
  `AudioCommand::SetLoopRange(Option<(start_secs, end_secs)>)`, which the prep
  thread folds its own mix position on without a transport epoch, so a lap
  costs no gap — to the engine on every transport
  command so the `SyncClock` stays aligned for the switch.
  Prepared chunks carry a transport epoch: pause/seek and mixer-state changes
  invalidate old queued audio. An atomic transport gate couples epoch changes
  to clock writes; the callback tries it without waiting and advances the
  clock only for current-epoch frames actually copied (never underrun silence).

## ravel-cli — headless render front end

`crates/ravel-cli`, binary `ravel-cli`. **No `gpui`, `ravel-ui`, `ravel-dock`
or `ravel-app` dependency** — that absence is the design, not an accident
(`docs/implementation/M3-responsiveness/render-export.md`, "CLI は GPUI にリンクしない
別バイナリにする"). `ffmpeg` is an off-by-default feature exactly as in
`ravel-app`; image sequences never need it. The one edge between the two runs
the other way and only in tests: `ravel-app`'s **dev**-dependency on this crate
lets `tests/export_pipeline.rs` render the same export through `plan_render`
and `execute` and compare it with the dialog's. It adds nothing to either
shipped binary, and `cargo build -p ravel-cli` is untouched by it.

```text
ravel-cli render <project.ravprj> -o <DIR>
    [--comp NAME_OR_ID] [--range START-END] [--format png|exr|vp9|…]
    [--png-depth 8|16] [--prefix …] [--suffix …] [--padding N]
    [--param NAME=VALUE]… [--overwrite] [--no-audio]
    [--progress auto|bar|json|quiet]
ravel-cli list comps  <project.ravprj>     // JSON
ravel-cli list params <project.ravprj>     // ExposedListing's own JSON
ravel-cli list codecs                      // every target, with route or reason
ravel-cli interactive <project.ravprj>     // asks, then renders (needs a TTY
                                           // on **stdin**; refuses otherwise)
ravel-cli mcp [--allow-dir DIR]… [--attach]  // MCP server on stdio (AI-1);
                                           // --attach adds live_edit (AI-5)
```

```rust
// crate root
locale_dir() -> PathBuf / init_locale()
load_project(&Path) -> Result<ProjectFile, CliError>   // never writes
plan_from_args(&RenderArgs) -> Result<RenderPlan, CliError>
render_with_hooks<H: EvalWorkerHooks,
                  F: FnOnce(&SharedCacheBudget) -> Result<H, CliError>>(
    &RenderArgs, global_settings: Option<&Path>, F, &CancelFlag,
    &mut dyn Reporter)
    -> Result<Summary, CliError>   // hooks are a factory: plan, then refuse
                                   // an existing output, only then build them.
                                   // The budget is built here and given to
                                   // both the hooks and the render worker, so
                                   // `ravel-cli render` has one ceiling, not
                                   // three (CACHE-3). `global_settings` is a
                                   // parameter so a test renders against a
                                   // file of its own, never the machine's
render(&RenderArgs, &CancelFlag, &mut dyn Reporter)    // GpuEvalHooks
run(Cli) -> u8                                          // the exit code

plan::plan_render(&RenderArgs, &Document, project_root, &[EncoderAvailability])
    -> Result<RenderPlan, CliError>                     // pure decision
plan::Warning::{AudioNotRendered { layers, reason: audio::NoAudio },
                AudioSourceSkipped { layer, asset, detail },
                BindingIssue { detail },
                MediaOffline { asset, layers: Vec<String> },
                MediaUnreadable { asset, layers: Vec<String>, detail },
                IdentifierNotStatic { layer, node, param, shape }}
    // The last three are the picture's warnings, collected by plan_render
    // from a STATIC scan of the rendered composition — WARN-1 folded every
    // identifier down to a static value, so nothing has to be evaluated to
    // know a reference is dead (and a cached frame cannot go unreported).
    // Media rows are one per AssetId and carry EVERY layer that names it;
    // IdentifierNotStatic is one per (node, parameter) and its `shape` is
    // DynamicIdentifier::as_str() — untranslated, like the id.
audio::plan_audio(&Document, CompId, &ImageSequenceOutput, Range<u64>, bool)
    -> (Option<AudioPlan>, Vec<Warning>)        // called by plan_render
audio::render_audio(&RenderPlan, &mut dyn Reporter)
    -> Result<Option<PendingAudio>, CliError>   // mixes and writes the WAV,
                                                // under a temporary name
audio::PendingAudio.destination() -> &Path
    .publish() -> Result<PathBuf, CliError>     // rename into place, after the
                                                // frames; Drop removes instead
audio::DECODE_AVAILABLE: bool                   // cfg!(feature = "ffmpeg")
audio::{OUTPUT_SAMPLE_RATE = 48_000, OUTPUT_CHANNELS = 2}
execute::CancelFlag  // .request() / .is_requested(); safe in a signal handler
report::Reporter { note / update / success / failure }  // bar, JSON, quiet
error::CliError.code() / .id() / .localized()

// AI-1: `ravel-cli mcp` (docs/dev/mcp-cli.md)
mcp::Server::new(&[PathBuf]) / ::with_renderer(&[PathBuf], Box<Renderer>)
    .handle_line(&str) -> Option<serde_json::Value>   // one request → ≤1 reply,
                                                      // no I/O; tests inject a
                                                      // GPU-less renderer
mcp::serve(&Server, impl BufRead, impl Write) / mcp::run(&[PathBuf]) -> u8
mcp::ensure_allowed(&Path, &[PathBuf]) -> Result<(), CliError>
    // canonical-prefix check; CliError::OutputNotAllowed = "output-not-allowed"
    // (EXIT_USAGE). Listings reuse listing::*_json — no second enumeration.
// AI-3: assembling a new file (the draft; docs/dev/mcp-cli.md, "組み立て")
mcp::Server::with_renderers(&[PathBuf], Box<Renderer>, Box<DraftRenderer>)   // DraftRenderer gets the project root (None for a draft)
    // tools new_project / edit (ravel_core::edit::apply_batch) / list_node_types /
    // describe_node / save_project; inspect_document / check_warnings /
    // render_preview take `draft: true`. Errors: CliError::{NoDraft, DraftExists,
    // Edit{index, source}, UnknownNodeType, ProjectExists, BadProjectPath,
    // SaveFailed} = "no-draft", "draft-exists", <EditError::code()>,
    // "unknown-node-type", "project-exists", "bad-project-path", "save-failed"
plan_from_draft(&RenderArgs, &ProjectFile, Option<&Path> root) / render_draft(..) /
render_draft_with_hooks(..)   // the in-memory twins of plan_from_args / render /
                              // render_with_hooks; one plan, one writer

// AI-4: the app's local live-edit door (docs/dev/live-edit.md), ravel-app
live_edit::start(&Entity<ProjectState>, &mut App) -> Option<Entity<LiveEdit>>
    // global `[agent] live_edit_enabled` only; protocol::{parse_request,
    // first_removal, ok_response, batch_error_response, confirmation_denied,
    // document_changed} are pure; apply() is one commit_edit_ops per request
// AI-5: a request that removes waits for the user
LiveEdit: EventEmitter<LiveEditEvent>   // ConfirmRemoval(confirm::RemovalRequest);
    // RavelWorkspace subscribes and opens the dialog. Approve applies (one undo
    // step) if the document is still the one asked about, else "document-changed";
    // deny / dropped request / nobody subscribed = "confirmation-denied"
confirm::{RemovalRequest::{approve, deny}, Removal, describe_removals(&Document, &[EditOp])}
ravel_project::paths::live_edit_endpoint() -> Option<PathBuf>
    // the one definition of the socket path / pipe name (app and cli);
    // paths::current_user_sid() on Windows

// AI-5: `ravel-cli mcp --attach` (ravel-cli)
mcp::Server::with_attach(self, endpoint: PathBuf) -> Server   // offers live_edit
live::live_edit(&Path, &[EditOp]) -> Result<Value, CliError>  // one connection per call
    // CliError::{AppNotRunning, AppDisconnected, LiveEdit{code, index, message}}
    // = "app-not-running", "app-disconnected", "live-edit-refused" (the tool
    // result's `id` is the app's own `code`)
// AI-7: reading the live document
live::live_read(&Path) -> Result<LiveDocument{project: ProjectFile, root: Option<PathBuf>}, CliError>
    // request {"id", "read": "document"}; answer limit 64 MiB (edits: 4 MiB).
    // The `live: true` of inspect_document / check_warnings / render_preview
    // takes the draft path with this copy (mcp::Server::in_memory)
live_edit::protocol::{Action::{Edit, ReadDocument}, Request::ops(), read_response, read_failed}
ravel_project::{document_to_ron, document_from_ron}   // the wire form of a read

// EXPORT-7: the interactive mode, a layer over `listing` + `plan_render`
interactive::gate(stdin_is_terminal: bool) -> Result<(), CliError>
interactive::Prompt { select / text / confirm / note }   // stderr; testable
interactive::TerminalPrompt                              // dialoguer
interactive::collect(&mut dyn Prompt, project, &Document, project_root,
    &[EncoderAvailability]) -> Result<RenderArgs, CliError>
interactive::usable_formats(&[EncoderAvailability]) -> Vec<(OutputFormat, String)>
interactive::equivalent_argv(&RenderArgs) -> Vec<String> / shell_join(&[String])
interactive::PROGRESS = ProgressMode::Bar   // never Json: exclusive by
                                            // construction
```

Exit codes (`error::EXIT_*`): `0` ok, `1` internal (no adapter, no interrupt
handler), `2` usage (clap's own, an unknown or ambiguous composition, an empty
range, and `interactive` with no terminal on stdin), `3` load, `4` `--param`,
`5` codec, `6` output exists, `7`
evaluation, `8` encoding, `9` cancelled. `9` rather than `130`: Windows has no
`128 + signal` convention and the code has to mean one thing everywhere.

A composition named by a name two compositions share is `AmbiguousComposition`
rather than a silent pick, and the message lists the ids `--comp` accepts. An
interrupt handler that cannot be installed is fatal *before* the render, since
"an interrupt leaves nothing behind" cannot hold without one.

Four seams are load-bearing for later units:

- **`plan_render` is a pure function** of arguments plus a document — no
  filesystem — so every refusal it can make happens before a job exists.
  `interactive::collect` builds the same `RenderArgs` from answers and calls
  it after each one, which is why the interactive mode adds no validation of
  its own and can reach no render the flags cannot express.
- **`execute` is generic over `EvalWorkerHooks`**, so the binary passes
  `ravel_nodes::GpuEvalHooks` and tests pass a CPU stub — the plan's
  guarantees are verified without a device (`tests/render_cli.rs`), and the
  binary's own wiring separately (`tests/cli_binary.rs`, needs a GPU).
- **The hooks are built after every refusal and before anything is written** —
  after loading, planning and the output-conflict scan, and before the
  soundtrack. A machine with no adapter therefore still reports a bad
  `--param` as `4` and an existing output as `6`, instead of collapsing every
  class into the `1` a failed `GpuContext::new_blocking` would produce, and
  fails without having written a note of sound.
- **Progress arithmetic is `ravel_core::runtime::JobProgress`**, not a CLI
  type, so `EXPORT-5`'s render queue panel reads the same projection.

**A render obeys the settings layers, as the GUI does** (`MED-APP-33`): the
cache budget comes from `default → global → project`, so
`<config>/ravel/settings.toml` and the `.ravprj`'s own `settings.toml` change
what `ravel-cli render` may hold in memory — until this, a headless render ran
on the built-in defaults whatever either file said. The layers are resolved
through `ravel_project::settings::usable_cache_budget`, the same boundary the
application applies, so a hand-edited `vram_limit_mb = 0` is refused for a
render as it is for a session. The `user` layer stays unused; no flag
overrides a setting yet.

`--param` is parsed against the **declared** type, so `--param scale=2` for a
float declaration is `Float(2.0)`; a value that will not read is `CliError::
ParamValue` (exit 4). A name with no declaration is passed through as a
string so `exposed::apply` reports `Undeclared` — the CLI never decides what
a project declares. `--range` is **inclusive at both ends** (`0-9` is ten
frames) and becomes the worker's half-open range.

Video targets are enumerated but not writable: there is no container
`Encoder` yet, so `--format vp9` fails with `CodecUnavailable` (no FFmpeg) or
`CodecNoWriter` (FFmpeg present) — both exit 5. `EXPORT-4` did **not** remove
the second; opening a video codec is a later unit.

**Sound** (`EXPORT-4`): a composition with audio layers gets a WAV beside its
frames, `output.audio_path(range)`, covering the same absolute range — so `N`
processes rendering disjoint `--range` slices produce WAVs that concatenate
into the whole, exactly as their frames do. The mix is
`ravel_audio::offline::mix_range` at 48 kHz stereo (fixed: there is no device
to ask, and no flag exposes it), written by `ravel_media::encode::WavWriter`.

The soundtrack is produced **before** the frames — a decode warning is worth
having before an hour of rendering, and undoing one WAV on failure or
cancellation is simpler than undoing frames the worker wrote — but it lands on
a temporary name in the frames' own directory and is renamed into place only
once the pictures exist. Nothing is created, truncated or replaced at
`frame_0000-0009.wav` until there is a render to go with it, so a failure
before the first frame leaves no orphan soundtrack, an interrupted
`--overwrite` still has the previous one, and a `finish()` that dies partway
cannot leave a WAV that claims to be complete. `RenderPlan::conflicts()`
includes the destination and asks `runtime::occupied` about it — the frames'
own predicate — so an existing soundtrack is refused like an existing frame,
a dangling symlink included.

Two things are said rather than silently done. `--no-audio`, or a build
without FFmpeg, yields `Warning::AudioNotRendered` (id `audio-not-rendered`,
`reason` distinguishing them); an individual source that cannot be loaded —
offline, relinked away, past `MAX_DECODE_BYTES` — yields
`Warning::AudioSourceSkipped` (id `audio-source-skipped`) and the render
continues, with the mix still the full length so picture and sound stay in
sync.

The picture says the same three kinds of thing about itself, so a render that
loses footage is never a silently black deliverable: a reference that resolves
to no asset is `media-offline`, one whose file cannot be opened is
`media-unreadable`, and an identifier parameter that does not stand still — a
wire, keyframes, a step curve — is `identifier-not-static`. All decided during
planning, none of them a failure: the exit code is unchanged.

The mixdown returns a `ravel_core::types::AudioBuffer`, which is what
`MediaWriter::write_audio_chunk` takes: when a container `Encoder` exists its
audio stream comes from the same call, and only the last step changes. That
is the whole of the muxing wiring — there is no container branch yet, because
one would be dead code behind `CodecNoWriter`.
