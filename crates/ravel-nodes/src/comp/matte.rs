// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `comp.matte.*` — the shell's track-matte stage.
//!
//! Sits between a layer's Opacity and Merge nodes and cuts the layer out by
//! its matte source's result (the source layer's network → transform →
//! opacity chain at the same composition frame):
//!
//! | type key | matte value `m` |
//! |---|---|
//! | `comp.matte.alpha` | `a` |
//! | `comp.matte.alpha_inverted` | `1 - a` |
//! | `comp.matte.luma` | `luma(rgb) * a` |
//! | `comp.matte.luma_inverted` | `1 - luma(rgb) * a` |
//!
//! The output is the input with `a' = a * m`; RGB is kept, because frames
//! carry straight alpha. Luma is Rec.709 of the matte's **straight** colour
//! multiplied by its alpha, which is the same as the luma of its premultiplied
//! colour — so a transparent matte pixel is 0 whatever colour it carries, and
//! the number agrees with `comp.alpha`'s `matte_luma`.
//!
//! The matte kind is encoded in the node's type key, so editing it recompiles
//! the shell chain like a blend-mode change does; the processor reads nothing
//! from the `Document`. A missing matte input passes the layer through
//! unchanged. [`CompMatteGpuProcessor`] is the production GPU path (keeps the
//! entire shell chain GPU-resident with zero readbacks); [`CompMatteProcessor`]
//! is kept as the CPU reference.

use ravel_core::eval::{EvalContext, EvalScope, NodeProcessor, ResolvedParams};
use ravel_core::graph::Node;
use ravel_core::types::{FrameBuffer, NodeData};
use ravel_gpu::{
    ComputeDispatch, ComputePipeline, GpuContext, GpuFrameBuffer, ShaderManager, TexturePool,
};
use std::sync::{Arc, Mutex};

use super::merge::pixel_at;
use super::transparent;
use crate::gpu_util::{self, GpuImage, ensure_cpu};

const SHADER_SRC: &str = include_str!("../shaders/comp_matte.wgsl");

/// What the matte stage reads off the matte pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatteMode {
    Alpha,
    Luma,
}

/// Parse a `comp.matte.*` type key into `(mode, inverted)`.
fn matte_kind(type_key: &str) -> Option<(MatteMode, bool)> {
    match type_key {
        "comp.matte.alpha" => Some((MatteMode::Alpha, false)),
        "comp.matte.alpha_inverted" => Some((MatteMode::Alpha, true)),
        "comp.matte.luma" => Some((MatteMode::Luma, false)),
        "comp.matte.luma_inverted" => Some((MatteMode::Luma, true)),
        _ => None,
    }
}

/// The matte value of one straight-alpha RGBA pixel.
fn matte_value(mode: MatteMode, inverted: bool, px: &[f32]) -> f32 {
    let m = match mode {
        MatteMode::Alpha => px[3],
        MatteMode::Luma => (0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2]) * px[3],
    }
    .clamp(0.0, 1.0);
    if inverted { 1.0 - m } else { m }
}

pub struct CompMatteProcessor {
    mode: MatteMode,
    inverted: bool,
}

impl CompMatteProcessor {
    /// `None` for a type key that is not a `comp.matte.*` kind.
    pub fn from_node(node: &Node) -> Option<Self> {
        let (mode, inverted) = matte_kind(&node.type_key)?;
        Some(Self { mode, inverted })
    }
}

impl NodeProcessor for CompMatteProcessor {
    fn process(
        &self,
        _node: &Node,
        ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let Some(input) = inputs.first().and_then(|i| i.clone()) else {
            return Ok(transparent(ctx));
        };
        let Some(matte) = inputs.get(1).and_then(|i| i.clone()) else {
            return Ok(input);
        };

        let source = ensure_cpu(input.as_ref())?;
        let matte = ensure_cpu(matte.as_ref())?;
        // Either side may carry media at its native size (identity transform
        // and opacity pass frames through), so both are padded/cropped onto
        // the composition raster the way `comp.merge` does.
        let (width, height) = ctx.resolution;
        let source_px = source.as_rgba_f32()?;
        let matte_px = matte.as_rgba_f32()?;
        let mut pixels = vec![0.0f32; width as usize * height as usize * 4];
        for y in 0..height {
            for x in 0..width {
                let mut px = pixel_at(&source_px, source.width, source.height, x, y);
                let m = pixel_at(&matte_px, matte.width, matte.height, x, y);
                px[3] *= matte_value(self.mode, self.inverted, &m);
                let idx = ((y * width + x) * 4) as usize;
                pixels[idx..idx + 4].copy_from_slice(&px);
            }
        }
        Ok(Arc::new(FrameBuffer::from_f32(width, height, pixels)))
    }

