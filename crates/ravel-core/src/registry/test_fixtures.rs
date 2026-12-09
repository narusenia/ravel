// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal built-in-like node templates for `ravel-core` unit tests.
//!
//! Full built-in node definitions live in `ravel-nodes` (`OVERHAUL-1-01`).
//! `ravel-core` unit tests that exercise layer templates, `edit`, color
//! migration, and derived/contextual registry metadata register only the small
//! set of templates they directly reference here, avoiding a circular
//! dependency on `ravel-nodes`.

use crate::animation::channel::AnimationChannel;
use crate::graph::{InputPort, OutputPort, Parameter, ParameterValue};
use crate::id::DataTypeId;
use crate::registry::builtin::{ATTRIBUTE_SET_DEFAULT_TYPE, ATTRIBUTE_SET_TYPES};
use crate::registry::{
    ContextualKind, DerivedFrom, NodeCategory, NodeRegistry, NodeTemplate, SIZING_AUTO,
    SIZING_FIXED, SIZING_PARAM,
};

fn float_param(key: &str, v: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Float(v),
    }
}

fn string_param(key: &str, v: &str) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::String(v.into()),
    }
}

fn color_param(key: &str, rgba: [f32; 4]) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::Channel4(rgba.map(AnimationChannel::constant)),
    }
}

fn channel2_param(key: &str, x: f32, y: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::vec2(x, y),
    }
}

fn channel3_param(key: &str, x: f32, y: f32, z: f32) -> Parameter {
    Parameter {
        key: key.into(),
        value: ParameterValue::vec3(x, y, z),
    }
}

fn input(name: &str, ty: DataTypeId) -> InputPort {
    InputPort {
        name: name.into(),
        accepted_types: vec![ty],
        is_param: false,
        is_variadic: false,
    }
}

fn output(name: &str, ty: DataTypeId) -> OutputPort {
    OutputPort {
        name: name.into(),
        data_type: ty,
    }
}

