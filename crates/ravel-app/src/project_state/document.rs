// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Live document store and shared node registry entity.
//!
//! [`DocumentState`] is the sole owner of the live [`Document`], its undo
//! history ([`DocumentStore`]), and the session's [`NodeRegistry`]. It calls
//! `cx.notify()` **only** when the document content itself changes (live edits,
//! commits, reverts, undo/redo, loads/new replacements, or asset rederives),
//! never for save completion, GPU state changes, or viewer display toggles.

use gpui::Context;
use ravel_core::composition::Document;
use ravel_core::registry::NodeRegistry;
use ravel_ui::document::DocumentStore;
use std::sync::Arc;

/// GPUI entity owning the live [`Document`], its undo stack, and the shared
/// [`NodeRegistry`].
pub struct DocumentState {
    pub(super) store: DocumentStore,
    pub(super) registry: Arc<NodeRegistry>,
    revision: u64,
}

impl DocumentState {
    pub(crate) fn new(document: Document, registry: Arc<NodeRegistry>) -> Self {
        Self {
            store: DocumentStore::new(document),
            registry,
            revision: 0,
        }
    }

    pub fn document(&self) -> &Document {
        self.store.document()
    }

    /// Whether the live document currently holds uncommitted mid-gesture
    /// updates from [`ProjectState::apply_document`](super::ProjectState::apply_document).
    pub fn has_uncommitted_gesture(&self) -> bool {
        self.store.has_uncommitted_gesture()
    }

    pub(super) fn clear_uncommitted_if_unchanged(&mut self) -> bool {
        self.store.clear_uncommitted_if_unchanged()
    }

    /// Monotonically advancing revision bumped on every live document change
    /// (edits, undo/redo, reverts, replacements, and asset rederives).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn registry(&self) -> &NodeRegistry {
        &self.registry
    }

    /// The same registry as a shared handle, for panels and the overlay snapshot.
    pub fn shared_registry(&self) -> Arc<NodeRegistry> {
        self.registry.clone()
    }

    /// Replace the shared node registry (e.g. when plugins or tests register
    /// additional templates beyond the built-ins).
    pub fn set_registry(&mut self, registry: Arc<NodeRegistry>) {
        self.registry = registry;
    }

    pub(super) fn apply(&mut self, document: Document, cx: &mut Context<Self>) {
        self.store.apply(document);
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn commit(&mut self, document: Document, cx: &mut Context<Self>) {
        self.store.commit(document);
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
    }

    /// Returns `(committed, live_changed)`: `committed` is `true` when a new
    /// undo step was recorded; `live_changed` is `true` when the live preview
    /// differed from `document` (for instance a mid-gesture preview snapped
    /// back to the committed baseline on release) so observers still repaint.
    pub(super) fn commit_if_changed(
        &mut self,
        document: Document,
        cx: &mut Context<Self>,
    ) -> (bool, bool) {
        let live_changed = self.store.document() != &document;
        let committed = self.store.commit_if_changed(document);
        if committed || live_changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        (committed, live_changed)
    }

    pub(super) fn revert(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.store.revert();
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        changed
    }

    pub(super) fn restore_snapshot(&mut self, snapshot: Document, cx: &mut Context<Self>) -> bool {
        let changed = self.store.restore_snapshot(snapshot);
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        changed
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.store.undo();
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        changed
    }

    pub(super) fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.store.redo();
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        changed
    }

    pub(super) fn replace(&mut self, document: Document, cx: &mut Context<Self>) {
        self.store = DocumentStore::new(document);
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn rederive(
        &mut self,
        f: impl Fn(&Document) -> Document,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self.store.rederive(f);
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
        changed
    }
}
