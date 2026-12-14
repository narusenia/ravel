// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project file persistence (`.ravprj`) state machine: open path, dirty
//! tracking, serialized async save queue, and latest-wins async loading.

use gpui::{App, Context, Task};
use ravel_core::composition::Document;
use ravel_project::settings::SettingsLayer;
use ravel_project::ui_state::UiState;
use ravel_ui::layout_doc::LayoutDocument;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Result delivered to a caller waiting for one particular save request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The request saved the current document and no later edit remains.
    Saved,
    /// The request succeeded, but the document changed again while it ran.
    SavedButDirty,
    /// The request belonged to a document that has since been replaced.
    Superseded,
    /// The project archive could not be written.
    Failed,
}

/// Whether a save was explicitly requested by the user or triggered by the
/// periodic auto-save timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveOrigin {
    Manual,
    Auto,
}

/// RAII guard that suspends periodic auto-save ticks while held (e.g. while an
/// unsaved-changes confirmation dialog is open or a live pointer gesture is in
/// progress). Dropping the guard automatically resumes auto-save.
#[derive(Debug)]
pub struct AutoSaveSuspensionGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for AutoSaveSuspensionGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) type SaveCompletion = Box<dyn FnOnce(SaveOutcome, &mut App)>;

/// One save request: the destination plus the document snapshot and
/// document-generation captured when the user asked for it.
pub(super) struct SaveRequest {
    pub(super) path: PathBuf,
    pub(super) document: Document,
    pub(super) ui_state: UiState,
    pub(super) workspace_layout: Option<LayoutDocument>,
    pub(super) settings: SettingsLayer,
    pub(super) generation: u64,
    pub(super) revision: u64,
    pub(super) origin: SaveOrigin,
    pub(super) completion: Option<SaveCompletion>,
}

/// GPUI entity owning the `.ravprj` path, dirty state, async save queue, and
/// latest-wins load generation.
pub struct PersistenceState {
    /// Path of the currently open `.ravprj`, set after a successful save or
    /// load; `None` for a never-saved document.
    pub(super) project_path: Option<PathBuf>,
    /// Document identity counter, bumped when the document is replaced
    /// wholesale (new/load).
    pub(super) generation: u64,
    /// Document mutation counter, bumped by every user-driven mutation.
    pub(super) revision: u64,
    /// Revision captured by the most recent successful save of this document.
    pub(super) saved_revision: u64,
    /// Whether an async save is currently in flight.
    pub(super) save_in_flight: bool,
    /// Queued save requests, oldest first.
    pub(super) pending_saves: VecDeque<SaveRequest>,
    /// Monotonic load-request counter; only the newest load may apply.
    pub(super) load_request: u64,
    /// Active periodic auto-save interval, or `None` when disabled.
    pub(super) auto_save_interval: Option<Duration>,
    /// Running periodic auto-save timer task; dropped to cancel.
    pub(super) auto_save_task: Option<Task<()>>,
    /// Number of active RAII suspension guards preventing auto-save ticks.
    pub(super) auto_save_suspensions: Arc<AtomicUsize>,
}

impl PersistenceState {
    pub(crate) fn new() -> Self {
        Self {
            project_path: None,
            generation: 0,
            revision: 0,
            saved_revision: 0,
            save_in_flight: false,
            pending_saves: VecDeque::new(),
            load_request: 0,
            auto_save_interval: None,
            auto_save_task: None,
            auto_save_suspensions: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Active periodic auto-save interval, or `None` when disabled.
    pub fn auto_save_interval(&self) -> Option<Duration> {
        self.auto_save_interval
    }

    /// Suspend periodic auto-save ticks until the returned guard is dropped.
    pub fn suspend_auto_save(&self) -> AutoSaveSuspensionGuard {
        self.auto_save_suspensions.fetch_add(1, Ordering::SeqCst);
        AutoSaveSuspensionGuard {
            counter: self.auto_save_suspensions.clone(),
        }
    }

    /// Whether periodic auto-save ticks are currently suspended.
    pub fn is_auto_save_suspended(&self) -> bool {
        self.auto_save_suspensions.load(Ordering::SeqCst) > 0
    }

    /// Path of the currently open `.ravprj`, if the document was saved or
    /// loaded.
    pub fn project_path(&self) -> Option<&Path> {
        self.project_path.as_deref()
    }

    /// The directory the open `.ravprj` lives in.
    pub fn project_root(&self) -> Option<PathBuf> {
        self.project_path
            .as_deref()
            .and_then(ravel_project::project_root_of)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the live document has changes newer than its last completed
    /// save (or its New/load baseline).
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    pub(super) fn bump_revision(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        cx.notify();
    }

    pub(super) fn reset_for_replaced_document(
        &mut self,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.project_path = path;
        self.generation += 1;
        self.saved_revision = self.revision;
        cx.notify();
    }
}
