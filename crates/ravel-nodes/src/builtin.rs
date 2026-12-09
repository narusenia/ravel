// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Built-in node template definitions.

use ravel_core::animation::channel::AnimationChannel;
use ravel_core::graph::{InputPort, OutputPort, Parameter, ParameterValue};
use ravel_core::id::DataTypeId;
use ravel_core::param_curve::CurveParam;
use ravel_core::param_ramp::RampParam;
use ravel_core::registry::{
    ContextualKind, DerivedFrom, NodeCategory, NodeRegistry, NodeTemplate, PIECE_MODE_INSTANCES,
    PIECE_MODE_PARAM, PIECE_MODE_WHOLE, ParamRole, SIZING_AUTO, SIZING_FIXED, SIZING_PARAM,
};
use ravel_core::scene::{camera, light};

pub use ravel_core::registry::builtin::{
    ATTRIBUTE_SET_DEFAULT_TYPE, ATTRIBUTE_SET_TYPES, VECTOR_COMPONENT_KEYS, VECTOR_CONSTRUCT_VEC2,
    VECTOR_CONSTRUCT_VEC3, VECTOR_CONSTRUCT_VEC4, attribute_set_value_arity,
    attribute_set_value_defaults, attribute_set_value_for_type, dependent_param_updates,
    dependent_port_updates,
};

/// Direct separable blur loop budget. Larger visual radii need a future
/// downsampled or multi-pass approximation instead of an unbounded shader loop.
pub const MAX_BLUR_RADIUS: f32 = 64.0;

/// Default `max_iterations` of `geometry.iterate`.
pub const MAX_ITERATIONS_DEFAULT: i32 = 256;

/// Default `max_points` of `particle.simulate`: the ceiling the node holds
/// when the parameter is not on the node. Declared once so the template and
/// the processor's fallback cannot drift (the `center_input` lesson).
pub const PARTICLE_MAX_POINTS_DEFAULT: i32 = 100_000;

/// Built-in types whose template declares the transform section
/// ([`NodeTemplate::with_transform_section`]).
///
/// The list and the `.with_transform_section()` calls in the template
/// functions below are checked against each other by
/// `the_transform_section_list_matches_the_templates`, so the declaration
/// site stays the single source: a consumer asks [`has_transform_section`]
/// and never matches on a `type_key` of its own.
pub const TRANSFORM_SECTION_NODES: &[&str] = &[
    "geometry.from_image",
    "geometry.merge",
    "mesh.box",
    "mesh.cylinder",
    "mesh.plane",
    "mesh.sphere",
    "scatter.circular",
    "scatter.grid",
    "scatter.path",
    "scatter.points",
    "scatter.random",
    "shape.custom_path",
    "shape.ellipse",
    "shape.grid",
    "shape.line",
    "shape.polygon",
    "shape.rect",
    "shape.star",
    "text.layout",
];

/// Whether `type_key`'s built-in template declares the transform section, so
/// its geometry output is put through
/// `ravel_nodes::geometry::apply_transform` with the node's own parameters.
pub fn has_transform_section(type_key: &str) -> bool {
    TRANSFORM_SECTION_NODES.contains(&type_key)
}

use crate::registry::{NodeCatalog, ProcessorRegistry};
use crate::{
    attribute, blur, color, color_correct, comp, comp_info, constant, field, geometry,
    geometry_ops, iterate, layer_info, layer_ref, math, media, merge, mesh_primitives, model, net,
    particle, rasterize, scatter, scene, scene_render, shape, style, subnet, text, transform,
    vector,
};
use std::sync::{Arc, OnceLock};

/// Shared built-in catalog containing every built-in template paired with its
/// processor factory.
pub fn builtin_catalog() -> &'static NodeCatalog {
    static CATALOG: OnceLock<NodeCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = NodeCatalog::new();
        register_builtin_catalog(&mut catalog);
        catalog
    })
}

/// Build a fresh [`NodeRegistry`] populated with all built-in node templates.
pub fn builtin_registry() -> NodeRegistry {
    let mut reg = NodeRegistry::new();
    register_builtins(&mut reg);
    reg
}

/// Register every built-in node template into `reg`.
///
/// The templates come directly from [`register_builtin_catalog`], so the
/// template list and the processor factory list share a single declaration site.
pub fn register_builtins(reg: &mut NodeRegistry) {
    for template in builtin_catalog().templates().all_templates() {
        reg.register(template.clone());
    }
}