    fn is_time_dependent(&self) -> bool {
        // Pure function of its inputs: when both source and matte are static,
        // the evaluator cache hits across frames.
        false
    }

    fn rebuild_on_node_change(&self) -> bool {
        false
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    src_width: u32,
    src_height: u32,
    matte_width: u32,
    matte_height: u32,
    out_width: u32,
    out_height: u32,
    mode: u32,
    inverted: u32,
}

/// GPU-resident track-matte processor (`HIGH-42`). Keeps the shell chain in
/// VRAM with zero readbacks, handling size mismatches in `comp_matte.wgsl`.
pub struct CompMatteGpuProcessor {
    ctx: GpuContext,
    pipeline: Arc<ComputePipeline>,
    pool: Arc<Mutex<TexturePool>>,
}

impl CompMatteGpuProcessor {
    /// Returns `None` for a type key that is not a `comp.matte.*` kind.
    pub fn from_node(
        ctx: GpuContext,
        shaders: &mut ShaderManager,
        pool: Arc<Mutex<TexturePool>>,
        node: &Node,
    ) -> Option<Self> {
        let _ = matte_kind(&node.type_key)?;
        Some(Self::new(ctx, shaders, pool))
    }

    pub fn new(
        ctx: GpuContext,
        shaders: &mut ShaderManager,
        pool: Arc<Mutex<TexturePool>>,
    ) -> Self {
        let layout = [
            gpu_util::input_texture_layout_entry(0),
            gpu_util::input_texture_layout_entry(1),
            gpu_util::output_storage_layout_entry(2),
            gpu_util::uniform_layout_entry(3),
        ];
        let pipeline = shaders
            .compute_pipeline(
                "comp_matte",
                SHADER_SRC,
                "main",
                &layout,
                gpu_util::WORKGROUP_SIZE,
            )
            .expect("comp_matte.wgsl compilation failed");
        Self {
            ctx,
            pipeline,
            pool,
        }
    }

    fn side<'a>(&self, input: &'a dyn NodeData) -> anyhow::Result<(GpuImage<'a>, (u32, u32))> {
        if let Some(fb) = input.downcast_ref::<FrameBuffer>()
            && (fb.width == 0 || fb.height == 0)
        {
            let stand_in = self
                .pool
                .lock()
                .unwrap()
                .acquire(gpu_util::tex_key_rw(1, 1));
            return Ok((
                GpuImage::Uploaded {
                    texture: stand_in,
                    width: 1,
                    height: 1,
                },
                (0, 0),
            ));
        }
        let image = gpu_util::ensure_gpu(&self.ctx, &self.pool, input)
            .map_err(|e| anyhow::anyhow!("comp.matte: {e}"))?;
        let dims = image.size();
        Ok((image, dims))
    }
}