/// Register the minimal set of node templates required by `ravel-core`'s own
/// unit tests.
pub(crate) fn register_test_builtins(reg: &mut NodeRegistry) {
    reg.register(
        NodeTemplate::new("value.constant", "Constant", NodeCategory::Utility)
            .with_output(output("value", DataTypeId::SCALAR))
            .with_param(float_param("value", 0.0)),
    );

    reg.register(
        NodeTemplate::new("color.constant", "RGB Color", NodeCategory::Color)
            .with_output(output("color", DataTypeId::COLOR))
            .with_param(color_param("color", [1.0, 1.0, 1.0, 1.0]))
            .with_color_param("color"),
    );

    reg.register(
        NodeTemplate::new("image.media", "Media", NodeCategory::Image)
            .with_output(output("frame", DataTypeId::FRAME_BUFFER))
            .with_param(string_param("asset_id", ""))
            .with_param(Parameter {
                key: "frame_offset".into(),
                value: ParameterValue::Int(0),
            }),
    );

    reg.register(NodeTemplate::new(
        "graph.subnet",
        "Subnet",
        NodeCategory::Utility,
    ));

    reg.register(
        NodeTemplate::new("layer.ref", "Layer Ref", NodeCategory::Utility)
            .with_output(output("output", DataTypeId::FRAME_BUFFER))
            .with_param(string_param("layer", ""))
            .with_param(string_param("port", "frame"))
            .with_contextual_param_options("layer", ContextualKind::CompLayer)
            .with_contextual_param_options("port", ContextualKind::LayerOutputPort),
    );

    reg.register(
        NodeTemplate::new("shape.rect", "Rectangle", NodeCategory::Geometry)
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(string_param(SIZING_PARAM, SIZING_FIXED))
            .with_param(channel2_param("center", 0.0, 0.0))
            .with_param(float_param("width", 200.0))
            .with_param(float_param("height", 200.0))
            .with_param_options(SIZING_PARAM, [SIZING_FIXED, SIZING_AUTO])
            .with_derived_params(
                ["center", "width", "height"],
                SIZING_PARAM,
                SIZING_AUTO,
                DerivedFrom::CompFrame,
            )
            .with_param_range("width", 0.0..=1e6, 0.0..=2000.0)
            .with_param_range("height", 0.0..=1e6, 0.0..=2000.0)
            .with_transform_section(),
    );

    reg.register(
        NodeTemplate::new("image.rasterize", "Rasterize", NodeCategory::Image)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_input(InputPort {
                name: "color".into(),
                accepted_types: vec![DataTypeId::COLOR, DataTypeId::VEC4],
                is_param: true,
                is_variadic: false,
            })
            .with_output(output("output", DataTypeId::FRAME_BUFFER))
            .with_param(Parameter {
                key: "fill".into(),
                value: ParameterValue::Bool(true),
            })
            .with_param(float_param("stroke_width", 2.0))
            .with_param(color_param("color", [1.0, 1.0, 1.0, 1.0]))
            .with_color_param("color"),
    );

    reg.register(
        NodeTemplate::new("shape.ellipse", "Ellipse", NodeCategory::Geometry)
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(channel2_param("center", 0.0, 0.0))
            .with_param(channel2_param("radius", 100.0, 100.0))
            .with_param(Parameter {
                key: "segments".into(),
                value: ParameterValue::Int(64),
            })
            .with_transform_section(),
    );

    reg.register(
        NodeTemplate::new("shape.polygon", "Polygon", NodeCategory::Geometry)
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(channel2_param("center", 0.0, 0.0))
            .with_param(float_param("radius", 100.0))
            .with_param(Parameter {
                key: "sides".into(),
                value: ParameterValue::Int(6),
            })
            .with_param_range("sides", 3.0..=128.0, 3.0..=24.0)
            .with_transform_section(),
    );

    reg.register(
        NodeTemplate::new("geometry.merge", "Geometry Merge", NodeCategory::Geometry)
            .with_variadic_input_group(input("input", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_transform_section(),
    );

    reg.register(
        NodeTemplate::new("scatter.grid", "Grid", NodeCategory::Geometry)
            .with_variadic_input_group(input("instance_source", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_transform_section(),
    );

    reg.register(
        NodeTemplate::new("geometry.iterate", "Iterate", NodeCategory::Geometry)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(Parameter {
                key: "iterations".into(),
                value: ParameterValue::Int(4),
            })
            .with_param(Parameter {
                key: "max_iterations".into(),
                value: ParameterValue::Int(256),
            })
            .with_param_range("iterations", 0.0..=10000.0, 0.0..=32.0),
    );

    reg.register(
        NodeTemplate::new("style.stroke", "Style Stroke", NodeCategory::Geometry)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(float_param("width", 2.0))
            .with_param(color_param("color", [1.0, 1.0, 1.0, 1.0]))
            .with_param(string_param("domain", "primitive"))
            .with_param(string_param("group", ""))
            .with_param(string_param("cap", "butt"))
            .with_param(string_param("join", "miter"))
            .with_param(string_param("stroke_align", "center"))
            .with_color_param("color")
            .with_param_range("width", 0.0..=1000.0, 0.0..=50.0),
    );

    reg.register(
        NodeTemplate::new("mesh.import", "Import Model", NodeCategory::Geometry)
            .with_output(output("geometry", DataTypeId::GEOMETRY))
            .with_output(output("scene", DataTypeId::SCENE))
            .with_param(string_param("asset_id", "")),
    );

    reg.register(
        NodeTemplate::new("scene.add", "Scene Add", NodeCategory::Scene)
            .with_input(InputPort {
                name: "object".into(),
                accepted_types: vec![DataTypeId::GEOMETRY, DataTypeId::SCENE],
                is_param: false,
                is_variadic: false,
            })
            .with_output(output("scene", DataTypeId::SCENE))
            .with_param(channel3_param("translate", 0.0, 0.0, 0.0))
            .with_param(channel3_param("rotation", 0.0, 0.0, 0.0))
            .with_param(channel3_param("scale", 1.0, 1.0, 1.0))
            .with_param(channel3_param("pivot", 0.0, 0.0, 0.0)),
    );

    reg.register(
        NodeTemplate::new("scene.camera", "Camera", NodeCategory::Scene)
            .with_output(output("scene", DataTypeId::SCENE))
            .with_param(channel3_param("position", 0.0, 0.0, 500.0))
            .with_param(channel3_param("target", 0.0, 0.0, 0.0))
            .with_param(float_param("fov", 45.0)),
    );

    reg.register(
        NodeTemplate::new("scene.merge", "Scene Merge", NodeCategory::Scene)
            .with_input(input("A", DataTypeId::SCENE))
            .with_input(input("B", DataTypeId::SCENE))
            .with_output(output("scene", DataTypeId::SCENE)),
    );

    reg.register(
        NodeTemplate::new("scene.render", "Scene Render", NodeCategory::Scene)
            .with_input(input("scene", DataTypeId::SCENE))
            .with_output(output("output", DataTypeId::FRAME_BUFFER)),
    );

    reg.register(
        NodeTemplate::new("image.blur", "Blur", NodeCategory::Image)
            .with_input(input("image", DataTypeId::FRAME_BUFFER))
            .with_output(output("output", DataTypeId::FRAME_BUFFER))
            .with_param(float_param("radius", 5.0))
            .with_param_range("radius", 0.0..=64.0, 0.0..=50.0),
    );

    reg.register(
        NodeTemplate::new("image.transform", "Transform", NodeCategory::Image)
            .with_input(input("image", DataTypeId::FRAME_BUFFER))
            .with_output(output("output", DataTypeId::FRAME_BUFFER))
            .with_param(channel3_param("translate", 0.0, 0.0, 0.0))
            .with_param(float_param("rotation", 0.0))
            .with_param(float_param("scale", 1.0)),
    );

    reg.register(
        NodeTemplate::new("geometry.transform", "Transform", NodeCategory::Geometry)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(channel3_param("translate", 0.0, 0.0, 0.0))
            .with_param(channel3_param("rotation", 0.0, 0.0, 0.0))
            .with_param(channel3_param("scale", 1.0, 1.0, 1.0))
            .with_param(Parameter {
                key: "use_centroid".into(),
                value: ParameterValue::Bool(true),
            })
            .with_param(channel3_param("pivot", 0.0, 0.0, 0.0)),
    );

    reg.register(
        NodeTemplate::new("attribute.set", "Attribute Set", NodeCategory::Geometry)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(string_param("domain", "point"))
            .with_param(string_param("name", ""))
            .with_param(string_param("type", ATTRIBUTE_SET_DEFAULT_TYPE))
            .with_param(Parameter {
                key: "value".into(),
                value: ParameterValue::Channel(AnimationChannel::constant(0.0)),
            })
            .with_param(Parameter {
                key: "int_value".into(),
                value: ParameterValue::Int(0),
            })
            .with_param(Parameter {
                key: "bool_value".into(),
                value: ParameterValue::Bool(false),
            })
            .with_param(string_param("string_value", ""))
            .with_param(string_param("group", ""))
            .with_param_options("type", ATTRIBUTE_SET_TYPES)
            .with_color_param_when("value", "type", "color"),
    );

    reg.register(
        NodeTemplate::new("generate.solid", "Solid", NodeCategory::Image)
            .with_output(output("output", DataTypeId::FRAME_BUFFER))
            .with_param(color_param("color", [1.0, 1.0, 1.0, 1.0]))
            .with_color_param("color"),
    );

    reg.register(
        NodeTemplate::new("style.fill", "Style Fill", NodeCategory::Geometry)
            .with_input(input("geometry", DataTypeId::GEOMETRY))
            .with_output(output("output", DataTypeId::GEOMETRY))
            .with_param(Parameter {
                key: "enabled".into(),
                value: ParameterValue::Bool(true),
            })
            .with_param(color_param("color", [1.0, 1.0, 1.0, 1.0]))
            .with_color_param("color"),
    );
}
