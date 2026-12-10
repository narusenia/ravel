// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Audio playback wiring: document observer → mixer tracks → CPAL engine
//! (`docs/implementation/M1-correctness/audio.md`, unit 3).
//!
//! [`AudioService`] owns the optional [`AudioEngine`] and turns document
//! changes into mixer commands:
//!
//! - [`ProjectState`](crate::project_state::ProjectState) funnels every
//!   document mutation through [`sync_from_document`]; the service diffs
//!   [`AudioMixdown::desired_tracks`] against what it last sent and emits
//!   only `SetTrack` / `RemoveTrack` changes. Source audio is prepared at the
//!   output rate before it enters the cache, so later placement edits reach
//!   the mixer at the next mixed block without repeating SRC.
//! - Source audio is decoded and resampled on the background executor (never
//!   the UI thread) and cached per asset + stream + resolved file (the key a
//!   relink has to miss, see [`CacheKey`]), per decision 8 of the plan
//!   (full-length decode, memory-resident, warn-and-skip past
//!   [`mixdown::MAX_DECODE_BYTES`]).
//! - The engine starts lazily on the first audio layer and its absence is
//!   a fallback, not an error: with no output device (CI, headless tests)
//!   playback simply stays on the wall clock.
//!
//! The playback clock switch (decision 4) has exactly one decision point,
//! [`playback_clock`]: an audio clock is used while the active composition
//! has audio tracks **and** an engine is running; everything else falls
//! back to `ClockSource::Wall`.

use gpui::{App, Context, Entity, EventEmitter, Global, WeakEntity};
use ravel_audio::mixdown::{self, AudioMixdown, CacheKey, DecodedAudio, TrackSpec};
use ravel_audio::{
    AudioCommand, AudioEngine, AudioEngineConfig, AudioError, OutputConfig, SyncClock, Track,
};
use ravel_core::composition::Document;
use ravel_core::id::{AssetId, LayerId};
use ravel_core::types::FrameRate;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// Destination for mixer commands: the real engine in production, a
/// recording stub in tests. Abstracted so the diff/clock logic is testable
/// without an audio device. Used only on the UI thread (`cpal::Stream` is
/// platform-dependently `!Send`, so no `Send` bound here).
pub trait AudioSink {
    /// Forward one command to the engine's prep thread.
    fn send(&self, command: AudioCommand) -> Result<(), AudioError>;
    /// The shared playback clock (used only while audio tracks exist).
    fn sync_clock(&self) -> Arc<SyncClock>;
}

/// Sink backed by a running [`AudioEngine`]. `Rc`, not `Arc`: the engine
/// (and its `cpal::Stream`) is platform-dependently `!Send`/`!Sync` and
/// only ever touched on the UI thread.
struct EngineSink(Rc<AudioEngine>);

impl AudioSink for EngineSink {
    fn send(&self, command: AudioCommand) -> Result<(), AudioError> {
        self.0.send(command)
    }

    fn sync_clock(&self) -> Arc<SyncClock> {
        self.0.sync_clock().clone()
    }
}

/// What was last sent to the mixer for one layer, for diffing.
struct SentTrack {
    spec: TrackSpec,
    /// `false` while the source audio is still being decoded: the spec is
    /// recorded (so a repeated document change does not spawn a second
    /// decode) but nothing has reached the mixer yet.
    delivered: bool,
    /// Last built track, reused for cheap updates that only move the layer
    /// on the timeline or toggle mute/solo/fades (no re-slice, no gain
    /// curve re-sampling — important while a layer is dragged).
    built: Option<Track>,
}

/// One-shot feedback from background audio preparation. Durable preparation
/// state remains queryable on [`AudioService`]; failures are events so a
/// workspace notification is emitted exactly once.
#[derive(Clone, Debug)]
pub enum AudioServiceEvent {
    /// A decoded asset could not be prepared for playback.
    ///
    /// `asset` is the asset's **display name**, not its
    /// [`AssetId`](ravel_core::id::AssetId): the payload ends up in a
    /// notification the user reads, and an id is a number they cannot connect
    /// to a file.
    PreparationFailed { asset: String, error: String },
}