/// Register every built-in node (template + processor factory) and internal
/// synthetic processor into `catalog`.
pub fn register_builtin_catalog(catalog: &mut NodeCatalog) {
    // --- Constants & values ---
    catalog.register(constant(), |node, _| {
        Arc::new(constant::ConstantProcessor::from_node(node))
    });
    catalog.register(constant_color(), |node, _| {
        Arc::new(constant::ColorConstantProcessor::from_node(node))
    });
    catalog.register(
        constant_vector(
            CONSTANT_VEC2,
            "Constant Vec2",
            DataTypeId::VEC2,
            ParameterValue::vec2(0.0, 0.0),
        ),
        |_, _| Arc::new(constant::VectorConstantProcessor::new(DataTypeId::VEC2)),
    );
    catalog.register(
        constant_vector(
            CONSTANT_VEC3,
            "Constant Vec3",
            DataTypeId::VEC3,
            ParameterValue::vec3(0.0, 0.0, 0.0),
        ),
        |_, _| Arc::new(constant::VectorConstantProcessor::new(DataTypeId::VEC3)),
    );
    catalog.register(
        constant_vector(
            CONSTANT_VEC4,
            "Constant Vec4",
            DataTypeId::VEC4,
            ParameterValue::Channel4([
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
            ]),
        ),
        |_, _| Arc::new(constant::VectorConstantProcessor::new(DataTypeId::VEC4)),
    );

    // --- Media, references & graph structure ---
    catalog.register(media(), |node, svc| {
        Arc::new(media::MediaProcessor::from_node(node, svc.media_frames))
    });
    catalog.register(layer_ref(), |node, _| {
        Arc::new(layer_ref::LayerRefProcessor::from_node(node))
    });
    catalog.register(layer_info(), |node, _| {
        Arc::new(layer_info::LayerInfoProcessor::from_node(node))
    });
    catalog.register(comp_info(), |node, _| {
        Arc::new(comp_info::CompInfoProcessor::from_node(node))
    });
    catalog.register(subnet(), |node, _| {
        Arc::new(subnet::SubnetProcessor::from_node(node))
    });

    // --- Math & vectors ---
    catalog.register(math_scalar(), |node, _| {
        Arc::new(math::MathScalarProcessor::from_node(node))
    });
    catalog.register(math_remap(), |node, _| {
        Arc::new(math::MathRemapProcessor::from_node(node))
    });
    catalog.register(math_curve(), |node, _| {
        Arc::new(math::MathCurveProcessor::from_node(node))
    });
    catalog.register(
        vector_construct(VECTOR_CONSTRUCT_VEC2, "Construct Vec2", DataTypeId::VEC2, 2),
        |_, _| {
            Arc::new(vector::VectorConstructProcessor::new(
                vector::VectorArity::Vec2,
            ))
        },
    );
    catalog.register(
        vector_construct(VECTOR_CONSTRUCT_VEC3, "Construct Vec3", DataTypeId::VEC3, 3),
        |_, _| {
            Arc::new(vector::VectorConstructProcessor::new(
                vector::VectorArity::Vec3,
            ))
        },
    );
    catalog.register(
        vector_construct(VECTOR_CONSTRUCT_VEC4, "Construct Vec4", DataTypeId::VEC4, 4),
        |_, _| {
            Arc::new(vector::VectorConstructProcessor::new(
                vector::VectorArity::Vec4,
            ))
        },
    );
    catalog.register(
        vector_split(VECTOR_SPLIT_VEC2, "Split Vec2", DataTypeId::VEC2, 2),
        |_, _| Arc::new(vector::VectorSplitProcessor::new(vector::VectorArity::Vec2)),
    );
    catalog.register(
        vector_split(VECTOR_SPLIT_VEC3, "Split Vec3", DataTypeId::VEC3, 3),
        |_, _| Arc::new(vector::VectorSplitProcessor::new(vector::VectorArity::Vec3)),
    );
    catalog.register(
        vector_split(VECTOR_SPLIT_VEC4, "Split Vec4", DataTypeId::VEC4, 4),
        |_, _| Arc::new(vector::VectorSplitProcessor::new(vector::VectorArity::Vec4)),
    );
    catalog.register(
        vector_swizzle(VECTOR_SWIZZLE_VEC2, "Swizzle Vec2", DataTypeId::VEC2, 2),
        |_, _| {
            Arc::new(vector::VectorSwizzleProcessor::new(
                vector::VectorArity::Vec2,
            ))
        },
    );
    catalog.register(
        vector_swizzle(VECTOR_SWIZZLE_VEC3, "Swizzle Vec3", DataTypeId::VEC3, 3),
        |_, _| {
            Arc::new(vector::VectorSwizzleProcessor::new(
                vector::VectorArity::Vec3,
            ))
        },
    );
    catalog.register(
        vector_swizzle(VECTOR_SWIZZLE_VEC4, "Swizzle Vec4", DataTypeId::VEC4, 4),
        |_, _| {
            Arc::new(vector::VectorSwizzleProcessor::new(
                vector::VectorArity::Vec4,
            ))
        },
    );
    catalog.register(vector_length(), |_, _| {
        Arc::new(vector::VectorLengthProcessor)
    });
    catalog.register(
        vector_normalize(VECTOR_NORMALIZE_VEC2, "Normalize Vec2", DataTypeId::VEC2),
        |_, _| {
            Arc::new(vector::VectorNormalizeProcessor::new(
                vector::VectorArity::Vec2,
            ))
        },
    );
    catalog.register(
        vector_normalize(VECTOR_NORMALIZE_VEC3, "Normalize Vec3", DataTypeId::VEC3),
        |_, _| {
            Arc::new(vector::VectorNormalizeProcessor::new(
                vector::VectorArity::Vec3,
            ))
        },
    );
    catalog.register(
        vector_normalize(VECTOR_NORMALIZE_VEC4, "Normalize Vec4", DataTypeId::VEC4),
        |_, _| {
            Arc::new(vector::VectorNormalizeProcessor::new(
                vector::VectorArity::Vec4,
            ))
        },
    );
    catalog.register(vector_dot(), |_, _| Arc::new(vector::VectorDotProcessor));
    catalog.register(
        vector_cross(
            VECTOR_CROSS_VEC2,
            "Cross Vec2",
            DataTypeId::VEC2,
            "cross",
            DataTypeId::SCALAR,
        ),
        |_, _| Arc::new(vector::VectorCrossProcessor::new(vector::VectorArity::Vec2)),
    );
    catalog.register(
        vector_cross(
            VECTOR_CROSS_VEC3,
            "Cross Vec3",
            DataTypeId::VEC3,
            "vector",
            DataTypeId::VEC3,
        ),
        |_, _| Arc::new(vector::VectorCrossProcessor::new(vector::VectorArity::Vec3)),
    );

    // --- Geometry & particles ---
    catalog.register(geometry_transform(), |node, _| {
        Arc::new(geometry::GeometryTransformProcessor::from_node(node))
    });
    catalog.register(geometry_merge(), |node, _| {
        Arc::new(geometry::GeometryMergeProcessor::from_node(node))
    });
    catalog.register(geometry_connect(), |node, _| {
        Arc::new(geometry::GeometryConnectProcessor::from_node(node))
    });
    catalog.register(geometry_sort(), |node, _| {
        Arc::new(geometry::GeometrySortProcessor::from_node(node))
    });
    catalog.register(geometry_group_index(), |node, _| {
        Arc::new(geometry_ops::GeometryGroupIndexProcessor::from_node(node))
    });
    catalog.register(geometry_repeat(), |node, _| {
        Arc::new(geometry_ops::GeometryRepeatProcessor::from_node(node))
    });
    catalog.register(geometry_distribute(), |_, _| {
        Arc::new(geometry_ops::GeometryDistributeProcessor)
    });
    catalog.register(geometry_deformer("geometry.bend", "Bend", 90.0), |_, _| {
        Arc::new(geometry_ops::GeometryDeformProcessor::bend())
    });
    catalog.register(
        geometry_deformer("geometry.twist", "Twist", 90.0),
        |_, _| Arc::new(geometry_ops::GeometryDeformProcessor::twist()),
    );
    catalog.register(geometry_deformer("geometry.taper", "Taper", 0.5), |_, _| {
        Arc::new(geometry_ops::GeometryDeformProcessor::taper())
    });
    catalog.register(geometry_blast(), |_, _| {
        Arc::new(geometry::GeometryBlastProcessor)
    });
    catalog.register(geometry_measure(), |_, _| {
        Arc::new(geometry::GeometryMeasureProcessor)
    });
    catalog.register(geometry_resample(), |_, _| {
        Arc::new(geometry::GeometryResampleProcessor)
    });
    catalog.register(geometry_switch(), |_, _| {
        Arc::new(geometry::GeometrySwitchProcessor)
    });
    catalog.register(geometry_null(), |_, _| {
        Arc::new(geometry::GeometryNullProcessor)
    });
    catalog.register(geometry_from_image(), |node, _| {
        Arc::new(geometry::GeometryFromImageProcessor::from_node(node))
    });
    catalog.register(geometry_iterate(), |node, _| {
        Arc::new(iterate::IterateProcessor::from_node(node))
    });
    catalog.register(particle_simulate(), |_, _| {
        ravel_core::eval::stateful_processor(particle::ParticleSimulate)
    });
    catalog.register(scatter_points(), |node, _| {
        Arc::new(scatter::PointsProcessor::from_node(node))
    });
    catalog.register(mesh_import(), |node, _| {
        Arc::new(model::MeshImportProcessor::from_node(node))
    });

    // --- 3D Scene ---
    catalog.register(scene_add(), |node, _| {
        Arc::new(scene::SceneAddProcessor::from_node(node))
    });
    catalog.register(scene_merge(), |node, _| {
        Arc::new(scene::SceneMergeProcessor::from_node(node))
    });
    catalog.register(scene_camera(), |node, _| {
        Arc::new(scene::SceneCameraProcessor::from_node(node))
    });
    catalog.register(scene_light(), |node, _| {
        Arc::new(scene::SceneLightProcessor::from_node(node))
    });
    catalog.register(scene_render(), |node, svc| {
        Arc::new(scene_render::SceneRenderProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });

    // --- Image & compositing ---
    catalog.register(merge(), |node, svc| {
        Arc::new(merge::MergeProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(blur(), |node, svc| {
        Arc::new(blur::BlurProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(transform(), |node, svc| {
        Arc::new(transform::TransformProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(color_correct(), |node, svc| {
        Arc::new(color_correct::ColorCorrectProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(comp_solid(), |node, svc| {
        Arc::new(comp::CompSolidProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(comp_fill(), |_, svc| {
        Arc::new(comp::CompColorizeProcessor::new(
            comp::ColorizeKind::Fill,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_tint(), |_, svc| {
        Arc::new(comp::CompColorizeProcessor::new(
            comp::ColorizeKind::Tint,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_alpha(), |node, svc| {
        Arc::new(comp::CompAlphaProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(comp_brightness_contrast(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::BrightnessContrast,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_hue_saturation(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::HueSaturation,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_levels(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::Levels,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_curves(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::Curves,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_lift_gamma_gain(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::LiftGammaGain,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_hsl_curves(), |_, svc| {
        Arc::new(comp::CompGradeProcessor::new(
            comp::GradeKind::HslCurves,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_directional_blur(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::DirectionalBlur,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_radial_blur(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::RadialBlur,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_sharpen(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::Sharpen,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_warp(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::Warp,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_lens_distortion(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::LensDistortion,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_ripple(), |_, svc| {
        Arc::new(comp::CompDistortProcessor::new(
            comp::DistortKind::Ripple,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_mirror(), |_, svc| {
        Arc::new(comp::CompTileProcessor::new(
            comp::TileKind::Mirror,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_tile(), |_, svc| {
        Arc::new(comp::CompTileProcessor::new(
            comp::TileKind::Tile,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_mask(), |node, svc| {
        Arc::new(comp::CompMaskProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register(comp_key(), |_, svc| {
        Arc::new(comp::CompKeyProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_gradient(), |_, svc| {
        Arc::new(comp::CompGenerateProcessor::new(
            comp::GenerateKind::Gradient,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_noise(), |_, svc| {
        Arc::new(comp::CompGenerateProcessor::new(
            comp::GenerateKind::Noise,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_fractal(), |_, svc| {
        Arc::new(comp::CompGenerateProcessor::new(
            comp::GenerateKind::Fractal,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_checkerboard(), |_, svc| {
        Arc::new(comp::CompGenerateProcessor::new(
            comp::GenerateKind::Checkerboard,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_glow(), |_, svc| {
        Arc::new(comp::CompStylizeProcessor::new(
            comp::StylizeKind::Glow,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_drop_shadow(), |_, svc| {
        Arc::new(comp::CompStylizeProcessor::new(
            comp::StylizeKind::DropShadow,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_stroke(), |_, svc| {
        Arc::new(comp::CompStylizeProcessor::new(
            comp::StylizeKind::Stroke,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_emboss(), |_, svc| {
        Arc::new(comp::CompStylizeProcessor::new(
            comp::StylizeKind::Emboss,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_time_remap(), |_, svc| {
        Arc::new(comp::CompTimeProcessor::new(
            comp::TimeKind::Remap,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_freeze_frame(), |_, svc| {
        Arc::new(comp::CompTimeProcessor::new(
            comp::TimeKind::Freeze,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(comp_frame_blend(), |_, svc| {
        Arc::new(comp::CompTimeProcessor::new(
            comp::TimeKind::FrameBlend,
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
        ))
    });
    catalog.register(color_ramp(), |node, _| {
        Arc::new(color::ColorRampProcessor::from_node(node))
    });
    catalog.register(rasterize(), |node, svc| {
        Arc::new(rasterize::RasterizeProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });

    // --- Shapes, meshes & scatter ---
    catalog.register(shape_rect(), |node, _| {
        Arc::new(shape::RectProcessor::from_node(node))
    });
    catalog.register(shape_ellipse(), |node, _| {
        Arc::new(shape::EllipseProcessor::from_node(node))
    });
    catalog.register(shape_polygon(), |node, _| {
        Arc::new(shape::PolygonProcessor::from_node(node))
    });
    catalog.register(shape_star(), |node, _| {
        Arc::new(shape::StarProcessor::from_node(node))
    });
    catalog.register(shape_line(), |node, _| {
        Arc::new(shape::LineProcessor::from_node(node))
    });
    catalog.register(shape_grid(), |node, _| {
        Arc::new(shape::GridProcessor::from_node(node))
    });
    catalog.register(shape_custom_path(), |node, _| {
        Arc::new(shape::CustomPathProcessor::from_node(node))
    });
    catalog.register(mesh_box(), |node, _| {
        Arc::new(mesh_primitives::BoxProcessor::from_node(node))
    });
    catalog.register(mesh_sphere(), |node, _| {
        Arc::new(mesh_primitives::SphereProcessor::from_node(node))
    });
    catalog.register(mesh_cylinder(), |node, _| {
        Arc::new(mesh_primitives::CylinderProcessor::from_node(node))
    });
    catalog.register(mesh_plane(), |node, _| {
        Arc::new(mesh_primitives::PlaneProcessor::from_node(node))
    });
    catalog.register(scatter_grid(), |node, _| {
        Arc::new(scatter::GridProcessor::from_node(node))
    });
    catalog.register(scatter_circular(), |node, _| {
        Arc::new(scatter::CircularProcessor::from_node(node))
    });
    catalog.register(scatter_path_array(), |node, _| {
        Arc::new(scatter::PathArrayProcessor::from_node(node))
    });
    catalog.register(scatter_scatter(), |node, _| {
        Arc::new(scatter::ScatterProcessor::from_node(node))
    });

    // --- Attributes & styles ---
    catalog.register(attribute_set(), |node, _| {
        Arc::new(attribute::AttributeSetProcessor::from_node(node))
    });
    catalog.register(style_fill(), |node, _| {
        Arc::new(style::StyleFillProcessor::from_node(node))
    });
    catalog.register(style_stroke(), |node, _| {
        Arc::new(style::StyleStrokeProcessor::from_node(node))
    });
    catalog.register(style_dash(), |node, _| {
        Arc::new(style::StyleDashProcessor::from_node(node))
    });
    catalog.register(attribute_delete(), |node, _| {
        Arc::new(attribute::AttributeDeleteProcessor::from_node(node))
    });
    catalog.register(attribute_promote(), |node, _| {
        Arc::new(attribute::AttributePromoteProcessor::from_node(node))
    });
    catalog.register(attribute_transfer(), |node, _| {
        Arc::new(attribute::AttributeTransferProcessor::from_node(node))
    });
    catalog.register(attribute_path_sample(), |node, _| {
        Arc::new(attribute::PathSampleProcessor::from_node(node))
    });
    catalog.register(attribute_curveu(), |node, _| {
        Arc::new(attribute::CurveUProcessor::from_node(node))
    });

    // --- Fields ---
    catalog.register(field_noise(), |node, _| {
        Arc::new(field::NoiseFieldProcessor::from_node(node))
    });
    catalog.register(field_direction_to(), |_, _| {
        Arc::new(field::DirectionToFieldProcessor)
    });
    catalog.register(field_curl_noise(), |_, _| {
        Arc::new(field::CurlNoiseFieldProcessor)
    });
    catalog.register(field_gradient(), |_, _| {
        Arc::new(field::GradientFieldProcessor)
    });
    catalog.register(field_radial(), |_, _| Arc::new(field::RadialFieldProcessor));
    catalog.register(field_falloff(), |node, _| {
        Arc::new(field::FalloffFieldProcessor::from_node(node))
    });
    catalog.register(field_curve_remap(), |node, _| {
        Arc::new(field::CurveRemapFieldProcessor::from_node(node))
    });
    catalog.register(field_ramp(), |node, _| {
        Arc::new(field::RampFieldProcessor::from_node(node))
    });
    catalog.register(field_expression(), |node, _| {
        Arc::new(field::ExpressionFieldProcessor::from_node(node))
    });
    catalog.register(field_binary("field.add", "Field Add"), |_, _| {
        Arc::new(field::AddFieldProcessor)
    });
    catalog.register(field_binary("field.multiply", "Field Multiply"), |_, _| {
        Arc::new(field::MultiplyFieldProcessor)
    });
    catalog.register(field_binary("field.max", "Field Max"), |_, _| {
        Arc::new(field::MaxFieldProcessor)
    });
    catalog.register(field_blend(), |node, _| {
        Arc::new(field::BlendFieldProcessor::from_node(node))
    });
    catalog.register(field_length(), |_, _| Arc::new(field::LengthFieldProcessor));
    catalog.register(field_angle(), |_, _| Arc::new(field::AngleFieldProcessor));
    catalog.register(field_component(), |_, _| {
        Arc::new(field::ComponentFieldProcessor)
    });
    catalog.register(
        field_compose(FIELD_COMPOSE_VEC2, "Field Compose Vec2", 2),
        |_, _| Arc::new(field::ComposeFieldProcessor::new(2)),
    );
    catalog.register(
        field_compose(FIELD_COMPOSE_VEC3, "Field Compose Vec3", 3),
        |_, _| Arc::new(field::ComposeFieldProcessor::new(3)),
    );
    catalog.register(
        field_compose(FIELD_COMPOSE_VEC4, "Field Compose Vec4", 4),
        |_, _| Arc::new(field::ComposeFieldProcessor::new(4)),
    );
    catalog.register(field_attribute(), |node, _| {
        Arc::new(field::AttributeFieldProcessor::from_node(node))
    });
    catalog.register(field_time(), |_, _| Arc::new(field::TimeFieldProcessor));
    catalog.register(field_constant(), |_, _| {
        Arc::new(field::ConstantFieldProcessor)
    });
    catalog.register(field_apply(), |node, svc| match svc.fields {
        Some(fields) => Arc::new(field::GpuApplyFieldProcessor::new(fields.clone())),
        None => Arc::new(field::ApplyFieldProcessor::from_node(node)),
    });

    // --- Typography ---
    catalog.register(text_font(), |node, _| {
        Arc::new(text::FontProcessor::from_node(node))
    });
    catalog.register(text_layout(), |node, _| {
        Arc::new(text::LayoutProcessor::from_node(node))
    });
    catalog.register(text_to_path(), |node, _| {
        Arc::new(text::ToPathProcessor::from_node(node))
    });
    catalog.register(text_on_path(), |node, _| {
        Arc::new(text::OnPathProcessor::from_node(node))
    });

    // --- Internal / synthetic / legacy alias processors (not in Add Node menu) ---
    catalog.register_internal("comp.background", |node, _| {
        Arc::new(comp::CompBackgroundProcessor::from_node(node))
    });
    catalog.register_internal("comp.network", |node, _| {
        Arc::new(comp::CompNetworkProcessor::from_node(node))
    });
    catalog.register_internal("comp.transform", |node, svc| {
        Arc::new(comp::CompTransformGpuProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register_internal("comp.opacity", |node, svc| {
        Arc::new(comp::CompOpacityGpuProcessor::new(
            svc.ctx.clone(),
            svc.shaders,
            svc.pool.clone(),
            node,
        ))
    });
    catalog.register_prefix(
        "comp.matte.",
        Arc::new(|node, svc| {
            comp::CompMatteGpuProcessor::from_node(
                svc.ctx.clone(),
                svc.shaders,
                svc.pool.clone(),
                node,
            )
            .map(|p| Arc::new(p) as _)
        }),
    );
    catalog.register_prefix(
        "comp.merge.",
        Arc::new(|node, svc| {
            Some(Arc::new(comp::CompMergeGpuProcessor::new(
                svc.ctx.clone(),
                svc.shaders,
                svc.pool.clone(),
                node,
            )))
        }),
    );
    catalog.register_internal("net.in", |node, _| {
        Arc::new(net::NetInProcessor::from_node(node))
    });
    catalog.register_internal("net.out", |node, _| {
        Arc::new(net::NetOutProcessor::from_node(node))
    });
}

/// Build a [`ProcessorRegistry`] containing all built-in node factories.
pub fn builtin_processor_registry() -> ProcessorRegistry {
    builtin_catalog().processors().clone()
}

fn geometry_input(name: &str) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![DataTypeId::GEOMETRY],
        is_param: false,
        is_variadic: false,
    }
}

fn geometry_output() -> OutputPort {
    OutputPort {
        name: "output".into(),
        data_type: DataTypeId::GEOMETRY,
    }
}

fn field_input(name: &str) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![DataTypeId::FIELD],
        is_param: false,
        is_variadic: false,
    }
}

fn field_output() -> OutputPort {
    OutputPort {
        name: "field".into(),
        data_type: DataTypeId::FIELD,
    }
}

fn string_parameter(key: &str, value: &str) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::String(value.into()),
    }
}

/// A structural transfer-curve parameter. Edited through the curve editor,
/// never as text — the string form it replaced is upgraded on load
/// (`.ravprj` v5 → v6).
fn curve_parameter(key: &str, value: CurveParam) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Curve(value),
    }
}

/// A structural colour-ramp parameter. Edited through the gradient editor,
/// never as text, for the same reason a curve is not a string.
fn ramp_parameter(key: &str, value: RampParam) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Ramp(value),
    }
}

fn float_parameter(key: &str, value: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Float(value),
    }
}

fn int_parameter(key: &str, value: i32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Int(value),
    }
}

/// A 2-component vector parameter. Geometric vectors are declared as one
/// `Channel2` rather than a `_x` / `_y` pair of Floats so Properties renders
/// one Vector row, one parameter port carries the whole value (VEC2), and
/// `ParamRole` has a single parameter to attach a meaning to.
fn channel2_parameter(key: &str, x: f32, y: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::vec2(x, y),
    }
}

/// A 3-component vector parameter. Parameters that gain a Z component with
/// 3D support are declared `Channel3` from the start so `.ravprj` migration
/// runs once instead of twice (`M6-expression/3d-scene.md` unit 1a).
fn channel3_parameter(key: &str, x: f32, y: f32, z: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::vec3(x, y, z),
    }
}

/// A colour parameter. Declared `Channel4` so Properties draws a colour
/// swatch and the `.ravprj` migration tells a colour from a `VEC4`
/// (`docs/dev/add-node.md`).
fn color_parameter(key: &str, rgba: [f32; 4]) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Channel4(rgba.map(AnimationChannel::constant)),
    }
}

/// Domains the style nodes can write their per-element attributes on. Detail
/// is absent on purpose: `rasterize` resolves `fill` / `stroke_width` /
/// `stroke_color` per primitive and per instance, so a Detail column would be
/// written and never read.
/// Domains `style.fill` / `style.stroke` can write to.
///
/// **`point` is deliberately absent.** `rasterize` reads a path's style from
/// the Primitive domain and an instance's from the Instance domain; nothing
/// reads `fill` or `stroke_width` from a point. Offering the domain anyway
/// would put a third "succeeds and changes nothing" trap next to the two this
/// codebase already paid for — the `stroke_align` attribute that unit 1 of
/// `M6-expression/style-attributes.md` declined to declare until it worked, and the
/// `attribute.set(domain = "primitive")` that silently wrote to points.
///
/// Per-point colour is `attribute.set` / `field.apply` writing `Cd`, which
/// loose points do render. Per-point styling *of a path* needs vertex
/// interpolation in the rasterizer — `M6-expression/path-shading.md`.
pub const STYLE_DOMAINS: [&str; 2] = ["primitive", "instance"];

/// Attribute domains supported by the general-purpose attribute nodes. Unlike
/// the style nodes, `attribute.set` writes ordinary attributes, so all four
/// geometry domains are meaningful here.
pub const ATTRIBUTE_DOMAINS: [&str; 4] = ["point", "primitive", "instance", "detail"];

/// Aggregation modes supported by `attribute.promote`.
pub const ATTRIBUTE_AGGREGATES: [&str; 3] = ["average", "max", "first"];

/// Shapes supported by `field.falloff`.
pub const FALLOFF_SHAPES: [&str; 2] = ["sphere", "linear"];

/// Stroke end shapes `style.stroke` can select, ordered to match the `cap`
/// attribute codes (`geometry::names::CAP_*`).
pub const STROKE_CAPS: [&str; 3] = ["butt", "round", "square"];

/// Stroke corner shapes `style.stroke` can select, ordered to match the `join`
/// attribute codes (`geometry::names::JOIN_*`).
pub const STROKE_JOINS: [&str; 3] = ["miter", "round", "bevel"];

/// Stroke alignments `style.stroke` can select, ordered to match the
/// `stroke_align` attribute codes (`geometry::names::STROKE_ALIGN_*`).
pub const STROKE_ALIGNS: [&str; 3] = ["center", "inside", "outside"];

/// `value` is one parameter whose arity follows `type` (`f32` → `Channel`,
/// `vec2` → `Channel2`, …, `color` → `Channel4`), not a `value` / `value_y` /
/// `value_z` / `value_w` family. Editing `type` reshapes it through
/// [`dependent_param_updates`]; `.ravprj` v4 files are folded on load. The
/// `i32` / `bool` / `string` types read their own parameters and leave `value`
/// as an inert 1-component channel.
fn attribute_set() -> NodeTemplate {
    NodeTemplate::new("attribute.set", "Attribute Set", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("domain", "point"))
        .with_param_options("domain", ATTRIBUTE_DOMAINS)
        .with_param(string_parameter("name", "value"))
        .with_param(string_parameter("type", ATTRIBUTE_SET_DEFAULT_TYPE))
        .with_param_options("type", ATTRIBUTE_SET_TYPES)
        .with_param(Parameter {
            key: "value".into(),
            value: ParameterValue::Channel(AnimationChannel::constant(0.0)),
        })
        .with_param(int_parameter("int_value", 0))
        .with_param(Parameter {
            key: "bool_value".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param(string_parameter("string_value", ""))
        // Empty writes every element; otherwise a Bool column of `domain`.
        .with_param(string_parameter("group", ""))
        // `value` is the same `Channel4` for `color` and for `vec4`; only the
        // first is a colour, so the declaration reads `type`.
        .with_color_param_when("value", "type", "color")
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("int_value", -1e9..=1e9, -100.0..=100.0)
        // `type` decides which of the four value rows is read, so the choice
        // of attribute and the value written to it are two separate steps.
        .with_param_group("target", ["domain", "name", "type"])
        .with_param_group(
            "value",
            ["value", "int_value", "bool_value", "string_value"],
        )
        .with_param_group("scope", ["group"])
}

/// Writes the fill attributes (`fill`, `Cd`) onto the chosen domain.
///
/// Style nodes do not rasterize: the picture is still made by `rasterize`
/// alone, which resolves these attributes per element (attribute > its own
/// parameter > default). That is what lets `field.apply` modulate the look
/// between here and there.
fn style_fill() -> NodeTemplate {
    NodeTemplate::new("style.fill", "Style Fill", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(Parameter {
            key: "enabled".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
        .with_param(string_parameter("domain", "primitive"))
        .with_param_options("domain", STYLE_DOMAINS)
        .with_param(string_parameter("group", ""))
}

/// Writes the stroke attributes (`stroke_width`, `stroke_color`) onto the
/// chosen domain. See [`style_fill`] for why this does not draw anything.
fn style_stroke() -> NodeTemplate {
    NodeTemplate::new("style.stroke", "Style Stroke", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(float_parameter("width", 1.0))
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
        .with_param(string_parameter("domain", "primitive"))
        .with_param_options("domain", STYLE_DOMAINS)
        .with_param(string_parameter("group", ""))
        // Cap and join are Detail: one value for the whole geometry, because a
        // per-element corner shape would grow the GPU instance buffer for a
        // need nobody has. `group` and `domain` do not apply to them.
        .with_param(string_parameter("cap", STROKE_CAPS[1]))
        .with_param_options("cap", STROKE_CAPS)
        .with_param(string_parameter("join", STROKE_JOINS[1]))
        .with_param_options("join", STROKE_JOINS)
        // Unlike cap and join, the alignment is per element (Primitive), so it
        // answers to `group`. Only a closed path has an inside.
        .with_param(string_parameter("stroke_align", STROKE_ALIGNS[0]))
        .with_param_options("stroke_align", STROKE_ALIGNS)
        .with_param_range("width", 0.0..=1000.0, 0.0..=20.0)
        // Cap and join are Detail — one value for the whole geometry — while
        // width and colour are per-element, so they answer to `domain` and
        // `group` and the corner shape does not.
        .with_param_group("stroke", ["width", "color", "stroke_align"])
        .with_param_group("target", ["domain", "group"])
        .with_param_group("corner", ["cap", "join"])
}

/// Writes the Detail dash attributes. Separate from `style.stroke` because a
/// dash is the one stroke property that costs the rasterizer its GPU path
/// (`M6-expression/style-attributes.md` unit 3), so it should be visible in the graph
/// that a dash was asked for.
fn style_dash() -> NodeTemplate {
    NodeTemplate::new("style.dash", "Style Dash", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("pattern", ""))
        .with_param(float_parameter("offset", 0.0))
        .with_param_range("offset", -1e6..=1e6, -100.0..=100.0)
}

/// `attribute.delete`: drops one attribute column.
///
/// The mirror of [`attribute_set`], and what lets a modulation graph write a
/// scratch column (`stagger_t` and friends) and keep it out of everything
/// downstream. Deleting `P` from the point or instance domain is refused by
/// the op, because both domains are validated on having one.
fn attribute_delete() -> NodeTemplate {
    NodeTemplate::new(
        "attribute.delete",
        "Attribute Delete",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("geometry"))
    .with_output(geometry_output())
    .with_param(string_parameter("domain", "point"))
    .with_param_options("domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("name", "value"))
}

fn attribute_promote() -> NodeTemplate {
    NodeTemplate::new(
        "attribute.promote",
        "Attribute Promote",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("geometry"))
    .with_output(geometry_output())
    .with_param(string_parameter("source_domain", "point"))
    .with_param_options("source_domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("target_domain", "detail"))
    .with_param_options("target_domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("name", "value"))
    .with_param(string_parameter("aggregate", "average"))
    .with_param_options("aggregate", ATTRIBUTE_AGGREGATES)
    // Empty aggregates every source element; otherwise a Bool column of
    // `source_domain` that narrows which of them contribute.
    .with_param(string_parameter("group", ""))
}

fn attribute_transfer() -> NodeTemplate {
    NodeTemplate::new(
        "attribute.transfer",
        "Attribute Transfer",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("target"))
    .with_input(geometry_input("source"))
    .with_output(geometry_output())
    .with_param(string_parameter("target_domain", "point"))
    .with_param_options("target_domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("source_domain", "point"))
    .with_param_options("source_domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("name", "value"))
    .with_param(string_parameter("mode", "nearest"))
}

fn attribute_path_sample() -> NodeTemplate {
    NodeTemplate::new(
        "attribute.path_sample",
        "Path Sample",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("path"))
    .with_output(geometry_output())
    .with_param(float_parameter("distance", 0.0))
    .with_param_range("distance", 0.0..=1e6, 0.0..=1000.0)
}

/// `attribute.curveu`: write the path parameter `u` on every point.
///
/// The companion of `attribute.path_sample`, which reads *one* place on a
/// path; this one labels every point with where it sits, which is what
/// `field.attribute("u")` needs to drive anything along the path.
fn attribute_curveu() -> NodeTemplate {
    NodeTemplate::new("attribute.curveu", "Curve U", NodeCategory::Geometry)
        .with_input(geometry_input("path"))
        .with_output(geometry_output())
        .with_param(string_parameter("mode", "by_arc_length"))
        .with_param_options("mode", ["by_arc_length", "by_vertex_order"])
}

/// The `noise_type` dropdown options shared by `generate.noise`, `field.noise`,
/// and `field.curl_noise` (`OVERHAUL-2-02`).
pub const NOISE_TYPES: [&str; 5] = ravel_core::geometry::NoiseType::ALL_NAMES;

fn field_noise() -> NodeTemplate {
    NodeTemplate::new("field.noise", "Noise Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("noise_type", "perlin"))
        .with_param(float_parameter("scale", 100.0))
        .with_param(float_parameter("evolution", 0.0))
        .with_param(int_parameter("octaves", 3))
        .with_param(float_parameter("roughness", 0.5))
        .with_param(float_parameter("lacunarity", 2.0))
        .with_param(channel2_parameter("offset", 0.0, 0.0))
        .with_param(int_parameter("seed", 0))
        .with_param_options("noise_type", NOISE_TYPES)
        .with_param_group(
            "pattern",
            ["noise_type", "scale", "evolution", "offset", "seed"],
        )
        .with_param_group("fractal", ["octaves", "roughness", "lacunarity"])
        .with_param_range("scale", 0.001..=100_000.0, 1.0..=500.0)
        .with_param_range("evolution", -1e6..=1e6, 0.0..=10.0)
        .with_param_range("octaves", 1.0..=8.0, 1.0..=8.0)
        .with_param_range("roughness", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("lacunarity", 1.0..=4.0, 1.0..=4.0)
        .with_param_range("offset", -1e6..=1e6, -500.0..=500.0)
        .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
}

fn field_direction_to() -> NodeTemplate {
    NodeTemplate::new(
        "field.direction_to",
        "Direction To Field",
        NodeCategory::Field,
    )
    .with_input(geometry_input("target_geometry"))
    .with_output(field_output())
    .with_param(channel2_parameter("target", 0.0, 0.0))
    .with_param_range("target", -1e9..=1e9, -10_000.0..=10_000.0)
}

fn field_curl_noise() -> NodeTemplate {
    NodeTemplate::new("field.curl_noise", "Curl Noise Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("noise_type", "perlin"))
        .with_param(float_parameter("scale", 100.0))
        .with_param(float_parameter("evolution", 0.0))
        .with_param(int_parameter("octaves", 3))
        .with_param(float_parameter("roughness", 0.5))
        .with_param(float_parameter("lacunarity", 2.0))
        .with_param(channel2_parameter("offset", 0.0, 0.0))
        .with_param(int_parameter("seed", 0))
        .with_param(float_parameter("step", 0.01))
        .with_param_options("noise_type", NOISE_TYPES)
        .with_param_group(
            "pattern",
            ["noise_type", "scale", "evolution", "offset", "seed"],
        )
        .with_param_group("fractal", ["octaves", "roughness", "lacunarity"])
        .with_param_group("curl", ["step"])
        .with_param_range("scale", 0.001..=100_000.0, 1.0..=500.0)
        .with_param_range("evolution", -1e6..=1e6, 0.0..=10.0)
        .with_param_range("octaves", 1.0..=8.0, 1.0..=8.0)
        .with_param_range("roughness", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("lacunarity", 1.0..=4.0, 1.0..=4.0)
        .with_param_range("offset", -1e6..=1e6, -500.0..=500.0)
        .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_range("step", 1e-5..=100.0, 0.001..=1.0)
}

fn field_gradient() -> NodeTemplate {
    NodeTemplate::new("field.gradient", "Gradient Field", NodeCategory::Field)
        .with_input(field_input("field"))
        .with_output(field_output())
        .with_param(float_parameter("step", 0.01))
        .with_param_range("step", 1e-5..=100.0, 0.001..=1.0)
}

fn field_radial() -> NodeTemplate {
    NodeTemplate::new("field.radial", "Radial Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(string_parameter("mode", "radial"))
        .with_param_options("mode", ["radial", "tangent"])
        .with_param_range("center", -1e9..=1e9, -10_000.0..=10_000.0)
}

fn field_falloff() -> NodeTemplate {
    NodeTemplate::new("field.falloff", "Falloff Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("shape", "sphere"))
        .with_param_options("shape", FALLOFF_SHAPES)
        .with_param(channel3_parameter("center", 0.0, 0.0, 0.0))
        .with_param(float_parameter("inner_radius", 0.0))
        .with_param(float_parameter("outer_radius", 1.0))
        .with_param(channel3_parameter("direction", 1.0, 0.0, 0.0))
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("inner_radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("outer_radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("direction", -1.0..=1.0, -1.0..=1.0)
}

fn field_curve_remap() -> NodeTemplate {
    NodeTemplate::new(
        "field.curve_remap",
        "Curve Remap Field",
        NodeCategory::Field,
    )
    .with_input(field_input("field"))
    .with_output(field_output())
    // The control points were a comma-separated string until `.ravprj` v6;
    // `Document::upgrade_curve_params` converts stored ones on load.
    .with_param(curve_parameter("points", CurveParam::identity()))
}

/// `field.ramp`: a scalar field read through a colour ramp.
///
/// The only field that turns a number into a hue: `in_min` / `in_max`
/// normalize the input onto the ramp's `0..=1` domain, and the result drops
/// straight into `field.apply`'s Color targets (`Cd`, `stroke_color`).
fn field_ramp() -> NodeTemplate {
    NodeTemplate::new("field.ramp", "Ramp Field", NodeCategory::Field)
        .with_input(field_input("field"))
        .with_output(field_output())
        .with_param(ramp_parameter("stops", RampParam::default()))
        .with_param(float_parameter("in_min", 0.0))
        .with_param(float_parameter("in_max", 1.0))
        .with_param_range("in_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_max", -1e9..=1e9, -10.0..=10.0)
}

fn field_expression() -> NodeTemplate {
    NodeTemplate::new("field.expression", "Expression Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("expression", ""))
        .with_param(float_parameter("default", 0.0))
        .with_param_range("default", -1e9..=1e9, -10.0..=10.0)
}

fn field_binary(type_key: &str, label: &str) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Field)
        .with_input(field_input("left"))
        .with_input(field_input("right"))
        .with_output(field_output())
}

fn field_blend() -> NodeTemplate {
    field_binary("field.blend", "Field Blend")
        .with_param(float_parameter("amount", 0.5))
        .with_param_range("amount", 0.0..=1.0, 0.0..=1.0)
}

/// Single-component selectors offered by `field.attribute` and
/// `field.component`, which double as the input port names of
/// `field.compose`.
pub const FIELD_COMPONENTS: [&str; 4] = ["x", "y", "z", "w"];

/// `type_key` of the 2-component `field.compose` template.
pub const FIELD_COMPOSE_VEC2: &str = "field.compose.vec2";
/// `type_key` of the 3-component `field.compose` template.
pub const FIELD_COMPOSE_VEC3: &str = "field.compose.vec3";
/// `type_key` of the 4-component `field.compose` template.
pub const FIELD_COMPOSE_VEC4: &str = "field.compose.vec4";

/// `field.length`: a vector field's magnitude, as a scalar field.
///
/// One `type_key` covers every arity. Unlike the value-domain
/// `vector.normalize`, arity cannot be read off a port here — every field
/// wire is `FIELD` whatever the field samples to — so the only reason to
/// split would be the *number of ports*, and this node has one of each.
fn field_length() -> NodeTemplate {
    NodeTemplate::new("field.length", "Field Length", NodeCategory::Field)
        .with_input(field_input("field"))
        .with_output(field_output())
}

/// `field.angle`: the direction of a vector field as radians, `atan2(y, x)`.
///
/// The bridge from a direction field to `rot`, which is an F32 and cannot
/// take a vector (`M6-expression/vector-field.md`: no implicit conversion, an explicit
/// node instead).
fn field_angle() -> NodeTemplate {
    NodeTemplate::new("field.angle", "Field Angle", NodeCategory::Field)
        .with_input(field_input("field"))
        .with_output(field_output())
}

/// `field.component`: one component of a vector field, as a scalar field.
fn field_component() -> NodeTemplate {
    NodeTemplate::new("field.component", "Field Component", NodeCategory::Field)
        .with_input(field_input("field"))
        .with_output(field_output())
        .with_param(string_parameter("component", "x"))
        .with_param_options("component", FIELD_COMPONENTS)
}

/// One arity of `field.compose`: scalar fields in, a vector field out.
///
/// Arity is a separate `type_key` because the **number of input ports**
/// follows it and port lists live on the node instance — the same reason
/// `vector.split` splits, only on the input side. The output port is `FIELD`
/// either way, so nothing about the wire type forces the split.
fn field_compose(type_key: &str, label: &str, components: usize) -> NodeTemplate {
    let mut template =
        NodeTemplate::new(type_key, label, NodeCategory::Field).with_output(field_output());
    for key in &FIELD_COMPONENTS[..components] {
        template = template.with_input(field_input(key));
    }
    template
}

fn field_attribute() -> NodeTemplate {
    NodeTemplate::new("field.attribute", "Attribute Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("name", "index"))
        .with_param(string_parameter("component", "x"))
        .with_param_options("component", FIELD_COMPONENTS)
        .with_param(Parameter {
            key: "normalize".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param(float_parameter("default", 0.0))
        .with_param_range("default", -1e9..=1e9, -10.0..=10.0)
}

/// Readings of the evaluation clock offered by `field.time`.
/// Mirrors [`ravel_core::geometry::TimeMode`].
pub const FIELD_TIME_MODES: [&str; 3] = ["frame", "seconds", "normalized"];

/// `field.time`: the evaluation clock as a field.
///
/// The driving source that makes modulation animate. `duration` is read by
/// the `normalized` mode alone — a field is handed the frame being evaluated,
/// never the length of the timeline it belongs to, so the span to normalize
/// against is stated here (300 frames, the fallback composition duration).
fn field_time() -> NodeTemplate {
    NodeTemplate::new("field.time", "Time Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(string_parameter("mode", "seconds"))
        .with_param_options("mode", FIELD_TIME_MODES)
        .with_param(float_parameter("duration", 300.0))
        .with_param(float_parameter("scale", 1.0))
        .with_param(float_parameter("offset", 0.0))
        .with_param_range("duration", 0.0..=1e9, 1.0..=1000.0)
        .with_param_range("scale", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("offset", -1e9..=1e9, -10.0..=10.0)
}

/// `field.constant`: the same scalar everywhere.
///
/// How a field graph writes a subtraction or a division: there is no
/// `field.subtract`, only `field.multiply` against this. The default is the
/// multiplicative identity — `0.0` is already what an unconnected `FIELD`
/// port answers, so a constant node defaulting to it would be a no-op.
fn field_constant() -> NodeTemplate {
    NodeTemplate::new("field.constant", "Constant Field", NodeCategory::Field)
        .with_output(field_output())
        .with_param(float_parameter("value", 1.0))
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
}

/// Domains `field.apply` samples. `primitive` is absent on purpose: the
/// processor maps anything but `instance` / `detail` to `point`, so offering
/// it would write to points.
pub const FIELD_APPLY_DOMAINS: [&str; 3] = ["point", "instance", "detail"];

/// How `field.apply` combines a sampled value with the existing one.
/// Mirrors [`ravel_core::geometry::CombineMode`].
pub const FIELD_COMBINE_MODES: [&str; 5] = ["set", "add", "multiply", "min", "max"];

fn field_apply() -> NodeTemplate {
    NodeTemplate::new("field.apply", "Apply Field", NodeCategory::Field)
        .with_input(geometry_input("geometry"))
        .with_input(field_input("field"))
        .with_output(geometry_output())
        .with_param(string_parameter("domain", "point"))
        .with_param_options("domain", FIELD_APPLY_DOMAINS)
        .with_param(string_parameter("target", "value"))
        .with_param(float_parameter("amount", 1.0))
        .with_param_range("amount", -10.0..=10.0, 0.0..=1.0)
        .with_param(string_parameter("combine", "set"))
        .with_param_options("combine", FIELD_COMBINE_MODES)
        // Empty selects every component; "xy" / "rgb" / "a" narrow it.
        .with_param(string_parameter("components", ""))
        // Empty affects every element; otherwise the name of a Bool attribute.
        .with_param(string_parameter("group", ""))
        // On by default: a target the geometry does not carry yet is created
        // with the reserved attribute's declared type and default rather than
        // failing (`stroke_color` / `stroke_width` start out absent).
        .with_param(Parameter {
            key: "create_if_missing".into(),
            value: ParameterValue::Bool(true),
        })
        // Which attribute is written, how the field's value is folded into it,
        // and which elements are reached are three separate questions.
        .with_param_group("target", ["domain", "target"])
        .with_param_group("blend", ["amount", "combine", "components"])
        .with_param_group("scope", ["group", "create_if_missing"])
}

fn rasterize() -> NodeTemplate {
    NodeTemplate::new("image.rasterize", "Rasterize", NodeCategory::Image)
        .with_input(InputPort {
            name: "geometry".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        // Pre-exposed parameter port: the evaluator overlays a connected
        // color onto the `color` parameter (attribute > pin > parameter,
        // REQ-LAYER-008 — the priority rule this node pioneered, now served
        // by the general parameter-port mechanism).
        .with_input(InputPort {
            name: "color".into(),
            accepted_types: vec![DataTypeId::COLOR],
            is_param: true,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(Parameter {
            key: "fill".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "stroke_width".into(),
            value: ParameterValue::Float(0.0),
        })
        // Element color priority: Cd/alpha attributes > `color` pin > this
        // parameter (REQ-LAYER-008).
        .with_param(Parameter {
            key: "color".into(),
            value: ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        })
        .with_color_param("color")
        .with_param_range("stroke_width", 0.0..=1000.0, 0.0..=20.0)
}

fn constant() -> NodeTemplate {
    NodeTemplate::new("value.constant", "Constant", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "value".into(),
            data_type: DataTypeId::SCALAR,
        })
        .with_param(Parameter {
            key: "value".into(),
            value: ParameterValue::Float(0.0),
        })
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
}

/// `type_key` of the 2-component vector constant template.
pub const CONSTANT_VEC2: &str = "value.vec2";
/// `type_key` of the 3-component vector constant template.
pub const CONSTANT_VEC3: &str = "value.vec3";
/// `type_key` of the 4-component vector constant template.
pub const CONSTANT_VEC4: &str = "value.vec4";

/// One animatable vector constant. The arity is part of the type key because
/// the output port type is stored on each node instance.
fn constant_vector(
    type_key: &str,
    label: &str,
    data_type: DataTypeId,
    value: ParameterValue,
) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Utility)
        .with_output(OutputPort {
            name: "value".into(),
            data_type,
        })
        .with_param(Parameter {
            key: "value".into(),
            value,
        })
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
}

/// One arity of `vector.construct`: Scalar components in, one vector out.
///
/// Arity is a separate `type_key` rather than a `type` parameter because port
/// types are stored on the node instance, so switching arity in place would
/// have to retype the output port and reconcile its edges. That machinery
/// belongs to network-interface editing; the vector constant nodes split by
/// arity for the same reason.
fn vector_construct(
    type_key: &str,
    label: &str,
    data_type: DataTypeId,
    components: usize,
) -> NodeTemplate {
    let mut template =
        NodeTemplate::new(type_key, label, NodeCategory::Utility).with_output(OutputPort {
            name: "vector".into(),
            data_type,
        });
    // Components are Float parameters with no fixed input ports, like
    // `math.scalar`: editable in Properties while unconnected and drivable
    // through an exposed parameter port once connected.
    for key in &VECTOR_COMPONENT_KEYS[..components] {
        template = template
            .with_param(float_parameter(key, 0.0))
            .with_param_range(*key, -1e9..=1e9, -10.0..=10.0);
    }
    template
}

/// `type_key` of the 2-component `vector.split` template.
pub const VECTOR_SPLIT_VEC2: &str = "vector.split.vec2";
/// `type_key` of the 3-component `vector.split` template.
pub const VECTOR_SPLIT_VEC3: &str = "vector.split.vec3";
/// `type_key` of the 4-component `vector.split` template.
pub const VECTOR_SPLIT_VEC4: &str = "vector.split.vec4";

/// An input port that accepts exactly one value-domain vector arity.
fn vector_input(name: &str, data_type: DataTypeId) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![data_type],
        is_param: false,
        is_variadic: false,
    }
}

/// An input port that accepts any value-domain vector arity. Used where the
/// output type does not depend on the input arity (`vector.length`) or where
/// the node reports a mismatch itself (`vector.dot`, `vector.swizzle`).
fn any_vector_input(name: &str) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4],
        is_param: false,
        is_variadic: false,
    }
}

/// One arity of `vector.split`: one vector in, its components out as
/// separate Scalar ports (a multi-output node, so its value is a
/// [`ravel_core::types::PortRecord`] in port order).
///
/// Arity is a separate `type_key` for the same reason as `vector.construct`,
/// only more so: here the *number of output ports* follows the arity, and
/// port lists live on the node instance. Changing arity in place would have
/// to add or remove output ports and re-index the edges behind them
/// (`Graph::insert_output_port` / `remove_output_port`), which is
/// network-interface editing, not a parameter edit.
fn vector_split(
    type_key: &str,
    label: &str,
    data_type: DataTypeId,
    components: usize,
) -> NodeTemplate {
    let mut template = NodeTemplate::new(type_key, label, NodeCategory::Utility)
        .with_input(vector_input("vector", data_type));
    for key in &VECTOR_COMPONENT_KEYS[..components] {
        template = template.with_output(OutputPort {
            name: (*key).into(),
            data_type: DataTypeId::SCALAR,
        });
    }
    template
}

/// `type_key` of the 2-component `vector.swizzle` template.
pub const VECTOR_SWIZZLE_VEC2: &str = "vector.swizzle.vec2";
/// `type_key` of the 3-component `vector.swizzle` template.
pub const VECTOR_SWIZZLE_VEC3: &str = "vector.swizzle.vec3";
/// `type_key` of the 4-component `vector.swizzle` template.
pub const VECTOR_SWIZZLE_VEC4: &str = "vector.swizzle.vec4";

/// Parameter key of the `vector.swizzle` component pattern.
pub const VECTOR_SWIZZLE_PATTERN: &str = "pattern";

/// One *output* arity of `vector.swizzle`: any vector in, a reordered vector
/// of this template's arity out.
///
/// The pattern is a free string (`"xy"`, `"zyx"`, `"xxx"`), so its length
/// would otherwise decide the output type — but the output port's type lives
/// on the node instance, so the arity has to be fixed by the `type_key` and
/// the pattern has to match it. The input accepts every arity because the
/// *input* type is not what the port declaration pins down; a pattern naming
/// a component the wired vector does not have is an evaluation error.
fn vector_swizzle(
    type_key: &str,
    label: &str,
    data_type: DataTypeId,
    components: usize,
) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Utility)
        .with_input(any_vector_input("vector"))
        .with_output(OutputPort {
            name: "vector".into(),
            data_type,
        })
        .with_param(string_parameter(
            VECTOR_SWIZZLE_PATTERN,
            &VECTOR_COMPONENT_KEYS[..components].concat(),
        ))
}

/// `type_key` of the vector magnitude template.
pub const VECTOR_LENGTH: &str = "vector.length";
/// `type_key` of the 2-component `vector.normalize` template.
pub const VECTOR_NORMALIZE_VEC2: &str = "vector.normalize.vec2";
/// `type_key` of the 3-component `vector.normalize` template.
pub const VECTOR_NORMALIZE_VEC3: &str = "vector.normalize.vec3";
/// `type_key` of the 4-component `vector.normalize` template.
pub const VECTOR_NORMALIZE_VEC4: &str = "vector.normalize.vec4";
/// `type_key` of the dot-product template.
pub const VECTOR_DOT: &str = "vector.dot";
/// `type_key` of the 2D cross-product template (a scalar).
pub const VECTOR_CROSS_VEC2: &str = "vector.cross.vec2";
/// `type_key` of the 3D cross-product template (a vector).
pub const VECTOR_CROSS_VEC3: &str = "vector.cross.vec3";

/// `vector.length`: magnitude of a vector of any arity.
///
/// One `type_key` covers every arity because the output is a Scalar whatever
/// goes in — the arity split the other vector nodes need exists only where
/// the *output* port type follows the input.
fn vector_length() -> NodeTemplate {
    NodeTemplate::new(VECTOR_LENGTH, "Vector Length", NodeCategory::Utility)
        .with_input(any_vector_input("vector"))
        .with_output(OutputPort {
            name: "length".into(),
            data_type: DataTypeId::SCALAR,
        })
}

/// One arity of `vector.normalize`: the input scaled to unit length.
///
/// The output arity is the input arity, so the port declares exactly one type
/// and the node editor offers no mismatched connection. The processor still
/// reports one, because `Graph::add_edge` itself does not type-check.
fn vector_normalize(type_key: &str, label: &str, data_type: DataTypeId) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Utility)
        .with_input(vector_input("vector", data_type))
        .with_output(OutputPort {
            name: "vector".into(),
            data_type,
        })
}

/// `vector.dot`: the dot product of two vectors of the same arity.
///
/// Both inputs accept every arity — the output is a Scalar regardless — so
/// mixing arities is a connection the editor allows, and the processor
/// reports it when the node evaluates.
fn vector_dot() -> NodeTemplate {
    NodeTemplate::new(VECTOR_DOT, "Vector Dot", NodeCategory::Utility)
        .with_input(any_vector_input("a"))
        .with_input(any_vector_input("b"))
        .with_output(OutputPort {
            name: "dot".into(),
            data_type: DataTypeId::SCALAR,
        })
}

/// One arity of `vector.cross`. The output type differs per arity — the 2D
/// cross product is the scalar `ax·by - ay·bx`, the 3D one a vector — so the
/// two are separate templates rather than one polymorphic node, and there is
/// no 4-component cross product to declare.
fn vector_cross(
    type_key: &str,
    label: &str,
    data_type: DataTypeId,
    output: &str,
    output_type: DataTypeId,
) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Utility)
        .with_input(vector_input("a", data_type))
        .with_input(vector_input("b", data_type))
        .with_output(OutputPort {
            name: output.into(),
            data_type: output_type,
        })
}

fn media() -> NodeTemplate {
    NodeTemplate::new("image.media", "Media", NodeCategory::Image)
        .with_output(OutputPort {
            name: "frame".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(string_parameter("asset_id", ""))
}

fn subnet() -> NodeTemplate {
    // Pins are dynamic: the inner net.in / net.out definitions become the
    // node's ports (REQ-LAYER-003), so the template declares none.
    // `NodeTemplate::create_node` builds that inner pair and derives the pins
    // from it — a subnet is the one node whose interface the template cannot
    // state.
    NodeTemplate::new(
        ravel_core::network::SUBNET_TYPE_KEY,
        "Subnet",
        NodeCategory::Utility,
    )
}

fn layer_ref() -> NodeTemplate {
    NodeTemplate::new("layer.ref", "Layer Ref", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        // Target layer within the same composition (REQ-LAYER-005), held as
        // the decimal `LayerId` so the `.ravprj` upgrade is one type change.
        // A string rather than an int because what the user picks is a
        // sibling layer, not a number: candidates need labels, and only
        // `PropertyField::Enum` — a string row — can carry them. `""` is
        // "no target", the spelling `ParameterValue::identifier` already
        // reads as `Identifier::Unset`.
        .with_param(string_parameter("layer", ""))
        // The port the target layer exposes, so the candidates come from that
        // layer's `net.out` and the output type follows the one picked
        // (`dependent_port_updates`). `"frame"` is a real port — every layer
        // network has it — and not a stand-in for "unset".
        .with_param(string_parameter("port", "frame"))
        .with_contextual_param_options("layer", ContextualKind::SiblingLayer)
        .with_contextual_param_options("port", ContextualKind::LayerOutputPort)
}

/// The output ports `layer.info` can grow, in the order an editor should
/// offer them. Name and type together, because picking a candidate picks
/// both.
///
/// **Local and world are separate ports on purpose.** One `position` that
/// silently folded in the parent chain would make "is parenting applied here"
/// a property of nothing visible — the same value would mean two different
/// things depending on a shell field the network cannot see.
///
/// `world_scale` and `world_rotation` read the composed matrix's basis — the
/// length of each basis vector and the angle of the first — rather than
/// factorising it. Under a non-uniform scale above a rotation the matrix
/// shears and is not any rotation-times-scale, so the two do not compose back
/// into it; `world_position` is a point and stays exact. The processor's
/// `world` documents the whole rule.
fn layer_info_port_options() -> Vec<OutputPort> {
    [
        ("name", DataTypeId::PLAIN_TEXT),
        ("index", DataTypeId::SCALAR),
        ("start_frame", DataTypeId::SCALAR),
        ("in_frame", DataTypeId::SCALAR),
        ("out_frame", DataTypeId::SCALAR),
        ("duration", DataTypeId::SCALAR),
        ("size", DataTypeId::VEC2),
        ("local_t", DataTypeId::SCALAR),
        ("local_f", DataTypeId::SCALAR),
        ("position", DataTypeId::VEC2),
        ("scale", DataTypeId::VEC2),
        ("anchor", DataTypeId::VEC2),
        ("rotation", DataTypeId::SCALAR),
        ("opacity", DataTypeId::SCALAR),
        ("world_position", DataTypeId::VEC2),
        ("world_scale", DataTypeId::VEC2),
        ("world_rotation", DataTypeId::SCALAR),
    ]
    .into_iter()
    .map(|(name, data_type)| OutputPort {
        name: name.into(),
        data_type,
    })
    .collect()
}

/// `layer.info`: reads a layer's **shell** — placement, size, transform,
/// opacity — without evaluating its network (REQ-LAYER-002/005).
///
/// The counterpart of `layer.ref`, which reads a layer's network *output*.
/// Because this one pulls nothing, it cannot form an evaluation cycle and it
/// can name its own layer: `-1`, the default, is "the layer this network
/// belongs to".
///
/// The outputs are picked from [`layer_info_port_options`] rather than fixed,
/// and the node starts with the three that answer most questions. Growing all
/// seventeen would make one node taller than the graph around it.
fn layer_info() -> NodeTemplate {
    let options = layer_info_port_options();
    let defaults = ["index", "size", "local_t"].map(|name| {
        options
            .iter()
            .find(|port| port.name == name)
            .expect("a default port is one of the candidates")
            .clone()
    });
    let mut template = NodeTemplate::new("layer.info", "Layer Info", NodeCategory::Utility)
        // `-1` is the owning layer; anything else is the decimal `LayerId`,
        // spelled as text for the same reason `layer.ref`'s is — what the
        // user picks is a layer, and only a string row can carry labels.
        .with_param(string_parameter("layer", "-1"))
        .with_contextual_param_options("layer", ContextualKind::CompLayer)
        .with_output_options(options);
    for port in defaults {
        template = template.with_output(port);
    }
    template
}

/// The output ports `comp.info` can grow, in the order an editor should
/// offer them. Name and type together, as [`layer_info_port_options`] does.
///
/// `comp_t` and `comp_f` are one instant in two forms, and they are not
/// interchangeable across compositions: the seconds are the authority and the
/// frame number is that instant divided by the **target's** frame rate. A
/// `FrameRate` is rational (30000/1001), so a frame number round-tripped
/// through a second composition loses the instant it came from.
fn comp_info_port_options() -> Vec<OutputPort> {
    [
        ("name", DataTypeId::PLAIN_TEXT),
        ("resolution", DataTypeId::VEC2),
        ("frame_rate", DataTypeId::SCALAR),
        ("duration_frames", DataTypeId::SCALAR),
        ("comp_t", DataTypeId::SCALAR),
        ("comp_f", DataTypeId::SCALAR),
        ("background", DataTypeId::COLOR),
        ("layer_count", DataTypeId::SCALAR),
    ]
    .into_iter()
    .map(|(name, data_type)| OutputPort {
        name: name.into(),
        data_type,
    })
    .collect()
}

/// `comp.info`: reads a **composition's** own fields — resolution, frame
/// rate, duration, background, layer count — without evaluating anything
/// (REQ-LAYER-002/005).
///
/// The composition-scale counterpart of `layer.info`, and like it a pure
/// `Document` read: it pulls no network, so naming another composition here
/// forms no cycle and needs none of `precomp`'s machinery. `-1`, the default,
/// is the composition the node's network belongs to.
///
/// The outputs are picked from [`comp_info_port_options`]; a new node starts
/// with the three that answer "how big, how fast, how far in".
fn comp_info() -> NodeTemplate {
    let options = comp_info_port_options();
    let defaults = ["resolution", "frame_rate", "comp_t"].map(|name| {
        options
            .iter()
            .find(|port| port.name == name)
            .expect("a default port is one of the candidates")
            .clone()
    });
    let mut template = NodeTemplate::new("comp.info", "Comp Info", NodeCategory::Utility)
        // `-1` is the owning composition; anything else is the decimal
        // `CompId`, spelled as text for the same reason `layer.info`'s target
        // is — what the user picks is a composition, and only a string row
        // can carry labels. There is no `ContextualKind` for it yet:
        // `contextual_options` resolves against one `Composition` and cannot
        // see the document's table, so the picker is unit 4's.
        .with_param(string_parameter("comp", "-1"))
        .with_output_options(options);
    for port in defaults {
        template = template.with_output(port);
    }
    template
}

fn constant_color() -> NodeTemplate {
    NodeTemplate::new("color.constant", "RGB Color", NodeCategory::Color)
        .with_output(OutputPort {
            name: "color".into(),
            data_type: DataTypeId::COLOR,
        })
        .with_param(Parameter {
            key: "color".into(),
            value: ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        })
        .with_color_param("color")
}

fn merge() -> NodeTemplate {
    NodeTemplate::new("image.merge", "Merge", NodeCategory::Image)
        .with_input(InputPort {
            name: "A".into(),
            accepted_types: vec![DataTypeId::FRAME_BUFFER],
            is_param: false,
            is_variadic: false,
        })
        .with_input(InputPort {
            name: "B".into(),
            accepted_types: vec![DataTypeId::FRAME_BUFFER],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(Parameter {
            key: "operation".into(),
            value: ParameterValue::String("over".into()),
        })
        .with_param_options("operation", ["over", "add", "multiply"])
        .with_param(Parameter {
            key: "mix".into(),
            value: ParameterValue::Float(1.0),
        })
        .with_param_range("mix", 0.0..=1.0, 0.0..=1.0)
}

/// Ops of `math.scalar`; binary ops read `a` and `b`, unary ops read `a`.
pub const MATH_SCALAR_OPS: [&str; 16] = [
    "add", "subtract", "multiply", "divide", "min", "max", "mod", "pow", "abs", "negate", "floor",
    "ceil", "round", "sqrt", "sin", "cos",
];

fn math_scalar() -> NodeTemplate {
    NodeTemplate::new("math.scalar", "Math", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::SCALAR,
        })
        // `a` starts exposed as an input port. Every op reads it — the unary
        // ones read nothing else — so a `math.scalar` that is not driven
        // through `a` is the exception, and making the common case cost a
        // right-click on a node whose whole purpose is to sit mid-chain is
        // backwards. `b` stays a plain parameter: it is the constant of a
        // binary op far more often than it is a wire.
        //
        // Declared as an input rather than exposed after creation because a
        // template cannot run graph operations — the same shape `rasterize`
        // uses for its `color` pin. `is_param` ports must follow the fixed and
        // variadic ones (see `Graph::expose_param_port`), which holds here
        // because this template declares neither. The accepted types come from
        // the parameter's own value so this port and the one
        // `expose_param_port` would push cannot drift apart.
        .with_input(InputPort {
            name: "a".into(),
            accepted_types: ParameterValue::Float(0.0).port_accepted_types(),
            is_param: true,
            is_variadic: false,
        })
        .with_param(string_parameter("op", "add"))
        .with_param_options("op", MATH_SCALAR_OPS)
        .with_param(float_parameter("a", 0.0))
        .with_param(float_parameter("b", 1.0))
        .with_param_range("a", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("b", -1e9..=1e9, -10.0..=10.0)
}

fn math_remap() -> NodeTemplate {
    NodeTemplate::new("math.remap", "Remap", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::SCALAR,
        })
        .with_param(float_parameter("value", 0.0))
        .with_param(float_parameter("in_min", 0.0))
        .with_param(float_parameter("in_max", 1.0))
        .with_param(float_parameter("out_min", 0.0))
        .with_param(float_parameter("out_max", 1.0))
        .with_param(Parameter {
            key: "clamp".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_max", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("out_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("out_max", -1e9..=1e9, -10.0..=10.0)
        // `clamp` is an output property: it bounds the remapped value, not
        // the incoming one.
        .with_param_group("input", ["value", "in_min", "in_max"])
        .with_param_group("output", ["out_min", "out_max", "clamp"])
}

fn math_curve() -> NodeTemplate {
    NodeTemplate::new("math.curve", "Curve", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::SCALAR,
        })
        .with_param(float_parameter("value", 0.0))
        .with_param(float_parameter("in_min", 0.0))
        .with_param(float_parameter("in_max", 1.0))
        .with_param(float_parameter("out_min", 0.0))
        .with_param(float_parameter("out_max", 1.0))
        .with_param(string_parameter("extrapolation", "clamp"))
        .with_param_options("extrapolation", ["clamp", "repeat", "extend"])
        .with_param(curve_parameter("curve", CurveParam::identity()))
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_max", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("out_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("out_max", -1e9..=1e9, -10.0..=10.0)
        .with_param_group("input", ["value", "in_min", "in_max"])
        .with_param_group("output", ["out_min", "out_max"])
        // The shape of the mapping, separate from the two ranges it is read
        // between: the inline curve editor is the tallest row on the node.
        .with_param_group("curve", ["extrapolation", "curve"])
}

fn geometry_transform() -> NodeTemplate {
    NodeTemplate::new(
        "geometry.transform",
        "Geometry Transform",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("geometry"))
    .with_output(geometry_output())
    .with_param(channel3_parameter("translate", 0.0, 0.0, 0.0))
    // Euler angles in degrees. 2D rotation is about Z, so `(0, 0, θ)`
    // reproduces the former scalar `rotation` exactly.
    .with_param(channel3_parameter("rotation", 0.0, 0.0, 0.0))
    .with_param(channel3_parameter("scale", 1.0, 1.0, 1.0))
    .with_param(Parameter {
        key: "use_centroid".into(),
        value: ParameterValue::Bool(true),
    })
    .with_param(channel3_parameter("pivot", 0.0, 0.0, 0.0))
    .with_param_range("translate", -1e9..=1e9, -1000.0..=1000.0)
    .with_param_range("rotation", -1e9..=1e9, -360.0..=360.0)
    .with_param_range("scale", -1e9..=1e9, -10.0..=10.0)
    .with_param_range("pivot", -1e9..=1e9, -1000.0..=1000.0)
    // Empty moves every element; otherwise a Bool column of the point domain
    // (and of the instance domain, resolved on its own).
    .with_param(string_parameter("group", ""))
    .with_param_group("placement", ["translate", "rotation", "scale"])
    .with_param_group("pivot", ["use_centroid", "pivot"])
    .with_param_group("scope", ["group"])
}

fn geometry_merge() -> NodeTemplate {
    NodeTemplate::new("geometry.merge", "Geometry Merge", NodeCategory::Geometry)
        .with_input(geometry_input("A"))
        .with_input(geometry_input("B"))
        .with_output(geometry_output())
        // A merge has no position of its own — the branches arrive where they
        // are — so the section's `translate` is the one and takes the role.
        .with_transform_section()
        .with_param_role("translate", ParamRole::Position)
}

/// `geometry.iterate`: run the body network once per distinct value of an
/// integer primitive attribute and merge the results (REQ-CORE-013).
///
/// The body is the node's own inner graph, seeded at creation
/// ([`ravel_core::network::seed_iterate_node`]). `max_iterations` is a ceiling,
/// not a truncation: a geometry with more pieces is an evaluation error.
fn geometry_iterate() -> NodeTemplate {
    NodeTemplate::new(
        ravel_core::network::ITERATE_TYPE_KEY,
        "Iterate",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("geometry"))
    .with_output(geometry_output())
    .with_param(string_parameter(
        "attribute",
        ravel_core::geometry::names::PIECE,
    ))
    .with_param(int_parameter("max_iterations", MAX_ITERATIONS_DEFAULT))
    .with_param_range("max_iterations", 1.0..=100_000.0, 1.0..=1000.0)
}

/// `geometry.from_image`: a frame buffer as one instance stamping it.
///
/// The domain of the `type_key` is the **output** type, the way every other
/// built-in spells it (`shape.*` / `scatter.*` / `geometry.*` produce a
/// geometry, `comp.*` a frame buffer). No parameters: the rectangle is the
/// source's own pixel resolution, centred on the origin, and everything that
/// would move or resize it is an instance attribute that the geometry
/// operators already write.
fn geometry_from_image() -> NodeTemplate {
    NodeTemplate::new(
        "geometry.from_image",
        "Image to Geometry",
        NodeCategory::Geometry,
    )
    .with_input(InputPort {
        name: "image".into(),
        accepted_types: vec![DataTypeId::FRAME_BUFFER],
        is_param: false,
        is_variadic: false,
    })
    .with_output(geometry_output())
    // The rectangle is centred on the origin and the node has no parameter
    // saying otherwise, so the section's `translate` is its position.
    .with_transform_section()
    .with_param_role("translate", ParamRole::Position)
}

/// `geometry.connect`: add connectivity to a point cloud without adding
/// points.
///
/// `group` names the `Bool` column `mode = "group"` reads; the other modes
/// ignore it, the same way `attribute.set`'s typed value parameters sit
/// inert until their `type` selects them.
fn geometry_connect() -> NodeTemplate {
    NodeTemplate::new("geometry.connect", "Connect", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("mode", "order"))
        .with_param_options("mode", ["order", "nearest", "group"])
        .with_param(string_parameter("group", ""))
        .with_param(string_parameter("interpolation", "linear"))
        .with_param_options("interpolation", ["linear", "bezier"])
        .with_param(Parameter {
            key: "closed".into(),
            value: ParameterValue::Bool(false),
        })
}

/// `geometry.group_index`: write a `Bool` group from an index range.
///
/// `range` takes `"3"`, `"3-7"` (inclusive), `"3,5,9"` and a stride
/// `"0-20:2"`; what it cannot select is ignored with a warning.
fn geometry_group_index() -> NodeTemplate {
    NodeTemplate::new(
        "geometry.group_index",
        "Group by Index",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("geometry"))
    .with_output(geometry_output())
    .with_param(string_parameter("range", "0"))
    .with_param(string_parameter("domain", "point"))
    .with_param_options("domain", ATTRIBUTE_DOMAINS)
    .with_param(string_parameter("name", "group"))
    .with_param(Parameter {
        key: "invert".into(),
        value: ParameterValue::Bool(false),
    })
}

/// `geometry.repeat`: the transform repeater. Output is on the instance
/// domain with the source in `instance_source`, like `scatter.*`.
///
/// No transform section: the per-copy transform is this node's placement.
fn geometry_repeat() -> NodeTemplate {
    NodeTemplate::new("geometry.repeat", "Repeat", NodeCategory::Geometry)
        .with_input(geometry_input("instance_source"))
        .with_output(geometry_output())
        .with_param(int_parameter("count", 5))
        .with_param(channel2_parameter("translate", 10.0, 0.0))
        .with_param(float_parameter("rotate", 0.0))
        .with_param(channel2_parameter("scale", 1.0, 1.0))
        .with_param_range("count", 0.0..=100_000.0, 0.0..=100.0)
        .with_param_range("translate", -1e9..=1e9, -500.0..=500.0)
        .with_param_range("rotate", -1e6..=1e6, -180.0..=180.0)
        .with_param_range("scale", -1e6..=1e6, -2.0..=2.0)
}

/// `geometry.bend` / `geometry.twist` / `geometry.taper`: the controlled
/// deformers. They share every parameter, so one template builder serves all
/// three; `amount` is degrees for bend and twist, a width fraction for taper.
fn geometry_deformer(type_key: &str, label: &str, amount: f32) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("axis", "x"))
        .with_param_options("axis", ["x", "y"])
        .with_param(float_parameter("start", 0.0))
        .with_param(float_parameter("end", 100.0))
        .with_param(float_parameter("amount", amount))
        .with_param(string_parameter("group", ""))
        .with_param_range("start", -1e9..=1e9, -500.0..=500.0)
        .with_param_range("end", -1e9..=1e9, -500.0..=500.0)
        .with_param_range("amount", -1e6..=1e6, -360.0..=360.0)
}

/// `geometry.distribute`: align or space the elements by their extents. Moves
/// primitives when the geometry has any, otherwise instances.
fn geometry_distribute() -> NodeTemplate {
    NodeTemplate::new("geometry.distribute", "Distribute", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("axis", "x"))
        .with_param_options("axis", ["x", "y"])
        .with_param(string_parameter("mode", "gaps"))
        .with_param_options("mode", ["min", "center", "max", "centers", "gaps"])
}

/// `geometry.sort`: reorder the elements of one domain and renumber `index`.
///
/// The `path` input is only read by `mode = "along_path"`, and `center` /
/// `seed` / `attribute` likewise sit inert until the mode that reads them is
/// selected — the same shape `geometry.connect`'s `group` has.
///
/// Every mode is ascending; descending is a second sort with
/// `mode = "reverse"`, which is why there is no direction parameter.
fn geometry_sort() -> NodeTemplate {
    NodeTemplate::new("geometry.sort", "Sort", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_input(geometry_input("path"))
        .with_output(geometry_output())
        // Detail holds exactly one element, so it has no order to change.
        .with_param(string_parameter("domain", "point"))
        .with_param_options("domain", ["point", "primitive", "instance"])
        .with_param(string_parameter("mode", "x"))
        .with_param_options(
            "mode",
            [
                "x",
                "y",
                "radial",
                "along_path",
                "random",
                "attribute",
                "reverse",
            ],
        )
        .with_param(channel3_parameter("center", 0.0, 0.0, 0.0))
        .with_param(int_parameter("seed", 0))
        .with_param(string_parameter("attribute", ""))
        .with_param_range("center", -1e9..=1e9, -1000.0..=1000.0)
        .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_role("center", ParamRole::Position)
}

/// `geometry.blast`: delete the elements a Bool `group` attribute flags.
///
/// The `group` default is empty on purpose: elsewhere an empty group means
/// every element, which for a deletion would empty the geometry the moment the
/// node is created, so here it means none.
fn geometry_blast() -> NodeTemplate {
    NodeTemplate::new("geometry.blast", "Blast", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        // Detail holds exactly one element; there is nothing to delete from it.
        .with_param(string_parameter("domain", "point"))
        .with_param_options("domain", ["point", "primitive", "instance"])
        .with_param(string_parameter("group", ""))
        .with_param(Parameter {
            key: "invert".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param(Parameter {
            key: "remove_unused_points".into(),
            value: ParameterValue::Bool(true),
        })
}

/// `geometry.measure`: write one geometric quantity as an attribute.
///
/// The output domain follows the quantity (perimeter / area / size on the
/// primitives, curvature / segment_length on the points, bounds on the detail),
/// so `measure` is the one parameter and there is no `domain`.
fn geometry_measure() -> NodeTemplate {
    NodeTemplate::new("geometry.measure", "Measure", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(string_parameter("measure", "perimeter"))
        .with_param_options(
            "measure",
            [
                "perimeter",
                "area",
                "curvature",
                "segment_length",
                "bounds",
                "size",
            ],
        )
        .with_param(string_parameter("name", ""))
}

/// `geometry.resample`: re-place the points of every path at even arc-length
/// spacing. `length` wins when positive, otherwise `segments` decides.
fn geometry_resample() -> NodeTemplate {
    NodeTemplate::new("geometry.resample", "Resample", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(float_parameter("length", 0.0))
        .with_param(int_parameter("segments", 16))
        .with_param(Parameter {
            key: "keep_corners".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param_range("length", 0.0..=1e6, 0.0..=100.0)
        .with_param_range("segments", 1.0..=1e6, 1.0..=256.0)
}

/// `geometry.switch`: pass one of the variadic inputs through, picked by
/// `index`. Out-of-range clamps to the last connected input.
fn geometry_switch() -> NodeTemplate {
    NodeTemplate::new("geometry.switch", "Switch", NodeCategory::Geometry)
        .with_variadic_input_group(geometry_input("geometry"))
        .with_output(geometry_output())
        .with_param(int_parameter("index", 0))
        .with_param_range("index", 0.0..=1e6, 0.0..=16.0)
}

/// `geometry.null`: the identity. Hands the input on untouched, for tidying a
/// graph and for giving links a stable place to point at.
fn geometry_null() -> NodeTemplate {
    NodeTemplate::new("geometry.null", "Null", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
}

fn scene_input(name: &str) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![DataTypeId::SCENE],
        is_param: false,
        is_variadic: false,
    }
}

fn scene_output() -> OutputPort {
    OutputPort {
        name: "scene".into(),
        data_type: DataTypeId::SCENE,
    }
}

/// `mesh.import`: a glTF / GLB / OBJ model from the media asset table.
///
/// `asset_id` is the reference a `media` node holds — the decimal
/// [`AssetId`](ravel_core::id::AssetId) — so the file resolves through the same
/// project-relative machinery as footage and the same asset queries see it.
/// Two outputs: the file's node hierarchy as a `scene`, and every mesh baked
/// into one `geometry` in scene space for the geometry and field nodes.
fn mesh_import() -> NodeTemplate {
    NodeTemplate::new("mesh.import", "Import Model", NodeCategory::Geometry)
        .with_output(scene_output())
        .with_output(OutputPort {
            name: "geometry".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(string_parameter("asset_id", ""))
}

/// `scene.add`: place one value in a scene with a 3D transform.
///
/// The `object` port accepts a geometry or another **scene** — the nesting
/// case, which is how a transform hierarchy is built. `scene` is the scene to
/// add into and may be left unconnected, so a chain of `scene.add` nodes
/// accumulates objects without a `scene.merge` between each pair.
///
/// A frame buffer is deliberately **not** accepted: an image reaches a scene
/// as a geometry carrying it as an instance source, so images and geometry
/// share one placement mechanism
/// (`docs/implementation/M3-responsiveness/image-instancing.md`).
///
/// The transform parameters carry the same keys as `geometry.transform`, so
/// the two read alike in Properties, and each is a `Channel3` on the unified
/// animation channel.
fn scene_add() -> NodeTemplate {
    NodeTemplate::new("scene.add", "Scene Add", NodeCategory::Scene)
        .with_input(InputPort {
            name: "object".into(),
            accepted_types: vec![DataTypeId::GEOMETRY, DataTypeId::SCENE],
            is_param: false,
            is_variadic: false,
        })
        .with_input(scene_input("scene"))
        .with_output(scene_output())
        .with_param(channel3_parameter("translate", 0.0, 0.0, 0.0))
        // Euler angles in degrees, applied Z → Y → X.
        .with_param(channel3_parameter("rotation", 0.0, 0.0, 0.0))
        .with_param(channel3_parameter("scale", 1.0, 1.0, 1.0))
        .with_param(channel3_parameter("pivot", 0.0, 0.0, 0.0))
        .with_param_range("translate", -1e9..=1e9, -1000.0..=1000.0)
        .with_param_range("rotation", -1e9..=1e9, -360.0..=360.0)
        .with_param_range("scale", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("pivot", -1e9..=1e9, -1000.0..=1000.0)
}

fn scene_merge() -> NodeTemplate {
    NodeTemplate::new("scene.merge", "Scene Merge", NodeCategory::Scene)
        .with_input(scene_input("A"))
        .with_input(scene_input("B"))
        .with_output(scene_output())
}

/// `scene.camera`: a scene holding one camera and no objects.
///
/// A camera is carried inside the `Scene` value rather than in a data type of
/// its own, so `scene.merge` combines cameras and objects with one node and a
/// scene can hold several cameras for several render passes (REQ-3D-001).
///
/// `fov` applies to a perspective projection and `ortho_height` to an
/// orthographic one; the unused one is kept rather than reshaped so switching
/// `projection` back and forth does not lose an authored value (or its
/// keyframes).
fn scene_camera() -> NodeTemplate {
    NodeTemplate::new("scene.camera", "Camera", NodeCategory::Scene)
        .with_output(scene_output())
        .with_param(channel3_parameter(
            "position",
            0.0,
            0.0,
            -camera::DEFAULT_DISTANCE,
        ))
        .with_param(channel3_parameter("target", 0.0, 0.0, 0.0))
        .with_param(string_parameter(
            "projection",
            camera::PROJECTION_PERSPECTIVE,
        ))
        .with_param_options("projection", camera::PROJECTION_KINDS)
        .with_param(float_parameter("fov", camera::DEFAULT_FOV_Y_DEGREES))
        .with_param(float_parameter(
            "ortho_height",
            camera::DEFAULT_ORTHOGRAPHIC_HEIGHT,
        ))
        .with_param(float_parameter("near", camera::DEFAULT_NEAR))
        .with_param(float_parameter("far", camera::DEFAULT_FAR))
        .with_param_range("position", -1e9..=1e9, -5000.0..=5000.0)
        .with_param_range("target", -1e9..=1e9, -5000.0..=5000.0)
        // A field of view of 0 or 180 degrees has no projection.
        .with_param_range("fov", 1e-3..=179.999, 10.0..=120.0)
        .with_param_range("ortho_height", 1e-3..=1e9, 1.0..=4000.0)
        .with_param_range("near", 1e-4..=1e9, 0.1..=1000.0)
        .with_param_range("far", 1e-4..=1e9, 100.0..=20000.0)
        // Where the camera is and what it looks at, the lens it looks through
        // (`fov` for perspective, `ortho_height` for orthographic), and the
        // depth range it keeps.
        .with_param_group("view", ["position", "target", "projection"])
        .with_param_group("lens", ["fov", "ortho_height"])
        .with_param_group("clip", ["near", "far"])
}

/// `scene.light`: a scene holding one light and no objects.
///
/// Carried inside the `Scene` like a camera, so `scene.merge` combines lights,
/// cameras and objects with one node. `direction` is used by a directional
/// light and `position` / `radius` by a point light; the unused ones are kept
/// so switching `type` does not lose an authored value (or its keyframes).
fn scene_light() -> NodeTemplate {
    NodeTemplate::new("scene.light", "Light", NodeCategory::Scene)
        .with_output(scene_output())
        .with_param(string_parameter("type", light::LIGHT_DIRECTIONAL))
        .with_param_options("type", light::LIGHT_KINDS)
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
        .with_param(float_parameter("intensity", 1.0))
        .with_param(channel3_parameter(
            "direction",
            light::DEFAULT_DIRECTION[0],
            light::DEFAULT_DIRECTION[1],
            light::DEFAULT_DIRECTION[2],
        ))
        .with_param(channel3_parameter(
            "position",
            light::DEFAULT_POSITION[0],
            light::DEFAULT_POSITION[1],
            light::DEFAULT_POSITION[2],
        ))
        .with_param(float_parameter("radius", light::DEFAULT_RADIUS))
        .with_param_range("intensity", 0.0..=light::MAX_INTENSITY, 0.0..=4.0)
        .with_param_range("direction", -1e9..=1e9, -1.0..=1.0)
        .with_param_range("position", -1e9..=1e9, -5000.0..=5000.0)
        .with_param_range("radius", light::MIN_RADIUS..=1e9, 10.0..=5000.0)
        // What the light is, then where it is or which way it points.
        .with_param_group("light", ["type", "color", "intensity"])
        .with_param_group("placement", ["direction", "position", "radius"])
}

/// `scene.render`: a scene seen through its first camera, as an image.
///
/// `fill`, `stroke_width` and `color` are `rasterize`'s, with the same meaning
/// and the same priority (element `Cd` / `alpha` over the `color` pin over the
/// parameter): they style the **Path** objects of the scene and tint meshes that
/// carry no `Cd` of their own. The camera is the first one merged into the
/// scene; with none, the default camera looks at the origin.
fn scene_render() -> NodeTemplate {
    NodeTemplate::new("scene.render", "Scene Render", NodeCategory::Scene)
        .with_input(scene_input("scene"))
        .with_input(InputPort {
            name: "color".into(),
            accepted_types: vec![DataTypeId::COLOR],
            is_param: true,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(Parameter {
            key: "fill".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "stroke_width".into(),
            value: ParameterValue::Float(0.0),
        })
        .with_param(Parameter {
            key: "color".into(),
            value: ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        })
        .with_color_param("color")
        .with_param_range("stroke_width", 0.0..=1000.0, 0.0..=20.0)
}

/// The `edge_mode` dropdown options of `image.blur`.
pub const BLUR_EDGE_MODES: [&str; 3] = ["clamp", "transparent", "repeat"];

fn blur() -> NodeTemplate {
    NodeTemplate::new("image.blur", "Blur", NodeCategory::Image)
        .with_input(InputPort {
            name: "image".into(),
            accepted_types: vec![DataTypeId::FRAME_BUFFER],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(Parameter {
            key: "radius".into(),
            value: ParameterValue::Float(5.0),
        })
        .with_param(float_parameter("aspect", 1.0))
        .with_param(string_parameter("edge_mode", "clamp"))
        .with_param_options("edge_mode", BLUR_EDGE_MODES)
        .with_param_range("radius", 0.0..=MAX_BLUR_RADIUS, 0.0..=50.0)
        .with_param_range("aspect", 0.0..=10.0, 0.1..=4.0)
}

fn transform() -> NodeTemplate {
    NodeTemplate::new("image.transform", "Transform", NodeCategory::Image)
        .with_input(InputPort {
            name: "image".into(),
            accepted_types: vec![DataTypeId::FRAME_BUFFER],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(channel3_parameter("translate", 0.0, 0.0, 0.0))
        .with_param(Parameter {
            key: "rotation".into(),
            value: ParameterValue::Float(0.0),
        })
        .with_param(Parameter {
            key: "scale".into(),
            value: ParameterValue::Float(1.0),
        })
        .with_param_range("translate", -1e5..=1e5, -1000.0..=1000.0)
        .with_param_range("rotation", -36000.0..=36000.0, -360.0..=360.0)
        .with_param_range("scale", -100.0..=100.0, 0.0..=4.0)
}

/// `color.ramp`: one scalar to one colour through a colour ramp.
///
/// The value-domain counterpart of `field.ramp`: same `stops` parameter and
/// same `[in_min, in_max]` normalization, but a single `COLOR` out instead of
/// a Color field. There is no `extrapolation` parameter the way `math.curve`
/// has one — a ramp ends in colours, not slopes, so out-of-range input clamps
/// to the end stops and nothing else is defined.
fn color_ramp() -> NodeTemplate {
    NodeTemplate::new("color.ramp", "Color Ramp", NodeCategory::Color)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::COLOR,
        })
        .with_param(float_parameter("value", 0.0))
        .with_param(float_parameter("in_min", 0.0))
        .with_param(float_parameter("in_max", 1.0))
        .with_param(ramp_parameter("stops", RampParam::default()))
        .with_param_range("value", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_min", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("in_max", -1e9..=1e9, -10.0..=10.0)
}

/// `color_correct`: the all-in-one grading node. `brightness`, `contrast` and
/// `saturation` are the original three (name and meaning unchanged, so saved
/// projects load as before); everything else is appended with a neutral
/// default. Four display groups mirror the Lumetri sections, each locale key
/// `node.color_correct.group.<name>`. The wheels are RGB vectors, not colour
/// parameters (the picker clamps to 0..1; `comp.lift_gamma_gain`). The maths is
/// `ravel-nodes::color_correct`'s module comment.
fn color_correct() -> NodeTemplate {
    let neutral_hsl = || CurveParam::linear([(0.0, 0.5), (1.0, 0.5)]);
    NodeTemplate::new("color.grade", "Color Grade", NodeCategory::Color)
        .with_input(InputPort {
            name: "image".into(),
            accepted_types: vec![DataTypeId::FRAME_BUFFER],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::FRAME_BUFFER,
        })
        .with_param(float_parameter("brightness", 0.0))
        .with_param(float_parameter("contrast", 1.0))
        .with_param(float_parameter("saturation", 1.0))
        .with_param(float_parameter("temperature", 0.0))
        .with_param(float_parameter("tint", 0.0))
        .with_param(float_parameter("exposure", 0.0))
        .with_param(float_parameter("highlights", 0.0))
        .with_param(float_parameter("shadows", 0.0))
        .with_param(float_parameter("whites", 0.0))
        .with_param(float_parameter("blacks", 0.0))
        .with_param(float_parameter("vibrance", 0.0))
        .with_param(curve_parameter("rgb", CurveParam::identity()))
        .with_param(curve_parameter("red", CurveParam::identity()))
        .with_param(curve_parameter("green", CurveParam::identity()))
        .with_param(curve_parameter("blue", CurveParam::identity()))
        .with_param(curve_parameter("hue_vs_hue", neutral_hsl()))
        .with_param(curve_parameter("hue_vs_sat", neutral_hsl()))
        .with_param(curve_parameter("hue_vs_lum", neutral_hsl()))
        .with_param(channel3_parameter("lift", 0.0, 0.0, 0.0))
        .with_param(channel3_parameter("gamma", 1.0, 1.0, 1.0))
        .with_param(channel3_parameter("gain", 1.0, 1.0, 1.0))
        .with_param(float_parameter("fade", 0.0))
        .with_param(float_parameter("vignette", 0.0))
        .with_param(float_parameter("vignette_midpoint", 0.5))
        .with_param(float_parameter("vignette_feather", 0.5))
        .with_param_range("brightness", -1.0..=1.0, -1.0..=1.0)
        .with_param_range("contrast", 0.0..=10.0, 0.0..=2.0)
        .with_param_range("saturation", 0.0..=10.0, 0.0..=2.0)
        .with_param_range("temperature", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("tint", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("exposure", -10.0..=10.0, -3.0..=3.0)
        .with_param_range("highlights", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("shadows", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("whites", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("blacks", -4.0..=4.0, -1.0..=1.0)
        .with_param_range("vibrance", -1.0..=10.0, -1.0..=1.0)
        .with_param_range("lift", -10.0..=10.0, -1.0..=1.0)
        .with_param_range("gamma", 0.01..=10.0, 0.1..=4.0)
        .with_param_range("gain", 0.0..=10.0, 0.0..=4.0)
        .with_param_range("fade", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("vignette", -1.0..=1.0, -1.0..=1.0)
        .with_param_range("vignette_midpoint", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("vignette_feather", 0.0..=1.0, 0.0..=1.0)
        .with_param_group(
            "basic",
            [
                "temperature",
                "tint",
                "exposure",
                "brightness",
                "contrast",
                "highlights",
                "shadows",
                "whites",
                "blacks",
                "saturation",
                "vibrance",
            ],
        )
        .with_param_group(
            "curves",
            [
                "rgb",
                "red",
                "green",
                "blue",
                "hue_vs_hue",
                "hue_vs_sat",
                "hue_vs_lum",
            ],
        )
        .with_param_group("wheels", ["lift", "gamma", "gain"])
        .with_param_group(
            "creative",
            ["fade", "vignette", "vignette_midpoint", "vignette_feather"],
        )
}

fn frame_buffer_input(name: &str) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![DataTypeId::FRAME_BUFFER],
        is_param: false,
        is_variadic: false,
    }
}

fn frame_buffer_output() -> OutputPort {
    OutputPort {
        name: "output".into(),
        data_type: DataTypeId::FRAME_BUFFER,
    }
}

/// `comp.solid`: one colour over the evaluation frame. An Image-category
/// generator, not a shell node (`ravel-nodes::comp` explains the difference).
fn comp_solid() -> NodeTemplate {
    NodeTemplate::new("generate.solid", "Solid", NodeCategory::Image)
        .with_output(frame_buffer_output())
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
}

/// `comp.fill`: replaces RGB with one colour, keeping alpha. Unrelated to the
/// Geometry node `style.fill`, which writes an attribute and never rasterizes.
fn comp_fill() -> NodeTemplate {
    NodeTemplate::new("color.fill", "Fill", NodeCategory::Color)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
}

/// `comp.tint`: maps luminance onto the line between two colours.
fn comp_tint() -> NodeTemplate {
    NodeTemplate::new("color.tint", "Tint", NodeCategory::Color)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(color_parameter("map_black", [0.0, 0.0, 0.0, 1.0]))
        .with_param(color_parameter("map_white", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("map_black")
        .with_color_param("map_white")
}

/// The `mode` values of `comp.alpha`, in dropdown order.
pub const COMP_ALPHA_MODES: [&str; 5] = [
    "invert",
    "luma_to_alpha",
    "alpha_to_luma",
    "matte_alpha",
    "matte_luma",
];

/// `comp.alpha`: alpha operations; the optional `matte` input feeds the two
/// matte modes.
fn comp_alpha() -> NodeTemplate {
    NodeTemplate::new("image.alpha", "Alpha", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_input(frame_buffer_input("matte"))
        .with_output(frame_buffer_output())
        .with_param(Parameter {
            key: "mode".into(),
            value: ParameterValue::String("invert".into()),
        })
        .with_param_options("mode", COMP_ALPHA_MODES)
}

/// `comp.brightness_contrast`: contrast about a pivot, then a brightness offset.
/// Unlike `color_correct` (which also has saturation) the pivot is a parameter.
fn comp_brightness_contrast() -> NodeTemplate {
    NodeTemplate::new(
        "color.brightness_contrast",
        "Brightness / Contrast",
        NodeCategory::Color,
    )
    .with_input(frame_buffer_input("image"))
    .with_output(frame_buffer_output())
    .with_param(float_parameter("brightness", 0.0))
    .with_param(float_parameter("contrast", 1.0))
    .with_param(float_parameter("pivot", 0.5))
    .with_param_range("brightness", -10.0..=10.0, -1.0..=1.0)
    .with_param_range("contrast", 0.0..=10.0, 0.0..=2.0)
    .with_param_range("pivot", -10.0..=10.0, 0.0..=1.0)
}

/// `comp.hue_saturation`: a hue rotation about the gray axis, then a
/// saturation scale about luminance.
fn comp_hue_saturation() -> NodeTemplate {
    NodeTemplate::new(
        "color.hue_saturation",
        "Hue / Saturation",
        NodeCategory::Color,
    )
    .with_input(frame_buffer_input("image"))
    .with_output(frame_buffer_output())
    .with_param(float_parameter("hue", 0.0))
    .with_param(float_parameter("saturation", 1.0))
    .with_param_range("hue", -3600.0..=3600.0, -180.0..=180.0)
    .with_param_range("saturation", 0.0..=10.0, 0.0..=2.0)
}

/// `comp.levels`: input range, gamma, output range, applied to each channel.
fn comp_levels() -> NodeTemplate {
    NodeTemplate::new("color.levels", "Levels", NodeCategory::Color)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("in_black", 0.0))
        .with_param(float_parameter("in_white", 1.0))
        .with_param(float_parameter("gamma", 1.0))
        .with_param(float_parameter("out_black", 0.0))
        .with_param(float_parameter("out_white", 1.0))
        .with_param_range("in_black", -10.0..=10.0, 0.0..=1.0)
        .with_param_range("in_white", -10.0..=10.0, 0.0..=1.0)
        .with_param_range("gamma", 0.01..=10.0, 0.1..=4.0)
        .with_param_range("out_black", -10.0..=10.0, 0.0..=1.0)
        .with_param_range("out_white", -10.0..=10.0, 0.0..=1.0)
}

/// `comp.curves`: a transfer curve over all channels (`rgb`) and one per
/// channel, as `Curve` parameters — the same type as `math.curve`, so the
/// curve editor is shared. Each channel runs through `rgb` first, then its own.
fn comp_curves() -> NodeTemplate {
    NodeTemplate::new("color.curves", "Curves", NodeCategory::Color)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(curve_parameter("rgb", CurveParam::identity()))
        .with_param(curve_parameter("red", CurveParam::identity()))
        .with_param(curve_parameter("green", CurveParam::identity()))
        .with_param(curve_parameter("blue", CurveParam::identity()))
}

/// `comp.lift_gamma_gain`: the three controls of a three-way grade, each an RGB
/// vector. They are deliberately **not** colour parameters: the colour picker
/// clamps to 0..1, which would leave only darkening reachable (lift >= 0,
/// gain <= 1, gamma <= 1). Neutral is 0, 1, 1.
fn comp_lift_gamma_gain() -> NodeTemplate {
    NodeTemplate::new(
        "color.lift_gamma_gain",
        "Lift / Gamma / Gain",
        NodeCategory::Color,
    )
    .with_input(frame_buffer_input("image"))
    .with_output(frame_buffer_output())
    .with_param(channel3_parameter("lift", 0.0, 0.0, 0.0))
    .with_param(channel3_parameter("gamma", 1.0, 1.0, 1.0))
    .with_param(channel3_parameter("gain", 1.0, 1.0, 1.0))
    // Soft ranges reach both sides of neutral: lift may go negative (crush
    // below black), gain above 1 (push highlights), gamma either way.
    .with_param_range("lift", -10.0..=10.0, -1.0..=1.0)
    .with_param_range("gamma", 0.01..=10.0, 0.1..=4.0)
    .with_param_range("gain", 0.0..=10.0, 0.0..=4.0)
}

/// `comp.hsl_curves`: three `Curve` parameters read over the hue circle. The
/// neutral curve is flat at 0.5 for all three (the hue axis is periodic; the
/// node's module comment defines the seam).
fn comp_hsl_curves() -> NodeTemplate {
    let neutral = || CurveParam::linear([(0.0, 0.5), (1.0, 0.5)]);
    NodeTemplate::new("color.hsl_curves", "HSL Curves", NodeCategory::Color)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(curve_parameter("hue_vs_hue", neutral()))
        .with_param(curve_parameter("hue_vs_sat", neutral()))
        .with_param(curve_parameter("hue_vs_lum", neutral()))
}

/// A frame fraction (0.5, 0.5 is the middle); shared by the nodes that act
/// about a point.
fn comp_center_parameter() -> Parameter {
    channel2_parameter("center", 0.5, 0.5)
}

/// `comp.directional_blur`: a box blur along an angle. Lengths are in
/// composition pixels (a preview scale does not change the picture).
fn comp_directional_blur() -> NodeTemplate {
    NodeTemplate::new(
        "image.directional_blur",
        "Directional Blur",
        NodeCategory::Image,
    )
    .with_input(frame_buffer_input("image"))
    .with_output(frame_buffer_output())
    .with_param(float_parameter("length", 0.0))
    .with_param(float_parameter("angle", 0.0))
    .with_param_range("length", 0.0..=1000.0, 0.0..=100.0)
    .with_param_range("angle", -3600.0..=3600.0, -180.0..=180.0)
}

/// The `mode` values of `comp.radial_blur`, in dropdown order.
pub const COMP_RADIAL_BLUR_MODES: [&str; 2] = ["spin", "zoom"];

/// `comp.radial_blur`: spin or zoom blur about a point; the point itself is
/// unchanged. `angle` is read in `spin` mode, `zoom` in `zoom` mode.
fn comp_radial_blur() -> NodeTemplate {
    NodeTemplate::new("image.radial_blur", "Radial Blur", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(string_parameter("mode", "spin"))
        .with_param(float_parameter("angle", 0.0))
        .with_param(float_parameter("zoom", 0.0))
        .with_param(comp_center_parameter())
        .with_param_options("mode", COMP_RADIAL_BLUR_MODES)
        .with_param_range("angle", -360.0..=360.0, -90.0..=90.0)
        .with_param_range("zoom", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("center", -10.0..=10.0, 0.0..=1.0)
}

/// `comp.sharpen`: unsharp mask. `radius` is in composition pixels.
fn comp_sharpen() -> NodeTemplate {
    NodeTemplate::new("image.sharpen", "Sharpen", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("amount", 0.0))
        .with_param(float_parameter("radius", 2.0))
        .with_param_range("amount", 0.0..=20.0, 0.0..=5.0)
        .with_param_range("radius", 0.0..=100.0, 0.0..=20.0)
}

/// `comp.warp`: displacement-map warp; the `map` input drives it (R across,
/// G down, mid-gray is no shift) and without it the image passes through.
fn comp_warp() -> NodeTemplate {
    NodeTemplate::new("image.warp", "Warp", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_input(frame_buffer_input("map"))
        .with_output(frame_buffer_output())
        .with_param(channel2_parameter("amount", 10.0, 10.0))
        .with_param_range("amount", -10_000.0..=10_000.0, -200.0..=200.0)
}

/// `comp.lens_distortion`: radial lens model; `amount` 0 is the identity.
fn comp_lens_distortion() -> NodeTemplate {
    NodeTemplate::new(
        "image.lens_distortion",
        "Lens Distortion",
        NodeCategory::Image,
    )
    .with_input(frame_buffer_input("image"))
    .with_output(frame_buffer_output())
    .with_param(float_parameter("amount", 0.0))
    .with_param(comp_center_parameter())
    .with_param_range("amount", -2.0..=2.0, -1.0..=1.0)
    .with_param_range("center", -10.0..=10.0, 0.0..=1.0)
}

/// `comp.ripple`: concentric radial waves; `amplitude` 0 is the identity.
/// Lengths are in composition pixels, `phase` in wavelengths.
fn comp_ripple() -> NodeTemplate {
    NodeTemplate::new("image.ripple", "Ripple", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("amplitude", 10.0))
        .with_param(float_parameter("wavelength", 60.0))
        .with_param(float_parameter("phase", 0.0))
        .with_param(comp_center_parameter())
        .with_param_range("amplitude", -1000.0..=1000.0, -100.0..=100.0)
        .with_param_range("wavelength", 1.0..=10_000.0, 4.0..=500.0)
        .with_param_range("phase", -1000.0..=1000.0, -1.0..=1.0)
        .with_param_range("center", -10.0..=10.0, 0.0..=1.0)
}

/// The `interpolation` values of `comp.time_remap`, in dropdown order: how a
/// fractional source frame is read.
pub const COMP_TIME_REMAP_INTERPOLATIONS: [&str; 2] = ["nearest", "blend"];

/// `comp.time_remap`: the output frame `x` shows the input's frame `curve(x)`.
/// The default curve is empty, which is the identity for every frame (a
/// two-point 0..1 curve would clamp past frame 1).
fn comp_time_remap() -> NodeTemplate {
    NodeTemplate::new("time.remap", "Time Remap", NodeCategory::Time)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(curve_parameter("curve", CurveParam::from_points([])))
        .with_param(string_parameter("interpolation", "nearest"))
        .with_param_options("interpolation", COMP_TIME_REMAP_INTERPOLATIONS)
}

/// `comp.freeze_frame`: shows one frame of the input for every frame.
fn comp_freeze_frame() -> NodeTemplate {
    NodeTemplate::new("time.freeze", "Freeze Frame", NodeCategory::Time)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("frame", 0.0))
        .with_param_range("frame", 0.0..=100_000.0, 0.0..=300.0)
}

/// `comp.frame_blend`: mixes the input's frames `frame + floor(offset)` and the
/// next one by the fractional part of `offset` (0.5 is their average).
fn comp_frame_blend() -> NodeTemplate {
    NodeTemplate::new("time.frame_blend", "Frame Blend", NodeCategory::Time)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("offset", 0.5))
        .with_param_range("offset", -1000.0..=1000.0, -2.0..=2.0)
}

/// The `mode` values of `comp.mirror`, in dropdown order.
pub const COMP_MIRROR_MODES: [&str; 3] = ["horizontal", "vertical", "both"];

/// `comp.mirror`: flips the image about the frame centre; twice is the input.
fn comp_mirror() -> NodeTemplate {
    NodeTemplate::new("image.mirror", "Mirror", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(string_parameter("mode", "horizontal"))
        .with_param_options("mode", COMP_MIRROR_MODES)
}

/// `image.tile`: repeats the image `columns` x `rows` times; 1 x 1 is the input.
/// `offset` shifts the tiling in fractions of a frame; `mirror` flips alternate
/// tiles so boundaries stay continuous.
fn comp_tile() -> NodeTemplate {
    NodeTemplate::new("image.tile", "Tile", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(int_parameter("columns", 1))
        .with_param(int_parameter("rows", 1))
        .with_param(channel2_parameter("offset", 0.0, 0.0))
        .with_param(Parameter {
            key: "mirror".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param_range("columns", 1.0..=256.0, 1.0..=16.0)
        .with_param_range("rows", 1.0..=256.0, 1.0..=16.0)
        .with_param_range("offset", -100.0..=100.0, -1.0..=1.0)
}

/// `comp.mask`: keeps the image where the geometry covers it. The geometry is
/// drawn by `rasterize`'s own processor; this is `rasterize` -> `comp.alpha`
/// (`matte_alpha`) in one node, with `invert` to keep the outside instead.
fn comp_mask() -> NodeTemplate {
    NodeTemplate::new("image.mask", "Mask", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_input(InputPort {
            name: "geometry".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(frame_buffer_output())
        .with_param(Parameter {
            key: "invert".into(),
            value: ParameterValue::Bool(false),
        })
}

/// The `mode` values of `comp.key`, in dropdown order.
pub const COMP_KEY_MODES: [&str; 2] = ["chroma", "luma"];

/// `comp.key`: removes the pixels near `key_color` (alpha only, RGB kept). The
/// key colour is a colour parameter, which the picker clamps to 0..1 — all a
/// backdrop colour needs.
fn comp_key() -> NodeTemplate {
    NodeTemplate::new("image.key", "Key", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(string_parameter("mode", "chroma"))
        .with_param(color_parameter("key_color", [0.0, 1.0, 0.0, 1.0]))
        .with_param(float_parameter("tolerance", 0.15))
        .with_param(float_parameter("softness", 0.1))
        .with_param(Parameter {
            key: "invert".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param_options("mode", COMP_KEY_MODES)
        .with_color_param("key_color")
        .with_param_range("tolerance", 0.0..=2.0, 0.0..=1.0)
        .with_param_range("softness", 0.0..=2.0, 0.0..=1.0)
}

/// The `type` values of `comp.gradient`, in dropdown order.
pub const COMP_GRADIENT_TYPES: [&str; 2] = ["linear", "radial"];

/// `comp.gradient`: a multi-stop gradient over the whole frame. `start` and
/// `end` are frame fractions, so the picture is the same at any resolution.
/// `linear` runs from `start` to `end`; `radial` is centred on `start` with the
/// distance to `end` as its radius. The stops are the shared `Ramp` parameter.
fn comp_gradient() -> NodeTemplate {
    NodeTemplate::new("generate.gradient", "Gradient", NodeCategory::Image)
        .with_output(frame_buffer_output())
        .with_param(string_parameter("type", "linear"))
        .with_param(channel2_parameter("start", 0.0, 0.5))
        .with_param(channel2_parameter("end", 1.0, 0.5))
        .with_param(ramp_parameter("stops", RampParam::default()))
        .with_param_options("type", COMP_GRADIENT_TYPES)
        .with_param_range("start", -10.0..=10.0, 0.0..=1.0)
        .with_param_range("end", -10.0..=10.0, 0.0..=1.0)
}

/// `generate.noise`: fractal noise mapped between two colours, sharing its
/// mathematical noise modes (`perlin` / `simplex` / `turbulent` / `ridged` /
/// `cellular`) and seamless period-1 `evolution` with `field.noise` and
/// `field.curl_noise` (`OVERHAUL-2-02`). `scale` and `offset` are composition
/// pixels.
fn comp_noise() -> NodeTemplate {
    NodeTemplate::new("generate.noise", "Procedural Noise", NodeCategory::Image)
        .with_output(frame_buffer_output())
        .with_param(string_parameter("noise_type", "perlin"))
        .with_param(float_parameter("scale", 100.0))
        .with_param(float_parameter("evolution", 0.0))
        .with_param(int_parameter("octaves", 4))
        .with_param(float_parameter("roughness", 0.5))
        .with_param(float_parameter("lacunarity", 2.0))
        .with_param(channel2_parameter("offset", 0.0, 0.0))
        .with_param(int_parameter("seed", 0))
        .with_param(float_parameter("contrast", 1.0))
        .with_param(float_parameter("brightness", 0.0))
        .with_param(Parameter {
            key: "invert".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param(color_parameter("color_a", [0.0, 0.0, 0.0, 1.0]))
        .with_param(color_parameter("color_b", [1.0, 1.0, 1.0, 1.0]))
        .with_param_options("noise_type", NOISE_TYPES)
        .with_color_param("color_a")
        .with_color_param("color_b")
        .with_param_group(
            "pattern",
            [
                "noise_type",
                "scale",
                "evolution",
                "octaves",
                "roughness",
                "lacunarity",
                "offset",
                "seed",
            ],
        )
        .with_param_group(
            "colors",
            ["contrast", "brightness", "invert", "color_a", "color_b"],
        )
        .with_param_range("scale", 1.0..=100_000.0, 4.0..=500.0)
        .with_param_range("evolution", -1e6..=1e6, 0.0..=10.0)
        .with_param_range("octaves", 1.0..=8.0, 1.0..=8.0)
        .with_param_range("roughness", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("lacunarity", 1.0..=4.0, 1.0..=4.0)
        .with_param_range("offset", -1e6..=1e6, -500.0..=500.0)
        .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_range("contrast", 0.0..=10.0, 0.0..=4.0)
        .with_param_range("brightness", -2.0..=2.0, -1.0..=1.0)
}

/// The `type` values of `comp.fractal`, in dropdown order.
pub const COMP_FRACTAL_TYPES: [&str; 2] = ["mandelbrot", "julia"];

/// `comp.fractal`: the Mandelbrot or Julia set. The view is `center` (complex
/// plane) and `zoom` (1 shows 3 units top to bottom), so it is resolution
/// independent. The escape time is looked up in the `stops` ramp; points that
/// never escape are `inside`.
fn comp_fractal() -> NodeTemplate {
    NodeTemplate::new("generate.mandelbrot", "Mandelbrot", NodeCategory::Image)
        .with_output(frame_buffer_output())
        .with_param(string_parameter("type", "mandelbrot"))
        .with_param(channel2_parameter("center", -0.5, 0.0))
        .with_param(float_parameter("zoom", 1.0))
        .with_param(int_parameter("iterations", 64))
        .with_param(channel2_parameter("julia", -0.8, 0.156))
        .with_param(ramp_parameter("stops", RampParam::default()))
        .with_param(color_parameter("inside", [0.0, 0.0, 0.0, 1.0]))
        .with_color_param("inside")
        .with_param_options("type", COMP_FRACTAL_TYPES)
        .with_param_group("view", ["type", "center", "zoom", "iterations", "julia"])
        .with_param_group("colors", ["stops", "inside"])
        .with_param_range("center", -100.0..=100.0, -2.0..=2.0)
        .with_param_range("zoom", 0.001..=1e6, 0.5..=50.0)
        .with_param_range("iterations", 1.0..=1000.0, 16.0..=256.0)
        .with_param_range("julia", -4.0..=4.0, -2.0..=2.0)
}

/// `comp.checkerboard`: alternating `color_a` / `color_b` cells. `size` and
/// `offset` are composition pixels.
fn comp_checkerboard() -> NodeTemplate {
    NodeTemplate::new("generate.checkerboard", "Checkerboard", NodeCategory::Image)
        .with_output(frame_buffer_output())
        .with_param(channel2_parameter("size", 50.0, 50.0))
        .with_param(channel2_parameter("offset", 0.0, 0.0))
        .with_param(color_parameter("color_a", [1.0, 1.0, 1.0, 1.0]))
        .with_param(color_parameter("color_b", [0.0, 0.0, 0.0, 1.0]))
        .with_color_param("color_a")
        .with_color_param("color_b")
        .with_param_range("size", 1.0..=100_000.0, 4.0..=200.0)
        .with_param_range("offset", -1e6..=1e6, -200.0..=200.0)
}

/// `image.glow`: extracts highlights above `threshold` (feathered by
/// `soft_knee`), blurs them by `radius` composition pixels, and adds the
/// tinted result back onto the image.
fn comp_glow() -> NodeTemplate {
    NodeTemplate::new("image.glow", "Glow", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("radius", 20.0))
        .with_param(float_parameter("intensity", 1.0))
        .with_param(float_parameter("threshold", 0.6))
        .with_param(float_parameter("soft_knee", 0.2))
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_color_param("color")
        .with_param_range("radius", 0.0..=MAX_BLUR_RADIUS, 0.0..=50.0)
        .with_param_range("intensity", 0.0..=20.0, 0.0..=4.0)
        .with_param_range("threshold", 0.0..=10.0, 0.0..=2.0)
        .with_param_range("soft_knee", 0.0..=1.0, 0.0..=1.0)
}

/// `image.drop_shadow`: the image's alpha, blurred and shifted, drawn behind
/// it (or alone when `shadow_only` is set). `offset` and `softness` are
/// composition pixels.
fn comp_drop_shadow() -> NodeTemplate {
    NodeTemplate::new("image.drop_shadow", "Drop Shadow", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(color_parameter("color", [0.0, 0.0, 0.0, 1.0]))
        .with_param(float_parameter("opacity", 0.75))
        .with_param(channel2_parameter("offset", 5.0, 5.0))
        .with_param(float_parameter("softness", 5.0))
        .with_param(Parameter {
            key: "shadow_only".into(),
            value: ParameterValue::Bool(false),
        })
        .with_color_param("color")
        .with_param_range("opacity", 0.0..=1.0, 0.0..=1.0)
        .with_param_range("offset", -10_000.0..=10_000.0, -100.0..=100.0)
        .with_param_range("softness", 0.0..=MAX_BLUR_RADIUS, 0.0..=50.0)
}

/// The `position` values of `comp.stroke`, in dropdown order.
pub const COMP_STROKE_POSITIONS: [&str; 2] = ["outside", "inside"];

/// `comp.stroke`: an outline `width` composition pixels wide around the
/// image's alpha shape; width 0 is the input.
fn comp_stroke() -> NodeTemplate {
    NodeTemplate::new("image.stroke", "Stroke", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
        .with_param(float_parameter("width", 2.0))
        .with_param(string_parameter("position", "outside"))
        .with_color_param("color")
        .with_param_options("position", COMP_STROKE_POSITIONS)
        // The stroke search stops at `MAX_REACH` (48 device px) in
        // `ravel-nodes/src/comp/stylize.rs`; a wider value would draw nothing more.
        .with_param_range("width", 0.0..=48.0, 0.0..=24.0)
}

/// `comp.emboss`: relief lit from `angle`; `amount` 0 is the input.
fn comp_emboss() -> NodeTemplate {
    NodeTemplate::new("image.emboss", "Emboss", NodeCategory::Image)
        .with_input(frame_buffer_input("image"))
        .with_output(frame_buffer_output())
        .with_param(float_parameter("angle", 225.0))
        .with_param(float_parameter("amount", 1.0))
        .with_param(float_parameter("distance", 1.0))
        .with_param_range("angle", -3600.0..=3600.0, -180.0..=360.0)
        .with_param_range("amount", 0.0..=20.0, 0.0..=4.0)
        .with_param_range("distance", 0.0..=100.0, 0.0..=10.0)
}

/// `shape.rect`: a sized quad, and the one node a Solid layer's network is
/// built on (`assets/layer-templates/solid.ron`).
///
/// `sizing` seeds to [`SIZING_FIXED`] so a rectangle created here is the
/// 100×100 board it always was; the Solid template asks for
/// [`SIZING_AUTO`] on its own node, which is the only place the composition
/// frame is wanted by default.
fn shape_rect() -> NodeTemplate {
    NodeTemplate::new("shape.rect", "Rectangle", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: SIZING_PARAM.into(),
            value: ParameterValue::String(SIZING_FIXED.into()),
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "width".into(),
            value: ParameterValue::Float(100.0),
        })
        .with_param(Parameter {
            key: "height".into(),
            value: ParameterValue::Float(100.0),
        })
        .with_param_options(SIZING_PARAM, [SIZING_AUTO, SIZING_FIXED])
        .with_derived_params(
            ["center", "width", "height"],
            SIZING_PARAM,
            SIZING_AUTO,
            DerivedFrom::CompFrame,
        )
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("width", 0.0..=1e5, 0.0..=1000.0)
        .with_param_range("height", 0.0..=1e5, 0.0..=1000.0)
        // `width` / `height` are separate scalars, not an offset from the
        // centre, so they carry no role: a role is a point on the canvas.
        .with_param_role("center", ParamRole::Position)
        // `center` is where the rectangle is; the section's `translate` is an
        // extra move on top of it, so the grabbable point stays `center`.
        .with_transform_section()
}

fn shape_ellipse() -> NodeTemplate {
    NodeTemplate::new("shape.ellipse", "Ellipse", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(channel2_parameter("radius", 50.0, 50.0))
        .with_param(Parameter {
            key: "segments".into(),
            value: ParameterValue::Int(32),
        })
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("segments", 3.0..=512.0, 3.0..=128.0)
        .with_param_role("center", ParamRole::Position)
        // The radius *is* the offset from the centre to the rim, which is
        // what a `Size` handle writes.
        .with_param_role("radius", ParamRole::Size)
        // `center` stays the grabbable point: the section moves the ellipse a
        // second time rather than replacing where it is.
        .with_transform_section()
}

fn shape_polygon() -> NodeTemplate {
    NodeTemplate::new("shape.polygon", "Polygon", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "radius".into(),
            value: ParameterValue::Float(50.0),
        })
        .with_param(Parameter {
            key: "sides".into(),
            value: ParameterValue::Int(6),
        })
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("sides", 3.0..=128.0, 3.0..=32.0)
        .with_param_role("center", ParamRole::Position)
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

fn shape_star() -> NodeTemplate {
    NodeTemplate::new("shape.star", "Star", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "outer_radius".into(),
            value: ParameterValue::Float(50.0),
        })
        .with_param(Parameter {
            key: "inner_radius".into(),
            value: ParameterValue::Float(25.0),
        })
        .with_param(Parameter {
            key: "points".into(),
            value: ParameterValue::Int(5),
        })
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("outer_radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("inner_radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("points", 3.0..=128.0, 3.0..=32.0)
        .with_param_role("center", ParamRole::Position)
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

/// What every `mesh.*` primitive declares: a geometry output and a 3D
/// `center` the Viewer can grab (X and Y; the canvas is two-dimensional).
///
/// Each template ends with the transform section (`geometry.transform` turns
/// `N` by the inverse-transpose and flips the winding of a mirror, so a
/// rotated or scaled primitive keeps correct normals). `center` stays the
/// grabbable point; the section is the extra move.
fn mesh_primitive(type_key: &str, label: &str) -> NodeTemplate {
    NodeTemplate::new(type_key, label, NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel3_parameter("center", 0.0, 0.0, 0.0))
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_role("center", ParamRole::Position)
}

/// An `Int` division count, at least 1, the way the 3D primitives spell them.
fn mesh_segments(template: NodeTemplate, key: &str, default: i32, min: f32) -> NodeTemplate {
    template
        .with_param(Parameter {
            key: key.into(),
            value: ParameterValue::Int(default),
        })
        .with_param_range(key, min..=1000.0, min..=64.0)
}

/// `mesh.box`: an axis-aligned box of `size`, divided per axis.
fn mesh_box() -> NodeTemplate {
    let template = mesh_primitive("mesh.box", "Box")
        .with_param(channel3_parameter("size", 100.0, 100.0, 100.0))
        .with_param_range("size", 0.0..=1e5, 0.0..=1000.0);
    let template = mesh_segments(template, "segments_x", 1, 1.0);
    let template = mesh_segments(template, "segments_y", 1, 1.0);
    mesh_segments(template, "segments_z", 1, 1.0)
        .with_param_group(
            "shape",
            ["center", "size", "segments_x", "segments_y", "segments_z"],
        )
        .with_transform_section()
}

/// `mesh.sphere`: a UV sphere about the Y axis.
fn mesh_sphere() -> NodeTemplate {
    let template = mesh_primitive("mesh.sphere", "Sphere")
        .with_param(Parameter {
            key: "radius".into(),
            value: ParameterValue::Float(50.0),
        })
        .with_param_range("radius", 0.0..=1e5, 0.0..=500.0);
    let template = mesh_segments(template, "segments", 32, 3.0);
    mesh_segments(template, "rings", 16, 2.0)
        .with_param_group("shape", ["center", "radius", "segments", "rings"])
        .with_transform_section()
}

/// `mesh.cylinder`: a cylinder about the Y axis, optionally capped.
fn mesh_cylinder() -> NodeTemplate {
    let template = mesh_primitive("mesh.cylinder", "Cylinder")
        .with_param(Parameter {
            key: "radius".into(),
            value: ParameterValue::Float(50.0),
        })
        .with_param(Parameter {
            key: "height".into(),
            value: ParameterValue::Float(100.0),
        })
        .with_param(Parameter {
            key: "caps".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param_range("radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("height", 0.0..=1e5, 0.0..=1000.0);
    let template = mesh_segments(template, "segments", 32, 3.0);
    mesh_segments(template, "height_segments", 1, 1.0)
        .with_param_group("shape", ["center", "radius", "height"])
        .with_param_group("divisions", ["segments", "height_segments", "caps"])
        .with_transform_section()
}

/// `mesh.plane`: a rectangle in the XY plane facing the camera.
fn mesh_plane() -> NodeTemplate {
    let template = mesh_primitive("mesh.plane", "Plane")
        .with_param(channel2_parameter("size", 100.0, 100.0))
        .with_param_range("size", 0.0..=1e5, 0.0..=1000.0);
    let template = mesh_segments(template, "segments_x", 1, 1.0);
    mesh_segments(template, "segments_y", 1, 1.0)
        .with_param_group("shape", ["center", "size", "segments_x", "segments_y"])
        .with_transform_section()
}

fn scatter_grid() -> NodeTemplate {
    NodeTemplate::new("scatter.grid", "Grid", NodeCategory::Geometry)
        .with_variadic_input_group(InputPort {
            name: "instance_source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: "count_x".into(),
            value: ParameterValue::Int(5),
        })
        .with_param(Parameter {
            key: "count_y".into(),
            value: ParameterValue::Int(5),
        })
        // A third axis, additive: 1 keeps the grid planar, and a graph saved
        // without these still evaluates as the 2D grid it was.
        .with_param(Parameter {
            key: "count_z".into(),
            value: ParameterValue::Int(1),
        })
        .with_param(channel2_parameter("spacing", 20.0, 20.0))
        .with_param(Parameter {
            key: "spacing_z".into(),
            value: ParameterValue::Float(20.0),
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "center_input".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "source_mode".into(),
            value: ParameterValue::String("sequential".into()),
        })
        .with_param_options("source_mode", ["sequential", "random"])
        .with_param(Parameter {
            key: "source_seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: PIECE_MODE_PARAM.into(),
            value: ParameterValue::String(PIECE_MODE_WHOLE.into()),
        })
        .with_param_options(PIECE_MODE_PARAM, [PIECE_MODE_WHOLE, PIECE_MODE_INSTANCES])
        // `count_x` / `count_y` stay separate Ints: `Channel2` is a pair of
        // float channels, so folding them would change what the value means.
        .with_param_range("count_x", 1.0..=1000.0, 1.0..=50.0)
        .with_param_range("count_y", 1.0..=1000.0, 1.0..=50.0)
        .with_param_range("count_z", 1.0..=1000.0, 1.0..=50.0)
        .with_param_range("spacing", -1e5..=1e5, 0.0..=200.0)
        .with_param_range("spacing_z", -1e5..=1e5, 0.0..=200.0)
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("source_seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_role("center", ParamRole::Position)
        // Where the points are, then how the connected geometries are handed
        // out to them — the same split on all three scatter nodes.
        .with_param_group(
            "layout",
            [
                "count_x",
                "count_y",
                "count_z",
                "spacing",
                "spacing_z",
                "center",
            ],
        )
        .with_param_group(
            "source",
            ["center_input", "piece_mode", "source_mode", "source_seed"],
        )
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

fn scatter_circular() -> NodeTemplate {
    NodeTemplate::new("scatter.circular", "Circular", NodeCategory::Geometry)
        .with_variadic_input_group(InputPort {
            name: "instance_source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: "count".into(),
            value: ParameterValue::Int(8),
        })
        .with_param(Parameter {
            key: "radius".into(),
            value: ParameterValue::Float(50.0),
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "align_rotation".into(),
            value: ParameterValue::Bool(true),
        })
        // Which axis the ring turns about; `z` is the 2D ring in the XY plane.
        .with_param(Parameter {
            key: "axis".into(),
            value: ParameterValue::String("z".into()),
        })
        .with_param_options("axis", ["z", "x", "y"])
        .with_param(Parameter {
            key: "center_input".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "source_mode".into(),
            value: ParameterValue::String("sequential".into()),
        })
        .with_param_options("source_mode", ["sequential", "random"])
        .with_param(Parameter {
            key: "source_seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: PIECE_MODE_PARAM.into(),
            value: ParameterValue::String(PIECE_MODE_WHOLE.into()),
        })
        .with_param_options(PIECE_MODE_PARAM, [PIECE_MODE_WHOLE, PIECE_MODE_INSTANCES])
        .with_param_range("count", 1.0..=10000.0, 1.0..=100.0)
        .with_param_range("radius", 0.0..=1e5, 0.0..=500.0)
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("source_seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_role("center", ParamRole::Position)
        .with_param_group(
            "layout",
            ["count", "radius", "center", "axis", "align_rotation"],
        )
        .with_param_group(
            "source",
            ["center_input", "piece_mode", "source_mode", "source_seed"],
        )
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

fn scatter_path_array() -> NodeTemplate {
    NodeTemplate::new("scatter.path", "Path Array", NodeCategory::Geometry)
        .with_input(InputPort {
            name: "path".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_variadic_input_group(InputPort {
            name: "instance_source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: "count".into(),
            value: ParameterValue::Int(10),
        })
        .with_param(Parameter {
            key: "center_input".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "source_mode".into(),
            value: ParameterValue::String("sequential".into()),
        })
        .with_param_options("source_mode", ["sequential", "random"])
        .with_param(Parameter {
            key: "source_seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: PIECE_MODE_PARAM.into(),
            value: ParameterValue::String(PIECE_MODE_WHOLE.into()),
        })
        .with_param_options(PIECE_MODE_PARAM, [PIECE_MODE_WHOLE, PIECE_MODE_INSTANCES])
        .with_param_range("count", 1.0..=100000.0, 1.0..=100.0)
        .with_param_range("source_seed", 0.0..=1e9, 0.0..=1000.0)
        // The array is placed by its input path, so this node holds no position
        // of its own: the section's `translate` is the one, and it takes the role.
        .with_transform_section()
        .with_param_role("translate", ParamRole::Position)
}

/// `particle.simulate`: frame-sequential point particles (REQ-MOGRAPH-002).
///
/// The one stateful geometry node. The emitter is any geometry (`emit_from`
/// picks its path, points or instances; `auto` takes the first that exists);
/// an unconnected emitter emits from the origin. Lengths are in composition
/// pixels, time in frames except `rate` and the velocities, which are per
/// second so a change of frame rate does not change the motion.
///
/// The `force` group takes fields: each answers an acceleration (px/s²), a
/// scalar one along `force_direction`, a `Vec2` one as it is.
///
/// No transform section: the particles are placed by the emitter they leave.
fn particle_simulate() -> NodeTemplate {
    NodeTemplate::new(
        "particle.simulate",
        "Particle Simulate",
        NodeCategory::Geometry,
    )
    .with_input(geometry_input("emitter"))
    .with_variadic_input_group(field_input("force"))
    .with_output(geometry_output())
    .with_param(float_parameter("rate", 60.0))
    .with_param(float_parameter("life", 60.0))
    .with_param(float_parameter("life_variance", 0.0))
    .with_param(int_parameter("max_points", PARTICLE_MAX_POINTS_DEFAULT))
    .with_param(int_parameter("seed", 0))
    .with_param(string_parameter("emit_from", "auto"))
    .with_param_options("emit_from", ["auto", "points", "path", "instances"])
    .with_param(float_parameter("jitter", 0.0))
    .with_param(string_parameter("velocity_mode", "fixed"))
    .with_param_options("velocity_mode", ["fixed", "random", "normal"])
    .with_param(channel2_parameter("initial_velocity", 0.0, 0.0))
    .with_param(float_parameter("initial_spread", 0.0))
    .with_param(channel2_parameter("force_direction", 0.0, 1.0))
    .with_param(float_parameter("drag", 0.0))
    .with_param_range("rate", 0.0..=1e7, 0.0..=1000.0)
    .with_param_range("life", 0.0..=1e6, 1.0..=300.0)
    .with_param_range("life_variance", 0.0..=1e6, 0.0..=100.0)
    .with_param_range("max_points", 0.0..=1e7, 0.0..=100_000.0)
    .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
    .with_param_range("jitter", 0.0..=1e6, 0.0..=100.0)
    .with_param_range("initial_velocity", -1e6..=1e6, -500.0..=500.0)
    .with_param_range("initial_spread", 0.0..=1e6, 0.0..=200.0)
    .with_param_range("force_direction", -1e6..=1e6, -1.0..=1.0)
    .with_param_range("drag", 0.0..=1e3, 0.0..=5.0)
    .with_param_group(
        "emission",
        ["rate", "life", "life_variance", "max_points", "seed"],
    )
    .with_param_group("emitter", ["emit_from", "jitter"])
    .with_param_group(
        "motion",
        ["velocity_mode", "initial_velocity", "initial_spread"],
    )
    .with_param_group("forces", ["force_direction", "drag"])
}

/// `scatter.points`: one instance of the source shape on every point of the
/// `points` input (copy-to-points). Placement comes from the point's `P`,
/// `rot`, `scale` and `pscale`; its other attributes ride onto the instance.
fn scatter_points() -> NodeTemplate {
    NodeTemplate::new("scatter.points", "Scatter Points", NodeCategory::Geometry)
        .with_input(InputPort {
            name: "points".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_variadic_input_group(InputPort {
            name: "instance_source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: "center_input".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "source_mode".into(),
            value: ParameterValue::String("sequential".into()),
        })
        .with_param_options("source_mode", ["sequential", "random"])
        .with_param(Parameter {
            key: "source_seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: PIECE_MODE_PARAM.into(),
            value: ParameterValue::String(PIECE_MODE_WHOLE.into()),
        })
        .with_param_options(PIECE_MODE_PARAM, [PIECE_MODE_WHOLE, PIECE_MODE_INSTANCES])
        .with_param_range("source_seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_group(
            "source",
            ["center_input", "piece_mode", "source_mode", "source_seed"],
        )
        // Placed by the points it stamps on, like `scatter.path_array`: the
        // section's `translate` is the node's one position.
        .with_transform_section()
        .with_param_role("translate", ParamRole::Position)
}

fn scatter_scatter() -> NodeTemplate {
    NodeTemplate::new("scatter.random", "Random Scatter", NodeCategory::Geometry)
        .with_variadic_input_group(InputPort {
            name: "instance_source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        })
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(Parameter {
            key: "count".into(),
            value: ParameterValue::Int(20),
        })
        .with_param(channel2_parameter("area", 200.0, 200.0))
        // Depth of the area; 0 keeps the scatter planar.
        .with_param(Parameter {
            key: "area_z".into(),
            value: ParameterValue::Float(0.0),
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(Parameter {
            key: "seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: "center_input".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "source_mode".into(),
            value: ParameterValue::String("sequential".into()),
        })
        .with_param_options("source_mode", ["sequential", "random"])
        .with_param(Parameter {
            key: "source_seed".into(),
            value: ParameterValue::Int(0),
        })
        .with_param(Parameter {
            key: PIECE_MODE_PARAM.into(),
            value: ParameterValue::String(PIECE_MODE_WHOLE.into()),
        })
        .with_param_options(PIECE_MODE_PARAM, [PIECE_MODE_WHOLE, PIECE_MODE_INSTANCES])
        .with_param_range("count", 0.0..=100000.0, 0.0..=500.0)
        .with_param_range("area", 0.0..=1e5, 0.0..=2000.0)
        .with_param_range("area_z", 0.0..=1e5, 0.0..=2000.0)
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_range("source_seed", 0.0..=1e9, 0.0..=1000.0)
        .with_param_role("center", ParamRole::Position)
        // `seed` places the points; `source_seed` picks which geometry lands
        // on each. Two seeds, two groups.
        .with_param_group("layout", ["count", "area", "area_z", "center", "seed"])
        .with_param_group(
            "source",
            ["center_input", "piece_mode", "source_mode", "source_seed"],
        )
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

/// `shape.line`: one open path from `start` to `end`.
///
/// `segments` is the number of edges, so the path carries `segments + 1`
/// points and the intermediate ones sit at even parameter steps — they exist
/// to give `field.apply` something to modulate along the line.
fn shape_line() -> NodeTemplate {
    NodeTemplate::new("shape.line", "Line", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel2_parameter("start", -50.0, 0.0))
        .with_param(channel2_parameter("end", 50.0, 0.0))
        .with_param(int_parameter("segments", 1))
        .with_param_range("start", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("end", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("segments", 1.0..=1000.0, 1.0..=64.0)
        // Both ends are points on the canvas, so both are `Position`. The
        // first one declared is also what a `Size` / `Direction` on the same
        // node would measure from; the line declares neither.
        .with_param_role("start", ParamRole::Position)
        .with_param_role("end", ParamRole::Position)
        // `start` is already the grabbable point, so the section's `translate`
        // declares no role of its own.
        .with_transform_section()
}

/// `shape.grid`: a lattice of open paths — `rows` horizontal lines and
/// `columns` vertical ones, so the geometry carries `rows + columns`
/// primitives.
///
/// The lines are the point of the node: for a lattice of loose *points* use
/// `scatter.grid`, which places instances instead of paths.
///
/// `rows` / `columns` stay separate `Int`s for the same reason
/// `scatter.grid`'s counts do: `Channel2` is a pair of float channels.
fn shape_grid() -> NodeTemplate {
    NodeTemplate::new("shape.grid", "Grid Lines", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        .with_param(channel2_parameter("center", 0.0, 0.0))
        .with_param(channel2_parameter("size", 100.0, 100.0))
        .with_param(int_parameter("rows", 3))
        .with_param(int_parameter("columns", 3))
        .with_param_range("center", -1e5..=1e5, -2000.0..=2000.0)
        .with_param_range("size", 0.0..=1e5, 0.0..=1000.0)
        .with_param_range("rows", 2.0..=1000.0, 2.0..=50.0)
        .with_param_range("columns", 2.0..=1000.0, 2.0..=50.0)
        // `size` is the lattice's full extent, not the offset from its
        // centre, so it is not a `Size` handle: dragging one would move the
        // corner at half the pointer's speed.
        .with_param_role("center", ParamRole::Position)
        // `center` stays the grabbable point; the section is the extra move.
        .with_transform_section()
}

fn shape_custom_path() -> NodeTemplate {
    NodeTemplate::new("shape.custom_path", "Custom Path", NodeCategory::Geometry)
        .with_output(OutputPort {
            name: "output".into(),
            data_type: DataTypeId::GEOMETRY,
        })
        // Pen-tool output (REQ-UI-011): control points with bezier tangent
        // offsets (zero tangent = corner). Read-only in Properties.
        .with_param(Parameter {
            key: "points".into(),
            value: ParameterValue::PathPoints(Vec::new()),
        })
        .with_param(Parameter {
            key: "closed".into(),
            value: ParameterValue::Bool(false),
        })
        // The control points *are* where this node is, and REQ-UI-011 already
        // moves a `PathPoints` node by shifting all of them; the section adds the
        // rotation and scale a path had to borrow a `geometry.transform` for.
        .with_transform_section()
}

/// `text.font`: resolves a family, weight, and style into a font face.
///
/// Utility rather than Geometry: the node produces a value, not geometry —
/// `text.layout` is the one that turns a string and this face into glyph
/// instances (`docs/implementation/M6-expression/typography.md`).
///
/// A family the machine does not have does **not** fail the evaluation. The
/// node answers with the built-in face and one warning, so opening someone
/// else's project renders text in the wrong font rather than rendering an
/// error (`ravel_core::text`).
fn text_font() -> NodeTemplate {
    NodeTemplate::new("text.font", "Font", NodeCategory::Utility)
        .with_output(OutputPort {
            name: "font".into(),
            data_type: DataTypeId::FONT,
        })
        .with_param(string_parameter("family", ravel_core::text::DEFAULT_FAMILY))
        .with_param(string_parameter("weight", "regular"))
        .with_param_options("weight", ravel_core::text::FONT_WEIGHTS)
        .with_param(string_parameter("style", "normal"))
        .with_param_options("style", ravel_core::text::FONT_STYLES)
}

/// `text.layout`: a string and a face become one instance per character.
///
/// Geometry rather than Utility: the output *is* geometry, in the same shape
/// `scatter.*` produces — an instance domain plus the glyph outlines in
/// `instance_sources` — so `rasterize` draws it, `geometry.merge` merges it,
/// and a field modulates it without any of them knowing what text is
/// (`docs/implementation/M6-expression/typography.md`, unit 2).
///
/// Per-character animation is **not** a parameter here. The node writes
/// `char_index` / `word_index` / `line_index` / `char_progress` / `advance`,
/// and `field.attribute` → `field.curve_remap` → `field.apply` does the
/// staggering; a Range Selector data model would be a second animation system
/// beside the one the unified channels already provide.
fn text_layout() -> NodeTemplate {
    NodeTemplate::new("text.layout", "Text Layout", NodeCategory::Geometry)
        .with_input(InputPort {
            name: "font".into(),
            accepted_types: vec![DataTypeId::FONT],
            is_param: false,
            is_variadic: false,
        })
        .with_output(geometry_output())
        .with_param(string_parameter("text", ""))
        .with_param(float_parameter("size", ravel_core::text::DEFAULT_SIZE))
        .with_param(float_parameter("tracking", 0.0))
        // Zero is not "no leading": it means the face's own
        // `ascender - descender + line_gap`, which is the only default that
        // stays right when the font changes.
        .with_param(float_parameter("leading", 0.0))
        .with_param(string_parameter("align", ravel_core::text::TEXT_ALIGNS[0]))
        .with_param_options("align", ravel_core::text::TEXT_ALIGNS)
        // Zero disables wrapping, so a title breaks only where its string does.
        .with_param(float_parameter("wrap_width", 0.0))
        .with_param(string_parameter(
            "anchor",
            ravel_core::text::TEXT_ANCHORS[0],
        ))
        .with_param_options("anchor", ravel_core::text::TEXT_ANCHORS)
        // Vertical is `vertical-rl`, and it re-reads `align` / `anchor` /
        // `wrap_width` against the swapped axes rather than adding
        // parameters of its own (`ravel_core::text::WritingMode`).
        .with_param(string_parameter(
            "writing_mode",
            ravel_core::text::TEXT_WRITING_MODES[0],
        ))
        .with_param_options("writing_mode", ravel_core::text::TEXT_WRITING_MODES)
        // `position`, not `center`: `anchor` and `align` decide how the block
        // is placed *against* this point, so it is the layout's origin rather
        // than the middle of anything (a `center`-anchored block does put its
        // middle here, but a `left` / `first_baseline` one does not).
        .with_param(channel2_parameter("position", 0.0, 0.0))
        .with_param_range("size", 0.0..=10000.0, 8.0..=400.0)
        .with_param_range("tracking", -1000.0..=1000.0, -20.0..=100.0)
        .with_param_range("leading", 0.0..=10000.0, 0.0..=400.0)
        .with_param_range("wrap_width", 0.0..=100000.0, 0.0..=2000.0)
        .with_param_range("position", -1e5..=1e5, -2000.0..=2000.0)
        // Declaring the role is the whole of what makes the block grabbable in
        // the Viewer (REQ-UI-011's movement semantics): without a position of
        // its own, moving text meant inserting a `geometry.transform`.
        .with_param_role("position", ParamRole::Position)
        .with_param_group("content", ["text"])
        .with_param_group("metrics", ["size", "tracking", "leading"])
        .with_param_group(
            "paragraph",
            ["writing_mode", "align", "wrap_width", "anchor"],
        )
        .with_param_group("placement", ["position"])
        // `position` is the layout's own origin, so it stays the grabbable point
        // and the section's `translate` declares no role.
        .with_transform_section()
}

/// `text.to_path`: flattens a text layout's character instances into one
/// geometry of outline paths.
///
/// The node the acceptance criterion "the converted geometry is affected by
/// fields" rests on (REQ-MOGRAPH-004, typography-plan unit 5). Each
/// character's placement is baked into its outline points and the
/// per-character attributes descend onto the Point domain, so
/// `field.noise` -> `field.apply(P)` on the **Point** domain distorts the
/// letter shapes themselves rather than moving whole characters about.
///
/// No parameters: what to convert is the input, and there is nothing to
/// decide. Not text-specific either — the operation flattens any instance
/// geometry, and a geometry with no instances passes straight through — but
/// it lives in the `text.` namespace because converting letters to outlines
/// is the workflow it exists for.
fn text_to_path() -> NodeTemplate {
    NodeTemplate::new("text.to_path", "Text To Path", NodeCategory::Geometry)
        .with_input(geometry_input("geometry"))
        .with_output(geometry_output())
}

/// `text.on_path`: re-places a text layout's character instances along a
/// path (typography-plan unit 4).
///
/// Only `P` and `rot` are rewritten, so the glyph outlines in
/// `instance_sources` and every per-character attribute (`char_index` /
/// `word_index` / `line_index` / `char_progress` / `advance`) survive — the
/// field-modulation entry point is the same after the node as before it.
///
/// The arc-length coordinate of a character is the running sum of the
/// `advance` column, not a component of `P`: `advance` is the writing-axis
/// step in **either** writing mode (`names::ADVANCE`), so vertical text runs
/// along the path instead of stacking every character at one arc length.
///
/// An unconnected `path` input passes the text straight through rather than
/// failing, for the reason the other `text.*` nodes give: a node the user
/// has just dropped in must not blank the frame.
fn text_on_path() -> NodeTemplate {
    NodeTemplate::new("text.on_path", "Text On Path", NodeCategory::Geometry)
        .with_input(geometry_input("text"))
        .with_input(geometry_input("path"))
        .with_output(geometry_output())
        .with_param(float_parameter("offset", 0.0))
        .with_param(float_parameter("spacing", 0.0))
        .with_param(string_parameter("align", "start"))
        .with_param_options("align", ["start", "center", "end"])
        .with_param(Parameter {
            key: "flip".into(),
            value: ParameterValue::Bool(false),
        })
        .with_param_range("offset", -100000.0..=100000.0, -2000.0..=2000.0)
        .with_param_range("spacing", -1000.0..=1000.0, -20.0..=100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::animation::channel::ChannelSource;
    use ravel_core::composition::Composition;
    use ravel_core::graph::Node;
    use ravel_core::graph::PortRetype;
    use ravel_core::id::NodeId;
    use ravel_core::registry::{TRANSFORM_SECTION_GROUP, TRANSFORM_SECTION_PARAMS};

    // ----- the output type a layer reference follows (CPO-4) ---------------

    /// A composition whose layers (ids from 1, bottom-most first) own a
    /// network whose `net.out` declares the given ports.
    fn comp_of(layers: &[&[(&str, DataTypeId)]]) -> Composition {
        use ravel_core::composition::Layer;
        use ravel_core::id::{CompId, LayerId};
        use ravel_core::types::FrameRate;

        layers.iter().enumerate().fold(
            Composition::new(CompId::new(1), "C", (16, 16), FrameRate::new(30, 1), 100),
            |comp, (index, ports)| {
                let mut out = Node::new(
                    NodeId::new(1000 + index as u64),
                    ravel_core::network::NET_OUT_TYPE_KEY,
                );
                for (name, data_type) in *ports {
                    out = out.with_input(*name, &[*data_type]);
                }
                let network = ravel_core::graph::Graph::new()
                    .add_node(out)
                    .expect("a fresh graph takes the Out node");
                comp.add_layer(Layer::new(LayerId::new(index as u64 + 1), "L", network))
            },
        )
    }

    /// A `layer.ref` node with `layer` / `port` set as given.
    /// The same node with its target written in the **numeric** spelling — the
    /// shape a pre-v13 document whose upgrade could not run still carries.
    fn numeric_target(mut node: Node) -> Node {
        for param in &mut node.parameters {
            if param.key == "layer" {
                param.value = ParameterValue::Int(1);
            }
        }
        node
    }

    fn layer_ref_node(layer: &str, port: &str) -> Node {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let mut node = reg
            .create_node("layer.ref", NodeId::new(1))
            .expect("layer.ref is registered");
        for param in &mut node.parameters {
            match param.key.as_str() {
                "layer" => param.value = ParameterValue::String(layer.into()),
                "port" => param.value = ParameterValue::String(port.into()),
                _ => {}
            }
        }
        node
    }

    fn changed(key: &str, value: &str) -> Parameter {
        Parameter {
            key: key.into(),
            value: ParameterValue::String(value.into()),
        }
    }

    fn retype(data_type: DataTypeId) -> Vec<PortRetype> {
        vec![PortRetype {
            port: "output".into(),
            data_type,
        }]
    }

    /// **Either** parameter decides the type: the port names it, and the
    /// layer says whose port it is. The one not being edited is read off the
    /// node, so a layer whose same-named port carries something else retypes
    /// the output too.
    #[test]
    fn a_layer_reference_output_follows_the_port_it_names() {
        let comp = comp_of(&[
            &[
                ("frame", DataTypeId::FRAME_BUFFER),
                ("geo", DataTypeId::GEOMETRY),
            ],
            &[("frame", DataTypeId::GEOMETRY)],
        ]);

        assert_eq!(
            dependent_port_updates(
                &layer_ref_node("1", "frame"),
                &changed("port", "geo"),
                Some(&comp)
            ),
            retype(DataTypeId::GEOMETRY),
            "the port picked decides the type"
        );
        assert_eq!(
            dependent_port_updates(
                &layer_ref_node("1", "frame"),
                &changed("layer", "2"),
                Some(&comp)
            ),
            retype(DataTypeId::GEOMETRY),
            "`frame` is geometry on layer 2, so changing the layer retypes it"
        );
        assert_eq!(
            dependent_port_updates(
                &layer_ref_node("2", "frame"),
                &changed("layer", "1"),
                Some(&comp)
            ),
            retype(DataTypeId::FRAME_BUFFER),
            "and back again"
        );
    }

    /// Every way the reference fails to resolve leaves the declared type
    /// alone. A reference that broke mid-edit must not take the edges the
    /// output feeds with it.
    #[test]
    fn an_unresolvable_layer_reference_retypes_nothing() {
        let comp = comp_of(&[&[("frame", DataTypeId::FRAME_BUFFER)]]);

        for (why, node, edit, against) in [
            (
                "no composition to resolve against",
                layer_ref_node("1", "frame"),
                changed("port", "frame"),
                None,
            ),
            (
                "no layer picked",
                layer_ref_node("", "frame"),
                changed("port", "frame"),
                Some(&comp),
            ),
            (
                "a layer the composition does not hold",
                layer_ref_node("404", "frame"),
                changed("port", "frame"),
                Some(&comp),
            ),
            (
                "a port the target does not have",
                layer_ref_node("1", "frame"),
                changed("port", "geo"),
                Some(&comp),
            ),
            (
                "another parameter entirely",
                layer_ref_node("1", "frame"),
                changed("nothing", "geo"),
                Some(&comp),
            ),
            // The numeric spelling names a layer nothing reads: the processor
            // takes this parameter with `str_or`, so an `Int` reaches
            // evaluation as a number and the reference does not resolve
            // (`ParameterValue::static_identifier` states the rule). Retyping
            // the output for it would make the graph declare a type the
            // evaluator refuses to produce — a pre-v13 document whose upgrade
            // could not run is exactly this state (`LOW-CORE-06`).
            (
                "a target in the numeric spelling the evaluator does not read",
                numeric_target(layer_ref_node("1", "frame")),
                changed("port", "frame"),
                Some(&comp),
            ),
        ] {
            assert!(
                dependent_port_updates(&node, &edit, against).is_empty(),
                "{why}"
            );
        }

        // A layer whose network has no `net.out` node at all.
        let no_out = {
            use ravel_core::composition::Layer;
            use ravel_core::id::{CompId, LayerId};
            use ravel_core::types::FrameRate;
            Composition::new(CompId::new(1), "C", (16, 16), FrameRate::new(30, 1), 100).add_layer(
                Layer::new(LayerId::new(1), "L", ravel_core::graph::Graph::new()),
            )
        };
        assert!(
            dependent_port_updates(
                &layer_ref_node("1", "frame"),
                &changed("port", "frame"),
                Some(&no_out)
            )
            .is_empty(),
            "a network with no Out node offers no type"
        );
    }

    /// No other node type has an output a parameter decides, so nothing else
    /// is retyped by an edit.
    #[test]
    fn only_a_layer_reference_has_an_output_its_parameters_decide() {
        let comp = comp_of(&[&[("frame", DataTypeId::FRAME_BUFFER)]]);
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for template in reg.all_templates() {
            if template.type_key == "layer.ref" {
                continue;
            }
            let node = template.create_node(NodeId::new(2));
            for key in ["layer", "port"] {
                assert!(
                    dependent_port_updates(&node, &changed(key, "geo"), Some(&comp)).is_empty(),
                    "{} retyped an output",
                    template.type_key
                );
            }
        }
    }

    /// The constant value of a template-declared channel. Template defaults
    /// are always constants, so anything else is a declaration bug.
    fn constant_of(channel: &AnimationChannel) -> f32 {
        match channel.source {
            ChannelSource::Constant(v) => v,
            ref other => panic!("template default is not a constant: {other:?}"),
        }
    }

    /// Every component value a parameter declares, in order.
    fn default_components(value: &ParameterValue) -> Vec<f32> {
        match value {
            ParameterValue::Float(v) => vec![*v],
            ParameterValue::Int(v) => vec![*v as f32],
            ParameterValue::Channel(ch) => vec![constant_of(ch)],
            ParameterValue::Channel2(chs) => chs.iter().map(constant_of).collect(),
            ParameterValue::Channel3(chs) => chs.iter().map(constant_of).collect(),
            ParameterValue::Channel4(chs) => chs.iter().map(constant_of).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn register_all_builtins() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        assert_eq!(reg.all_templates().count(), 142);
    }

    #[test]
    fn builtins_cover_expected_categories() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        assert_eq!(reg.list_by_category(NodeCategory::Geometry).len(), 47);
        assert_eq!(reg.list_by_category(NodeCategory::Scene).len(), 5);
        assert_eq!(reg.list_by_category(NodeCategory::Field).len(), 23);
        assert_eq!(reg.list_by_category(NodeCategory::Image).len(), 25);
        assert_eq!(reg.list_by_category(NodeCategory::Color).len(), 11);
        assert_eq!(reg.list_by_category(NodeCategory::Time).len(), 3);
        assert_eq!(reg.list_by_category(NodeCategory::Utility).len(), 28);
    }

    /// Each `field.compose` arity declares one `FIELD` input per component,
    /// named after it, and one `FIELD` output. The port *count* is what the
    /// arity decides here — a Vec2 compose reading three inputs would build a
    /// Vec2 out of two of them and silently drop the third.
    #[test]
    fn field_compose_arities_declare_one_input_per_component() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for (type_key, components) in [
            (FIELD_COMPOSE_VEC2, 2),
            (FIELD_COMPOSE_VEC3, 3),
            (FIELD_COMPOSE_VEC4, 4),
        ] {
            let t = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            let names: Vec<&str> = t.inputs.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, FIELD_COMPONENTS[..components], "{type_key}");
            for port in &t.inputs {
                assert_eq!(port.accepted_types, [DataTypeId::FIELD], "{type_key}");
            }
            assert_eq!(t.outputs.len(), 1, "{type_key}");
            assert_eq!(t.outputs[0].data_type, DataTypeId::FIELD, "{type_key}");
        }
    }

    /// The scalar-answering transforms take one field and give one back, and
    /// `field.component` offers a closed set of component names rather than a
    /// free string.
    #[test]
    fn field_transforms_declare_one_field_in_and_one_out() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for type_key in ["field.length", "field.angle", "field.component"] {
            let t = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            assert_eq!(t.inputs.len(), 1, "{type_key}");
            assert_eq!(
                t.inputs[0].accepted_types,
                [DataTypeId::FIELD],
                "{type_key}"
            );
            assert_eq!(t.outputs.len(), 1, "{type_key}");
            assert_eq!(t.outputs[0].data_type, DataTypeId::FIELD, "{type_key}");
        }
        let component = reg.get("field.component").expect("field.component");
        assert_eq!(
            component.param_option_values("component"),
            Some(&FIELD_COMPONENTS.map(String::from)[..]),
        );
    }

    /// Each `vector.construct` arity outputs its own vector type and declares
    /// exactly its component parameters — a Vec2 must not carry a `z`.
    #[test]
    fn vector_construct_arities_declare_their_components() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for (type_key, data_type, components) in [
            (VECTOR_CONSTRUCT_VEC2, DataTypeId::VEC2, 2),
            (VECTOR_CONSTRUCT_VEC3, DataTypeId::VEC3, 3),
            (VECTOR_CONSTRUCT_VEC4, DataTypeId::VEC4, 4),
        ] {
            let t = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            assert!(t.inputs.is_empty(), "{type_key} declares no fixed inputs");
            assert_eq!(t.outputs.len(), 1, "{type_key}");
            assert_eq!(t.outputs[0].data_type, data_type, "{type_key}");
            let keys: Vec<&str> = t.default_params.iter().map(|p| p.key.as_str()).collect();
            assert_eq!(keys, VECTOR_COMPONENT_KEYS[..components], "{type_key}");
            for key in keys {
                assert!(
                    matches!(
                        t.default_params
                            .iter()
                            .find(|p| p.key == key)
                            .map(|p| &p.value),
                        Some(ParameterValue::Float(v)) if *v == 0.0
                    ),
                    "{type_key} {key} defaults to Float(0.0)"
                );
                assert!(
                    reg.param_range(type_key, key).is_some(),
                    "{type_key} {key} has an editing range"
                );
            }
        }
    }

    /// Each `vector.split` arity takes exactly its own vector type and
    /// declares one Scalar output per component, named for that component.
    #[test]
    fn vector_split_arities_declare_one_output_per_component() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for (type_key, data_type, components) in [
            (VECTOR_SPLIT_VEC2, DataTypeId::VEC2, 2),
            (VECTOR_SPLIT_VEC3, DataTypeId::VEC3, 3),
            (VECTOR_SPLIT_VEC4, DataTypeId::VEC4, 4),
        ] {
            let t = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            assert_eq!(t.inputs.len(), 1, "{type_key}");
            assert_eq!(t.inputs[0].accepted_types, [data_type], "{type_key}");
            let names: Vec<&str> = t.outputs.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, VECTOR_COMPONENT_KEYS[..components], "{type_key}");
            assert!(
                t.outputs.iter().all(|p| p.data_type == DataTypeId::SCALAR),
                "{type_key} splits into scalars"
            );
            assert!(t.default_params.is_empty(), "{type_key} has no parameters");
        }
    }

    /// `vector.swizzle` fixes its *output* arity in the `type_key` and seeds
    /// the pattern with the identity for that arity, so a freshly placed node
    /// evaluates. The input accepts every arity.
    #[test]
    fn vector_swizzle_arities_seed_the_identity_pattern() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for (type_key, data_type, pattern) in [
            (VECTOR_SWIZZLE_VEC2, DataTypeId::VEC2, "xy"),
            (VECTOR_SWIZZLE_VEC3, DataTypeId::VEC3, "xyz"),
            (VECTOR_SWIZZLE_VEC4, DataTypeId::VEC4, "xyzw"),
        ] {
            let t = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            assert_eq!(t.inputs.len(), 1, "{type_key}");
            assert_eq!(
                t.inputs[0].accepted_types,
                [DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4],
                "{type_key} takes any arity"
            );
            assert_eq!(t.outputs.len(), 1, "{type_key}");
            assert_eq!(t.outputs[0].data_type, data_type, "{type_key}");
            assert!(
                matches!(
                    t.default_params
                        .iter()
                        .find(|p| p.key == VECTOR_SWIZZLE_PATTERN)
                        .map(|p| &p.value),
                    Some(ParameterValue::String(p)) if p == pattern
                ),
                "{type_key} defaults to {pattern:?}"
            );
        }
    }

    /// `math.scalar` ships with `a` already exposed. Pinned two ways because
    /// the template writes the port by hand: it has to be the *only* input, so
    /// the `is_param` ports still come last, and it has to be byte-identical to
    /// what `expose_param_port` would have pushed — a port that differs is one
    /// the graph would refuse to re-create after a remove.
    #[test]
    fn math_scalar_ships_with_a_exposed() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let id = ravel_core::id::NodeId::new(1);
        let node = reg.create_node("math.scalar", id).unwrap();
        assert_eq!(node.inputs.len(), 1, "`a` is the only input");
        assert_eq!(node.inputs[0].name, "a");
        assert!(node.inputs[0].is_param);

        // The same node with the port removed and re-exposed the ordinary way
        // must be indistinguishable from the one the template built.
        let graph = ravel_core::graph::Graph::new()
            .add_node(node.clone())
            .expect("a fresh graph accepts the node")
            .remove_param_port(id, "a")
            .expect("the template's port is removable")
            .expose_param_port(id, "a")
            .expect("and re-exposable");
        assert_eq!(graph.node(id).unwrap().inputs, node.inputs);
    }

    #[test]
    fn enum_params_declare_their_options() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let ops = reg.param_options("math.scalar", "op").unwrap();
        assert_eq!(ops, MATH_SCALAR_OPS);
        let merge_ops = reg.param_options("image.merge", "operation").unwrap();
        assert_eq!(merge_ops, ["over", "add", "multiply"]);
        // Numeric parameters carry no option set.
        assert!(reg.param_options("math.scalar", "a").is_none());
    }

    #[test]
    fn closed_attribute_parameter_options_match_the_processor_contracts() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for type_key in ["attribute.set", "attribute.delete"] {
            assert_eq!(
                reg.param_options(type_key, "domain").unwrap(),
                ATTRIBUTE_DOMAINS,
                "{type_key}.domain"
            );
        }
        for key in ["source_domain", "target_domain"] {
            assert_eq!(
                reg.param_options("attribute.transfer", key).unwrap(),
                ATTRIBUTE_DOMAINS,
                "attribute.transfer.{key}"
            );
        }
        // Every parameter that takes a domain declares its option set, so a
        // new node cannot reintroduce a free-text domain.
        let mut seen = 0;
        for template in reg.all_templates() {
            let type_key = &template.type_key;
            for parameter in &template.default_params {
                if parameter.key == "domain" || parameter.key.ends_with("_domain") {
                    seen += 1;
                    assert!(
                        reg.param_options(type_key, &parameter.key).is_some(),
                        "{type_key}.{} has no declared options",
                        parameter.key
                    );
                }
            }
        }
        assert!(seen >= 10, "found only {seen} domain parameters");
        assert_eq!(
            reg.param_options("attribute.promote", "aggregate").unwrap(),
            ATTRIBUTE_AGGREGATES
        );
        assert_eq!(
            reg.param_options("field.falloff", "shape").unwrap(),
            FALLOFF_SHAPES
        );
    }

    #[test]
    fn math_curve_declares_its_curve_and_extrapolation_options() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let template = reg.get("math.curve").unwrap();
        assert!(matches!(
            template
                .default_params
                .iter()
                .find(|parameter| parameter.key == "curve")
                .map(|parameter| &parameter.value),
            Some(ParameterValue::Curve(_))
        ));
        assert_eq!(
            reg.param_options("math.curve", "extrapolation").unwrap(),
            ["clamp", "repeat", "extend"]
        );
    }

    /// `color.ramp` declares the ramp as a `Ramp` parameter and answers a
    /// `COLOR`, and it declares **no** `extrapolation`: the clamp is the ramp's
    /// own, so an options list here would promise modes the node does not have.
    #[test]
    fn color_ramp_declares_a_ramp_parameter_and_a_color_output() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let template = reg.get("color.ramp").unwrap();
        assert!(matches!(
            template
                .default_params
                .iter()
                .find(|parameter| parameter.key == "stops")
                .map(|parameter| &parameter.value),
            Some(ParameterValue::Ramp(_))
        ));
        assert_eq!(template.outputs.len(), 1);
        assert_eq!(template.outputs[0].data_type, DataTypeId::COLOR);
        assert!(
            template
                .default_params
                .iter()
                .all(|parameter| parameter.key != "extrapolation")
        );
    }

    #[test]
    fn constant_node_has_no_inputs() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let tmpl = reg.get("value.constant").unwrap();
        assert!(tmpl.inputs.is_empty());
        assert_eq!(tmpl.outputs.len(), 1);
    }

    #[test]
    fn vector_constant_arities_declare_their_value_channels() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for (type_key, data_type, expected) in [
            (CONSTANT_VEC2, DataTypeId::VEC2, vec![0.0, 0.0]),
            (CONSTANT_VEC3, DataTypeId::VEC3, vec![0.0, 0.0, 0.0]),
            (CONSTANT_VEC4, DataTypeId::VEC4, vec![0.0, 0.0, 0.0, 0.0]),
        ] {
            let template = reg.get(type_key).unwrap_or_else(|| panic!("{type_key}"));
            assert!(template.inputs.is_empty(), "{type_key} declares no inputs");
            assert_eq!(template.outputs.len(), 1, "{type_key}");
            assert_eq!(template.outputs[0].data_type, data_type, "{type_key}");
            assert_eq!(template.default_params.len(), 1, "{type_key}");
            assert_eq!(template.default_params[0].key, "value");
            assert_eq!(
                default_components(&template.default_params[0].value),
                expected
            );
            assert!(template.param_range("value").is_some(), "{type_key}.value");
        }
    }

    #[test]
    fn merge_node_has_two_inputs() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let tmpl = reg.get("image.merge").unwrap();
        assert_eq!(tmpl.inputs.len(), 2);
        assert_eq!(tmpl.inputs[0].name, "A");
        assert_eq!(tmpl.inputs[1].name, "B");
    }

    #[test]
    fn scatter_templates_enable_center_input_by_default() {
        let mut registry = NodeRegistry::new();
        register_builtins(&mut registry);

        for type_key in [
            "scatter.grid",
            "scatter.circular",
            "scatter.path",
            "scatter.points",
            "scatter.random",
        ] {
            let template = registry.get(type_key).unwrap();
            let center_input = template
                .default_params
                .iter()
                .find(|parameter| parameter.key == "center_input")
                .unwrap_or_else(|| panic!("{type_key} missing center_input"));
            assert_eq!(center_input.value, ParameterValue::Bool(true));
            assert!(template.param_range("center_input").is_none());

            let source_mode = template
                .default_params
                .iter()
                .find(|parameter| parameter.key == "source_mode")
                .unwrap_or_else(|| panic!("{type_key} missing source_mode"));
            assert_eq!(
                source_mode.value,
                ParameterValue::String("sequential".into())
            );
            assert_eq!(
                template.param_option_values("source_mode").unwrap(),
                ["sequential", "random"]
            );

            let source_seed = template
                .default_params
                .iter()
                .find(|parameter| parameter.key == "source_seed")
                .unwrap_or_else(|| panic!("{type_key} missing source_seed"));
            assert_eq!(source_seed.value, ParameterValue::Int(0));
            assert!(template.param_range("source_seed").is_some());

            let variadic_start = template.inputs.len();
            assert_eq!(
                variadic_start,
                usize::from(type_key == "scatter.path" || type_key == "scatter.points")
            );
            let node = template.create_node(ravel_core::id::NodeId::new(99));
            assert_eq!(node.inputs.len(), variadic_start + 1);
            assert!(node.inputs[variadic_start].is_variadic);
            assert_eq!(node.inputs[variadic_start].name, "instance_source");
        }
    }

    /// Vector parameters are declared once, not once per component: a
    /// `Channel2` / `Channel3` carries a single key, a single range, and a
    /// single parameter port.
    #[test]
    fn attribute_set_value_arity_follows_the_type() {
        for (type_name, arity) in [
            ("f32", 1),
            ("vec2", 2),
            ("vec3", 3),
            ("vec4", 4),
            ("color", 4),
            // The types that read `int_value` / `bool_value` / `string_value`
            // carry `value` along as an inert single channel.
            ("i32", 1),
            ("bool", 1),
            ("string", 1),
            ("nonsense", 1),
        ] {
            assert_eq!(attribute_set_value_arity(type_name), arity, "{type_name}");
        }
        assert_eq!(attribute_set_value_defaults("color"), &[0.0, 0.0, 0.0, 1.0]);
        assert_eq!(attribute_set_value_defaults("vec4"), &[0.0, 0.0, 0.0, 0.0]);
    }

    /// Retyping keeps the components both shapes share and fills the rest from
    /// the type's defaults; widening then narrowing is not expected to restore
    /// what narrowing dropped.
    #[test]
    fn attribute_set_value_retyping_keeps_shared_components() {
        let sample = |value: &ParameterValue| -> Vec<f32> {
            value
                .channels()
                .unwrap()
                .iter()
                .map(constant_of)
                .collect::<Vec<_>>()
        };
        let scalar = ParameterValue::Float(7.0);
        let widened = attribute_set_value_for_type("vec3", &scalar).unwrap();
        assert_eq!(sample(&widened), vec![7.0, 0.0, 0.0], "x survives");
        assert!(matches!(widened, ParameterValue::Channel3(_)));

        let coloured = attribute_set_value_for_type("color", &scalar).unwrap();
        assert_eq!(
            sample(&coloured),
            vec![7.0, 0.0, 0.0, 1.0],
            "colour alpha fills from its own default"
        );

        let narrowed = attribute_set_value_for_type("f32", &widened).unwrap();
        assert_eq!(sample(&narrowed), vec![7.0]);
        assert!(matches!(narrowed, ParameterValue::Channel(_)));

        // A value with no float components cannot be reshaped.
        assert!(attribute_set_value_for_type("vec2", &ParameterValue::Bool(true)).is_none());
    }

    /// A keyframed component keeps its curve across a retype.
    #[test]
    fn attribute_set_value_retyping_preserves_keyframes() {
        use ravel_core::animation::curve::KeyframeCurve;
        use ravel_core::animation::interpolation::Interpolation;
        let mut curve = KeyframeCurve::new();
        curve.insert(0, 0.0, Interpolation::Linear);
        curve.insert(10, 100.0, Interpolation::Linear);
        let existing = ParameterValue::Channel(AnimationChannel::keyframes(curve));
        let ParameterValue::Channel2(chs) =
            attribute_set_value_for_type("vec2", &existing).unwrap()
        else {
            panic!("expected Channel2");
        };
        assert!(matches!(
            chs[0].source,
            ravel_core::animation::channel::ChannelSource::Keyframes(_)
        ));
        assert_eq!(constant_of(&chs[1]), 0.0);
    }

    #[test]
    fn dependent_updates_reshape_only_attribute_set_value() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let node = reg
            .create_node("attribute.set", ravel_core::id::NodeId::new(1))
            .unwrap();
        let to_vec3 = Parameter {
            key: "type".into(),
            value: ParameterValue::String("vec3".into()),
        };
        let updates = dependent_param_updates(&node, &to_vec3);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].key, "value");
        assert!(matches!(updates[0].value, ParameterValue::Channel3(_)));

        // Same type: nothing to reshape.
        let to_f32 = Parameter {
            key: "type".into(),
            value: ParameterValue::String("f32".into()),
        };
        assert!(dependent_param_updates(&node, &to_f32).is_empty());
        // Another parameter of the same node, and another node type.
        let name = Parameter {
            key: "name".into(),
            value: ParameterValue::String("Cd".into()),
        };
        assert!(dependent_param_updates(&node, &name).is_empty());
        let other = reg
            .create_node("shape.rect", ravel_core::id::NodeId::new(2))
            .unwrap();
        assert!(dependent_param_updates(&other, &to_vec3).is_empty());
    }

    #[test]
    fn vector_params_are_declared_as_channels() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let arity = |type_key: &str, key: &str| {
            let value = &reg
                .get(type_key)
                .unwrap_or_else(|| panic!("{type_key}"))
                .default_params
                .iter()
                .find(|p| p.key == key)
                .unwrap_or_else(|| panic!("{type_key}.{key}"))
                .value;
            match value {
                ParameterValue::Channel2(chs) => chs.iter().map(constant_of).collect::<Vec<_>>(),
                ParameterValue::Channel3(chs) => chs.iter().map(constant_of).collect::<Vec<_>>(),
                other => panic!("{type_key}.{key} is {other:?}, not a vector channel"),
            }
        };
        // Defaults preserve the pre-fold behaviour: translate 0, scale 1,
        // rotation (0, 0, θ) with θ = 0, pivot 0.
        assert_eq!(
            arity("geometry.transform", "translate"),
            vec![0.0, 0.0, 0.0]
        );
        assert_eq!(arity("geometry.transform", "scale"), vec![1.0, 1.0, 1.0]);
        assert_eq!(arity("geometry.transform", "rotation"), vec![0.0, 0.0, 0.0]);
        assert_eq!(arity("geometry.transform", "pivot"), vec![0.0, 0.0, 0.0]);
        assert_eq!(arity("image.transform", "translate"), vec![0.0, 0.0, 0.0]);
        assert_eq!(arity("field.falloff", "center"), vec![0.0, 0.0, 0.0]);
        assert_eq!(arity("field.falloff", "direction"), vec![1.0, 0.0, 0.0]);
        assert_eq!(arity("shape.rect", "center"), vec![0.0, 0.0]);
        assert_eq!(arity("shape.ellipse", "radius"), vec![50.0, 50.0]);
        assert_eq!(arity("scatter.grid", "spacing"), vec![20.0, 20.0]);
        for type_key in [
            "shape.rect",
            "shape.ellipse",
            "shape.polygon",
            "shape.star",
            "scatter.grid",
            "scatter.circular",
            "scatter.random",
        ] {
            assert_eq!(arity(type_key, "center"), vec![0.0, 0.0], "{type_key}");
        }
        // No template keeps a folded component key any more.
        for tmpl in reg.all_templates() {
            for param in &tmpl.default_params {
                let folded = matches!(
                    param.key.as_str(),
                    "center_x"
                        | "center_y"
                        | "translate_x"
                        | "translate_y"
                        | "scale_x"
                        | "scale_y"
                        | "pivot_x"
                        | "pivot_y"
                        | "radius_x"
                        | "radius_y"
                        | "spacing_x"
                        | "spacing_y"
                        | "direction_x"
                        | "direction_y"
                        | "area_x"
                        | "area_y"
                );
                assert!(!folded, "{}.{} was not folded", tmpl.type_key, param.key);
            }
        }
        // `scatter.grid` counts are Int pairs and stay separate.
        assert!(matches!(
            reg.get("scatter.grid")
                .unwrap()
                .default_params
                .iter()
                .find(|p| p.key == "count_x")
                .map(|p| &p.value),
            Some(ParameterValue::Int(5))
        ));
    }

    /// Every built-in four-component parameter is classified, and the ones
    /// that are colours say so.
    ///
    /// A `Channel4` with no declaration renders as four numbered scrubs and
    /// its Timeline rows read `X`/`Y`/`Z`/`W` (`MED-APP-19`, `MED-APP-30`),
    /// so a new colour that forgets [`NodeTemplate::with_color_param`] is a
    /// silent regression — a swatch turning into four numbers. The list below
    /// is the whole set; anything else has to be added here on purpose.
    #[test]
    fn every_builtin_four_component_parameter_is_classified() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);

        // (`type_key`, `key`, is a colour). `attribute.set`'s `value` is not
        // here: it defaults to a 1-component channel and only widens to four
        // when `type` says so, which the next test covers.
        let expected: &[(&str, &str, bool)] = &[
            ("value.vec4", "value", false),
            ("color.constant", "color", true),
            ("image.rasterize", "color", true),
            ("scene.render", "color", true),
            ("scene.light", "color", true),
            ("generate.solid", "color", true),
            ("color.fill", "color", true),
            ("color.tint", "map_black", true),
            ("color.tint", "map_white", true),
            ("image.key", "key_color", true),
            ("generate.noise", "color_a", true),
            ("generate.noise", "color_b", true),
            ("generate.mandelbrot", "inside", true),
            ("generate.checkerboard", "color_a", true),
            ("generate.checkerboard", "color_b", true),
            ("image.glow", "color", true),
            ("image.drop_shadow", "color", true),
            ("image.stroke", "color", true),
            ("style.fill", "color", true),
            ("style.stroke", "color", true),
        ];

        let mut found: Vec<(String, String, bool)> = Vec::new();
        for tmpl in reg.all_templates() {
            for param in &tmpl.default_params {
                if !matches!(param.value, ParameterValue::Channel4(_)) {
                    continue;
                }
                found.push((
                    tmpl.type_key.clone(),
                    param.key.clone(),
                    tmpl.color_param(&param.key).is_some(),
                ));
            }
        }
        found.sort();
        let mut want: Vec<(String, String, bool)> = expected
            .iter()
            .map(|(t, k, c)| (t.to_string(), k.to_string(), *c))
            .collect();
        want.sort();
        assert_eq!(
            found, want,
            "a four-component parameter appeared, moved or lost its colour \
             declaration: an undeclared colour renders as four scrubs"
        );

        // A declaration on a key the template does not have is dead: it would
        // never be consulted and the colour it names would stay undrawn.
        for tmpl in reg.all_templates() {
            for key in tmpl.color_params.keys() {
                assert!(
                    tmpl.default_params.iter().any(|p| &p.key == key),
                    "{}.{key} is declared a colour but is not a parameter",
                    tmpl.type_key
                );
            }
        }
    }

    /// `attribute.set` writes a colour and a plain `vec4` through the *same*
    /// `Channel4` parameter, so its declaration reads `type` rather than
    /// holding unconditionally (`MED-APP-19`'s own example).
    #[test]
    fn attribute_set_is_a_colour_only_while_its_type_says_so() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);

        let node = reg.create_node("attribute.set", NodeId::new(1)).unwrap();
        let typed = |type_name: &str| {
            let mut node = node.clone();
            for param in &mut node.parameters {
                if param.key == "type" {
                    param.value = ParameterValue::String(type_name.into());
                }
                if param.key == "value" {
                    param.value = attribute_set_value_for_type(type_name, &param.value).unwrap();
                }
            }
            node
        };

        assert!(ravel_core::registry::is_color_parameter(
            &reg,
            &typed("color"),
            "value"
        ));
        assert!(!ravel_core::registry::is_color_parameter(
            &reg,
            &typed("vec4"),
            "value"
        ));
        // Fewer than four components is never a colour, whatever is declared.
        assert!(!ravel_core::registry::is_color_parameter(
            &reg,
            &typed("vec3"),
            "value"
        ));
    }

    /// A network-interface In node and the subnet node that promotes it have
    /// no template to declare anything, and `CustomPortType` offers `Color`
    /// and no `Vec4`: every four-component custom parameter is a colour.
    #[test]
    fn custom_port_nodes_read_four_components_as_a_colour() {
        let reg = NodeRegistry::new();
        let in_node = Node::new(NodeId::new(1), ravel_core::network::NET_IN_TYPE_KEY).with_param(
            "tint",
            ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        );
        assert!(ravel_core::registry::is_color_parameter(
            &reg, &in_node, "tint"
        ));

        // An unregistered ordinary type declares nothing, so the same value
        // is a vector.
        let plain = Node::new(NodeId::new(2), "some.node").with_param(
            "tint",
            ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ]),
        );
        assert!(!ravel_core::registry::is_color_parameter(
            &reg, &plain, "tint"
        ));
    }

    /// The shape sources declare what their vector parameters mean, so the
    /// Viewer's manipulator puts a handle on them without knowing any of these
    /// type keys. `shape.line` and `shape.grid` are named explicitly because
    /// they were added after the manipulator's other subjects and a new shape
    /// that forgets its roles is simply not grabbable.
    #[test]
    fn the_shape_sources_declare_what_their_vectors_mean() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);

        for (type_key, key, role) in [
            ("shape.rect", "center", ParamRole::Position),
            ("shape.ellipse", "center", ParamRole::Position),
            ("shape.ellipse", "radius", ParamRole::Size),
            ("shape.polygon", "center", ParamRole::Position),
            ("shape.star", "center", ParamRole::Position),
            ("shape.line", "start", ParamRole::Position),
            ("shape.line", "end", ParamRole::Position),
            ("shape.grid", "center", ParamRole::Position),
            ("scatter.grid", "center", ParamRole::Position),
            ("scatter.circular", "center", ParamRole::Position),
            ("scatter.random", "center", ParamRole::Position),
        ] {
            assert_eq!(
                reg.param_role(type_key, key),
                Some(role),
                "{type_key}.{key} declares no role"
            );
        }

        // A role names a point on the canvas: a scalar has no place to put a
        // handle, so declaring one would promise a grip that cannot exist.
        for tmpl in reg.all_templates() {
            for key in tmpl.param_roles.keys() {
                let value = &tmpl
                    .default_params
                    .iter()
                    .find(|param| &param.key == key)
                    .unwrap_or_else(|| {
                        panic!("{}.{key} has a role but no parameter", tmpl.type_key)
                    })
                    .value;
                assert!(
                    matches!(
                        value,
                        ParameterValue::Channel2(_) | ParameterValue::Channel3(_)
                    ),
                    "{}.{key} is {value:?}, which carries no canvas point",
                    tmpl.type_key
                );
            }
        }
    }

    /// `text.layout` carries its own origin so the Viewer's manipulator can
    /// grab the text block (REQ-UI-011's movement semantics limit that to
    /// nodes holding a position parameter of their own). The declaration is
    /// the whole mechanism, so a test on it is a test on the handle.
    #[test]
    fn text_layout_declares_its_origin_as_a_position() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);

        assert_eq!(
            reg.param_role("text.layout", "position"),
            Some(ParamRole::Position),
            "text.layout.position declares no role, so the block is not grabbable"
        );
        let node = reg
            .create_node("text.layout", ravel_core::id::NodeId::new(1))
            .expect("text.layout is registered");
        let position = node
            .parameters
            .iter()
            .find(|param| param.key == "position")
            .expect("text.layout declares a position parameter");
        assert!(
            matches!(position.value, ParameterValue::Channel2(_)),
            "text.layout.position is {:?}, which carries no canvas point",
            position.value
        );
    }

    /// The transform section **is** `geometry.transform`: the same spellings,
    /// the same defaults, the same ranges. One applying function serves both
    /// (`ravel_nodes::geometry::apply_transform`), so a drift here would be a
    /// node whose Properties rows no longer describe what the evaluator does.
    #[test]
    fn the_transform_section_declares_geometry_transforms_own_parameters() {
        let node = geometry_transform();
        let section = NodeTemplate::new("test.section", "Section", NodeCategory::Geometry)
            .with_transform_section();

        let declared: Vec<&str> = section
            .default_params
            .iter()
            .map(|param| param.key.as_str())
            .collect();
        assert_eq!(declared, TRANSFORM_SECTION_PARAMS);

        for key in TRANSFORM_SECTION_PARAMS {
            let of = |tmpl: &NodeTemplate| {
                tmpl.default_params
                    .iter()
                    .find(|param| param.key == key)
                    .unwrap_or_else(|| panic!("geometry.transform has no {key}"))
                    .value
                    .clone()
            };
            assert_eq!(of(&section), of(&node), "{key} defaults differ");
            assert_eq!(
                section.param_range(key),
                node.param_range(key),
                "{key} ranges differ"
            );
        }

        assert_eq!(
            section.param_group_declarations(),
            [(
                TRANSFORM_SECTION_GROUP.to_string(),
                TRANSFORM_SECTION_PARAMS.map(str::to_string).to_vec(),
            )]
        );
        // The section's own `translate` is not a Position: the node it sits on
        // decides that, because a node with two of them has the manipulator
        // writing whichever `find` reaches first.
        assert_eq!(section.param_role("translate"), None);
    }

    /// [`TRANSFORM_SECTION_NODES`] and the `.with_transform_section()` calls
    /// are two spellings of one fact, so they are checked against each other:
    /// `has_transform_section` is what every consumer asks, and a template
    /// that declares the parameters without being listed would carry rows the
    /// evaluator never applies.
    #[test]
    fn the_transform_section_list_matches_the_templates() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);

        for tmpl in reg.all_templates() {
            let declares = TRANSFORM_SECTION_PARAMS.iter().all(|key| {
                tmpl.default_params
                    .iter()
                    .any(|param| &param.key.as_str() == key)
            }) && tmpl
                .param_group_declarations()
                .iter()
                .any(|(name, _)| name == TRANSFORM_SECTION_GROUP);
            assert_eq!(
                declares,
                has_transform_section(&tmpl.type_key),
                "{} declares the section parameters but has_transform_section disagrees",
                tmpl.type_key
            );
        }
        for type_key in TRANSFORM_SECTION_NODES {
            assert!(
                reg.get(type_key).is_some(),
                "{type_key} is listed but is not a built-in"
            );
        }
    }

    #[test]
    fn every_numeric_param_declares_a_range() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            for param in &tmpl.default_params {
                let numeric = matches!(
                    param.value,
                    ParameterValue::Float(_)
                        | ParameterValue::Int(_)
                        | ParameterValue::Channel(_)
                        | ParameterValue::Channel2(_)
                        | ParameterValue::Channel3(_)
                );
                if numeric {
                    assert!(
                        tmpl.param_range(&param.key).is_some(),
                        "{}.{} has no ParamRange",
                        tmpl.type_key,
                        param.key
                    );
                }
            }
        }
    }

    #[test]
    fn ui_ranges_are_contained_in_hard_ranges() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            for (key, range) in &tmpl.param_ranges {
                assert!(
                    range.hard.start() <= range.ui.start() && range.ui.end() <= range.hard.end(),
                    "{}.{}: ui {:?} outside hard {:?}",
                    tmpl.type_key,
                    key,
                    range.ui,
                    range.hard
                );
            }
        }
    }

    #[test]
    fn default_values_lie_within_hard_ranges() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            for param in &tmpl.default_params {
                let Some(range) = tmpl.param_range(&param.key) else {
                    continue;
                };
                // A vector parameter declares one range shared by every
                // component, so each component must fit it.
                for value in default_components(&param.value) {
                    assert!(
                        range.hard.contains(&value),
                        "{}.{}: default {value} outside hard {:?}",
                        tmpl.type_key,
                        param.key,
                        range.hard
                    );
                }
            }
        }
    }
    /// Every key a built-in group declares must name a real parameter of that
    /// template. The sections drop an unknown key silently — that is
    /// deliberate, so a typo cannot break the panel — which means nothing but
    /// this test would ever report a parameter renamed out from under its
    /// group.
    #[test]
    fn declared_param_groups_name_real_parameters() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            for (group, keys) in tmpl.param_group_declarations() {
                for key in keys {
                    assert!(
                        tmpl.default_params.iter().any(|p| &p.key == key),
                        "{}: group {group:?} names parameter {key:?}, which it does not have",
                        tmpl.type_key
                    );
                }
            }
        }
    }

    /// The threshold `PGRP-2` set: a built-in template with **six or more**
    /// parameters declares groups. Below it a flat list still reads fine, so
    /// grouping is optional; above it the panel is the wall of rows the plan
    /// exists to break up. Without this test the next node with a dozen
    /// parameters would simply not be grouped and nothing would say so.
    #[test]
    fn every_built_in_with_six_or_more_parameters_declares_groups() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        let ungrouped: Vec<(&str, usize)> = reg
            .all_templates()
            .filter(|tmpl| tmpl.default_params.len() >= 6)
            .filter(|tmpl| tmpl.param_group_declarations().is_empty())
            .map(|tmpl| (tmpl.type_key.as_str(), tmpl.default_params.len()))
            .collect();
        assert!(
            ungrouped.is_empty(),
            "these templates are past the grouping threshold and declare none: {ungrouped:?}"
        );
    }

    /// A key may appear in at most one group of a template. A repeat is not a
    /// crash — the first declaration wins where the sections are built — but
    /// it always means one of the two declarations was meant to say something
    /// else.
    #[test]
    fn declared_param_groups_do_not_repeat_a_key() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            let mut seen = std::collections::HashSet::new();
            for (group, keys) in tmpl.param_group_declarations() {
                for key in keys {
                    assert!(
                        seen.insert(key),
                        "{}: parameter {key:?} is in two groups (second is {group:?})",
                        tmpl.type_key
                    );
                }
            }
        }
    }

    /// Every built-in that emits geometry is **classified**: it either
    /// declares the transform section or is named here as deliberately
    /// without one. Adding a geometry node and saying nothing about its
    /// placement fails this test, which is the only mechanism that makes the
    /// list exhaustive — a `&str` match cannot be.
    #[test]
    fn every_geometry_producing_built_in_decides_about_the_section() {
        // Operators. They pass a geometry through and change what it carries,
        // not where it is, so the placement belongs to whatever produced it;
        // wiring a `geometry.transform` in stays the way to move one branch of
        // a chain. `geometry.transform` is the section itself. `mesh.import`
        // is a source, but one with two outputs (scene and geometry) whose
        // placement is `scene.add`'s or `geometry.transform`'s: a section
        // would have to wrap a port record.
        const WITHOUT: &[&str] = &[
            "attribute.curveu",
            "attribute.delete",
            "attribute.path_sample",
            "attribute.promote",
            "attribute.set",
            "attribute.transfer",
            "field.apply",
            "geometry.blast",
            "geometry.connect",
            "geometry.bend",
            "geometry.distribute",
            "geometry.group_index",
            "geometry.repeat",
            "geometry.measure",
            "geometry.null",
            "geometry.resample",
            "geometry.iterate",
            "geometry.sort",
            "geometry.taper",
            "geometry.null",
            "geometry.switch",
            "geometry.transform",
            "geometry.twist",
            "particle.simulate",
            "mesh.import",
            "style.dash",
            "style.fill",
            "style.stroke",
            "text.on_path",
            "text.to_path",
        ];

        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            if !tmpl
                .outputs
                .iter()
                .any(|out| out.data_type == DataTypeId::GEOMETRY)
            {
                continue;
            }
            let key = tmpl.type_key.as_str();
            assert_ne!(
                has_transform_section(key),
                WITHOUT.contains(&key),
                "{key} emits geometry but is in neither list (or in both)"
            );
        }
        for key in WITHOUT {
            assert!(reg.get(key).is_some(), "{key} is listed but is no built-in");
        }
    }

    /// A node that declares the section carries **one** position: either its
    /// own or the section's `translate`, never both. The Viewer's manipulator
    /// takes the first role it finds, so two would make the drag target an
    /// accident of declaration order (`position_param`).
    #[test]
    fn a_section_node_declares_exactly_one_position() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for key in TRANSFORM_SECTION_NODES {
            let tmpl = reg.get(key).expect("a listed built-in");
            let positions: Vec<&str> = tmpl
                .default_params
                .iter()
                .filter(|param| tmpl.param_role(&param.key) == Some(ParamRole::Position))
                .map(|param| param.key.as_str())
                .collect();
            // `shape.line` is the one node with two ends, and both were
            // already positions before the section existed.
            let expected = if *key == "shape.line" { 2 } else { 1 };
            // `shape.custom_path` places itself by its control points, which
            // carry no role at all (REQ-UI-011 moves a `PathPoints` node by
            // shifting every point), so its section adds none either.
            let expected = if *key == "shape.custom_path" {
                0
            } else {
                expected
            };
            assert_eq!(
                positions.len(),
                expected,
                "{key} declares the positions {positions:?}"
            );
        }
    }

    /// A template that groups anything of **its own** groups all of its own:
    /// a leftover parameter would sit in the untitled leading section above
    /// the named ones, which reads as an oversight rather than a decision.
    ///
    /// The transform section does not trigger it. Its group is not the
    /// template author choosing to sort these rows — it arrives with
    /// `with_transform_section()`, one call, on types that grouped nothing
    /// before — and the layout it produces is the deliberate one the registry
    /// documents: the node's own parameters in the leading section, the
    /// section folded below them. A template that groups anything *else*
    /// still has to cover everything, and the section's own parameters count
    /// as grouped there.
    #[test]
    fn a_template_that_declares_groups_covers_every_parameter() {
        let mut reg = NodeRegistry::new();
        register_builtins(&mut reg);
        for tmpl in reg.all_templates() {
            if tmpl
                .param_group_declarations()
                .iter()
                .all(|(name, _)| name == TRANSFORM_SECTION_GROUP)
            {
                continue;
            }
            let grouped: std::collections::HashSet<&String> = tmpl
                .param_group_declarations()
                .iter()
                .flat_map(|(_, keys)| keys)
                .collect();
            for param in &tmpl.default_params {
                assert!(
                    grouped.contains(&param.key),
                    "{}: parameter {:?} is in no group",
                    tmpl.type_key,
                    param.key
                );
            }
        }
    }

    /// `SWEEP-3-02` / `MED-CORE-09`: every built-in template registered in the
    /// catalog must have a matching processor factory — verified without a GPU
    /// adapter so CI on headless runners catches a missing factory immediately.
    #[test]
    fn every_registered_template_has_a_processor_factory() {
        let catalog = builtin_catalog();
        let templates: Vec<_> = catalog.templates().all_templates().collect();
        assert!(!templates.is_empty(), "built-in catalog is populated");
        for tmpl in templates {
            assert!(
                catalog.processors().has_factory(&tmpl.type_key),
                "template {:?} has no registered processor factory",
                tmpl.type_key
            );
        }
    }

    /// `PLUG-1`: an unregistered `type_key` produces an explicit
    /// `UnknownNodeType` error instead of silently returning nothing.
    #[test]
    fn unknown_type_key_returns_explicit_error() {
        let processors = ProcessorRegistry::new();
        assert!(!processors.has_factory("plugin.does_not_exist"));
        assert_eq!(
            crate::registry::UnknownNodeType {
                type_key: "plugin.does_not_exist".into()
            }
            .to_string(),
            "unknown node type: plugin.does_not_exist"
        );
    }

    /// `PLUG-1`: built-in and plugin nodes register through the exact same
    /// `NodeCatalog` / `ProcessorRegistry` API and evaluate through `Evaluator`.
    #[test]
    fn custom_plugin_node_registers_and_evaluates_through_same_api() {
        use crate::registry::{BuiltinNode, ProcessorServices};
        use ravel_core::eval::{EvalContext, EvalScope, Evaluator, NodeProcessor, ResolvedParams};
        use ravel_core::graph::{Graph, Node};
        use ravel_core::id::NodeId;
        use ravel_core::types::{FrameRate, NodeData, Scalar};

        struct DoublePlugin;

        impl NodeProcessor for DoublePlugin {
            fn process(
                &self,
                _node: &Node,
                _ctx: &EvalContext,
                _inputs: &[Option<Arc<dyn NodeData>>],
                params: &ResolvedParams,
                _scope: &mut dyn EvalScope,
            ) -> anyhow::Result<Arc<dyn NodeData>> {
                Ok(Arc::new(Scalar(params.f32_or("x", 0.0) * 2.0)))
            }
        }

        struct DoublePluginNode;

        impl BuiltinNode for DoublePluginNode {
            const TYPE_KEY: &'static str = "plugin.double";

            fn template() -> NodeTemplate {
                NodeTemplate::new(Self::TYPE_KEY, "Double Plugin", NodeCategory::Utility)
                    .with_output(OutputPort {
                        name: "value".into(),
                        data_type: DataTypeId::SCALAR,
                    })
                    .with_param(float_parameter("x", 21.0))
            }

            fn build_processor(
                _node: &Node,
                _services: &mut ProcessorServices<'_>,
            ) -> Arc<dyn NodeProcessor> {
                Arc::new(DoublePlugin)
            }
        }

        let mut catalog = NodeCatalog::new();
        register_builtin_catalog(&mut catalog);
        catalog.register_node::<DoublePluginNode>();

        assert!(catalog.templates().get("plugin.double").is_some());
        assert!(catalog.processors().has_factory("plugin.double"));

        let node = catalog
            .templates()
            .create_node("plugin.double", NodeId::new(1))
            .expect("plugin node instantiates from the shared template registry");
        let graph = Graph::new().add_node(node).unwrap();
        let mut evaluator = Evaluator::new();
        evaluator.register(NodeId::new(1), Arc::new(DoublePlugin));
        let ctx = EvalContext::new(0, FrameRate::new(30, 1), (16, 16));
        let out = evaluator.evaluate(&graph, NodeId::new(1), &ctx).unwrap();
        assert_eq!(out.downcast_ref::<Scalar>().unwrap().0, 42.0);
    }

    /// Every built-in layer template in `ravel-core` instantiates against the
    /// full built-in node registry in `ravel-nodes`.
    #[test]
    fn every_builtin_layer_template_instantiates_against_full_registry() {
        let reg = builtin_registry();
        for template in ravel_core::composition::templates::builtin_layer_templates() {
            let network = template
                .instantiate(&reg)
                .unwrap_or_else(|err| panic!("layer template {} failed: {err}", template.key));
            assert!(
                ravel_core::network::find_in_node(&network).is_some(),
                "{}: missing net.in",
                template.key
            );
        }
    }

    /// Mechanical naming, category, and integer-parameter invariants (`OVERHAUL-2-01`).
    #[test]
    fn every_builtin_node_obeys_naming_category_and_integer_conventions() {
        let reg = builtin_registry();
        let integer_param_keys = [
            "seed",
            "source_seed",
            "octaves",
            "iterations",
            "max_iterations",
            "columns",
            "rows",
            "segments",
            "rings",
            "height_segments",
            "sides",
            "count",
            "count_x",
            "count_y",
            "count_z",
            "max_points",
        ];

        for template in reg.all_templates() {
            let key = template.type_key.as_str();
            assert!(
                key.contains('.'),
                "unprefixed built-in node type_key {key:?} violates <domain>.<name>"
            );
            assert!(
                !key.starts_with("comp.") || key == "comp.info",
                "user-facing built-in node {key:?} must not use the internal comp.* prefix"
            );

            let (domain, _) = key.split_once('.').unwrap();
            match domain {
                "color" => assert_eq!(
                    template.category,
                    NodeCategory::Color,
                    "{key} must live in NodeCategory::Color"
                ),
                "time" => assert_eq!(
                    template.category,
                    NodeCategory::Time,
                    "{key} must live in NodeCategory::Time"
                ),
                "field" => assert_eq!(
                    template.category,
                    NodeCategory::Field,
                    "{key} must live in NodeCategory::Field"
                ),
                "scene" => assert_eq!(
                    template.category,
                    NodeCategory::Scene,
                    "{key} must live in NodeCategory::Scene"
                ),
                "image" | "generate" => assert_eq!(
                    template.category,
                    NodeCategory::Image,
                    "{key} must live in NodeCategory::Image"
                ),
                _ => {}
            }

            for param in &template.default_params {
                if integer_param_keys.contains(&param.key.as_str()) {
                    assert!(
                        param.value.is_int_family(),
                        "{key}.{}: integer-named parameter must be Int/IntChannel, got {:?}",
                        param.key,
                        param.value
                    );
                }
            }
        }
    }
}