impl NodeProcessor for CompMatteGpuProcessor {
    fn process(
        &self,
        node: &Node,
        ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let (mode, inverted) = matte_kind(&node.type_key)
            .ok_or_else(|| anyhow::anyhow!("comp.matte: unknown matte type {}", node.type_key))?;
        let Some(input) = inputs.first().and_then(|i| i.clone()) else {
            return Ok(transparent(ctx));
        };
        let Some(matte) = inputs.get(1).and_then(|i| i.clone()) else {
            return Ok(input);
        };

        let (out_width, out_height) = ctx.resolution;
        if out_width == 0 || out_height == 0 {
            return Ok(transparent(ctx));
        }

        let (src_img, (src_width, src_height)) = self.side(input.as_ref())?;
        let (matte_img, (matte_width, matte_height)) = self.side(matte.as_ref())?;
        let output_tex = self
            .pool
            .lock()
            .unwrap()
            .acquire(gpu_util::tex_key_rw(out_width, out_height));

        let params = Params {
            src_width,
            src_height,
            matte_width,
            matte_height,
            out_width,
            out_height,
            mode: match mode {
                MatteMode::Alpha => 0,
                MatteMode::Luma => 1,
            },
            inverted: u32::from(inverted),
        };
        let bindings = [src_img.binding(), matte_img.binding()];
        let out_binding = output_tex.binding();
        self.ctx.dispatch_compute(&ComputeDispatch {
            label: "comp_matte",
            pipeline: &self.pipeline,
            inputs: &bindings,
            output: &out_binding,
            uniform: bytemuck::bytes_of(&params),
            width: out_width,
            height: out_height,
        });
        src_img.release(&self.pool);
        matte_img.release(&self.pool);

        Ok(Arc::new(GpuFrameBuffer::new(
            self.ctx.clone(),
            &self.pool,
            output_tex,
            out_width,
            out_height,
        )))
    }

    fn is_time_dependent(&self) -> bool {
        false
    }

    fn rebuild_on_node_change(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_keys_map_to_modes() {
        assert_eq!(
            matte_kind("comp.matte.alpha"),
            Some((MatteMode::Alpha, false))
        );
        assert_eq!(
            matte_kind("comp.matte.luma_inverted"),
            Some((MatteMode::Luma, true))
        );
        assert_eq!(matte_kind("comp.matte.nope"), None);
    }

    #[test]
    fn matte_values() {
        let px = [1.0, 1.0, 1.0, 0.5];
        assert_eq!(matte_value(MatteMode::Alpha, false, &px), 0.5);
        assert_eq!(matte_value(MatteMode::Alpha, true, &px), 0.5);
        assert!((matte_value(MatteMode::Luma, false, &px) - 0.5).abs() < 1e-6);
        // A transparent pixel is 0 as a luma matte whatever colour it holds.
        assert_eq!(
            matte_value(MatteMode::Luma, false, &[1.0, 1.0, 1.0, 0.0]),
            0.0
        );
        assert_eq!(
            matte_value(MatteMode::Luma, true, &[1.0, 1.0, 1.0, 0.0]),
            1.0
        );
        // Pure green is brighter than pure blue in Rec.709.
        let green = matte_value(MatteMode::Luma, false, &[0.0, 1.0, 0.0, 1.0]);
        let blue = matte_value(MatteMode::Luma, false, &[0.0, 0.0, 1.0, 1.0]);
        assert!(green > 0.7 && blue < 0.1);
    }

    /// A matte (or layer) at media-native size is fitted onto the composition
    /// raster like `comp.merge` does, instead of failing the composite.
    #[test]
    fn mismatched_sizes_are_fitted_to_the_composition() {
        let node = Node::new(ravel_core::id::NodeId::new(1), "comp.matte.alpha");
        let processor = CompMatteProcessor::from_node(&node).expect("matte kind");
        let ctx = EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (4, 4));
        // 4x4 opaque white layer, 2x2 opaque matte: the matte covers the
        // top-left quarter and the padded rest reads as transparent.
        let layer: Arc<dyn NodeData> = Arc::new(FrameBuffer::from_f32(4, 4, vec![1.0; 64]));
        let matte: Arc<dyn NodeData> = Arc::new(FrameBuffer::from_f32(2, 2, vec![1.0; 16]));
        let mut scope = ravel_core::eval::Evaluator::new();
        let out = processor
            .process(
                &node,
                &ctx,
                &[Some(layer), Some(matte)],
                &ResolvedParams::default(),
                &mut scope,
            )
            .expect("a size mismatch is not an error");
        let out = ensure_cpu(out.as_ref()).unwrap();
        assert_eq!((out.width, out.height), (4, 4));
        let px = out.as_rgba_f32().unwrap();
        let alpha = |x: usize, y: usize| px[(y * 4 + x) * 4 + 3];
        assert_eq!(alpha(1, 1), 1.0);
        assert_eq!(alpha(3, 3), 0.0);
    }