/// GPUI entity owning the audio engine, the decode cache, and the track
/// diff state. One per app session, registered through
/// [`AudioServiceHandle`]; sessions without the handle (unit tests) simply
/// get no audio, which is the designed fallback.
pub struct AudioService {
    sink: Option<Box<dyn AudioSink>>,
    /// Engine startup failed once (no device); do not retry on every edit.
    engine_unavailable: bool,
    /// Sample rate the engine runs at; every placement value is converted
    /// into these frames (see [`ravel_audio::mixdown`]).
    output_rate: u32,
    /// Fully decoded source audio per asset + stream + resolved file
    /// (decision 8).
    cache: HashMap<CacheKey, Arc<DecodedAudio>>,
    /// Attempts that failed to decode (offline, over the memory cap, …); not
    /// retried until the document is replaced or the asset resolves to
    /// another file — the key carries the path, so a relink is a miss here
    /// too.
    failed: HashSet<CacheKey>,
    /// Decodes currently in flight on the background executor, tagged with
    /// the document generation that requested them.
    pending: HashMap<CacheKey, u64>,
    /// Animated-gain track builds currently in flight on the background
    /// executor, keyed by layer with a monotonic build id and the spec it was
    /// built for so superseded edits discard stale completions (`MED-APP-09`).
    pending_builds: HashMap<LayerId, (u64, TrackSpec)>,
    next_build_id: u64,
    /// Last state sent to the mixer, per layer.
    sent: HashMap<LayerId, SentTrack>,
    /// Audio tracks in the active composition — the track-count half of
    /// the clock-switch condition.
    desired_count: usize,
    /// Bumped on document replacement so in-flight decodes of the previous
    /// document cannot populate the cache (asset ids may be reused across
    /// documents for different files).
    generation: u64,
    /// Loop span last forwarded by the transport, replayed when the engine
    /// starts (it does so lazily, on the first audio track).
    loop_secs: Option<(f64, f64)>,
}

impl AudioService {
    /// Create the service without an engine; the engine starts lazily when
    /// the first audio track appears, so sessions that never use audio
    /// (including every existing UI test) never open a device.
    pub fn new() -> Self {
        Self::with_sink(None, OutputConfig::default().sample_rate)
    }

    /// Create the service with a pre-installed sink (`None` = the real
    /// engine on first use, `Some` = a stub for tests).
    pub fn with_sink(sink: Option<Box<dyn AudioSink>>, output_rate: u32) -> Self {
        Self {
            sink,
            engine_unavailable: false,
            output_rate,
            cache: HashMap::new(),
            failed: HashSet::new(),
            pending: HashMap::new(),
            pending_builds: HashMap::new(),
            next_build_id: 0,
            sent: HashMap::new(),
            desired_count: 0,
            generation: 0,
            loop_secs: None,
        }
    }

    /// The shared sync clock while the audio path should drive playback:
    /// audio tracks exist in the active composition and an engine (or
    /// stub) is running. This is the track-count half of the single
    /// clock-switch decision point; see [`playback_clock`].
    pub fn audio_clock(&self) -> Option<Arc<SyncClock>> {
        if self.desired_count == 0 {
            return None;
        }
        self.sink.as_ref().map(|sink| sink.sync_clock())
    }

    /// Whether this layer is waiting for decode, output-rate conversion, or a
    /// background animated-gain build.
    pub fn is_layer_preparing(&self, layer_id: LayerId) -> bool {
        self.pending_builds.contains_key(&layer_id)
            || self.sent.get(&layer_id).is_some_and(|sent| {
                !sent.delivered && !self.failed.contains(&sent.spec.cache_key())
            })
    }

    /// Whether any requested stream of this asset is currently preparing.
    pub fn is_asset_preparing(&self, asset_id: AssetId) -> bool {
        self.pending.keys().any(|key| key.asset_id == asset_id)
    }

    /// Insert already-decoded audio into the cache (used by the decode
    /// completion path and by tests).
    pub fn cache_decoded(&mut self, key: CacheKey, audio: DecodedAudio) {
        debug_assert_eq!(audio.sample_rate, self.output_rate);
        self.cache.insert(key, Arc::new(audio));
    }

    /// Whether any decode state (buffer, failure, pending slot) is held for
    /// `asset_id`.
    #[cfg(test)]
    pub(crate) fn holds_decode_state(&self, asset_id: AssetId) -> bool {
        self.cache.keys().any(|key| key.asset_id == asset_id)
            || self.failed.iter().any(|key| key.asset_id == asset_id)
            || self.pending.keys().any(|key| key.asset_id == asset_id)
    }

    /// Mirror the transport into the engine: loop range and seek first (so a
    /// resume continues from the right position), then play/pause. Sent
    /// whenever the transport changes, even with zero audio tracks, so the
    /// clock is already aligned when a track appears mid-playback.
    ///
    /// The range is remembered rather than only forwarded, because the engine
    /// starts lazily on the first audio track: a loop set before that would
    /// otherwise never reach the mixer.
    pub fn forward_transport(
        &mut self,
        playing: bool,
        seek_secs: Option<f64>,
        loop_secs: Option<(f64, f64)>,
    ) {
        self.loop_secs = loop_secs;
        let Some(sink) = &self.sink else {
            return;
        };
        let _ = sink.send(AudioCommand::SetLoopRange(loop_secs));
        if let Some(secs) = seek_secs {
            let _ = sink.send(AudioCommand::Seek(secs));
        }
        let command = if playing {
            AudioCommand::Play
        } else {
            AudioCommand::Pause
        };
        let _ = sink.send(command);
    }

    /// Forget document-derived state on project New/Open: asset ids may be
    /// reused for different files, so the cache, the failure set, and all
    /// mixer tracks are dropped. In-flight decodes are discarded through
    /// the generation counter when they complete.
    pub fn on_document_replaced(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.cache.clear();
        self.failed.clear();
        self.pending.clear();
        self.pending_builds.clear();
        let removed: Vec<LayerId> = self.sent.keys().copied().collect();
        self.sent.clear();
        for id in removed {
            self.send(AudioCommand::RemoveTrack(id.raw()));
        }
        cx.notify();
    }

