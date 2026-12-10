// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared type keys, port names, and parameter keys for built-in nodes.
//!
//! Centralizing these constants prevents silent divergence between node
//! definitions in `ravel-nodes` and UI tools / inspectors in `ravel-app`.

pub use ravel_core::network::{PARAM_CENTER, PORT_FRAME, PORT_SOURCE, SHAPE_TYPE_PREFIX};

// Built-in shape generator type keys
pub const TYPE_SHAPE_RECT: &str = "shape.rect";
pub const TYPE_SHAPE_ELLIPSE: &str = "shape.ellipse";
pub const TYPE_SHAPE_POLYGON: &str = "shape.polygon";
pub const TYPE_SHAPE_STAR: &str = "shape.star";
pub const TYPE_SHAPE_LINE: &str = "shape.line";
pub const TYPE_SHAPE_GRID: &str = "shape.grid";
pub const TYPE_SHAPE_CUSTOM_PATH: &str = "shape.custom_path";

// Built-in rasterize / image type keys
pub const TYPE_IMAGE_RASTERIZE: &str = "image.rasterize";

// Common port names
pub const PORT_OUTPUT: &str = "output";
pub const PORT_GEOMETRY: &str = "geometry";

// Common shape / path parameter keys
pub const PARAM_WIDTH: &str = "width";
pub const PARAM_HEIGHT: &str = "height";
pub const PARAM_RADIUS: &str = "radius";
pub const PARAM_OUTER_RADIUS: &str = "outer_radius";
pub const PARAM_POINTS: &str = "points";
pub const PARAM_CLOSED: &str = "closed";