    #[test]
    fn gpu_and_cpu_matte_agree_across_all_modes_and_size_mismatches() {
        let Ok(gpu) = GpuContext::new_blocking() else {
            return;
        };
        let mut shaders = ShaderManager::new(gpu.clone());
        let pool = crate::shared_texture_pool(&gpu);
        let ctx = EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (6, 4));

        // Varying straight-alpha source (5x3, undersized vs 6x4 canvas) and
        // varying matte (7x5, oversized vs 6x4 canvas).
        let src_data: Vec<f32> = (0..(5 * 3))
            .flat_map(|i| {
                let t = i as f32 / 14.0;
                [t, 1.0 - t, 0.4, 0.25 + 0.75 * t]
            })
            .collect();
        let matte_data: Vec<f32> = (0..(7 * 5))
            .flat_map(|i| {
                let t = i as f32 / 34.0;
                [
                    0.1 + 0.9 * t,
                    (t * 2.0).fract(),
                    1.0 - t,
                    (i % 5) as f32 / 4.0,
                ]
            })
            .collect();
        let src: Arc<dyn NodeData> = Arc::new(FrameBuffer::from_f32(5, 3, src_data));
        let matte: Arc<dyn NodeData> = Arc::new(FrameBuffer::from_f32(7, 5, matte_data));