    /// Diff the active composition's audio layers against the mixer state
    /// and send only the changes. Called from
    /// [`ProjectState`](crate::project_state::ProjectState)'s document
    /// observer on every edit, undo/redo, and composition switch.
    pub fn sync(&mut self, document: &Document, cx: &mut Context<Self>) {
        let comp = crate::panels::active_composition_in(document, cx);
        let comp_fps = comp.map(|c| c.frame_rate).unwrap_or(FrameRate::new(30, 1));
        let mut desired = comp
            .map(|comp| AudioMixdown::desired_tracks(document, comp, self.output_rate))
            .unwrap_or_default();
        self.desired_count = desired.len();
        if self.desired_count > 0 {
            let previous_rate = self.output_rate;
            self.ensure_engine(cx);
            if self.output_rate != previous_rate {
                desired = comp
                    .map(|comp| AudioMixdown::desired_tracks(document, comp, self.output_rate))
                    .unwrap_or_default();
                self.desired_count = desired.len();
            }
        }

        // Removals first: a layer that lost its audio (or left the
        // composition) leaves the mixer immediately.
        let desired_ids: HashSet<LayerId> = desired.iter().map(|spec| spec.layer_id).collect();
        let removed: Vec<LayerId> = self
            .sent
            .keys()
            .copied()
            .filter(|id| !desired_ids.contains(id))
            .collect();
        for id in removed {
            self.sent.remove(&id);
            self.pending_builds.remove(&id);
            self.send(AudioCommand::RemoveTrack(id.raw()));
        }

        for spec in desired {
            if let Some(sent) = self.sent.get(&spec.layer_id)
                && !self.pending_builds.contains_key(&spec.layer_id)
            {
                if sent.delivered && sent.spec == spec {
                    continue; // Nothing changed: no command.
                }
                // Cheap update (timeline drag, mute/solo/fade): patch the
                // placement fields on the previously built track.
                if sent.delivered
                    && spec.shares_build_with(&sent.spec)
                    && let Some(built) = &sent.built
                {
                    let mut track = built.clone();
                    track.start_frame = spec.start_frame as usize;
                    track.muted = spec.muted;
                    track.solo = spec.solo;
                    track.fade_in_frames = spec.fade_in_frames as usize;
                    track.fade_out_frames = spec.fade_out_frames as usize;
                    self.send(AudioCommand::SetTrack(track.clone()));
                    self.sent.insert(
                        spec.layer_id,
                        SentTrack {
                            spec,
                            delivered: true,
                            built: Some(track),
                        },
                    );
                    continue;
                }
            }

            let key = spec.cache_key();
            // Whatever this asset's stream held under another file is
            // unreachable from here on, however this spec is served.
            self.drop_superseded(&key);
            match self.cache.get(&key).cloned() {
                Some(decoded) => {
                    // Trimming is zero-copy (`Track::with_source_range`), so a
                    // constant-gain track is O(1) and does zero sample memcpy.
                    // Animated gain curves sample once per output-rate sample
                    // (potentially millions of evaluations) and therefore run
                    // on the background executor with a per-layer generation
                    // guard (`MED-APP-09`).
                    let constant_gain = matches!(
                        spec.gain.source,
                        ravel_core::animation::ChannelSource::Constant(_)
                    );
                    if constant_gain {
                        self.pending_builds.remove(&spec.layer_id);
                        let built =
                            AudioMixdown::build_track(&spec, &decoded, comp_fps, self.output_rate);
                        self.deliver_built_track(spec, built);
                    } else {
                        if self
                            .pending_builds
                            .get(&spec.layer_id)
                            .is_some_and(|(_, pending_spec)| *pending_spec == spec)
                        {
                            continue;
                        }
                        // If the mixer currently holds a track from a different
                        // asset/stream (e.g. relink to another cached file),
                        // silence it immediately instead of letting the old
                        // audio play while the new gain curve builds.
                        if let Some(sent) = self.sent.get(&spec.layer_id)
                            && sent.delivered
                            && sent.spec.cache_key() != key
                        {
                            self.send(AudioCommand::RemoveTrack(spec.layer_id.raw()));
                            self.sent.insert(
                                spec.layer_id,
                                SentTrack {
                                    spec: spec.clone(),
                                    delivered: false,
                                    built: None,
                                },
                            );
                        }
                        self.next_build_id = self.next_build_id.wrapping_add(1);
                        let build_id = self.next_build_id;
                        let generation = self.generation;
                        let layer_id = spec.layer_id;
                        let output_rate = self.output_rate;
                        self.pending_builds
                            .insert(layer_id, (build_id, spec.clone()));
                        cx.spawn(async move |this, cx| {
                            let spec_for_bg = spec.clone();
                            let built = cx
                                .background_executor()
                                .spawn(async move {
                                    AudioMixdown::build_track(
                                        &spec_for_bg,
                                        &decoded,
                                        comp_fps,
                                        output_rate,
                                    )
                                })
                                .await;
                            let _ = this.update(cx, |service, _cx| {
                                if service.generation != generation
                                    || service.pending_builds.get(&layer_id)
                                        != Some(&(build_id, spec.clone()))
                                {
                                    return;
                                }
                                service.pending_builds.remove(&layer_id);
                                service.deliver_built_track(spec, built);
                            });
                        })
                        .detach();
                    }
                }
                None => {
                    // Any in-flight animated build for an earlier source/spec is
                    // now obsolete and must never overwrite the pending decode.
                    self.pending_builds.remove(&spec.layer_id);
                    // A track already in the mixer was built from another
                    // file or another stream — this spec's build key changed,
                    // or the cheap-update path above would have taken it.
                    // Silence beats the wrong sound: playing the previous
                    // file under the new reference is what `LOW-APP-08` is,
                    // and a decode that never succeeds would leave it
                    // audible for the rest of the session.
                    if self
                        .sent
                        .get(&spec.layer_id)
                        .is_some_and(|sent| sent.delivered)
                    {
                        self.send(AudioCommand::RemoveTrack(spec.layer_id.raw()));
                    }
                    // Record the spec now so further edits do not spawn
                    // duplicate decodes; delivery happens when the decode
                    // completes and triggers a re-sync.
                    self.sent.insert(
                        spec.layer_id,
                        SentTrack {
                            spec: spec.clone(),
                            delivered: false,
                            built: None,
                        },
                    );
                    self.request_decode(document, &spec, cx);
                }
            }
        }
    }

