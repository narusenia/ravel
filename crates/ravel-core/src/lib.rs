// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Core DAG evaluation engine, type system, and graph data structures for Ravel.

pub mod animation;
pub mod cache_budget;
pub mod color;
pub mod composition;
pub mod edit;
pub mod eval;
pub mod exposed;
pub mod expression;
pub mod geometry;
pub mod graph;
pub mod id;
#[cfg(feature = "logging")]
pub mod logging;
pub mod media;
pub mod network;
pub mod param_curve;
pub mod param_ramp;
pub mod registry;
pub mod runtime;
pub mod scene;
pub mod subgraph_template;
pub mod text;
pub mod types;
pub mod undo;
