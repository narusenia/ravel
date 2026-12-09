// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sample rate conversion via rubato.
//!
//! Wraps the rubato sinc resampler to convert audio between different
//! sample rates (e.g. 44 100 Hz source → 48 000 Hz output) directly on
//! interleaved sample slices via `audioadapter`.

use crate::error::AudioError;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler as RubatoResampler, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};

/// High-quality sinc-based sample rate converter.
///
/// Create one per source sample-rate / output sample-rate / channel
/// combination.  Feed it interleaved `f32` chunks via [`Resampler::process`]
/// or [`Resampler::process_into_buffer`]; it produces interleaved `f32`
/// output at the target rate.
pub struct Resampler {
    inner: Async<f32>,
    channels: usize,
    chunk_size: usize,
    input_rate: u32,
    output_rate: u32,
}

impl Resampler {
    /// Create a new sinc resampler.
    ///
    /// * `input_rate` / `output_rate` — source and target sample rates in Hz.
    /// * `channels` — number of audio channels.
    /// * `chunk_size` — number of **input frames** to process per call.
    ///   Larger values amortise the sinc filter overhead but increase latency.
    pub fn new(
        input_rate: u32,
        output_rate: u32,
        channels: usize,
        chunk_size: usize,
    ) -> Result<Self, AudioError> {
        if input_rate == 0 || output_rate == 0 {
            return Err(AudioError::Resampler(
                "sample rates must be > 0".to_string(),
            ));
        }
        if channels == 0 {
            return Err(AudioError::Resampler("channels must be > 0".to_string()));
        }
        if chunk_size == 0 {
            return Err(AudioError::Resampler("chunk_size must be > 0".to_string()));
        }

        let ratio = output_rate as f64 / input_rate as f64;
        let params = SincInterpolationParameters {
            // Full assets are prepared before playback, but this still sits
            // on the user's edit path. These settings retain a 64-tap sinc
            // while avoiding the debug-build cost of the former 256 × 256
            // interpolation table.
            sinc_len: 64,
            f_cutoff: Some(0.95),
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 32,
            window: WindowFunction::BlackmanHarris2,
        };

        let inner = Async::new_sinc(ratio, 2.0, &params, chunk_size, channels, FixedAsync::Input)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;

        Ok(Self {
            inner,
            channels,
            chunk_size,
            input_rate,
            output_rate,
        })
    }

    /// Number of input frames expected per [`Self::process`] call.
    pub fn input_frames_next(&self) -> usize {
        self.inner.input_frames_next()
    }

    /// Maximum number of output frames a single process call can produce.
    pub fn output_frames_max(&self) -> usize {
        self.inner.output_frames_max()
    }

    /// Process a chunk of interleaved `f32` samples into a caller-provided
    /// interleaved output buffer, returning the number of output frames written.
    ///
    /// `interleaved_output` must hold at least `output_frames_max() * channels`
    /// samples. If fewer than [`Self::input_frames_next`] frames are provided,
    /// the remainder is zero-padded.
    pub fn process_into_buffer(
        &mut self,
        interleaved_input: &[f32],
        interleaved_output: &mut [f32],
    ) -> Result<usize, AudioError> {
        let needed = self.input_frames_next();
        let frames_available = interleaved_input.len() / self.channels;
        let usable_frames = frames_available.min(needed);
        let input = InterleavedSlice::new(
            &interleaved_input[..usable_frames * self.channels],
            self.channels,
            usable_frames,
        )
        .map_err(|e| AudioError::Resampler(e.to_string()))?;

        let output_capacity = interleaved_output.len() / self.channels;
        let mut output = InterleavedSlice::new_mut(
            &mut interleaved_output[..output_capacity * self.channels],
            self.channels,
            output_capacity,
        )
        .map_err(|e| AudioError::Resampler(e.to_string()))?;

        let indexing = (usable_frames < needed).then(|| Indexing::new().partial_len(usable_frames));
        let (_, written_frames) = self
            .inner
            .process_into_buffer(&input, &mut output, indexing.as_ref())
            .map_err(|e| AudioError::Resampler(e.to_string()))?;

        Ok(written_frames)
    }

