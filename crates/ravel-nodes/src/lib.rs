// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Built-in node processors for the Ravel DAG evaluation pipeline.
//!
//! Each module implements [`ravel_core::eval::NodeProcessor`] for one of the
//! registered built-in node types. GPU-accelerated processors use
//! [`ravel_gpu`] for shader compilation and texture management.

pub mod attribute;
pub mod blur;
pub mod builtin;
pub mod color;
pub mod color_correct;
pub mod comp;
pub mod comp_info;
pub mod constant;
pub mod display;
pub use display::{DisplayFrame, DisplayTransform};
pub mod eval_hooks;
pub use eval_hooks::GpuEvalHooks;
pub mod field;
pub mod flatten;
pub mod geometry;
pub mod geometry_ops;
mod gpu_util;
pub mod iterate;
pub use gpu_util::{GpuImage, begin_upload_scope, clone_frame_value, ensure_cpu, ensure_gpu};
pub mod keys;
pub mod layer_info;
pub mod layer_ref;
pub mod math;
pub mod media;
pub mod merge;
pub mod mesh_primitives;
pub mod model;
pub mod net;
pub mod particle;
pub mod rasterize;
pub mod registry;
pub mod scatter;
pub mod scene;
pub mod scene_render;
pub mod shape;
#[cfg(test)]
mod sim_test_util;
pub mod style;
pub mod subnet;
pub mod text;
pub mod transform;
pub mod transform_section;
pub mod vector;

pub use builtin::{
    builtin_catalog, builtin_processor_registry, builtin_registry, register_builtin_catalog,
    register_builtins,
};
pub use registry::{
    BuiltinNode, NodeCatalog, ProcessorFactory, ProcessorRegistry as NodeProcessorRegistry,
    ProcessorServices, UnknownNodeType,
};

use ravel_core::eval::{EvalContext, ProcessorRegistry};
use ravel_core::graph::{Graph, Node};
use ravel_gpu::{GpuContext, ShaderManager, TexturePool};
use ravel_media::frame_cache::MediaFrameCache;
use std::sync::{Arc, Mutex};

/// Per-axis scale from composition-space coordinates to output-canvas pixels.
pub(crate) fn composition_scale(ctx: &EvalContext) -> (f64, f64) {
    ctx.comp_to_canvas_scale()
}

/// Preserve the outer composition-to-canvas scale for a new coordinate basis.
pub(crate) fn scaled_resolution(ctx: &EvalContext, comp_resolution: (u32, u32)) -> (u32, u32) {
    let scale = composition_scale(ctx);
    (
        (comp_resolution.0 as f64 * scale.0).round() as u32,
        (comp_resolution.1 as f64 * scale.1).round() as u32,
    )
}

/// Register a [`NodeProcessor`](ravel_core::eval::NodeProcessor) for every node in `graph` whose `type_key`
/// matches a built-in processor, recursing into subnet inner graphs
/// (REQ-LAYER-003).
///
/// Nodes with unrecognized type keys are silently skipped — they may be
/// handled by plugins or user scripts.
/// Takes any [`ProcessorRegistry`] — an
/// [`Evaluator`](ravel_core::eval::Evaluator) directly, or the restricted
/// view an evaluation worker hook is given.
///
/// `field.apply` is CPU-only here; [`register_all_processors_with_fields`] is
/// the form that hands it a GPU field backend.
pub fn register_all_processors<R: ProcessorRegistry + ?Sized>(
    evaluator: &mut R,
    graph: &Graph,
    ctx: &GpuContext,
    shaders: &mut ShaderManager,
    pool: &Arc<Mutex<TexturePool>>,
    media_frames: &MediaFrameCache,
) {
    register_all_processors_with_fields(evaluator, graph, ctx, shaders, pool, None, media_frames);
}

/// [`register_all_processors`] with a [`field::GpuFieldBackend`] for the
/// `field.apply` processors, which evaluate fields on the GPU where they can.
/// `None` keeps them on the CPU.
pub fn register_all_processors_with_fields<R: ProcessorRegistry + ?Sized>(
    evaluator: &mut R,
    graph: &Graph,
    ctx: &GpuContext,
    shaders: &mut ShaderManager,
    pool: &Arc<Mutex<TexturePool>>,
    fields: Option<&Arc<field::GpuFieldBackend>>,
    media_frames: &MediaFrameCache,
) {
    register_all_processors_with_registry(
        evaluator,
        graph,
        builtin::builtin_catalog().processors(),
        ctx,
        shaders,
        pool,
        fields,
        media_frames,
    );
}

/// Register a processor for every node in `graph` (recursing into subnets)
/// using `processors`, which holds both built-in and plugin factories (`PLUG-1`).
#[allow(clippy::too_many_arguments)]
pub fn register_all_processors_with_registry<R: ProcessorRegistry + ?Sized>(
    evaluator: &mut R,
    graph: &Graph,
    processors: &NodeProcessorRegistry,
    ctx: &GpuContext,
    shaders: &mut ShaderManager,
    pool: &Arc<Mutex<TexturePool>>,
    fields: Option<&Arc<field::GpuFieldBackend>>,
    media_frames: &MediaFrameCache,
) {
    let span = tracing::debug_span!("register_processors", nodes = graph.nodes().count());
    let _guard = span.enter();
    for node in graph.nodes() {
        let mut services = ProcessorServices {
            ctx,
            shaders,
            pool,
            fields,
            media_frames,
        };
        if let Some(proc) = processors.try_build(node, &mut services) {
            evaluator.register(node.id, proc);
        }
        if let Some(inner) = node.subnet.as_deref() {
            register_all_processors_with_registry(
                evaluator,
                inner,
                processors,
                ctx,
                shaders,
                pool,
                fields,
                media_frames,
            );
        }
    }
}

/// Convenience constructor for a standalone eval-worker texture pool.
///
/// One pool per evaluation worker: GPU node processors allocate their
/// intermediates and resident outputs from it, and `GpuFrameBuffer` handles
/// return textures on drop. This pool owns a fixed 512 MiB idle budget and
/// answers to nobody — for tests, examples and benchmarks. The application
/// uses [`shared_texture_pool_with_budget`], whose idle allowance is the VRAM
/// the shared `CacheBudget` has left.
pub fn shared_texture_pool(ctx: &GpuContext) -> Arc<Mutex<TexturePool>> {
    Arc::new(Mutex::new(TexturePool::new(ctx.clone(), 512 * 1024 * 1024)))
}

/// The eval-worker texture pool, subordinate to the process cache budget.
///
/// The production entry point (`CACHE-3`): resident textures and pooled
/// textures are then charged to one VRAM total, and the pool's idle share is
/// the residual rather than a second, independent ceiling.
pub fn shared_texture_pool_with_budget(
    ctx: &GpuContext,
    budget: ravel_core::cache_budget::SharedCacheBudget,
) -> Arc<Mutex<TexturePool>> {
    shared_pools_with_budget(ctx, budget).0
}

/// The eval-worker texture pool **and** buffer pool, both subordinate to the
/// process cache budget through one [`VramAllowance`](ravel_gpu::VramAllowance), so the idle textures and
/// idle buffers together stay inside the VRAM headroom (built independently,
/// each would hold up to the whole headroom and the pair twice that).
///
/// The production entry point: [`GpuEvalHooks`] builds its pools here.
pub fn shared_pools_with_budget(
    ctx: &GpuContext,
    budget: ravel_core::cache_budget::SharedCacheBudget,
) -> (Arc<Mutex<TexturePool>>, Arc<Mutex<ravel_gpu::BufferPool>>) {
    let allowance = ravel_gpu::VramAllowance::new(budget);
    (
        Arc::new(Mutex::new(TexturePool::with_vram_allowance(
            ctx.clone(),
            allowance.clone(),
        ))),
        Arc::new(Mutex::new(ravel_gpu::BufferPool::with_vram_allowance(
            ctx.clone(),
            allowance,
        ))),
    )
}

