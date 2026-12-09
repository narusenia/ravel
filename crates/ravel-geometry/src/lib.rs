// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Procedural geometry kernels, fields, WGSL field codegen, and polygon
//! triangulation for Ravel.
//!
//! Core geometry containers (`Geometry`, `AttributeArray`, `AttributeSet`,
//! `Primitive`, `Domain`, `names`, `rotation`) remain in [`ravel_core::geometry`]
//! so lightweight crates (`ravel-gpu`, `ravel-ui`, `ravel-project`) can inspect
//! geometry without rebuilding procedural kernels or depending on `earcut`.

pub mod absent;
pub mod deform;
pub mod distribute;
mod field;
mod field_wgsl;
pub mod index_group;
pub mod ops;
pub mod repeat;
pub mod triangulate;

pub use field::{
    AddField, AngleField, AttributeField, BlendField, CombineMode, ComponentField, ComponentMask,
    ComposeField, ConstantField, CurlNoiseField, CurveRemapField, DirectionToField, DivideField,
    ExpressionField, FalloffField, FalloffShape, Field, FieldApply, FieldError,
    FieldExpressionError, FieldSample, FieldValue, GradientField, ImageSamplerField, LengthField,
    MaxField, MinField, MultiplyField, NoiseField, NoiseType, RadialField, RampField,
    SubtractField, TimeField, TimeMode, apply_field, component_index, created_column,
    created_column_type, group_selection,
};
pub use field_wgsl::{
    APPLY_ROW_WIDTH, APPLY_WORKGROUP, ApplyKernelSpec, AttributeLookup, FieldProgram, FieldWgsl,
    MAX_FIELD_ATTRIBUTES, WgslFn, apply_kernel,
};
pub use ops::{
    AggregateMode, AttributeValue, ConnectInterpolation, ConnectMode, CurveUMode, GeometryOpError,
    Measure, PathArcTable, PathSample, SortMode, TransferMode, attribute_delete, attribute_set,
    attribute_set_in_group, attribute_transfer, blast, blast_with_options, bounds_center, connect,
    curve_u, drawn_bounds, element_hash, expand_instances, measure, path_sample, promote_attribute,
    promote_attribute_in_group, resample, sort, split_by_piece, stroke_reach,
};
pub use ravel_core::geometry::{
    AttrName, AttributeArray, AttributeSet, AttributeType, Domain, Geometry, GeometryError,
    GeometrySummary, InstanceColumns, InstanceColumns3, InstanceImage, InstancePlacement3,
    InstanceSource, InstanceTransform, MAX_INSTANCE_DEPTH, Positions, Primitive, names, rotation,
    wgsl_element_type,
};
pub use triangulate::Triangulator;
