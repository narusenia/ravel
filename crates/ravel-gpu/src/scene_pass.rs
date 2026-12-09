// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The render pass `scene.render` draws a 3D scene with.
//!
//! [`GpuContext::draw_quads`] draws instanced quads from procedurally expanded
//! data and has no vertex buffers and no depth. A scene is the opposite shape:
//! triangle meshes that are large, change rarely, and must hide one another.
//! [`ScenePass`] is that second pipeline, recorded into the same frame-shared
//! encoder as every other pass ([`GpuContext::draw_scene`]).
//!
//! # What lives where
//!
//! | Data | Type | Rebuilt |
//! |---|---|---|
//! | Static mesh: vertices, normals, UVs, indices, vertex colours | [`MeshBuffers`] | only when the caller makes a new one |
//! | Per object: matrices, colour, flags | [`ScenePass::objects`] | every pass |
//! | Lights, in scene space | [`ScenePass::lights`] | every pass |
//!
//! The split is the point. A transform is applied in the vertex shader, never
//! baked into a vertex, so animating an object rewrites 160 bytes of its object
//! record and leaves its mesh alone. This module never decides *when* a
//! [`MeshBuffers`] is stale — that is the caller's identity judgement, because
//! only the caller knows what a mesh is made of. It only makes a mesh that
//! survives from pass to pass cost nothing: the pass takes it by reference.
//!
//! # Draw order
//!
//! One render pass, one colour attachment, one depth attachment, calls in slice
//! order. The caller puts opaque meshes first ([`DrawClass::Opaque`] writes
//! depth) and the depth-sorted translucent meshes and path batches after
//! ([`DrawClass::Blended`] and [`SceneCall::Quads`] test depth and do not write
//! it).
//!
//! # Shader contract
//!
//! The mesh shader declares `@group(0) @binding(0)` the object records and
//! `@group(0) @binding(1)` the light records, `@group(1) @binding(0)` the vertex colours, `@group(2) @binding(0)` the
//! sampled texture, and takes vertex buffer 0 as [`MeshVertex`] at locations
//! 0 (position), 1 (normal) and 2 (uv). Entry points are `mesh_vertex` and
//! `mesh_fragment`. An object is drawn as instance `object`, so the shader
//! reads its record by `instance_index`.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::binding::{BindingDesc, BindingKind, ShaderVisibility};
use crate::buffer_pool::{BufferPool, BufferUsage, PooledBuffer};
use crate::device::GpuContext;
use crate::dispatch::TextureBinding;
use crate::raster::{ColorTarget, RasterPipeline};
use crate::shader::CompiledShader;
use crate::transfer::upload_buffer;

/// The depth format of a scene's depth attachment.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The smallest object buffer a pass binds. A runtime-sized array binding
/// must hold at least one element, and an empty scene has none to give.
const MIN_OBJECT_BYTES: usize = 256;

static NEXT_MESH_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_SCENE_PIPELINE_ID: AtomicU64 = AtomicU64::new(1);

/// Maximum cached texture bind groups held by [`SceneScratch`]. Pool eviction
/// invalidates evicted textures immediately; this is only a secondary cap.
const SCENE_TEXTURE_CACHE_CAPACITY: usize = 128;

/// Maximum cached quad bind groups held by [`SceneScratch`]. Normally only one
/// entry exists (one placeholder + one uniform size).
const SCENE_QUAD_GROUP_CACHE_CAPACITY: usize = 32;

/// One vertex of a static mesh, in the layout the vertex shader reads.
///
/// 32 bytes, the figure `docs/dev/perf-baseline.md` sizes the
/// upload budget with.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MeshVertex {
    /// Object-space position.
    pub position: [f32; 3],
    /// Object-space normal, carried to scene space for lighting.
    pub normal: [f32; 3],
    /// Texture coordinate, `(0, 0)` at the top-left texel.
    pub uv: [f32; 2],
}

