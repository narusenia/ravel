// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Undo/redo with structural sharing.
//!
//! [`UndoStack`] is an in-memory stack of `Graph` snapshots. Because `Graph`
//! uses `imbl::HashMap`, snapshots that share structure pay only for the
//! changed entries. Undo/redo is an O(1) pointer swap.

pub mod stack;

pub use stack::UndoStack;