    /// Process a chunk of interleaved `f32` samples and return the resampled
    /// output (also interleaved).
    ///
    /// The caller should supply exactly [`Self::input_frames_next`] frames
    /// (i.e. `input_frames_next() * channels` samples).  If fewer frames are
    /// provided, the remainder is zero-padded.
    pub fn process(&mut self, interleaved_input: &[f32]) -> Result<Vec<f32>, AudioError> {
        let needed = self.input_frames_next();
        let frames_available = interleaved_input.len() / self.channels;
        let usable_frames = frames_available.min(needed);
        let input = InterleavedSlice::new(
            &interleaved_input[..usable_frames * self.channels],
            self.channels,
            usable_frames,
        )
        .map_err(|e| AudioError::Resampler(e.to_string()))?;

        let indexing = (usable_frames < needed).then(|| Indexing::new().partial_len(usable_frames));
        let output = self
            .inner
            .process(&input, indexing.as_ref())
            .map_err(|e| AudioError::Resampler(e.to_string()))?;

        Ok(output.take_data())
    }

    /// Input sample rate.
    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    /// Output sample rate.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Resample ratio (`output_rate / input_rate`).
    pub fn ratio(&self) -> f64 {
        self.output_rate as f64 / self.input_rate as f64
    }

    /// Number of channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Chunk size (input frames per process call).
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// Returns `true` if the input and output rates are equal (no conversion
    /// needed).
    pub fn is_passthrough(&self) -> bool {
        self.input_rate == self.output_rate
    }
}

/// Resample an entire interleaved buffer in one shot.
///
/// This is a convenience function for offline / non-streaming use. For
/// real-time streaming, create a [`Resampler`] and call [`Resampler::process`]
/// in chunks.
pub fn resample_buffer(
    input: &[f32],
    input_rate: u32,
    output_rate: u32,
    channels: usize,
) -> Result<Vec<f32>, AudioError> {
    Ok(
        resample_buffer_cancellable(input, input_rate, output_rate, channels, || false)?
            .unwrap_or_default(),
    )
}