/// How a mesh call interacts with the depth attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawClass {
    /// Tests and **writes** depth. Draw these first.
    Opaque,
    /// Tests depth and does not write it, so a translucent surface never
    /// hides what is drawn after it.
    Blended,
}

/// A mesh's static GPU buffers.
///
/// Created once and shared by reference into as many [`ScenePass`]es as the
/// caller likes; this crate never rebuilds one on its own.
pub struct MeshBuffers {
    id: u64,
    pool: Arc<Mutex<BufferPool>>,
    /// Leased from `pool`; `Option` only so `Drop` can hand them back.
    leases: Option<MeshLeases>,
    /// Bytes of vertex / index data in the (larger, size-class) buffers.
    vertex_len: u64,
    index_len: u64,
    index_count: u32,
    colors: wgpu::BindGroup,
    byte_size: u64,
}

struct MeshLeases {
    vertices: PooledBuffer,
    indices: PooledBuffer,
    colors: PooledBuffer,
}

impl MeshBuffers {
    /// Upload a mesh into buffers leased from `pool`; they go back to it when
    /// the `MeshBuffers` is dropped.
    ///
    /// `colors` is one straight-alpha RGBA per vertex, or empty for a mesh
    /// with no vertex colours (the shader is told so by the object record's
    /// flags and never reads the placeholder bound here).
    ///
    /// Every index must be below `vertices.len()`; the caller validates, as
    /// `Geometry::validate` already does for a mesh primitive.
    pub fn new(
        ctx: &GpuContext,
        pool: &Arc<Mutex<BufferPool>>,
        pipelines: &ScenePipelines,
        vertices: &[MeshVertex],
        colors: &[[f32; 4]],
        indices: &[u32],
    ) -> Self {
        let device = ctx.device();
        let placeholder = [[1.0f32; 4]];
        let color_bytes: &[u8] = if colors.is_empty() {
            bytemuck::cast_slice(&placeholder)
        } else {
            bytemuck::cast_slice(colors)
        };
        // A mesh with no triangles is a legal (empty) value; its draw is
        // skipped by `index_count == 0`, but the buffers still need a byte.
        let vertex_bytes: &[u8] = if vertices.is_empty() {
            &[0u8; size_of::<MeshVertex>()]
        } else {
            bytemuck::cast_slice(vertices)
        };
        let index_bytes: &[u8] = if indices.is_empty() {
            &[0u8; 4]
        } else {
            bytemuck::cast_slice(indices)
        };
        let lease = |bytes: &[u8], usage: BufferUsage| {
            let buffer = pool
                .lock()
                .expect("buffer pool poisoned")
                .acquire(bytes.len() as u64, usage | BufferUsage::COPY_DST);
            upload_buffer(ctx, &buffer, bytes);
            buffer
        };
        let leases = MeshLeases {
            vertices: lease(vertex_bytes, BufferUsage::VERTEX),
            indices: lease(index_bytes, BufferUsage::INDEX),
            colors: lease(color_bytes, BufferUsage::STORAGE),
        };
        let colors = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene mesh colors"),
            layout: &pipelines.mesh_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: leases.colors.raw().as_entire_binding(),
            }],
        });
        Self {
            id: NEXT_MESH_ID.fetch_add(1, Ordering::Relaxed),
            pool: Arc::clone(pool),
            leases: Some(leases),
            vertex_len: vertex_bytes.len() as u64,
            index_len: index_bytes.len() as u64,
            index_count: indices.len() as u32,
            colors,
            byte_size: (vertex_bytes.len() + index_bytes.len() + color_bytes.len()) as u64,
        }
    }

    fn leases(&self) -> &MeshLeases {
        self.leases.as_ref().expect("leases live until drop")
    }

    /// The ids of the three pooled buffers, for the batcher's pending-use
    /// record.
    pub(crate) fn buffer_ids(&self) -> [u64; 3] {
        let leases = self.leases();
        [
            leases.vertices.id(),
            leases.indices.id(),
            leases.colors.id(),
        ]
    }

    /// Identity of this allocation: unique and never reused, so "the second
    /// frame drew the same buffers" is a comparison of two numbers.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Number of indices the mesh draws.
    pub fn index_count(&self) -> u32 {
        self.index_count
    }

    /// Ids of the pooled buffers this mesh holds (vertices, indices, colours):
    /// a second frame that reuses the mesh holds the very same ones.
    pub fn lease_ids(&self) -> [u64; 3] {
        self.buffer_ids()
    }

    /// Bytes of mesh data the three buffers hold (the leases are rounded up
    /// to size classes).
    pub fn byte_size(&self) -> u64 {
        self.byte_size
    }
}

