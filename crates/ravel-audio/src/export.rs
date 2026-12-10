// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared soundtrack export orchestration for offline renders (`MED-MED-11`).
//!
//! Both `ravel-app` and `ravel-cli` deliver an image sequence's soundtrack as a
//! WAV beside the frames, written first to a sibling temporary path and
//! atomically renamed into place only after the video frames finish. Centralizing
//! the orchestration here guarantees identical sample rates, skipped-source
//! resolution, overwrite checks, and atomic publication across both front ends.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ravel_core::composition::Document;
use ravel_core::id::{AssetId, CompId, LayerId};
use ravel_core::runtime::{OverwritePolicy, occupied};
use ravel_core::types::AudioBuffer;
use ravel_media::encode::WavWriter;
use thiserror::Error;

use crate::MixerConfig;

/// Default sample rate for exported render soundtracks (48 kHz).
pub const DEFAULT_EXPORT_SAMPLE_RATE: u32 = 48_000;
/// Default channel count for exported render soundtracks (stereo).
pub const DEFAULT_EXPORT_CHANNELS: u32 = 2;

/// Default mixer configuration shared by `ravel-app` and `ravel-cli`.
pub const fn default_export_config() -> MixerConfig {
    MixerConfig {
        output_sample_rate: DEFAULT_EXPORT_SAMPLE_RATE,
        output_channels: DEFAULT_EXPORT_CHANNELS,
    }
}

/// Errors produced while preparing or publishing an exported soundtrack.
#[derive(Debug, Error)]
pub enum AudioExportError {
    /// Destination already exists and overwrite was refused.
    #[error("audio destination already exists: {}", .0.display())]
    DestinationExists(PathBuf),
    /// Could not create the parent directory for the soundtrack.
    #[error("cannot create {}: {source}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Failed to create, write, or finalize the WAV file.
    #[error("{0}")]
    WriteWav(String),
    /// Atomic rename into the final destination failed.
    #[error("cannot put the soundtrack at {}: {source}", destination.display())]
    Publish {
        destination: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// One audio source that could not be decoded and was left out of the mix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedAudioSource {
    pub layer_id: LayerId,
    /// User-visible layer name, falling back to the raw layer id when missing.
    pub layer: String,
    pub asset_id: AssetId,
    /// User-visible asset name if the asset entry still exists in the document.
    pub asset_name: Option<String>,
    /// Underlying decode/offline reason.
    pub detail: String,
}

impl SkippedAudioSource {
    /// Asset display label, falling back to the raw asset id string.
    pub fn asset_or_id(&self) -> String {
        self.asset_name
            .clone()
            .unwrap_or_else(|| self.asset_id.to_string())
    }

    /// Asset display label, falling back to an empty string when absent.
    pub fn asset_or_empty(&self) -> String {
        self.asset_name.clone().unwrap_or_default()
    }
}

/// Output of [`prepare_soundtrack`]: the staged WAV file (if any audio layers
/// existed) and any sources skipped during decode.
#[derive(Default)]
pub struct PreparedAudio {
    pub pending: Option<PendingAudio>,
    pub skipped: Vec<SkippedAudioSource>,
}

/// A finished mix written to a sibling temporary file, waiting for the render
/// frames to succeed before publication.
///
/// **Dropping this removes the temporary file.** That is the cleanup path for
/// failed, cancelled, or aborted renders; [`PendingAudio::publish`] is the only
/// operation that moves the file into its final destination.
pub struct PendingAudio {
    destination: PathBuf,
    temporary: PathBuf,
}

impl PendingAudio {
    /// Final destination path where the soundtrack will be published.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// Atomically move the staged WAV into its final destination.
    pub fn publish(mut self) -> Result<PathBuf, AudioExportError> {
        std::fs::rename(&self.temporary, &self.destination).map_err(|source| {
            AudioExportError::Publish {
                destination: self.destination.clone(),
                source,
            }
        })?;
        self.temporary = PathBuf::new();
        Ok(self.destination.clone())
    }
}

impl Drop for PendingAudio {
    fn drop(&mut self) {
        if self.temporary.as_os_str().is_empty() {
            return;
        }
        if let Err(error) = std::fs::remove_file(&self.temporary)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %self.temporary.display(),
                %error,
                "could not remove the unfinished render's audio"
            );
        }
    }
}