    /// Deliver a freshly built track (or remove the track when trimmed to
    /// nothing) to the mixer and record it in `self.sent`.
    fn deliver_built_track(&mut self, spec: TrackSpec, built: Option<Track>) {
        match built {
            Some(track) => {
                self.send(AudioCommand::SetTrack(track.clone()));
                self.sent.insert(
                    spec.layer_id,
                    SentTrack {
                        spec,
                        delivered: true,
                        built: Some(track),
                    },
                );
            }
            None => {
                self.send(AudioCommand::RemoveTrack(spec.layer_id.raw()));
                self.sent.insert(
                    spec.layer_id,
                    SentTrack {
                        spec,
                        delivered: true,
                        built: None,
                    },
                );
            }
        }
    }

    /// Re-run the diff against the live document (decode completions land
    /// here, so a track always goes out with its freshest spec, not the
    /// spec captured when the decode started).
    fn resync_from_project(&mut self, cx: &mut Context<Self>) {
        let document = cx
            .try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade())
            .map(|project| project.read(cx).document(cx).clone());
        if let Some(document) = document {
            self.sync(&document, cx);
        }
    }

    /// The name to show the user for `asset_id`.
    ///
    /// Read from the live document rather than remembered alongside the cache
    /// key: the key is identity and a name is editable, so a remembered copy
    /// would go stale. An asset that has left the document has no name left to
    /// show, and its `Display` form at least says which reference broke.
    fn asset_display_name(&self, asset_id: AssetId, cx: &App) -> String {
        cx.try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade())
            .and_then(|project| {
                project
                    .read(cx)
                    .document(cx)
                    .get_media_asset(asset_id)
                    .map(|entry| entry.name.clone())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| asset_id.to_string())
    }

    fn send(&self, command: AudioCommand) {
        let Some(sink) = &self.sink else {
            return;
        };
        if let Err(err) = sink.send(command) {
            tracing::warn!(error = %err, "audio command dropped");
        }
    }

    fn mark_preparation_failed(
        &mut self,
        key: CacheKey,
        error: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let asset_id = key.asset_id;
        let error = error.into();
        if self.failed.insert(key) {
            tracing::warn!(
                asset_id = asset_id.raw(),
                error,
                "audio preparation failed; track skipped"
            );
            cx.emit(AudioServiceEvent::PreparationFailed {
                asset: self.asset_display_name(asset_id, cx),
                error,
            });
        }
        cx.notify();
    }

    /// Start the real engine on first use and align its clock with the
    /// current transport, so switching to the audio clock mid-playback
    /// does not jump the playhead. A missing device is a fallback, not an
    /// error: playback stays on the wall clock.
    fn ensure_engine(&mut self, cx: &App) {
        if self.sink.is_some() || self.engine_unavailable {
            return;
        }
        match AudioEngine::new(AudioEngineConfig::default()) {
            Ok(engine) => {
                self.output_rate = engine.output_config().sample_rate;
                let engine = Rc::new(engine);
                let position = cx
                    .try_global::<crate::panels::PlaybackPosition>()
                    .copied()
                    .unwrap_or_default();
                let fps = position.fps;
                let secs = position.frame as f64 * fps.den.max(1) as f64 / fps.num.max(1) as f64;
                let _ = engine.send(AudioCommand::SetLoopRange(self.loop_secs));
                let _ = engine.seek(secs);
                let playing = cx
                    .try_global::<crate::playback::PlaybackControllerHandle>()
                    .and_then(|handle| handle.0.upgrade())
                    .map(|controller| controller.read(cx).transport().is_playing())
                    .unwrap_or(false);
                if playing {
                    let _ = engine.play();
                }
                tracing::info!("audio engine started");
                self.sink = Some(Box::new(EngineSink(engine)));
            }
            Err(err) => {
                tracing::warn!(error = %err, "audio output unavailable; playback uses the wall clock");
                self.engine_unavailable = true;
            }
        }
    }

    /// Spawn a background decode for `spec`'s source, unless one is already
    /// cached, in flight, or known to fail. Completion re-syncs so the
    /// track goes out with the freshest spec.
    fn request_decode(&mut self, document: &Document, spec: &TrackSpec, cx: &mut Context<Self>) {
        let key = spec.cache_key();
        if self.pending.contains_key(&key) || self.failed.contains(&key) {
            return;
        }
        if document.get_media_asset(spec.asset_id).is_none() {
            self.mark_preparation_failed(key, "audio layer references an unknown media asset", cx);
            return;
        }
        // What the asset resolved to when the spec was built, not a second
        // lookup: the key this decode lands under has to be the key the
        // diff will look for.
        let Some(path) = spec.resolved.clone() else {
            self.mark_preparation_failed(key, "media asset is offline", cx);
            return;
        };
        let generation = self.generation;
        self.pending.insert(key.clone(), generation);
        cx.notify();
        let stream_index = spec.stream_index;
        let output_rate = self.output_rate;
        let decode = cx.background_executor().spawn(async move {
            let audio = mixdown::decode_full_audio(&path, stream_index)?;
            mixdown::prepare_audio_at_rate(audio, output_rate)
        });
        cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |this, cx| {
                let owns_slot = this.finish_pending_generation(&key, generation);
                if owns_slot && this.generation == generation {
                    match result {
                        Ok(audio) => {
                            this.cache.insert(key, Arc::new(audio));
                        }
                        Err(err) => {
                            this.mark_preparation_failed(key, err.to_string(), cx);
                        }
                    }
                }
                // Re-sync even on a generation mismatch: the new document's
                // diff decides what to decode next.
                this.resync_from_project(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Drop what this asset's stream held under a *different* file.
    ///
    /// Those entries are unreachable the moment the asset resolves elsewhere,
    /// and a decoded buffer is up to [`mixdown::MAX_DECODE_BYTES`] of memory
    /// nothing can read again.
    ///
    /// The pending slot goes too. A running decode cannot be cancelled, but
    /// giving up its slot is what makes its completion a no-op
    /// ([`Self::finish_pending_generation`]): a decode of the previous file
    /// must not record a cache entry — or, worse, a *failure* — under a key
    /// the asset may resolve to again, because a failure entry is never
    /// retried within a document.
    fn drop_superseded(&mut self, key: &CacheKey) {
        let superseded = |other: &CacheKey| {
            other.asset_id == key.asset_id
                && other.stream_index == key.stream_index
                && other.resolved != key.resolved
        };
        self.cache.retain(|other, _| !superseded(other));
        self.failed.retain(|other| !superseded(other));
        self.pending.retain(|other, _| !superseded(other));
    }

    /// Forget everything derived from these assets' files: the file behind
    /// them was overwritten in place, so the same path now holds other audio.
    ///
    /// [`Self::drop_superseded`] cannot see this — the key carries the path
    /// and the path did not change — so the buffer, the failure entry, the
    /// pending slot (its running decode read the old bytes) and the track
    /// already in the mixer all go by asset id. The next [`Self::sync`] finds
    /// no `sent` entry and decodes again.
    pub fn invalidate_assets(&mut self, ids: &HashSet<AssetId>) {
        self.cache.retain(|key, _| !ids.contains(&key.asset_id));
        self.failed.retain(|key| !ids.contains(&key.asset_id));
        self.pending.retain(|key, _| !ids.contains(&key.asset_id));
        let stale: Vec<LayerId> = self
            .sent
            .iter()
            .filter(|(_, sent)| ids.contains(&sent.spec.asset_id))
            .map(|(layer, _)| *layer)
            .collect();
        for layer in stale {
            self.sent.remove(&layer);
            self.pending_builds.remove(&layer);
            self.send(AudioCommand::RemoveTrack(layer.raw()));
        }
    }

    /// Release the pending slot of a completed preparation, and report
    /// whether it was this task's slot to release.
    ///
    /// `false` means the task was superseded while it ran — the document was
    /// replaced and a new task holds the slot for a reused asset id, or the
    /// asset was relinked and [`Self::drop_superseded`] took the slot away —
    /// and its result must not reach the cache or the failure set.
    fn finish_pending_generation(&mut self, key: &CacheKey, generation: u64) -> bool {
        if self.pending.get(key).copied() != Some(generation) {
            return false;
        }
        self.pending.remove(key);
        true
    }
}

impl Default for AudioService {
    fn default() -> Self {
        Self::new()
    }
}

impl EventEmitter<AudioServiceEvent> for AudioService {}

/// Durable registry of the app's single [`AudioService`], resolved by the
/// project state's document observer and the playback controller. Sessions
/// without the handle (unit tests that never register it) get no audio —
/// the designed fallback.
pub struct AudioServiceHandle(pub WeakEntity<AudioService>);

impl Global for AudioServiceHandle {}

fn service(cx: &App) -> Option<Entity<AudioService>> {
    cx.try_global::<AudioServiceHandle>()?.0.upgrade()
}

/// The single decision point for the playback clock switch (decision 4 of
/// the plan): `Some(sync_clock)` — playback follows the audio device — iff
/// the active composition has audio tracks and an engine is running.
/// Everything else (no tracks, no device, no service) returns `None` and
/// the transport uses `ClockSource::Wall`.
pub fn playback_clock(cx: &App) -> Option<Arc<SyncClock>> {
    service(cx)?.read(cx).audio_clock()
}

/// Forward a transport change to the audio engine (no-op without one).
pub fn forward_transport(
    playing: bool,
    seek_secs: Option<f64>,
    loop_secs: Option<(f64, f64)>,
    cx: &mut App,
) {
    if let Some(service) = service(cx) {
        service.update(cx, |service, _cx| {
            service.forward_transport(playing, seek_secs, loop_secs);
        });
    }
}

/// The project state's document observer entry point: diff the new
/// document against the mixer and send the changes.
pub fn sync_from_document(document: &Document, cx: &mut App) {
    if let Some(service) = service(cx) {
        service.update(cx, |service, cx| service.sync(document, cx));
    }
}

/// Drop the decoded audio of assets whose files changed on disk (no-op
/// without a service). Call before the [`sync_from_document`] that follows.
pub fn invalidate_assets(ids: &HashSet<AssetId>, cx: &mut App) {
    if let Some(service) = service(cx) {
        service.update(cx, |service, _cx| service.invalidate_assets(ids));
    }
}

/// Project New/Open hook: drop document-derived audio state before the
/// replacement document's first sync.
pub fn document_replaced(cx: &mut App) {
    if let Some(service) = service(cx) {
        service.update(cx, |service, cx| service.on_document_replaced(cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::animation::AnimationChannel;

    /// The asset both tests name; its display name plays no part here.
    fn music() -> AssetId {
        AssetId::new(1)
    }

    fn spec(layer: u64, asset_id: AssetId, stream_index: usize) -> TrackSpec {
        TrackSpec {
            layer_id: LayerId::new(layer),
            asset_id,
            stream_index,
            resolved: Some(std::sync::Arc::from(std::path::Path::new(
                "/ravel/tests/music.wav",
            ))),
            start_frame: 0,
            source_in_frames: 0,
            source_out_frames: u64::MAX,
            gain: AnimationChannel::constant(1.0),
            fade_in_frames: 0,
            fade_out_frames: 0,
            muted: false,
            solo: false,
        }
    }

    #[test]
    fn preparation_queries_follow_pending_and_failed_state() {
        let mut service = AudioService::with_sink(None, 48_000);
        let spec = spec(7, music(), 2);
        let key = spec.cache_key();
        service.pending.insert(key.clone(), service.generation);
        service.sent.insert(
            spec.layer_id,
            SentTrack {
                spec,
                delivered: false,
                built: None,
            },
        );

        assert!(service.is_asset_preparing(music()));
        assert!(service.is_layer_preparing(LayerId::new(7)));

        service.pending.remove(&key);
        service.failed.insert(key);
        assert!(!service.is_asset_preparing(music()));
        assert!(!service.is_layer_preparing(LayerId::new(7)));
    }

    /// A relink frees the previous file's decoded buffer and its failure
    /// entry, and leaves every other asset and stream alone.
    #[test]
    fn a_relink_drops_only_the_previous_files_entries() {
        let mut service = AudioService::with_sink(None, 48_000);
        let old_file = spec(7, music(), 2).cache_key();
        let other_stream = spec(7, music(), 3).cache_key();
        let mut relinked = old_file.clone();
        relinked.resolved = Some(std::sync::Arc::from(std::path::Path::new("/other.wav")));

        service.cache_decoded(
            old_file.clone(),
            DecodedAudio {
                samples: vec![0.0; 8].into(),
                sample_rate: 48_000,
                channels: 2,
            },
        );
        service.failed.insert(old_file.clone());
        service.failed.insert(other_stream.clone());

        service.pending.insert(old_file.clone(), service.generation);
        service
            .pending
            .insert(other_stream.clone(), service.generation);

        service.drop_superseded(&relinked);

        assert!(!service.cache.contains_key(&old_file), "buffer freed");
        assert!(!service.failed.contains(&old_file), "failure retried");
        assert!(
            !service.finish_pending_generation(&old_file, 0),
            "the superseded decode no longer owns its slot, so its result is dropped"
        );
        assert!(
            service.failed.contains(&other_stream),
            "another stream of the same asset is untouched"
        );
        assert!(
            service.finish_pending_generation(&other_stream, 0),
            "another stream's decode still owns its slot"
        );
    }

    /// An overwritten file keeps its path, so the key does not change and
    /// `drop_superseded` cannot help: the asset's entries must go by id, the
    /// mixer's track with them, and other assets stay.
    #[test]
    fn invalidating_an_asset_drops_its_decode_state_and_only_its() {
        let mut service = AudioService::with_sink(None, 48_000);
        let changed = spec(7, music(), 2);
        let other = spec(8, AssetId::new(2), 2);
        for spec in [&changed, &other] {
            service.cache_decoded(
                spec.cache_key(),
                DecodedAudio {
                    samples: vec![0.0; 8].into(),
                    sample_rate: 48_000,
                    channels: 2,
                },
            );
            service.failed.insert(spec.cache_key());
            service.pending.insert(spec.cache_key(), service.generation);
            service.sent.insert(
                spec.layer_id,
                SentTrack {
                    spec: spec.clone(),
                    delivered: true,
                    built: None,
                },
            );
        }

        service.invalidate_assets(&HashSet::from([music()]));

        let key = changed.cache_key();
        assert!(!service.cache.contains_key(&key), "buffer freed");
        assert!(!service.failed.contains(&key), "failure retried");
        assert!(!service.pending.contains_key(&key), "old decode disowned");
        assert!(
            !service.sent.contains_key(&changed.layer_id),
            "the next sync must rebuild the track"
        );
        let key = other.cache_key();
        assert!(service.cache.contains_key(&key));
        assert!(service.failed.contains(&key));
        assert!(service.pending.contains_key(&key));
        assert!(service.sent.contains_key(&other.layer_id));
    }

    #[test]
    fn stale_completion_keeps_the_replacement_documents_pending_entry() {
        let mut service = AudioService::with_sink(None, 48_000);
        let key = spec(7, music(), 2).cache_key();

        service.pending.insert(key.clone(), 0);
        service.pending.clear();
        service.generation = 1;
        service.pending.insert(key.clone(), 1);

        assert!(
            !service.finish_pending_generation(&key, 0),
            "the old document's task must not clear the replacement's slot"
        );
        assert!(service.is_asset_preparing(music()));

        assert!(service.finish_pending_generation(&key, 1));
        assert!(!service.is_asset_preparing(music()));
    }

    /// `MED-APP-09`: trimming a constant-gain track shares the cached sample
    /// buffer with zero memcpy, and an animated-gain track builds off the UI
    /// thread with superseding generation guards so rapid edits deliver only
    /// the latest curve.
    #[gpui::test]
    fn animated_gain_build_runs_in_background_and_supersedes_stale_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        use ravel_core::animation::{Interpolation, KeyframeCurve};
        use ravel_core::composition::{AudioSource, Composition, Layer, MediaAssetEntry};
        use ravel_core::graph::Graph;
        use ravel_core::id::CompId;
        use std::sync::Mutex;

        struct CaptureSink {
            tracks: Arc<Mutex<Vec<Track>>>,
            clock: Arc<SyncClock>,
        }

        impl AudioSink for CaptureSink {
            fn send(&self, command: AudioCommand) -> Result<(), AudioError> {
                if let AudioCommand::SetTrack(track) = command {
                    self.tracks.lock().unwrap().push(track);
                }
                Ok(())
            }
            fn sync_clock(&self) -> Arc<SyncClock> {
                self.clock.clone()
            }
        }

        let tracks = Arc::new(Mutex::new(Vec::new()));
        let audio = cx.update(|cx| {
            crate::panels::set_active_composition(Some(CompId::new(1)), cx);
            cx.new(|_| {
                AudioService::with_sink(
                    Some(Box::new(CaptureSink {
                        tracks: tracks.clone(),
                        clock: SyncClock::new(48_000, FrameRate::new(30, 1)),
                    })),
                    48_000,
                )
            })
        });

        let path = std::path::PathBuf::from("/ravel/tests/anim-gain.wav");
        let samples: Arc<[f32]> = vec![0.5; 48_000 * 2].into();
        let samples_ptr = samples.as_ptr();
        let cache_key = CacheKey {
            asset_id: music(),
            stream_index: 0,
            resolved: Some(Arc::from(path.as_path())),
        };
        audio.update(cx, |service, _cx| {
            service.cache_decoded(
                cache_key,
                DecodedAudio {
                    samples: samples.clone(),
                    sample_rate: 48_000,
                    channels: 2,
                },
            );
        });

        let make_doc = |in_frame: u64, end_gain: f32| {
            let mut curve = KeyframeCurve::new();
            curve.insert(0, 0.0, Interpolation::Linear);
            curve.insert(30, end_gain, Interpolation::Linear);
            let mut layer =
                Layer::new(LayerId::new(1), "a", Graph::new()).with_time(0, in_frame, 30);
            layer.audio = Some(AudioSource {
                asset_id: music(),
                stream_index: 0,
                gain: AnimationChannel::keyframes(curve),
                fade_in_frames: 0,
                fade_out_frames: 0,
                audio_muted: false,
            });
            let comp =
                Composition::new(CompId::new(1), "main", (16, 16), FrameRate::new(30, 1), 60)
                    .add_layer(layer);
            let mut doc = Document::default()
                .with_composition(comp)
                .with_media_asset_entry(music(), MediaAssetEntry::from_absolute(&path));
            doc.root_comp = Some(CompId::new(1));
            doc
        };

        let doc1 = make_doc(0, 0.25);
        let doc2 = make_doc(5, 0.75);
        audio.update(cx, |service, cx| {
            service.sync(&doc1, cx);
            // Synchronously during sync, the animated gain build is queued in
            // the background rather than blocking the UI thread.
            assert!(
                tracks.lock().unwrap().is_empty(),
                "animated gain curve must build off the UI thread"
            );
            service.sync(&doc2, cx);
        });

        cx.run_until_parked();

        let delivered = tracks.lock().unwrap().clone();
        assert_eq!(
            delivered.len(),
            1,
            "superseded first build must be discarded; only latest delivers"
        );
        assert_eq!(
            delivered[0].samples.as_ptr(),
            samples_ptr,
            "trimmed track shares cached samples with zero memcpy"
        );
        assert_eq!(delivered[0].source_start_frame, 8_000);
    }

    #[gpui::test]
    fn relink_to_uncached_file_removes_installed_track_and_cancels_pending_animated_build(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        use ravel_core::animation::{Interpolation, KeyframeCurve};
        use ravel_core::composition::{AudioSource, Composition, Layer, MediaAssetEntry};
        use ravel_core::graph::Graph;
        use ravel_core::id::CompId;
        use std::sync::Mutex;

        #[derive(Debug, PartialEq)]
        enum Cmd {
            Set(u64),
            Remove(u64),
        }

        struct CaptureSink {
            cmds: Arc<Mutex<Vec<Cmd>>>,
            clock: Arc<SyncClock>,
        }

        impl AudioSink for CaptureSink {
            fn send(&self, command: AudioCommand) -> Result<(), AudioError> {
                match command {
                    AudioCommand::SetTrack(t) => self.cmds.lock().unwrap().push(Cmd::Set(t.id)),
                    AudioCommand::RemoveTrack(id) => {
                        self.cmds.lock().unwrap().push(Cmd::Remove(id))
                    }
                    _ => {}
                }
                Ok(())
            }
            fn sync_clock(&self) -> Arc<SyncClock> {
                self.clock.clone()
            }
        }

        let cmds = Arc::new(Mutex::new(Vec::new()));
        let audio = cx.update(|cx| {
            crate::panels::set_active_composition(Some(CompId::new(1)), cx);
            cx.new(|_| {
                AudioService::with_sink(
                    Some(Box::new(CaptureSink {
                        cmds: cmds.clone(),
                        clock: SyncClock::new(48_000, FrameRate::new(30, 1)),
                    })),
                    48_000,
                )
            })
        });

        let path_a = std::path::PathBuf::from("/ravel/tests/a.wav");
        let path_b = std::path::PathBuf::from("/ravel/tests/missing-b.wav");
        audio.update(cx, |service, _cx| {
            service.cache_decoded(
                CacheKey {
                    asset_id: music(),
                    stream_index: 0,
                    resolved: Some(Arc::from(path_a.as_path())),
                },
                DecodedAudio {
                    samples: vec![0.5; 48_000 * 2].into(),
                    sample_rate: 48_000,
                    channels: 2,
                },
            );
        });

        let make_doc = |path: &std::path::Path, end_gain: f32| {
            let mut curve = KeyframeCurve::new();
            curve.insert(0, 0.0, Interpolation::Linear);
            curve.insert(30, end_gain, Interpolation::Linear);
            let mut layer = Layer::new(LayerId::new(1), "a", Graph::new()).with_time(0, 0, 30);
            layer.audio = Some(AudioSource {
                asset_id: music(),
                stream_index: 0,
                gain: AnimationChannel::keyframes(curve),
                fade_in_frames: 0,
                fade_out_frames: 0,
                audio_muted: false,
            });
            let comp =
                Composition::new(CompId::new(1), "main", (16, 16), FrameRate::new(30, 1), 60)
                    .add_layer(layer);
            let mut doc = Document::default()
                .with_composition(comp)
                .with_media_asset_entry(music(), MediaAssetEntry::from_absolute(path));
            doc.root_comp = Some(CompId::new(1));
            doc
        };

        // 1. Install track A in the mixer.
        let doc_a1 = make_doc(&path_a, 0.5);
        audio.update(cx, |service, cx| service.sync(&doc_a1, cx));
        cx.run_until_parked();
        assert_eq!(*cmds.lock().unwrap(), vec![Cmd::Set(1)]);

        // 2. Start a pending animated build on A, then immediately relink to
        //    uncached B before A's background build completes.
        let doc_a2 = make_doc(&path_a, 0.8);
        let doc_b = make_doc(&path_b, 0.8);
        audio.update(cx, |service, cx| {
            service.sync(&doc_a2, cx);
            service.sync(&doc_b, cx);
        });
        cx.run_until_parked();

        // Must have removed A from the mixer and never restored A after B's
        // relink cleared pending_builds.
        assert_eq!(*cmds.lock().unwrap(), vec![Cmd::Set(1), Cmd::Remove(1)]);
    }
}