/// Resample an interleaved buffer, checking `cancelled` between bounded
/// processing blocks. `Ok(None)` means the caller superseded the work.
pub(crate) fn resample_buffer_cancellable(
    input: &[f32],
    input_rate: u32,
    output_rate: u32,
    channels: usize,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Option<Vec<f32>>, AudioError> {
    if cancelled() {
        return Ok(None);
    }
    if input_rate == output_rate {
        return Ok(Some(input.to_vec()));
    }
    if channels == 0 || input.is_empty() {
        return Ok(Some(Vec::new()));
    }

    let total_input_frames = input.len() / channels;
    // Use a reasonable chunk size.
    let chunk_size = 1024.min(total_input_frames).max(1);

    let mut resampler = Resampler::new(input_rate, output_rate, channels, chunk_size)?;
    let output_delay = resampler.inner.output_delay();
    let expected_frames = ((total_input_frames as u128 * output_rate as u128
        + u128::from(input_rate) / 2)
        / u128::from(input_rate)) as usize;
    let required_frames = output_delay.saturating_add(expected_frames);
    let output_capacity_frames =
        required_frames.saturating_add(resampler.inner.output_frames_max());

    let input_adapter = InterleavedSlice::new(
        &input[..total_input_frames * channels],
        channels,
        total_input_frames,
    )
    .map_err(|e| AudioError::Resampler(e.to_string()))?;

    let mut output = vec![0.0_f32; output_capacity_frames.saturating_mul(channels)];
    let mut written_frames = 0_usize;
    {
        let mut output_adapter =
            InterleavedSlice::new_mut(&mut output, channels, output_capacity_frames)
                .map_err(|e| AudioError::Resampler(e.to_string()))?;
        let mut indexing = Indexing::new();

        while indexing.input_offset < total_input_frames {
            if cancelled() {
                return Ok(None);
            }
            let needed = resampler.input_frames_next();
            let remaining = total_input_frames - indexing.input_offset;
            let step = remaining.min(needed);
            indexing.partial_len = (remaining < needed).then_some(remaining);

            let (_, nbr_out) = resampler
                .inner
                .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
                .map_err(|e| AudioError::Resampler(e.to_string()))?;
            indexing.input_offset += step;
            written_frames += nbr_out;
            indexing.output_offset = written_frames;
        }

        // Push enough zero input through the filter to expose the delayed final
        // samples. `partial_len = Some(0)` always returns a block, so stop once
        // the exact delayed duration is available.
        indexing.input_offset = 0;
        indexing.partial_len = Some(0);
        while written_frames < required_frames {
            if cancelled() {
                return Ok(None);
            }
            let (_, nbr_out) = resampler
                .inner
                .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
                .map_err(|e| AudioError::Resampler(e.to_string()))?;
            written_frames += nbr_out;
            indexing.output_offset = written_frames;
        }
    }

    let written_samples = written_frames.saturating_mul(channels).min(output.len());
    let start = output_delay.saturating_mul(channels).min(written_samples);
    let end = start
        .saturating_add(expected_frames.saturating_mul(channels))
        .min(written_samples);
    output.copy_within(start..end, 0);
    output.truncate(end - start);
    Ok(Some(output))
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_detection() {
        let r = Resampler::new(48_000, 48_000, 2, 1024).unwrap();
        assert!(r.is_passthrough());

        let r2 = Resampler::new(44_100, 48_000, 2, 1024).unwrap();
        assert!(!r2.is_passthrough());
    }

    #[test]
    fn ratio_calculation() {
        let r = Resampler::new(44_100, 48_000, 1, 1024).unwrap();
        let expected = 48_000.0 / 44_100.0;
        assert!((r.ratio() - expected).abs() < 1e-9);
    }

    #[test]
    fn invalid_params() {
        assert!(Resampler::new(0, 48_000, 1, 1024).is_err());
        assert!(Resampler::new(44_100, 0, 1, 1024).is_err());
        assert!(Resampler::new(44_100, 48_000, 0, 1024).is_err());
        assert!(Resampler::new(44_100, 48_000, 1, 0).is_err());
    }

    #[test]
    fn resample_mono_upsample() {
        // Upsample 44100→48000, mono. Feed multiple chunks to let the
        // sinc filter fill its internal delay line.
        let mut r = Resampler::new(44_100, 48_000, 1, 1024).unwrap();
        let input = vec![0.5f32; 1024];
        let mut total_output = Vec::new();
        for _ in 0..4 {
            let output = r.process(&input).unwrap();
            total_output.extend_from_slice(&output);
        }
        // After several chunks the output should be significantly larger
        // than one input chunk (ratio ≈ 1.088).
        assert!(
            total_output.len() > 1024,
            "total output {} should exceed one input chunk",
            total_output.len()
        );
        // Skip the initial transient (sinc filter warm-up), then check DC.
        let skip = 512;
        for &s in &total_output[skip..] {
            assert!(
                (s - 0.5).abs() < 0.05,
                "DC signal should be preserved, got {s}"
            );
        }
    }

    #[test]
    fn resample_mono_downsample() {
        // Downsample 48000→44100, mono. Feed multiple chunks.
        let mut r = Resampler::new(48_000, 44_100, 1, 1024).unwrap();
        let input = vec![0.5f32; 1024];
        let mut total_output = Vec::new();
        for _ in 0..4 {
            let output = r.process(&input).unwrap();
            total_output.extend_from_slice(&output);
        }
        // Total output should be less than total input (ratio ≈ 0.919).
        let total_input = 4 * 1024;
        assert!(
            total_output.len() < total_input,
            "total output {} should be less than total input {total_input}",
            total_output.len()
        );
        // Skip transient, check DC.
        let skip = 512;
        for &s in &total_output[skip..] {
            assert!(
                (s - 0.5).abs() < 0.05,
                "DC signal should be preserved, got {s}"
            );
        }
    }

    #[test]
    fn resample_buffer_same_rate_passthrough() {
        let input = vec![1.0, 2.0, 3.0, 4.0];
        let output = resample_buffer(&input, 48_000, 48_000, 2).unwrap();
        assert_eq!(output, input);
    }

    #[test]
    fn cancellable_buffer_stops_before_processing_more_blocks() {
        let input = vec![0.25; 48_000];
        let mut checks = 0;
        let output = resample_buffer_cancellable(&input, 48_000, 44_100, 1, || {
            checks += 1;
            checks > 2
        })
        .unwrap();

        assert!(output.is_none());
        assert_eq!(checks, 3);
    }

    #[test]
    fn resample_buffer_empty() {
        let output = resample_buffer(&[], 44_100, 48_000, 1).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn resample_buffer_keeps_stereo_channels_apart() {
        // Asymmetric channels on purpose: the de-interleave / re-interleave
        // round trip and the chunk stepping must both stay frame-aligned, or
        // the channels swap (or smear into each other) somewhere in the
        // stream. An L == R signal would pass either way.
        let frames = 8 * 1024;
        let input: Vec<f32> = (0..frames).flat_map(|_| [0.5_f32, -0.25]).collect();
        let output = resample_buffer(&input, 44_100, 48_000, 2).unwrap();

        assert_eq!(output.len() % 2, 0, "output must stay frame-aligned");
        // Skip the sinc filter's warm-up, then every frame must still be
        // (0.5, -0.25) — in that order.
        let skip = 2_048;
        assert!(output.len() / 2 > skip, "expected more than the transient");
        // The recovered filter tail naturally decays into zero padding at
        // the very end. Check the steady-state region between both edges.
        let end = output.len() / 2 - 512;
        for frame in skip..end {
            assert!(
                (output[frame * 2] - 0.5).abs() < 0.01,
                "left channel drifted at frame {frame}: {}",
                output[frame * 2]
            );
            assert!(
                (output[frame * 2 + 1] + 0.25).abs() < 0.01,
                "right channel drifted at frame {frame}: {}",
                output[frame * 2 + 1]
            );
        }
    }

    #[test]
    fn resample_buffer_preserves_expected_duration() {
        for (input_rate, output_rate, frames) in [
            (44_100, 48_000, 44_100),
            (48_000, 44_100, 48_000),
            (44_100, 48_000, 137),
        ] {
            let input = vec![0.25; frames * 2];
            let output = resample_buffer(&input, input_rate, output_rate, 2).unwrap();
            let expected = ((frames as u128 * output_rate as u128 + input_rate as u128 / 2)
                / input_rate as u128) as usize;
            assert_eq!(output.len(), expected * 2);
        }
    }

    #[test]
    fn resample_buffer_removes_filter_delay_from_impulse() {
        let mut input = vec![0.0; 4_410];
        input[0] = 1.0;
        let output = resample_buffer(&input, 44_100, 48_000, 1).unwrap();
        let peak = output
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
            .map(|(index, _)| index)
            .unwrap();

        assert!(peak <= 1, "impulse peak was delayed to output frame {peak}");
    }

    #[test]
    fn process_into_buffer_reuses_caller_slice_without_allocating_per_chunk() {
        let mut r = Resampler::new(44_100, 48_000, 2, 1024).unwrap();
        let input: Vec<f32> = (0..1024).flat_map(|_| [0.5_f32, -0.25]).collect();
        let mut out_buf = vec![0.0_f32; r.output_frames_max() * 2];
        let mut total_frames = 0;

        for _ in 0..4 {
            let written = r.process_into_buffer(&input, &mut out_buf).unwrap();
            assert!(written > 0);
            total_frames += written;
        }
        assert!(total_frames > 1024);

        // Final steady-state chunk should match the channel values.
        let written = r.process_into_buffer(&input, &mut out_buf).unwrap();
        for frame in 0..written {
            assert!((out_buf[frame * 2] - 0.5).abs() < 0.02);
            assert!((out_buf[frame * 2 + 1] + 0.25).abs() < 0.02);
        }
    }

    #[test]
    fn process_zero_pads_short_final_chunk() {
        let mut r = Resampler::new(44_100, 48_000, 2, 1024).unwrap();
        let short_input = vec![0.5_f32; 128 * 2];
        let output = r.process(&short_input).unwrap();
        assert!(!output.is_empty());
        assert_eq!(output.len() % 2, 0);
    }
}