impl Drop for MeshBuffers {
    fn drop(&mut self) {
        let Some(leases) = self.leases.take() else {
            return;
        };
        // A poisoned pool only loses the recycling; the buffers drop with it.
        if let Ok(mut pool) = self.pool.lock() {
            pool.release(leases.vertices);
            pool.release(leases.indices);
            pool.release(leases.colors);
        }
    }
}

/// The depth attachment of a scene pass, sized to the colour target.
pub struct DepthBuffer {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl DepthBuffer {
    /// A `width` x `height` depth attachment. The pass clears it to the far
    /// plane, so a held one is reusable across frames.
    pub fn new(ctx: &GpuContext, width: u32, height: u32) -> Self {
        let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("scene depth"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            _texture: texture,
            view,
            width,
            height,
        }
    }

    /// Size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// The two mesh pipelines (depth-writing and depth-testing) and the three
/// bind-group layouts of the shader contract.
pub struct ScenePipelines {
    id: u64,
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    objects_layout: wgpu::BindGroupLayout,
    mesh_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

/// The depth state the blended mesh pipeline and the depth-tested quad
/// pipeline share: compare, never write.
pub(crate) fn blended_depth_state() -> wgpu::DepthStencilState {
    depth_state(false)
}

fn depth_state(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn layout(ctx: &GpuContext, label: &str, binding: BindingDesc) -> wgpu::BindGroupLayout {
    ctx.device()
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[binding.to_wgpu()],
        })
}

impl ScenePipelines {
    /// Build both pipelines from `shader` (entry points `mesh_vertex` /
    /// `mesh_fragment`), drawing into a colour attachment described by
    /// `target`.
    pub fn new(ctx: &GpuContext, shader: &CompiledShader, target: ColorTarget) -> Self {
        let device = ctx.device();
        let objects_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene objects"),
            entries: &[
                BindingDesc::new(
                    0,
                    BindingKind::ReadOnlyStorageBuffer,
                    ShaderVisibility::VERTEX_FRAGMENT,
                )
                .to_wgpu(),
                BindingDesc::new(
                    1,
                    BindingKind::ReadOnlyStorageBuffer,
                    ShaderVisibility::FRAGMENT,
                )
                .to_wgpu(),
            ],
        });
        let mesh_layout = layout(
            ctx,
            "scene mesh colors",
            BindingDesc::new(
                0,
                BindingKind::ReadOnlyStorageBuffer,
                ShaderVisibility::VERTEX,
            ),
        );
        let texture_layout = layout(
            ctx,
            "scene texture",
            BindingDesc::new(0, BindingKind::InputTexture, ShaderVisibility::FRAGMENT),
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene mesh"),
            bind_group_layouts: &[
                Some(&objects_layout),
                Some(&mesh_layout),
                Some(&texture_layout),
            ],
            immediate_size: 0,
        });
        let attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 2,
            },
        ];
        let buffers = [wgpu::VertexBufferLayout {
            array_stride: size_of::<MeshVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        }];
        let targets = [Some(target.to_wgpu())];
        let build = |write_depth: bool, label: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader.module,
                    entry_point: Some("mesh_vertex"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &buffers,
                },
                // Two-sided: a mesh's winding is not part of its contract
                // yet (an extruded back cap is wound by its author), and the
                // depth test decides what is visible.
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth_state(write_depth)),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader.module,
                    entry_point: Some("mesh_fragment"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            id: NEXT_SCENE_PIPELINE_ID.fetch_add(1, Ordering::Relaxed),
            opaque: build(true, "scene mesh opaque"),
            blended: build(false, "scene mesh blended"),
            objects_layout,
            mesh_layout,
            texture_layout,
        }
    }
}