        for type_key in [
            "comp.matte.alpha",
            "comp.matte.alpha_inverted",
            "comp.matte.luma",
            "comp.matte.luma_inverted",
        ] {
            let node = Node::new(ravel_core::id::NodeId::new(1), type_key);
            let cpu_proc = CompMatteProcessor::from_node(&node).expect("cpu");
            let gpu_proc =
                CompMatteGpuProcessor::from_node(gpu.clone(), &mut shaders, pool.clone(), &node)
                    .expect("gpu");
            let mut scope = ravel_core::eval::Evaluator::new();
            let cpu_out = cpu_proc
                .process(
                    &node,
                    &ctx,
                    &[Some(src.clone()), Some(matte.clone())],
                    &ResolvedParams::default(),
                    &mut scope,
                )
                .unwrap();
            let gpu_out = gpu_proc
                .process(
                    &node,
                    &ctx,
                    &[Some(src.clone()), Some(matte.clone())],
                    &ResolvedParams::default(),
                    &mut scope,
                )
                .unwrap();
            assert!(
                gpu_out.downcast_ref::<GpuFrameBuffer>().is_some(),
                "{type_key} must stay GPU-resident"
            );
            let cpu_fb = ensure_cpu(cpu_out.as_ref()).unwrap();
            let gpu_fb = ensure_cpu(gpu_out.as_ref()).unwrap();
            assert_eq!((gpu_fb.width, gpu_fb.height), (6, 4));
            for (i, (a, b)) in cpu_fb
                .as_f32()
                .iter()
                .zip(gpu_fb.as_f32().iter())
                .enumerate()
            {
                assert!(
                    (a - b).abs() < 1e-5,
                    "{type_key} channel {i}: cpu={a} gpu={b}"
                );
            }
        }
    }

    /// Issue HIGH-42: a GPU-resident layer + GPU-resident matte evaluated
    /// through `CompMatteGpuProcessor` performs zero GPU->CPU readbacks.
    #[test]
    fn gpu_matte_performs_zero_readbacks_for_gpu_inputs() {
        let Ok(gpu) = GpuContext::new_blocking() else {
            return;
        };
        let mut shaders = ShaderManager::new(gpu.clone());
        let pool = crate::shared_texture_pool(&gpu);
        let ctx = EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (8, 8));

        let src_gpu: Arc<dyn NodeData> = Arc::new(
            GpuFrameBuffer::from_frame_buffer(
                gpu.clone(),
                &pool,
                &FrameBuffer::from_f32(8, 8, vec![1.0; 8 * 8 * 4]),
            )
            .unwrap(),
        );
        let matte_gpu: Arc<dyn NodeData> = Arc::new(
            GpuFrameBuffer::from_frame_buffer(
                gpu.clone(),
                &pool,
                &FrameBuffer::from_f32(8, 8, vec![0.5; 8 * 8 * 4]),
            )
            .unwrap(),
        );
        let node = Node::new(ravel_core::id::NodeId::new(1), "comp.matte.luma");
        let proc = CompMatteGpuProcessor::from_node(gpu.clone(), &mut shaders, pool.clone(), &node)
            .unwrap();

        let before = gpu.transfer_stats();
        let out = proc
            .process(
                &node,
                &ctx,
                &[Some(src_gpu), Some(matte_gpu)],
                &ResolvedParams::default(),
                &mut ravel_core::eval::Evaluator::new(),
            )
            .unwrap();
        let after = gpu.transfer_stats();
        let delta = before.delta(&after);

        assert!(out.downcast_ref::<GpuFrameBuffer>().is_some());
        assert_eq!(
            delta.readbacks, 0,
            "comp.matte GPU path must perform zero readbacks"
        );
    }

    /// Issue HIGH-42: with static layer and static matte, frame 1 hits the
    /// evaluator cache instead of re-evaluating the matte node.
    #[test]
    fn static_matte_hits_evaluator_cache_on_subsequent_frame() {
        use ravel_core::eval::Evaluator;
        use ravel_core::graph::Graph;
        use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let Ok(gpu) = GpuContext::new_blocking() else {
            return;
        };
        let mut shaders = ShaderManager::new(gpu.clone());
        let pool = crate::shared_texture_pool(&gpu);

        struct CountingSource(FrameBuffer, Arc<AtomicUsize>);
        impl NodeProcessor for CountingSource {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                _params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                self.1.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(self.0.clone()))
            }
        }
        struct CountingMatte(CompMatteGpuProcessor, Arc<AtomicUsize>);
        impl NodeProcessor for CountingMatte {
            fn process(
                &self,
                node: &Node,
                ctx: &EvalContext,
                inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                self.1.fetch_add(1, Ordering::SeqCst);
                self.0.process(node, ctx, inputs, params, scope)
            }
            fn is_time_dependent(&self) -> bool {
                self.0.is_time_dependent()
            }
            fn rebuild_on_node_change(&self) -> bool {
                self.0.rebuild_on_node_change()
            }
        }

        let src_node =
            Node::new(NodeId::new(1), "test.src").with_output("out", DataTypeId::FRAME_BUFFER);
        let matte_src =
            Node::new(NodeId::new(2), "test.matte").with_output("out", DataTypeId::FRAME_BUFFER);
        let matte_node = Node::new(NodeId::new(3), "comp.matte.alpha")
            .with_input("source", &[DataTypeId::FRAME_BUFFER])
            .with_input("matte", &[DataTypeId::FRAME_BUFFER])
            .with_output("out", DataTypeId::FRAME_BUFFER);
        let graph = Graph::new()
            .add_node(src_node)
            .unwrap()
            .add_node(matte_src)
            .unwrap()
            .add_node(matte_node.clone())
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

        let calls = Arc::new(AtomicUsize::new(0));
        let mut ev = Evaluator::new();
        ev.register(
            NodeId::new(1),
            Arc::new(CountingSource(
                FrameBuffer::from_f32(4, 4, vec![1.0; 64]),
                Arc::new(AtomicUsize::new(0)),
            )),
        );
        ev.register(
            NodeId::new(2),
            Arc::new(CountingSource(
                FrameBuffer::from_f32(4, 4, vec![0.5; 64]),
                Arc::new(AtomicUsize::new(0)),
            )),
        );
        let gpu_matte =
            CompMatteGpuProcessor::from_node(gpu, &mut shaders, pool, &matte_node).unwrap();
        ev.register(
            NodeId::new(3),
            Arc::new(CountingMatte(gpu_matte, calls.clone())),
        );

        let fps = ravel_core::types::FrameRate::new(30, 1);
        let _ = ev
            .evaluate(&graph, NodeId::new(3), &EvalContext::new(0, fps, (4, 4)))
            .unwrap();
        let _ = ev
            .evaluate(&graph, NodeId::new(3), &EvalContext::new(1, fps, (4, 4)))
            .unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "second frame must hit the evaluator cache when inputs are static"
        );
    }
}
