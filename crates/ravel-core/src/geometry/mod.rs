// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Column-oriented geometry attributes with copy-on-write structural sharing.
//!
//! Procedural geometry operations, fields, WGSL field codegen, and polygon
//! triangulation live in the `ravel-geometry` crate so lightweight consumers
//! (`ravel-gpu`, `ravel-ui`, `ravel-project`) can inspect geometry without
//! compiling procedural kernels or depending on `earcut`.

mod attribute;
mod bounds;
mod container;
pub mod names;
pub mod rotation;

pub use attribute::{AttrName, AttributeArray, AttributeSet, AttributeType, GeometryError};
pub use bounds::{drawn_bounds, instance_extents, stroke_reach};
pub use container::{
    Domain, Geometry, GeometrySummary, InstanceColumns, InstanceColumns3, InstanceImage,
    InstancePlacement3, InstanceSource, InstanceTransform, MAX_INSTANCE_DEPTH, Positions,
    Primitive,
};

/// The WGSL type an attribute column of `ty` is declared as, or `None` for
/// `Str`. A column is a tightly packed `array<T>` of it.
///
/// `Vec3` is `vec3<f32>`, whose array stride is 16 bytes; `Color` and `Vec4`
/// are both `vec4<f32>`, so the type alone does not tell them apart.
pub const fn wgsl_element_type(ty: AttributeType) -> Option<&'static str> {
    match ty {
        AttributeType::F32 => Some("f32"),
        AttributeType::Vec2 => Some("vec2<f32>"),
        AttributeType::Vec3 => Some("vec3<f32>"),
        AttributeType::Vec4 | AttributeType::Color => Some("vec4<f32>"),
        AttributeType::I32 => Some("i32"),
        AttributeType::Bool => Some("u32"),
        AttributeType::Str => None,
    }
}
