// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Integration tests that mutate the process-global `ravel_i18n` locale.
//!
//! Kept in a separate binary from `integration` so locale switches never race
//! against tests that expect the default English catalog, and serialized inside
//! this binary through the shared [`TEST_LOCK`].

use std::sync::Mutex;

pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

mod localized_display_text;
mod node_hover_popover;
mod node_search_palette;
mod settings_apply;
mod settings_language;