/// The path / sprite draw data a scene pass shares between its
/// [`SceneCall::Quads`] calls.
///
/// The storage buffers are the three the rasterizer's shader reads (vertices,
/// items, vertex colours), bound at `@binding(1..=3)`; each call supplies its
/// own uniform at `@binding(0)`, which is how one batch carries a different
/// depth per object.
pub struct QuadBatch<'a> {
    /// A pipeline from [`RasterPipeline::new_depth_tested`].
    pub pipeline: &'a RasterPipeline,
    /// The three read-only storage buffers' bytes, non-empty each.
    pub storage: [&'a [u8]; 3],
}

/// One draw of a [`ScenePass`].
pub enum SceneCall<'a> {
    /// A mesh as one object.
    Mesh {
        /// The mesh's static buffers.
        buffers: &'a MeshBuffers,
        /// Index of this object's record in [`ScenePass::objects`].
        object: u32,
        /// The texture the fragment stage samples; `None` binds the pass's
        /// placeholder.
        texture: Option<&'a TextureBinding>,
        /// Whether the draw writes depth.
        class: DrawClass,
    },
    /// A run of the [`QuadBatch`]'s items.
    Quads {
        /// Item indices to draw.
        instances: Range<u32>,
        /// The uniform block at `@binding(0)` for this call.
        uniform: &'a [u8],
    },
}

/// One declaratively-described scene render pass.
pub struct ScenePass<'a> {
    /// Debug label.
    pub label: &'a str,
    /// The mesh pipelines.
    pub pipelines: &'a ScenePipelines,
    /// The colour attachment, cleared to transparent.
    pub color: &'a TextureBinding,
    /// The depth attachment, cleared to the far plane.
    pub depth: &'a DepthBuffer,
    /// Serialized object records, indexed by [`SceneCall::Mesh::object`].
    pub objects: &'a [u8],
    /// Serialized light records. Padded with zeros to the minimum buffer, so
    /// the shader's `arrayLength` sees trailing records the caller defines to
    /// deliver nothing.
    pub lights: &'a [u8],
    /// A texture to bind where a call samples nothing.
    pub placeholder: &'a TextureBinding,
    /// The shared path draw data, when any call is [`SceneCall::Quads`].
    pub quads: Option<QuadBatch<'a>>,
    /// The draws, in painter's order.
    pub calls: &'a [SceneCall<'a>],
}

/// Creation counts reported by one [`record`] call back to [`DispatchState`].
#[derive(Default)]
pub(crate) struct SceneRecordCounters {
    pub(crate) buffers_created: u64,
    pub(crate) bind_groups_created: u64,
}

struct ScratchBuffer {
    buffer: wgpu::Buffer,
    capacity: u64,
    generation: u64,
}

struct CachedObjectsGroup {
    pipeline_id: u64,
    objects_gen: u64,
    lights_gen: u64,
    group: wgpu::BindGroup,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct QuadGroupKey {
    pipeline_id: u64,
    placeholder_id: u64,
    uniform_size: u64,
    slab_generation: u64,
    storage_gens: [u64; 3],
}

/// Reusable per-context GPU buffers and bind groups for [`ScenePass`].
///
/// A 3D scene rewrites object transforms, lights, and path-quad geometry every
/// frame, so caching by content would miss continuously. Instead this struct
/// holds grow-only `STORAGE | COPY_DST` buffers overwritten through
/// `queue.write_buffer`, and caches the bind groups that point at them — so
/// frame 2+ of a steady scene performs zero unpooled buffer or bind-group
/// allocations.
#[derive(Default)]
pub(crate) struct SceneScratch {
    objects_buf: Option<ScratchBuffer>,
    lights_buf: Option<ScratchBuffer>,
    /// High-water byte length written to `lights_buf` in the previous pass.
    /// When a later pass supplies fewer lights, the tail up to this offset is
    /// zeroed so `arrayLength(&lights)` in WGSL never reads stale lights.
    lights_dirty_end: usize,
    objects_group: Option<CachedObjectsGroup>,
    textures: HashMap<(u64, u64), (wgpu::BindGroup, u64)>,
    quad_storage: [Option<ScratchBuffer>; 3],
    quad_groups: HashMap<QuadGroupKey, wgpu::BindGroup>,
    pad_scratch: Vec<u8>,
    next_generation: u64,
    tick: u64,
}

struct ScratchUpload<'a> {
    label: &'a str,
    bytes: &'a [u8],
    min_bytes: usize,
    zero_pad_to: usize,
}