/// A standalone buffer pool with a fixed 256 MiB idle budget, for tests,
/// examples and benchmarks (the counterpart of [`shared_texture_pool`]).
pub fn shared_buffer_pool(ctx: &GpuContext) -> Arc<Mutex<ravel_gpu::BufferPool>> {
    Arc::new(Mutex::new(ravel_gpu::BufferPool::new(
        ctx.clone(),
        256 * 1024 * 1024,
    )))
}

/// Build the built-in processor for a single `node`, or `None` when its
/// `type_key` is not a built-in (plugin space).
///
/// Processors never capture parameter values — the evaluator resolves them
/// per frame into [`ravel_core::eval::ResolvedParams`] — so parameter edits
/// only require dirty marking, not a rebuild.
///
/// A type whose template declares a transform section comes back wrapped in
/// [`transform_section::wrap`], which applies the node's own `translate` /
/// `rotation` / `scale` to the geometry it produced.
pub fn processor_for_node(
    node: &Node,
    ctx: &GpuContext,
    shaders: &mut ShaderManager,
    pool: &Arc<Mutex<TexturePool>>,
    media_frames: &MediaFrameCache,
) -> Option<Arc<dyn ravel_core::eval::NodeProcessor>> {
    processor_for_node_with_fields(node, ctx, shaders, pool, None, media_frames)
}

