// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Node editor preferences that outlive the panel that shows them.
//!
//! Defined in `ravel_project::ui_prefs` so headless persistence stays free of
//! `ravel-ui`, and re-exported here for UI callers.

pub use ravel_project::ui_prefs::{EdgeStyle, FlowDirection};