impl SceneScratch {
    fn ensure_and_upload(
        slot: &mut Option<ScratchBuffer>,
        pad_scratch: &mut Vec<u8>,
        next_generation: &mut u64,
        counters: &mut SceneRecordCounters,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        upload: ScratchUpload<'_>,
    ) -> (u64, bool) {
        let write_len = upload.bytes.len().max(upload.min_bytes).next_multiple_of(4);
        let required = write_len as u64;
        let reallocated = slot
            .as_ref()
            .is_none_or(|existing| existing.capacity < required);
        if reallocated {
            let capacity = required.next_power_of_two().max(upload.min_bytes as u64);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(upload.label),
                size: capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *next_generation += 1;
            counters.buffers_created += 1;
            *slot = Some(ScratchBuffer {
                buffer,
                capacity,
                generation: *next_generation,
            });
        }
        let target = slot.as_ref().expect("scratch buffer just ensured");
        // Fresh buffers are zero-initialized by wgpu, so tail-clearing a
        // previous frame's bytes is only needed when reusing an existing one.
        let padded_len = if reallocated {
            write_len
        } else {
            write_len.max(upload.zero_pad_to.next_multiple_of(4))
        };
        if upload.bytes.len() == padded_len {
            queue.write_buffer(&target.buffer, 0, upload.bytes);
        } else {
            pad_scratch.clear();
            pad_scratch.extend_from_slice(upload.bytes);
            pad_scratch.resize(padded_len, 0);
            queue.write_buffer(&target.buffer, 0, pad_scratch);
        }
        (target.generation, reallocated)
    }

    /// Drop cached bind groups referencing any evicted pooled texture id so
    /// evicted textures are never pinned in VRAM.
    pub(crate) fn evict_textures(&mut self, textures: &[u64]) {
        self.textures
            .retain(|(_, texture_id), _| !textures.contains(texture_id));
        self.quad_groups
            .retain(|key, _| !textures.contains(&key.placeholder_id));
    }

    /// Drop cached quad bind groups when the shared uniform slab reallocates.
    pub(crate) fn invalidate_uniform_groups(&mut self) {
        self.quad_groups.clear();
    }
}

fn texture_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &TextureBinding,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene texture"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&texture.view),
        }],
    })
}