/// [`processor_for_node`] with the GPU field backend `field.apply` evaluates
/// on (`None`: the CPU).
pub fn processor_for_node_with_fields(
    node: &Node,
    ctx: &GpuContext,
    shaders: &mut ShaderManager,
    pool: &Arc<Mutex<TexturePool>>,
    fields: Option<&Arc<field::GpuFieldBackend>>,
    media_frames: &MediaFrameCache,
) -> Option<Arc<dyn ravel_core::eval::NodeProcessor>> {
    let mut services = ProcessorServices {
        ctx,
        shaders,
        pool,
        fields,
        media_frames,
    };
    builtin::builtin_catalog()
        .processors()
        .try_build(node, &mut services)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::eval::{EvalContext, Evaluator};
    use ravel_core::graph::{Node, ParameterValue};
    use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
    use ravel_core::types::{FrameBuffer, FrameRate, Scalar};
    use ravel_geometry::Geometry;

    fn ctx() -> EvalContext {
        EvalContext::new(0, FrameRate::new(30, 1), (4, 4))
    }

    fn solid_fb(width: u32, height: u32, r: f32, g: f32, b: f32, a: f32) -> FrameBuffer {
        let n = (width * height) as usize;
        let mut data = Vec::with_capacity(n * 4);
        for _ in 0..n {
            data.extend_from_slice(&[r, g, b, a]);
        }
        FrameBuffer::from_f32(width, height, data)
    }

    /// RESP-3 (issue HIGH-06): a document with N nodes of a GPU type must not
    /// pay N shader compilations and N pipeline creations. The pipeline depends
    /// on the shader and the layout, never on the node.
    #[test]
    fn gpu_nodes_of_one_type_share_a_pipeline() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();

        let blur = |id: u64, radius: f32| {
            Node::new(NodeId::new(id), "image.blur")
                .with_input("input", &[DataTypeId::FRAME_BUFFER])
                .with_output("output", DataTypeId::FRAME_BUFFER)
                .with_param("radius", ParameterValue::Float(radius))
        };

        let first = blur(1, 4.0);
        let _ =
            processor_for_node(&first, &gpu, &mut shaders, &pool, &frames).expect("blur processor");
        let after_first = shaders.created_pipeline_count();
        assert_eq!(after_first, 1, "the first blur node builds the pipeline");

        for id in 2..=8 {
            let node = blur(id, id as f32);
            let _ = processor_for_node(&node, &gpu, &mut shaders, &pool, &frames)
                .expect("blur processor");
        }
        assert_eq!(
            shaders.created_pipeline_count(),
            after_first,
            "further blur nodes must reuse it"
        );
        assert_eq!(shaders.cached_module_count(), 1, "and one compiled module");
    }

    /// The GPU processors are the ones that hold nothing off their node, so a
    /// parameter edit can invalidate instead of rebuilding them. Everything that
    /// captures node state keeps the conservative default.
    #[test]
    fn gpu_processors_opt_out_of_rebuild_on_node_change() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();

        let frame_node = |id: u64, type_key: &str| {
            Node::new(NodeId::new(id), type_key)
                .with_input("input", &[DataTypeId::FRAME_BUFFER])
                .with_output("output", DataTypeId::FRAME_BUFFER)
        };
        // The shell processors belong here too: they resolve their layer from
        // the `Document` at process time, so a layer edit must invalidate
        // rather than rebuild (and recompile the shader).
        for (id, type_key) in [
            "image.blur",
            "color.grade",
            "image.transform",
            "image.merge",
            "image.rasterize",
            "comp.opacity",
            "generate.solid",
            "color.fill",
            "color.tint",
            "image.alpha",
            "color.brightness_contrast",
            "color.hue_saturation",
            "color.levels",
            "color.curves",
            "color.lift_gamma_gain",
            "color.hsl_curves",
            "image.directional_blur",
            "image.radial_blur",
            "image.sharpen",
            "image.warp",
            "image.lens_distortion",
            "image.ripple",
            "image.mirror",
            "image.tile",
            "image.mask",
            "image.key",
            "generate.gradient",
            "generate.noise",
            "generate.mandelbrot",
            "generate.checkerboard",
            "image.glow",
            "image.drop_shadow",
            "image.stroke",
            "image.emboss",
            "time.remap",
            "time.freeze",
            "time.frame_blend",
            "comp.transform",
            "comp.matte.alpha",
            "comp.matte.luma_inverted",
            "comp.merge.normal",
            "comp.merge.adjustment",
            "image.media",
            "mesh.import",
        ]
        .iter()
        .enumerate()
        {
            let node = frame_node(id as u64 + 1, type_key);
            let proc = processor_for_node(&node, &gpu, &mut shaders, &pool, &frames)
                .unwrap_or_else(|| panic!("no processor for {type_key}"));
            assert!(
                !proc.rebuild_on_node_change(),
                "{type_key} captures nothing from its node and must not be rebuilt"
            );
        }

        // A processor that reads the node at construction must say so.
        let expr = Node::new(NodeId::new(99), "field.expression")
            .with_output("field", DataTypeId::FIELD)
            .with_param("expression", ParameterValue::String("frame".into()));
        let proc =
            processor_for_node(&expr, &gpu, &mut shaders, &pool, &frames).expect("processor");
        assert!(
            proc.rebuild_on_node_change(),
            "a node-state processor must keep the conservative default"
        );
    }

    /// The four user-placed image nodes are registered *and* evaluable: a chain
    /// built from the registry's own templates (so a template without a
    /// processor, or a processor keyed on another name, fails here) renders.
    #[test]
    fn solid_tint_alpha_chain_built_from_templates_evaluates() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);

        let node = |id: u64, key: &str| reg.create_node(key, NodeId::new(id)).expect(key);
        let mut graph = Graph::new();
        for (id, key) in [(1, "generate.solid"), (2, "color.tint"), (3, "image.alpha")] {
            graph = graph.add_node(node(id, key)).unwrap();
        }
        for (edge, from, to) in [(1, 1, 2), (2, 2, 3)] {
            graph = graph
                .add_edge(
                    EdgeId::new(edge),
                    NodeId::new(from),
                    OutputPortIndex(0),
                    NodeId::new(to),
                    InputPortIndex(0),
                )
                .unwrap();
        }
        // Default `comp.solid` is opaque white; default tint maps white to
        // white; default `comp.alpha` inverts: white at alpha 0.
        let mut ev = Evaluator::new();
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);
        let out = ev.evaluate(&graph, NodeId::new(3), &ctx()).unwrap();
        let fb = out
            .downcast_ref::<ravel_gpu::GpuFrameBuffer>()
            .expect("the chain stays GPU-resident")
            .to_frame_buffer()
            .expect("readback");
        assert_eq!((fb.width, fb.height), (4, 4));
        for px in fb.as_f32().chunks_exact(4) {
            assert_eq!(px, [1.0, 1.0, 1.0, 0.0]);
        }
    }

    /// `(type_key, param, from, to, fixed)`: every animatable parameter of the
    /// colour-adjustment nodes, with two values that change a mid-tone pixel
    /// and the other parameters it needs held at.
    type AnimCase = (
        &'static str,
        &'static str,
        [f32; 4],
        [f32; 4],
        &'static [(&'static str, f32)],
    );
    const GRADE_ANIMATION: &[AnimCase] = &[
        (
            "color.brightness_contrast",
            "brightness",
            [0.0; 4],
            [0.5; 4],
            &[],
        ),
        (
            "color.brightness_contrast",
            "contrast",
            [1.0; 4],
            [2.0; 4],
            &[],
        ),
        (
            "color.brightness_contrast",
            "pivot",
            [0.5; 4],
            [0.0; 4],
            &[("contrast", 2.0)],
        ),
        ("color.hue_saturation", "hue", [0.0; 4], [120.0; 4], &[]),
        (
            "color.hue_saturation",
            "saturation",
            [1.0; 4],
            [0.0; 4],
            &[],
        ),
        ("color.levels", "in_black", [0.0; 4], [0.25; 4], &[]),
        ("color.levels", "in_white", [1.0; 4], [0.5; 4], &[]),
        ("color.levels", "gamma", [1.0; 4], [2.0; 4], &[]),
        ("color.levels", "out_black", [0.0; 4], [0.5; 4], &[]),
        ("color.levels", "out_white", [1.0; 4], [0.5; 4], &[]),
        (
            "color.lift_gamma_gain",
            "lift",
            [0.0; 4],
            [-0.5, 0.0, 0.0, 0.0],
            &[],
        ),
        (
            "color.lift_gamma_gain",
            "gamma",
            [1.0; 4],
            [2.0, 1.0, 1.0, 1.0],
            &[],
        ),
        (
            "color.lift_gamma_gain",
            "gain",
            [1.0; 4],
            [2.0, 1.0, 1.0, 1.0],
            &[],
        ),
        ("color.grade", "temperature", [0.0; 4], [1.0; 4], &[]),
        ("color.grade", "tint", [0.0; 4], [1.0; 4], &[]),
        ("color.grade", "exposure", [0.0; 4], [1.0; 4], &[]),
        ("color.grade", "brightness", [0.0; 4], [0.5; 4], &[]),
        ("color.grade", "contrast", [1.0; 4], [2.0; 4], &[]),
        ("color.grade", "saturation", [1.0; 4], [0.0; 4], &[]),
        (
            "color.grade",
            "highlights",
            [0.0; 4],
            [1.0; 4],
            &[("exposure", 1.3)],
        ),
        ("color.grade", "shadows", [0.0; 4], [1.0; 4], &[]),
        (
            "color.grade",
            "whites",
            [0.0; 4],
            [1.0; 4],
            &[("exposure", 1.3)],
        ),
        (
            "color.grade",
            "blacks",
            [0.0; 4],
            [1.0; 4],
            &[("exposure", -1.5)],
        ),
        ("color.grade", "vibrance", [0.0; 4], [1.0; 4], &[]),
        ("color.grade", "lift", [0.0; 4], [-0.5, 0.0, 0.0, 0.0], &[]),
        ("color.grade", "gamma", [1.0; 4], [2.0, 1.0, 1.0, 1.0], &[]),
        ("color.grade", "gain", [1.0; 4], [2.0, 1.0, 1.0, 1.0], &[]),
        ("color.grade", "fade", [0.0; 4], [0.5; 4], &[]),
        ("color.grade", "vignette", [0.0; 4], [-1.0; 4], &[]),
        (
            "color.grade",
            "vignette_midpoint",
            [0.5; 4],
            [0.9; 4],
            &[("vignette", -1.0)],
        ),
        (
            "color.grade",
            "vignette_feather",
            [0.5; 4],
            [0.1; 4],
            &[("vignette", -1.0)],
        ),
    ];
    const GRADE_NODES: [&str; 7] = [
        "color.grade",
        "color.brightness_contrast",
        "color.hue_saturation",
        "color.levels",
        "color.curves",
        "color.lift_gamma_gain",
        "color.hsl_curves",
    ];

    /// `comp.solid` (a mid-tone colour) feeding `type_key`, evaluated at
    /// `frame` through `register_all_processors`. `param` replaces the node's
    /// default: keyframed `from` at frame 0 to `to` at frame 10.
    fn grade_pixel(
        type_key: &str,
        animated: Option<(&str, [f32; 4], [f32; 4])>,
        fixed: &[(&str, f32)],
        frame: u64,
    ) -> [f32; 4] {
        use ravel_core::animation::Interpolation;
        use ravel_core::animation::channel::AnimationChannel;
        use ravel_core::animation::curve::KeyframeCurve;

        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);

        let mut solid = reg.create_node("generate.solid", NodeId::new(1)).unwrap();
        let mut node = reg.create_node(type_key, NodeId::new(2)).expect(type_key);
        let set = |node: &mut Node, key: &str, value: ParameterValue| {
            node.parameters
                .iter_mut()
                .find(|p| p.key == key)
                .unwrap_or_else(|| panic!("{type_key} has no {key}"))
                .value = value;
        };
        let color = [0.6, 0.3, 0.2, 1.0];
        set(
            &mut solid,
            "color",
            ParameterValue::Channel4(color.map(AnimationChannel::constant)),
        );
        for (key, v) in fixed {
            set(&mut node, key, ParameterValue::Float(*v));
        }
        if let Some((key, from, to)) = animated {
            let keyed = |i: usize| {
                let mut curve = KeyframeCurve::new();
                curve.insert(0, from[i], Interpolation::Linear);
                curve.insert(10, to[i], Interpolation::Linear);
                AnimationChannel::keyframes(curve)
            };
            let template_value = node
                .parameters
                .iter()
                .find(|p| p.key == key)
                .unwrap()
                .value
                .clone();
            let value = match template_value {
                ParameterValue::Float(_) => ParameterValue::Channel(keyed(0)),
                ParameterValue::Channel3(_) => {
                    ParameterValue::Channel3([keyed(0), keyed(1), keyed(2)])
                }
                ParameterValue::Channel4(_) => {
                    ParameterValue::Channel4([keyed(0), keyed(1), keyed(2), keyed(3)])
                }
                other => panic!("{type_key}.{key} is {other:?}, not animatable"),
            };
            set(&mut node, key, value);
        }
        let graph = Graph::new()
            .add_node(solid)
            .unwrap()
            .add_node(node)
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
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);
        let out = ev
            .evaluate(
                &graph,
                NodeId::new(2),
                &EvalContext::new(frame, FrameRate::new(30, 1), (4, 4)),
            )
            .unwrap();
        let fb = out
            .downcast_ref::<ravel_gpu::GpuFrameBuffer>()
            .expect("GPU-resident")
            .to_frame_buffer()
            .expect("readback");
        let px = &fb.as_f32()[..4];
        [px[0], px[1], px[2], px[3]]
    }

    /// The image-effect nodes of the effects library (blur / distortion, then
    /// mirror / tile / mask / key).
    const FX_NODES: [&str; 13] = [
        "image.directional_blur",
        "image.radial_blur",
        "image.sharpen",
        "image.warp",
        "image.lens_distortion",
        "image.ripple",
        "image.mirror",
        "image.tile",
        "image.mask",
        "image.key",
        "time.remap",
        "time.freeze",
        "time.frame_blend",
    ];

    /// Every effect node, built from the registry's own template, evaluates
    /// through `register_all_processors` (a template without a processor, or a
    /// processor keyed on another name, fails here) and, with its default
    /// parameters set to the neutral values, keeps the image's size.
    #[test]
    fn every_distort_template_has_a_processor_and_evaluates() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        for type_key in FX_NODES {
            let mut graph = Graph::new()
                .add_node(reg.create_node("generate.solid", NodeId::new(1)).unwrap())
                .unwrap()
                .add_node(reg.create_node(type_key, NodeId::new(2)).unwrap())
                .unwrap()
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap();
            // The second input: a warp's map, a mask's geometry.
            let second = match type_key {
                "image.warp" => Some("generate.solid"),
                "image.mask" => Some("shape.rect"),
                _ => None,
            };
            if let Some(second) = second {
                graph = graph
                    .add_node(reg.create_node(second, NodeId::new(3)).unwrap())
                    .unwrap()
                    .add_edge(
                        EdgeId::new(2),
                        NodeId::new(3),
                        OutputPortIndex(0),
                        NodeId::new(2),
                        InputPortIndex(1),
                    )
                    .unwrap();
            }
            let mut ev = Evaluator::new();
            let pool = shared_texture_pool(&gpu);
            let frames = MediaFrameCache::standalone();
            register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);
            let out = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
            let fb = out
                .downcast_ref::<ravel_gpu::GpuFrameBuffer>()
                .unwrap_or_else(|| panic!("{type_key} stays GPU-resident"))
                .to_frame_buffer()
                .expect("readback");
            assert_eq!((fb.width, fb.height), (4, 4), "{type_key}");
            if type_key == "image.mask" {
                // Which pixels the default rectangle covers is `rasterize`'s
                // business (tested in `comp/mask.rs`); here the chain only has
                // to evaluate.
                continue;
            }
            // Opaque white in: a uniform image stays uniform whatever the
            // distortion (edge clamp), so the template defaults cannot have
            // produced anything but white.
            for px in fb.as_f32().chunks_exact(4) {
                for (g, w) in px.iter().zip([1.0f32; 4]) {
                    assert!((g - w).abs() < 1e-5, "{type_key}: {px:?}");
                }
            }
        }
    }

    /// Every numeric parameter of an FX-2 node is a unified animation channel
    /// (`Float` / `Channel2` / `Channel4`), none a plain value the animation system cannot
    /// reach; the strings are the dropdowns, and the time remap's curve is the
    /// one structural value.
    #[test]
    fn distort_parameters_are_animation_channels() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        for type_key in FX_NODES {
            for p in &reg.get(type_key).unwrap().default_params {
                match p.value {
                    ParameterValue::Float(_)
                    | ParameterValue::Int(_)
                    | ParameterValue::Channel2(_)
                    | ParameterValue::Channel4(_) => {}
                    // The dropdowns and the switches are not animatable.
                    ParameterValue::String(_) => assert!(
                        p.key == "mode" || p.key == "interpolation",
                        "{type_key}.{} is a string but not a dropdown",
                        p.key
                    ),
                    // `comp.time_remap`'s curve is edited structurally.
                    ParameterValue::Curve(_) => assert_eq!(p.key, "curve"),
                    ParameterValue::Bool(_) => assert!(
                        p.key == "invert" || p.key == "mirror",
                        "{type_key}.{} is a bool switch",
                        p.key
                    ),
                    ref other => panic!("{type_key}.{} is {other:?}", p.key),
                }
            }
        }
    }

    /// An animated FX-2 parameter changes the picture between frames: the
    /// processor reads each one per frame under the right key.
    #[test]
    fn distort_parameters_animate_through_the_unified_channels() {
        use ravel_core::animation::Interpolation;
        use ravel_core::animation::channel::AnimationChannel;
        use ravel_core::animation::curve::KeyframeCurve;

        // `(type_key, param, from, to, mode, fixed floats)`; Channel2 params key
        // both components. The fixed floats keep the animated parameter
        // visible (a blur angle is moot at length 0).
        type Case = (
            &'static str,
            &'static str,
            f32,
            f32,
            Option<&'static str>,
            &'static [(&'static str, f32)],
        );
        let cases: &[Case] = &[
            ("image.directional_blur", "length", 0.0, 6.0, None, &[]),
            (
                "image.directional_blur",
                "angle",
                0.0,
                90.0,
                None,
                &[("length", 6.0)],
            ),
            ("image.radial_blur", "angle", 0.0, 60.0, Some("spin"), &[]),
            ("image.radial_blur", "zoom", 0.0, 0.8, Some("zoom"), &[]),
            (
                "image.radial_blur",
                "center",
                0.5,
                0.0,
                Some("spin"),
                &[("angle", 60.0)],
            ),
            ("image.sharpen", "amount", 0.0, 3.0, None, &[]),
            (
                "image.sharpen",
                "radius",
                0.0,
                3.0,
                None,
                &[("amount", 3.0)],
            ),
            ("image.warp", "amount", 0.0, 3.0, None, &[]),
            ("image.lens_distortion", "amount", 0.0, 0.9, None, &[]),
            (
                "image.lens_distortion",
                "center",
                0.5,
                0.0,
                None,
                &[("amount", 0.9)],
            ),
            ("image.ripple", "amplitude", 0.0, 3.0, None, &[]),
            ("image.ripple", "wavelength", 20.0, 3.0, None, &[]),
            ("image.ripple", "phase", 0.0, 0.3, None, &[]),
            ("image.ripple", "center", 0.5, 0.0, None, &[]),
            ("image.tile", "columns", 1.0, 3.0, None, &[]),
            ("image.tile", "rows", 1.0, 3.0, None, &[]),
            ("image.tile", "offset", 0.0, 0.0625, None, &[]),
            ("image.key", "tolerance", 0.0, 1.0, None, &[]),
            (
                "image.key",
                "softness",
                0.0,
                1.0,
                None,
                &[("tolerance", 0.5)],
            ),
            // Luma key: key luminance 0 -> 1 flips which checker squares go.
            (
                "image.key",
                "key_color",
                0.0,
                1.0,
                Some("luma"),
                &[("tolerance", 0.45)],
            ),
        ];
        let at = |type_key: &str,
                  key: &str,
                  from: f32,
                  to: f32,
                  mode: Option<&str>,
                  fixed: &[(&str, f32)],
                  frame: u64|
         -> Vec<f32> {
            let gpu = GpuContext::new_blocking().expect("GPU required");
            let mut shaders = ShaderManager::new(gpu.clone());
            let mut reg = ravel_core::registry::NodeRegistry::new();
            builtin::register_builtins(&mut reg);
            // The source has structure (a checkerboard): every effect of a
            // uniform image is invisible. `comp.warp` gets a varying map too.
            let mut node = reg.create_node(type_key, NodeId::new(2)).unwrap();
            let keyed = |a: f32, b: f32| {
                let mut curve = KeyframeCurve::new();
                curve.insert(0, a, Interpolation::Linear);
                curve.insert(10, b, Interpolation::Linear);
                AnimationChannel::keyframes(curve)
            };
            let keyed_int = |a: f32, b: f32| {
                let mut curve = ravel_core::animation::IntKeyframeCurve::new();
                curve.insert(0, a.round() as i32, Interpolation::Linear);
                curve.insert(10, b.round() as i32, Interpolation::Linear);
                ravel_core::animation::IntChannel::keyframes(curve)
            };
            let slot = node.parameters.iter_mut().find(|p| p.key == key).unwrap();
            slot.value = match slot.value {
                ParameterValue::Float(_) => ParameterValue::Channel(keyed(from, to)),
                ParameterValue::Int(_) => ParameterValue::IntChannel(keyed_int(from, to)),
                ParameterValue::Channel2(_) => {
                    ParameterValue::Channel2([keyed(from, to), keyed(from, to)])
                }
                ParameterValue::Channel4(_) => ParameterValue::Channel4([
                    keyed(from, to),
                    keyed(from, to),
                    keyed(from, to),
                    keyed(from, to),
                ]),
                ref other => panic!("{type_key}.{key} is {other:?}"),
            };
            if let Some(mode) = mode {
                node.parameters
                    .iter_mut()
                    .find(|p| p.key == "mode")
                    .unwrap()
                    .value = ParameterValue::String(mode.into());
            }
            for (key, v) in fixed {
                node.parameters
                    .iter_mut()
                    .find(|p| p.key == *key)
                    .unwrap()
                    .value = ParameterValue::Float(*v);
            }
            let graph = Graph::new()
                .add_node(
                    Node::new(NodeId::new(1), "test.image")
                        .with_output("output", DataTypeId::FRAME_BUFFER),
                )
                .unwrap()
                .add_node(node)
                .unwrap()
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap();
            let graph = if type_key == "image.warp" {
                graph
                    .add_node(
                        Node::new(NodeId::new(3), "test.map")
                            .with_output("output", DataTypeId::FRAME_BUFFER),
                    )
                    .unwrap()
                    .add_edge(
                        EdgeId::new(2),
                        NodeId::new(3),
                        OutputPortIndex(0),
                        NodeId::new(2),
                        InputPortIndex(1),
                    )
                    .unwrap()
            } else {
                graph
            };
            let image = FrameBuffer::from_f32(
                8,
                8,
                (0..64)
                    .flat_map(|i| {
                        let v = if (i % 8 + i / 8) % 2 == 0 { 0.9 } else { 0.1 };
                        [v, 0.2 + v * 0.5, 0.3, 1.0]
                    })
                    .collect(),
            );
            let map = FrameBuffer::from_f32(
                8,
                8,
                (0..64)
                    .flat_map(|i| [(i % 8) as f32 / 7.0, (i / 8) as f32 / 7.0, 0.5, 1.0])
                    .collect(),
            );
            struct Fixed(FrameBuffer);
            impl ravel_core::eval::NodeProcessor for Fixed {
                fn process(
                    &self,
                    _node: &Node,
                    _ctx: &EvalContext,
                    _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
                    _params: &ravel_core::eval::ResolvedParams,
                    _scope: &mut dyn ravel_core::eval::EvalScope,
                ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
                    Ok(Arc::new(self.0.clone()))
                }
            }
            let mut ev = Evaluator::new();
            ev.register(NodeId::new(1), Arc::new(Fixed(image)));
            ev.register(NodeId::new(3), Arc::new(Fixed(map)));
            let pool = shared_texture_pool(&gpu);
            let frames = MediaFrameCache::standalone();
            register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);
            let out = ev
                .evaluate(
                    &graph,
                    NodeId::new(2),
                    &EvalContext::new(frame, FrameRate::new(30, 1), (8, 8)),
                )
                .unwrap();
            out.downcast_ref::<ravel_gpu::GpuFrameBuffer>()
                .expect("GPU-resident")
                .to_frame_buffer()
                .expect("readback")
                .as_f32()
                .to_vec()
        };
        for &(type_key, key, from, to, mode, fixed) in cases {
            let a = at(type_key, key, from, to, mode, fixed, 0);
            let b = at(type_key, key, from, to, mode, fixed, 10);
            assert!(
                a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-3),
                "{type_key}.{key} did not change the output between frames"
            );
        }
    }

    /// The dropdown values the mirror and key templates offer are exactly the
    /// ones their processors understand.
    #[test]
    fn comp_mirror_and_key_template_modes_are_all_known_to_the_processor() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        let offered = |type_key: &str| -> Vec<String> {
            reg.param_options(type_key, "mode")
                .expect("mode options")
                .to_vec()
        };
        assert_eq!(offered("image.mirror"), builtin::COMP_MIRROR_MODES);
        assert_eq!(offered("image.key"), builtin::COMP_KEY_MODES);
        for mode in offered("image.mirror") {
            assert!(comp::comp_mirror_mode_is_known(&mode), "{mode}");
        }
        for mode in offered("image.key") {
            assert!(comp::comp_key_mode_is_known(&mode), "{mode}");
        }
    }

    /// The dropdown values the time remap template offers are exactly the ones
    /// the processor understands.
    #[test]
    fn comp_time_remap_template_interpolations_are_all_known_to_the_processor() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        let offered = reg
            .param_options("time.remap", "interpolation")
            .expect("interpolation options");
        assert_eq!(offered, builtin::COMP_TIME_REMAP_INTERPOLATIONS);
        for value in offered {
            assert!(
                comp::comp_time_remap_interpolation_is_known(value),
                "{value}"
            );
        }
    }

    /// The dropdown values the radial blur template offers are exactly the
    /// ones the processor understands.
    #[test]
    fn comp_radial_blur_template_modes_are_all_known_to_the_processor() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        let offered = reg
            .param_options("image.radial_blur", "mode")
            .expect("mode options");
        assert_eq!(
            offered.iter().map(String::as_str).collect::<Vec<_>>(),
            builtin::COMP_RADIAL_BLUR_MODES
        );
        for mode in offered {
            assert!(comp::radial_blur_mode_is_known(mode), "{mode}");
        }
        assert!(!comp::radial_blur_mode_is_known("no_such_mode"));
    }

    /// Every colour-adjustment node, built from the registry's own template,
    /// evaluates through `register_all_processors` and, with its default
    /// parameters, leaves a pixel unchanged (alpha included).
    #[test]
    fn every_grade_template_has_a_processor_and_defaults_to_the_identity() {
        for type_key in GRADE_NODES {
            let px = grade_pixel(type_key, None, &[], 0);
            for (got, want) in px.iter().zip([0.6, 0.3, 0.2, 1.0]) {
                assert!((got - want).abs() < 1e-6, "{type_key}: {px:?}");
            }
        }
    }

    /// Every animatable parameter of the colour-adjustment nodes rides the
    /// unified animation channel: keyframed, it changes the output between
    /// frame 0 and frame 10, so the processor reads it per frame under the
    /// right key. The `Curve` parameters are structural (their shape is not
    /// animatable), and the guard below keeps this table complete.
    #[test]
    fn grade_parameters_animate_through_the_unified_channels() {
        for &(type_key, key, from, to, fixed) in GRADE_ANIMATION {
            let a = grade_pixel(type_key, Some((key, from, to)), fixed, 0);
            let b = grade_pixel(type_key, Some((key, from, to)), fixed, 10);
            assert!(
                a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-3),
                "{type_key}.{key} did not change the output: {a:?} vs {b:?}"
            );
        }

        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        for type_key in GRADE_NODES {
            for p in &reg.get(type_key).unwrap().default_params {
                match p.value {
                    ParameterValue::Curve(_) => {}
                    ParameterValue::Float(_)
                    | ParameterValue::Channel3(_)
                    | ParameterValue::Channel4(_) => assert!(
                        GRADE_ANIMATION
                            .iter()
                            .any(|c| c.0 == type_key && c.1 == p.key),
                        "{type_key}.{} is animatable but not covered above",
                        p.key
                    ),
                    ref other => panic!("{type_key}.{} is {other:?}", p.key),
                }
            }
        }
    }

    /// The dropdown values the template offers are exactly the ones the
    /// processor understands.
    #[test]
    fn comp_alpha_template_modes_are_all_known_to_the_processor() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        let offered = reg
            .param_options("image.alpha", "mode")
            .expect("mode options");
        assert_eq!(
            offered.iter().map(String::as_str).collect::<Vec<_>>(),
            builtin::COMP_ALPHA_MODES
        );
        assert!(comp::comp_alpha_mode_is_known("invert"));
        for mode in offered {
            assert!(comp::comp_alpha_mode_is_known(mode), "{mode}");
        }
        assert!(!comp::comp_alpha_mode_is_known("no_such_mode"));
    }

    /// Idle textures and idle buffers are charged to one allowance: with a
    /// megabyte of VRAM headroom, 512 KiB of idle texture leaves room for 512
    /// KiB of idle buffer and no more. Pools built independently would each
    /// keep the whole megabyte.
    #[test]
    fn the_workers_texture_and_buffer_pools_share_one_vram_allowance() {
        use ravel_core::cache_budget::{CacheBudgetConfig, SharedCacheBudget};
        use ravel_gpu::BufferUsage;

        let Ok(gpu) = GpuContext::new_blocking() else {
            eprintln!("skipping: no GPU adapter available");
            return;
        };
        let budget = SharedCacheBudget::new(CacheBudgetConfig {
            vram_bytes: 1 << 20,
            ram_bytes: 0,
            disk_bytes: 0,
            sim_reserve_ratio: 0.0,
        });
        let (textures, buffers) = shared_pools_with_budget(&gpu, budget);

        // 256 x 128 x 16 bytes (`Rgba32Float`) = 512 KiB.
        let texture = textures
            .lock()
            .unwrap()
            .acquire(gpu_util::tex_key_rw(256, 128));
        textures.lock().unwrap().release(texture);
        let first = buffers
            .lock()
            .unwrap()
            .acquire(512 * 1024, BufferUsage::COLUMN);
        let second = buffers
            .lock()
            .unwrap()
            .acquire(512 * 1024, BufferUsage::COLUMN);
        buffers.lock().unwrap().release(first);
        buffers.lock().unwrap().release(second);

        let idle = textures.lock().unwrap().idle_bytes() + buffers.lock().unwrap().idle_bytes();
        assert!(
            idle <= 1 << 20,
            "idle textures and buffers hold {idle} bytes against a 1 MiB headroom"
        );
        assert_eq!(
            buffers.lock().unwrap().idle_count(),
            1,
            "one buffer was evicted"
        );
    }

    #[test]
    fn register_all_covers_constant() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());

        let node = Node::new(NodeId::new(1), "value.constant")
            .with_output("value", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(7.0));
        let graph = Graph::new().add_node(node).unwrap();

        let mut ev = Evaluator::new();
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);

        let out = ev.evaluate(&graph, NodeId::new(1), &ctx()).unwrap();
        let s = out.downcast_ref::<Scalar>().unwrap();
        assert!((s.0 - 7.0).abs() < f32::EPSILON);
    }

    #[test]
    fn register_all_covers_gpu_nodes() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());

        // constant(0.5) feeds a FrameBuffer-producing chain is hard to test
        // without a FrameBuffer source. Instead test that color_correct registers
        // correctly by building: color_correct node.
        let cc_node = Node::new(NodeId::new(1), "color.grade")
            .with_input("image", &[DataTypeId::FRAME_BUFFER])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param("brightness", ParameterValue::Float(0.0))
            .with_param("contrast", ParameterValue::Float(1.0))
            .with_param("saturation", ParameterValue::Float(1.0));
        let graph = Graph::new().add_node(cc_node).unwrap();

        let mut ev = Evaluator::new();
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);

        // Processor is registered → is_dirty == true.
        assert!(ev.is_dirty(NodeId::new(1)));
    }

    /// The shell compiler marks the nodes it inserts `synthetic`, and a
    /// rasterize node that carries the flag used to be handed the CPU
    /// reference implementation. Both kinds now stay resident, so a
    /// composition previewed through the shell chain never reads a frame back
    /// just to hand it to the next GPU node.
    #[test]
    fn processor_factory_selects_gpu_for_every_rasterize_node() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        let mut shaders = ShaderManager::new(gpu.clone());
        let node = Node::new(NodeId::new(1), "image.rasterize");
        let mut scope = Evaluator::new();
        let geo: Arc<dyn ravel_core::types::NodeData> = Arc::new(Geometry::new());
        let processor = processor_for_node(&node, &gpu, &mut shaders, &pool, &frames).unwrap();
        let out = processor
            .process(
                &node,
                &ctx(),
                &[Some(geo.clone())],
                &ravel_core::eval::ResolvedParams::default(),
                &mut scope,
            )
            .unwrap();
        assert!(out.downcast_ref::<ravel_gpu::GpuFrameBuffer>().is_some());

        let mut synthetic = node.clone();
        synthetic.metadata.synthetic = true;
        let processor = processor_for_node(&synthetic, &gpu, &mut shaders, &pool, &frames).unwrap();
        let out = processor
            .process(
                &synthetic,
                &ctx(),
                &[Some(geo)],
                &ravel_core::eval::ResolvedParams::default(),
                &mut scope,
            )
            .unwrap();
        assert!(out.downcast_ref::<ravel_gpu::GpuFrameBuffer>().is_some());
    }

    /// `scene.render` is wired: the factory hands back the GPU renderer, which
    /// keeps its output resident like every other GPU node. A template with no
    /// arm in `processor_for_node` would place and never evaluate.
    #[test]
    fn processor_factory_wires_scene_render_to_the_gpu_renderer() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        let mut shaders = ShaderManager::new(gpu.clone());
        let node = Node::new(NodeId::new(1), "scene.render");
        let processor = processor_for_node(&node, &gpu, &mut shaders, &pool, &frames)
            .expect("scene.render has a processor");
        let scene: Arc<dyn ravel_core::types::NodeData> = Arc::new(ravel_core::scene::Scene::new());
        let out = processor
            .process(
                &node,
                &ctx(),
                &[Some(scene)],
                &ravel_core::eval::ResolvedParams::default(),
                &mut Evaluator::new(),
            )
            .unwrap();
        assert!(out.downcast_ref::<ravel_gpu::GpuFrameBuffer>().is_some());
    }

    /// Every `mesh.*` template has an arm in `processor_for_node`; the match is
    /// on strings, so a forgotten arm compiles and the node never evaluates.
    #[test]
    fn processor_factory_wires_every_mesh_primitive() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        let mut shaders = ShaderManager::new(gpu.clone());
        for type_key in ["mesh.box", "mesh.sphere", "mesh.cylinder", "mesh.plane"] {
            let node = Node::new(NodeId::new(1), type_key);
            let processor = processor_for_node(&node, &gpu, &mut shaders, &pool, &frames)
                .unwrap_or_else(|| panic!("{type_key} has no processor"));
            let out = processor
                .process(
                    &node,
                    &ctx(),
                    &[],
                    &ravel_core::eval::ResolvedParams::default(),
                    &mut Evaluator::new(),
                )
                .unwrap();
            let geometry = out.downcast_ref::<Geometry>().expect("a geometry");
            assert!(geometry.has_mesh(), "{type_key}");
        }
    }

    #[test]
    fn unknown_type_key_skipped_silently() {
        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());

        let node =
            Node::new(NodeId::new(1), "unknown_plugin_node").with_output("out", DataTypeId::SCALAR);
        let graph = Graph::new().add_node(node).unwrap();

        let mut ev = Evaluator::new();
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);

        // No processor registered → is_dirty returns false (not in dirty set).
        assert!(!ev.is_dirty(NodeId::new(1)));
    }

    #[test]
    fn integration_merge_two_constants_through_color_correct() {
        // Graph:
        //  const_a(value=0.3) → A \
        //                            merge(over) → color_correct(brightness=0.1)
        //  const_b(value=0.6) → B /
        //
        // Constants output Scalar, but merge expects FrameBuffer. To test the full
        // pipeline E2E, we build a simpler graph: two color_correct nodes feeding
        // into merge.

        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());

        // We'll manually provide FrameBuffer inputs and test the chain:
        // color_correct(identity) → merge(add)

        let cc_a = Node::new(NodeId::new(1), "color.grade")
            .with_input("image", &[DataTypeId::FRAME_BUFFER])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param("brightness", ParameterValue::Float(0.0))
            .with_param("contrast", ParameterValue::Float(1.0))
            .with_param("saturation", ParameterValue::Float(1.0));

        let cc_b = Node::new(NodeId::new(2), "color.grade")
            .with_input("image", &[DataTypeId::FRAME_BUFFER])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param("brightness", ParameterValue::Float(0.0))
            .with_param("contrast", ParameterValue::Float(1.0))
            .with_param("saturation", ParameterValue::Float(1.0));

        let merge = Node::new(NodeId::new(3), "image.merge")
            .with_input("A", &[DataTypeId::FRAME_BUFFER])
            .with_input("B", &[DataTypeId::FRAME_BUFFER])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param("operation", ParameterValue::String("add".into()))
            .with_param("mix", ParameterValue::Float(1.0));

        let graph = Graph::new()
            .add_node(cc_a)
            .unwrap()
            .add_node(cc_b)
            .unwrap()
            .add_node(merge)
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
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);

        // color_correct nodes have no upstream inputs, so we need to provide them
        // manually. For a true E2E test with FrameBuffer sources we'd need a
        // "generate" node. Instead, directly register stub processors that emit
        // solid FrameBuffers.
        struct FbSource(FrameBuffer);
        impl ravel_core::eval::NodeProcessor for FbSource {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
                _params: &ravel_core::eval::ResolvedParams,
                _scope: &mut dyn ravel_core::eval::EvalScope,
            ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
                Ok(Arc::new(self.0.clone()))
            }
        }

        ev.register(
            NodeId::new(1),
            Arc::new(FbSource(solid_fb(4, 4, 0.3, 0.0, 0.0, 1.0))),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(FbSource(solid_fb(4, 4, 0.0, 0.5, 0.0, 1.0))),
        );

        let out = ev.evaluate(&graph, NodeId::new(3), &ctx()).unwrap();
        let fb = out
            .downcast_ref::<ravel_gpu::GpuFrameBuffer>()
            .expect("merge output stays GPU-resident")
            .to_frame_buffer()
            .unwrap();

        assert_eq!(fb.width, 4);
        assert_eq!(fb.height, 4);
        // add mode: (0.3, 0.0, 0.0) + (0.0, 0.5, 0.0) = (0.3, 0.5, 0.0)
        assert!((fb.as_f32()[0] - 0.3).abs() < 0.02, "r={}", fb.as_f32()[0]);
        assert!((fb.as_f32()[1] - 0.5).abs() < 0.02, "g={}", fb.as_f32()[1]);
        assert!(fb.as_f32()[2] < 0.02, "b={}", fb.as_f32()[2]);
    }

    /// The generators (no input) and the stylize nodes (one image input) of
    /// the effects library.
    const GENERATE_NODES: [&str; 4] = [
        "generate.gradient",
        "generate.noise",
        "generate.mandelbrot",
        "generate.checkerboard",
    ];
    const STYLIZE_NODES: [&str; 4] = [
        "image.glow",
        "image.drop_shadow",
        "image.stroke",
        "image.emboss",
    ];

    /// Evaluate `type_key` (built from the registry's template) over a fixed
    /// 8 x 8 test image at `frame`, with `animated` keyframed from `from` at
    /// frame 0 to `to` at frame 10 and the other values set as given. A
    /// generator ignores the image.
    fn fx_output(
        type_key: &str,
        animated: Option<(&str, f32, f32)>,
        floats: &[(&str, f32)],
        strings: &[(&str, &str)],
        frame: u64,
    ) -> Vec<f32> {
        use ravel_core::animation::Interpolation;
        use ravel_core::animation::channel::AnimationChannel;
        use ravel_core::animation::curve::KeyframeCurve;

        let gpu = GpuContext::new_blocking().expect("GPU required");
        let mut shaders = ShaderManager::new(gpu.clone());
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        let mut node = reg.create_node(type_key, NodeId::new(2)).unwrap();
        fn slot<'a>(node: &'a mut Node, key: &str) -> &'a mut ravel_core::graph::Parameter {
            node.parameters
                .iter_mut()
                .find(|p| p.key == key)
                .unwrap_or_else(|| panic!("{} has no {key}", node.type_key))
        }
        // A two-component parameter takes the number on both components.
        for (key, v) in floats {
            let slot = slot(&mut node, key);
            slot.value = match slot.value {
                ParameterValue::Channel2(_) => ParameterValue::vec2(*v, *v),
                ParameterValue::Int(_) => ParameterValue::Int(v.round() as i32),
                _ => ParameterValue::Float(*v),
            };
        }
        for (key, v) in strings {
            slot(&mut node, key).value = ParameterValue::String((*v).into());
        }
        if let Some((key, from, to)) = animated {
            let keyed = || {
                let mut curve = KeyframeCurve::new();
                curve.insert(0, from, Interpolation::Linear);
                curve.insert(10, to, Interpolation::Linear);
                AnimationChannel::keyframes(curve)
            };
            let keyed_int = || {
                let mut curve = ravel_core::animation::IntKeyframeCurve::new();
                curve.insert(0, from.round() as i32, Interpolation::Linear);
                curve.insert(10, to.round() as i32, Interpolation::Linear);
                ravel_core::animation::IntChannel::keyframes(curve)
            };
            let slot = slot(&mut node, key);
            slot.value = match slot.value {
                ParameterValue::Float(_) => ParameterValue::Channel(keyed()),
                ParameterValue::Int(_) => ParameterValue::IntChannel(keyed_int()),
                ParameterValue::Channel2(_) => ParameterValue::Channel2([keyed(), keyed()]),
                ParameterValue::Channel4(_) => {
                    ParameterValue::Channel4([keyed(), keyed(), keyed(), keyed()])
                }
                ref other => panic!("{type_key}.{key} is {other:?}, not animatable"),
            };
        }
        let mut graph = Graph::new().add_node(node).unwrap();
        // A checker of opaque coloured and fully transparent pixels: every
        // stylize node has an edge and a coverage to work with.
        let image = FrameBuffer::from_f32(
            8,
            8,
            (0..64)
                .flat_map(|i| {
                    if (i % 8 + i / 8) % 2 == 0 {
                        [0.9, 0.6, 0.3, 1.0]
                    } else {
                        [0.0; 4]
                    }
                })
                .collect(),
        );
        struct Fixed(FrameBuffer);
        impl ravel_core::eval::NodeProcessor for Fixed {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn ravel_core::types::NodeData>>],
                _params: &ravel_core::eval::ResolvedParams,
                _scope: &mut dyn ravel_core::eval::EvalScope,
            ) -> anyhow::Result<Arc<dyn ravel_core::types::NodeData>> {
                Ok(Arc::new(self.0.clone()))
            }
        }
        if !GENERATE_NODES.contains(&type_key) {
            graph = graph
                .add_node(
                    Node::new(NodeId::new(1), "test.image")
                        .with_output("output", DataTypeId::FRAME_BUFFER),
                )
                .unwrap()
                .add_edge(
                    EdgeId::new(1),
                    NodeId::new(1),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(0),
                )
                .unwrap();
        }
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(image)));
        let pool = shared_texture_pool(&gpu);
        let frames = MediaFrameCache::standalone();
        register_all_processors(&mut ev, &graph, &gpu, &mut shaders, &pool, &frames);
        let out = ev
            .evaluate(
                &graph,
                NodeId::new(2),
                &EvalContext::new(frame, FrameRate::new(30, 1), (8, 8)),
            )
            .unwrap();
        out.downcast_ref::<ravel_gpu::GpuFrameBuffer>()
            .unwrap_or_else(|| panic!("{type_key} stays GPU-resident"))
            .to_frame_buffer()
            .expect("readback")
            .as_f32()
            .to_vec()
    }

    /// Every generator and stylize template has a processor under its own key
    /// and evaluates from the registry's defaults, to a frame of the
    /// evaluation resolution.
    #[test]
    fn every_generate_and_stylize_template_evaluates() {
        for type_key in GENERATE_NODES.iter().chain(&STYLIZE_NODES) {
            let out = fx_output(type_key, None, &[], &[], 0);
            assert_eq!(out.len(), 8 * 8 * 4, "{type_key}");
            assert!(out.iter().all(|v| v.is_finite()), "{type_key}");
            assert!(out.iter().any(|v| *v != 0.0), "{type_key} drew nothing");
        }
    }

    /// Every numeric parameter is a unified animation channel; the ramp is the
    /// structural parameter every ramp consumer shares; each string is a
    /// dropdown whose values the processor understands.
    #[test]
    fn generate_and_stylize_parameters_are_animation_channels() {
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        for type_key in GENERATE_NODES.iter().chain(&STYLIZE_NODES) {
            for p in &reg.get(type_key).unwrap().default_params {
                match p.value {
                    ParameterValue::Float(_)
                    | ParameterValue::Int(_)
                    | ParameterValue::Channel2(_)
                    | ParameterValue::Channel4(_) => {}
                    ParameterValue::Ramp(_) => assert_eq!(p.key, "stops"),
                    ParameterValue::Bool(_) => assert!(
                        p.key == "invert" || p.key == "shadow_only",
                        "{type_key}.{} is a bool switch",
                        p.key
                    ),
                    ParameterValue::String(_) => assert!(
                        reg.param_options(type_key, &p.key).is_some(),
                        "{type_key}.{} is a string but not a dropdown",
                        p.key
                    ),
                    ref other => panic!("{type_key}.{} is {other:?}", p.key),
                }
            }
        }
        let offered = |type_key: &str, key: &str| -> Vec<String> {
            reg.param_options(type_key, key).expect("options").to_vec()
        };
        assert_eq!(
            offered("generate.gradient", "type"),
            builtin::COMP_GRADIENT_TYPES
        );
        assert_eq!(
            offered("generate.mandelbrot", "type"),
            builtin::COMP_FRACTAL_TYPES
        );
        assert_eq!(
            offered("image.stroke", "position"),
            builtin::COMP_STROKE_POSITIONS
        );
        for t in offered("generate.gradient", "type") {
            assert!(comp::comp_gradient_type_is_known(&t), "{t}");
        }
        for t in offered("generate.mandelbrot", "type") {
            assert!(comp::comp_fractal_type_is_known(&t), "{t}");
        }
        for t in offered("image.stroke", "position") {
            assert!(comp::comp_stroke_position_is_known(&t), "{t}");
        }
    }

    /// Every animatable parameter of the generators and stylize nodes changes
    /// the picture between frame 0 and frame 10: the processor reads it per
    /// frame under the right key.
    #[test]
    fn generate_and_stylize_parameters_animate_through_the_unified_channels() {
        type Case = (
            &'static str,
            &'static str,
            f32,
            f32,
            &'static [(&'static str, f32)],
            &'static [(&'static str, &'static str)],
        );
        let cases: &[Case] = &[
            ("generate.gradient", "start", 0.0, 0.4, &[], &[]),
            ("generate.gradient", "end", 1.0, 0.6, &[], &[]),
            ("generate.noise", "scale", 40.0, 10.0, &[], &[]),
            ("generate.noise", "evolution", 0.0, 0.35, &[], &[]),
            ("generate.noise", "octaves", 1.0, 4.0, &[], &[]),
            (
                "generate.noise",
                "roughness",
                0.1,
                0.9,
                &[("octaves", 4.0)],
                &[],
            ),
            (
                "generate.noise",
                "lacunarity",
                1.2,
                3.5,
                &[("octaves", 4.0), ("scale", 20.0)],
                &[],
            ),
            ("generate.noise", "seed", 0.0, 5.0, &[], &[]),
            ("generate.noise", "offset", 0.0, 20.0, &[], &[]),
            ("generate.noise", "contrast", 0.5, 2.5, &[], &[]),
            ("generate.noise", "brightness", -0.3, 0.3, &[], &[]),
            ("generate.noise", "color_a", 0.0, 0.5, &[], &[]),
            ("generate.noise", "color_b", 1.0, 0.5, &[], &[]),
            ("generate.mandelbrot", "center", -0.5, 0.2, &[], &[]),
            ("generate.mandelbrot", "zoom", 1.0, 4.0, &[], &[]),
            ("generate.mandelbrot", "iterations", 3.0, 60.0, &[], &[]),
            (
                "generate.mandelbrot",
                "julia",
                -0.8,
                0.3,
                &[],
                &[("type", "julia")],
            ),
            ("generate.mandelbrot", "inside", 0.0, 1.0, &[], &[]),
            ("generate.checkerboard", "size", 2.0, 3.0, &[], &[]),
            ("generate.checkerboard", "offset", 0.0, 1.0, &[], &[]),
            ("generate.checkerboard", "color_a", 1.0, 0.0, &[], &[]),
            (
                "generate.checkerboard",
                "color_b",
                0.0,
                1.0,
                &[("size", 2.0)],
                &[],
            ),
            ("image.glow", "radius", 0.0, 4.0, &[], &[]),
            ("image.glow", "intensity", 0.0, 2.0, &[], &[]),
            ("image.glow", "threshold", 0.0, 1.0, &[], &[]),
            (
                "image.glow",
                "soft_knee",
                0.0,
                1.0,
                &[("threshold", 0.7)],
                &[],
            ),
            ("image.glow", "color", 1.0, 0.0, &[], &[]),
            ("image.drop_shadow", "color", 0.0, 1.0, &[], &[]),
            ("image.drop_shadow", "opacity", 0.0, 1.0, &[], &[]),
            ("image.drop_shadow", "offset", 0.0, 2.0, &[], &[]),
            ("image.drop_shadow", "softness", 0.0, 3.0, &[], &[]),
            ("image.stroke", "color", 1.0, 0.0, &[("width", 1.0)], &[]),
            ("image.stroke", "width", 0.0, 2.0, &[], &[]),
            ("image.emboss", "angle", 0.0, 180.0, &[], &[]),
            ("image.emboss", "amount", 0.0, 2.0, &[], &[]),
            ("image.emboss", "distance", 1.0, 2.0, &[], &[]),
        ];
        // Every numeric parameter is covered by a case.
        let mut reg = ravel_core::registry::NodeRegistry::new();
        builtin::register_builtins(&mut reg);
        for type_key in GENERATE_NODES.iter().chain(&STYLIZE_NODES) {
            for p in &reg.get(type_key).unwrap().default_params {
                if matches!(
                    p.value,
                    ParameterValue::Float(_)
                        | ParameterValue::Int(_)
                        | ParameterValue::Channel2(_)
                        | ParameterValue::Channel4(_)
                ) {
                    assert!(
                        cases.iter().any(|c| c.0 == *type_key && c.1 == p.key),
                        "{type_key}.{} has no animation case",
                        p.key
                    );
                }
            }
        }
        for &(type_key, key, from, to, floats, strings) in cases {
            let at = |frame| fx_output(type_key, Some((key, from, to)), floats, strings, frame);
            let (a, b) = (at(0), at(10));
            assert!(
                a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-3),
                "{type_key}.{key} did not change the output between frames"
            );
        }
    }
}
