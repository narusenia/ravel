// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Runtime services: the evaluation service, frame cache, playback clock and
//! render queue.

pub mod eval_service;
pub mod frame_cache;
pub mod playback;
pub mod render;

pub use eval_service::{
    EvalOutput, EvalRequest, EvalService, EvalServiceConfig, EvalUpdate, EvalWorkerHooks,
    InvalidationHint, ProcessorSync, ReadAhead, ScopedResult, ScopedTarget, ShellScope,
};
pub use frame_cache::{FrameCache, FrameCacheStats, SharedFrameCache};
pub use playback::{LoopRange, PlaybackClock, PlaybackState};
pub use render::{
    CONFLICT_SAMPLE, JobProgress, JobState, OverwritePolicy, RenderError, RenderEvent, RenderJob,
    RenderJobId, RenderOutput, RenderQueue, occupied,
};