/// Record `pass` into `encoder`, reusing grow-only scratch buffers and cached
/// bind groups across frames.
///
/// `uniform_slab` carries `(buffer, generation)` when `pass` has any
/// [`SceneCall::Quads`], and `quad_uniforms` is parallel to `pass.calls` with
/// `Some((dynamic_offset, uniform_size))` for each quad call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    scratch: &mut SceneScratch,
    uniform_slab: Option<(&wgpu::Buffer, u64)>,
    pass: &ScenePass<'_>,
    quad_uniforms: &[Option<(u32, u64)>],
    counters: &mut SceneRecordCounters,
) {
    let (objects_gen, _) = SceneScratch::ensure_and_upload(
        &mut scratch.objects_buf,
        &mut scratch.pad_scratch,
        &mut scratch.next_generation,
        counters,
        device,
        queue,
        ScratchUpload {
            label: pass.label,
            bytes: pass.objects,
            min_bytes: MIN_OBJECT_BYTES,
            zero_pad_to: MIN_OBJECT_BYTES,
        },
    );
    let lights_zero_pad = MIN_OBJECT_BYTES.max(scratch.lights_dirty_end);
    let (lights_gen, _) = SceneScratch::ensure_and_upload(
        &mut scratch.lights_buf,
        &mut scratch.pad_scratch,
        &mut scratch.next_generation,
        counters,
        device,
        queue,
        ScratchUpload {
            label: pass.label,
            bytes: pass.lights,
            min_bytes: MIN_OBJECT_BYTES,
            zero_pad_to: lights_zero_pad,
        },
    );
    scratch.lights_dirty_end = pass.lights.len().max(MIN_OBJECT_BYTES);

    let objects_group_hit = scratch.objects_group.as_ref().is_some_and(|cached| {
        cached.pipeline_id == pass.pipelines.id
            && cached.objects_gen == objects_gen
            && cached.lights_gen == lights_gen
    });
    if !objects_group_hit {
        let objects_buffer = &scratch
            .objects_buf
            .as_ref()
            .expect("objects buffer ensured")
            .buffer;
        let lights_buffer = &scratch
            .lights_buf
            .as_ref()
            .expect("lights buffer ensured")
            .buffer;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(pass.label),
            layout: &pass.pipelines.objects_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: objects_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lights_buffer.as_entire_binding(),
                },
            ],
        });
        counters.bind_groups_created += 1;
        scratch.objects_group = Some(CachedObjectsGroup {
            pipeline_id: pass.pipelines.id,
            objects_gen,
            lights_gen,
            group,
        });
    }

    // Resolve every call's texture group up front: the render pass borrows
    // the groups for its whole life, so none can be created inside it.
    let mut call_textures: Vec<Option<(u64, u64)>> = Vec::with_capacity(pass.calls.len());
    for call in pass.calls {
        match call {
            SceneCall::Mesh { texture, .. } => {
                let tex = texture.unwrap_or(pass.placeholder);
                let key = (pass.pipelines.id, tex.id);
                scratch.tick += 1;
                let tick = scratch.tick;
                if let Some((_, entry_tick)) = scratch.textures.get_mut(&key) {
                    *entry_tick = tick;
                } else {
                    if scratch.textures.len() >= SCENE_TEXTURE_CACHE_CAPACITY
                        && let Some(oldest) = scratch
                            .textures
                            .iter()
                            .min_by_key(|(_, (_, t))| *t)
                            .map(|(k, _)| *k)
                    {
                        scratch.textures.remove(&oldest);
                    }
                    let group = texture_group(device, &pass.pipelines.texture_layout, tex);
                    counters.bind_groups_created += 1;
                    scratch.textures.insert(key, (group, tick));
                }
                call_textures.push(Some(key));
            }
            SceneCall::Quads { .. } => call_textures.push(None),
        }
    }

    // The path batch: grow-only shared storage buffers + cached bind group over
    // the shared dynamic-offset uniform slab.
    let mut storage_gens = [0u64; 3];
    if let Some(batch) = &pass.quads {
        let mut any_reallocated = false;
        for (i, bytes) in batch.storage.iter().enumerate() {
            let (generation, reallocated) = SceneScratch::ensure_and_upload(
                &mut scratch.quad_storage[i],
                &mut scratch.pad_scratch,
                &mut scratch.next_generation,
                counters,
                device,
                queue,
                ScratchUpload {
                    label: pass.label,
                    bytes,
                    min_bytes: 4,
                    zero_pad_to: 0,
                },
            );
            storage_gens[i] = generation;
            any_reallocated |= reallocated;
        }
        if any_reallocated {
            scratch.quad_groups.clear();
        }
    }

    let mut call_quads: Vec<Option<(QuadGroupKey, u32)>> = Vec::with_capacity(pass.calls.len());
    for (index, call) in pass.calls.iter().enumerate() {
        match (
            call,
            &pass.quads,
            quad_uniforms.get(index).copied().flatten(),
        ) {
            (SceneCall::Quads { .. }, Some(batch), Some((dynamic_offset, uniform_size))) => {
                let (slab_buffer, slab_generation) =
                    uniform_slab.expect("uniform slab present for SceneCall::Quads");
                let key = QuadGroupKey {
                    pipeline_id: batch.pipeline.id(),
                    placeholder_id: pass.placeholder.id,
                    uniform_size,
                    slab_generation,
                    storage_gens,
                };
                if !scratch.quad_groups.contains_key(&key) {
                    if scratch.quad_groups.len() >= SCENE_QUAD_GROUP_CACHE_CAPACITY {
                        scratch.quad_groups.clear();
                    }
                    let mut entries = Vec::with_capacity(5);
                    entries.push(wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: slab_buffer,
                            offset: 0,
                            size: NonZeroU64::new(uniform_size),
                        }),
                    });
                    for (slot_index, slot) in scratch.quad_storage.iter().enumerate() {
                        let buffer = &slot.as_ref().expect("quad storage ensured").buffer;
                        entries.push(wgpu::BindGroupEntry {
                            binding: slot_index as u32 + 1,
                            resource: buffer.as_entire_binding(),
                        });
                    }
                    entries.push(wgpu::BindGroupEntry {
                        binding: scratch.quad_storage.len() as u32 + 1,
                        resource: wgpu::BindingResource::TextureView(&pass.placeholder.view),
                    });
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(pass.label),
                        layout: batch.pipeline.bind_group_layout(),
                        entries: &entries,
                    });
                    counters.bind_groups_created += 1;
                    scratch.quad_groups.insert(key, group);
                }
                call_quads.push(Some((key, dynamic_offset)));
            }
            _ => call_quads.push(None),
        }
    }

    let objects_group = &scratch
        .objects_group
        .as_ref()
        .expect("objects group ensured")
        .group;

    let color_attachments = [Some(wgpu::RenderPassColorAttachment {
        view: &pass.color.view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        },
    })];
    let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(pass.label),
        color_attachments: &color_attachments,
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &pass.depth.view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    for (index, call) in pass.calls.iter().enumerate() {
        match call {
            SceneCall::Mesh {
                buffers,
                object,
                class,
                ..
            } => {
                if buffers.index_count == 0 {
                    continue;
                }
                let texture_key = call_textures[index].expect("mesh calls resolved a texture");
                render.set_pipeline(match class {
                    DrawClass::Opaque => &pass.pipelines.opaque,
                    DrawClass::Blended => &pass.pipelines.blended,
                });
                render.set_bind_group(0, objects_group, &[]);
                render.set_bind_group(1, &buffers.colors, &[]);
                render.set_bind_group(2, &scratch.textures[&texture_key].0, &[]);
                render.set_vertex_buffer(
                    0,
                    buffers.leases().vertices.raw().slice(..buffers.vertex_len),
                );
                render.set_index_buffer(
                    buffers.leases().indices.raw().slice(..buffers.index_len),
                    wgpu::IndexFormat::Uint32,
                );
                render.draw_indexed(0..buffers.index_count, 0, *object..*object + 1);
            }
            SceneCall::Quads { instances, .. } => {
                let (Some(batch), Some((key, dynamic_offset))) = (&pass.quads, &call_quads[index])
                else {
                    continue;
                };
                render.set_pipeline(batch.pipeline.pipeline());
                render.set_bind_group(0, &scratch.quad_groups[key], &[*dynamic_offset]);
                render.draw(0..6, instances.clone());
            }
        }
    }
}

/// Every texture a pass reads or writes, for the batcher's pending-use
/// bookkeeping.
pub(crate) fn touched<'a>(pass: &'a ScenePass<'a>) -> impl Iterator<Item = &'a TextureBinding> {
    pass.calls
        .iter()
        .filter_map(|call| match call {
            SceneCall::Mesh { texture, .. } => *texture,
            SceneCall::Quads { .. } => None,
        })
        .chain(std::iter::once(pass.placeholder))
}