/// Mix `range` of `comp` and stage the resulting WAV beside `destination`.
///
/// Returns `PreparedAudio::default()` when the composition contains no audio
/// layers.
pub fn prepare_soundtrack(
    document: &Document,
    comp: CompId,
    range: Range<u64>,
    config: &MixerConfig,
    destination: PathBuf,
    overwrite: OverwritePolicy,
) -> Result<PreparedAudio, AudioExportError> {
    if overwrite == OverwritePolicy::Refuse && occupied(&destination) {
        return Err(AudioExportError::DestinationExists(destination));
    }

    let Some(mix) = crate::offline::mix_range(document, comp, range, config) else {
        return Ok(PreparedAudio::default());
    };

    let mut skipped_sources = Vec::with_capacity(mix.skipped.len());
    for skipped in &mix.skipped {
        let asset_name = document
            .get_media_asset(skipped.asset_id)
            .map(|entry| entry.name.clone());
        let layer = document
            .get_composition(comp)
            .and_then(|c| c.layers.iter().find(|l| l.id == skipped.layer_id))
            .map(|l| l.name.clone())
            .unwrap_or_else(|| skipped.layer_id.raw().to_string());
        tracing::warn!(
            layer = skipped.layer_id.raw(),
            asset = %skipped.asset_id,
            asset_name = asset_name.as_deref().unwrap_or(""),
            reason = %skipped.reason,
            "an audio source was left out of the render"
        );
        skipped_sources.push(SkippedAudioSource {
            layer_id: skipped.layer_id,
            layer,
            asset_id: skipped.asset_id,
            asset_name,
            detail: skipped.reason.clone(),
        });
    }

    let pending = stage_wav_buffer(&mix.buffer, destination)?;
    Ok(PreparedAudio {
        pending: Some(pending),
        skipped: skipped_sources,
    })
}

/// Write `buffer` to a sibling temporary WAV file beside `destination`.
pub fn stage_wav_buffer(
    buffer: &AudioBuffer,
    destination: PathBuf,
) -> Result<PendingAudio, AudioExportError> {
    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| AudioExportError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let temporary = temporary_path(&destination);
    let mut writer = WavWriter::create(&temporary, buffer.sample_rate, buffer.channels)
        .map_err(|error| AudioExportError::WriteWav(error.to_string()))?;
    writer
        .write_samples(&buffer.data)
        .map_err(|error| AudioExportError::WriteWav(error.to_string()))?;
    writer
        .finish()
        .map_err(|error| AudioExportError::WriteWav(error.to_string()))?;

    Ok(PendingAudio {
        destination,
        temporary,
    })
}

/// Compute a sibling temporary file name in the destination's directory so
/// [`PendingAudio::publish`] stays an atomic single-filesystem rename.
pub fn temporary_path(destination: &Path) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    destination.with_file_name(format!(".{name}.{}-{serial}.part", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::composition::{AudioSource, Composition, Layer};
    use ravel_core::graph::Graph;
    use ravel_core::types::FrameRate;

    fn audio_doc() -> (Document, CompId) {
        let comp_id = CompId::new(1);
        let asset_id = AssetId::next();
        let mut layer = Layer::new(LayerId::new(1), "Voice", Graph::new());
        layer.audio = Some(AudioSource::new(asset_id, 0));
        let comp =
            Composition::new(comp_id, "Main", (16, 16), FrameRate::new(30, 1), 30).add_layer(layer);
        let doc = Document::default().with_composition(comp);
        (doc, comp_id)
    }

    #[test]
    fn dropping_pending_audio_removes_the_temporary_file_and_leaves_destination_absent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("mix.wav");
        let buffer = AudioBuffer {
            data: vec![0.25, -0.25, 0.5, -0.5].into(),
            sample_rate: DEFAULT_EXPORT_SAMPLE_RATE,
            channels: DEFAULT_EXPORT_CHANNELS,
        };
        let pending = stage_wav_buffer(&buffer, dest.clone()).expect("stage");
        let temp = pending.temporary.clone();
        assert!(temp.exists());
        assert!(!dest.exists());
        drop(pending);
        assert!(!temp.exists(), "drop must clean up temporary file");
        assert!(!dest.exists());
    }

    #[test]
    fn publish_atomically_moves_staged_wav_and_two_frontends_match_byte_for_byte() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (doc, comp) = audio_doc();
        let config = default_export_config();

        let dest_app = dir.path().join("app.wav");
        let dest_cli = dir.path().join("cli.wav");

        let app_prepared = prepare_soundtrack(
            &doc,
            comp,
            0..10,
            &config,
            dest_app.clone(),
            OverwritePolicy::Refuse,
        )
        .expect("app prepare");
        let cli_prepared = prepare_soundtrack(
            &doc,
            comp,
            0..10,
            &config,
            dest_cli.clone(),
            OverwritePolicy::Replace,
        )
        .expect("cli prepare");

        // Both front ends observe the same skipped source metadata and produce
        // byte-identical WAV payloads.
        assert_eq!(app_prepared.skipped, cli_prepared.skipped);
        let app_path = app_prepared
            .pending
            .expect("app pending")
            .publish()
            .unwrap();
        let cli_path = cli_prepared
            .pending
            .expect("cli pending")
            .publish()
            .unwrap();
        assert_eq!(app_path, dest_app);
        assert_eq!(cli_path, dest_cli);
        assert_eq!(
            std::fs::read(&dest_app).unwrap(),
            std::fs::read(&dest_cli).unwrap(),
            "app and cli soundtrack outputs must match sample-for-sample"
        );
    }

    #[test]
    fn refuse_overwrite_rejects_an_occupied_destination() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("existing.wav");
        std::fs::write(&dest, b"keep").unwrap();
        let (doc, comp) = audio_doc();
        let err = prepare_soundtrack(
            &doc,
            comp,
            0..10,
            &default_export_config(),
            dest.clone(),
            OverwritePolicy::Refuse,
        )
        .err()
        .expect("occupied destination must fail");
        assert!(matches!(err, AudioExportError::DestinationExists(p) if p == dest));
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep");
    }
}
