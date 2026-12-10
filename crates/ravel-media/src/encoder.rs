// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! FFmpeg-based media encoder implementing [`MediaWriter`].
//!
//! Creates an output container, encodes video frames from RGBA f32
//! [`FrameBuffer`] data, and muxes audio from interleaved f32 PCM
//! [`AudioBuffer`] data.

use std::path::Path;

use ffmpeg_the_third as ffmpeg;
use ffmpeg_the_third::codec::config::Supported;
use ffmpeg_the_third::software::resampling as swr;
use ffmpeg_the_third::software::scaling as sws;
use ffmpeg_the_third::util::format::pixel::Pixel as PixelFmt;
use ffmpeg_the_third::util::format::sample::{Sample as SampleFmt, Type as SampleType};
use ffmpeg_the_third::util::frame;
use ffmpeg_the_third::{ChannelLayout, Rational};
use rayon::prelude::*;

use ravel_core::color::quantize_u8;
use ravel_core::media::{
    AudioEncoderConfig, EncoderConfig, MediaError, MediaResult, MediaWriter, VideoCodec,
    VideoEncoderConfig,
};
use ravel_core::types::{AudioBuffer, FrameBuffer};

/// Narrow `Send` newtype around a single `!Send` FFmpeg FFI handle.
///
/// Wrapping only the raw FFmpeg contexts lets [`FfmpegEncoder`] derive `Send`
/// structurally so any future `!Send` Rust field cannot silently slip past
/// thread-safety checks (`LOW-MED-02`).
struct SendFfi<T>(T);

// SAFETY: The wrapped FFmpeg contexts (`Output`, encoders, `sws::Context`,
// `swr::Context`, `frame::Video`) have no thread-local affinity and are owned
// exclusively by one sequential `FfmpegEncoder` (no concurrent access).
unsafe impl<T> Send for SendFfi<T> {}

struct VideoStream {
    index: usize,
    encoder: SendFfi<ffmpeg::codec::encoder::video::Encoder>,
    scaler: SendFfi<sws::Context>,
    time_base: Rational,
    /// Reused RGBA staging frame, reallocated only when dimensions change.
    rgba_frame: SendFfi<frame::Video>,
    /// Reused scaled YUV frame for the encoder.
    yuv_frame: SendFfi<frame::Video>,
    pts: i64,
}

struct AudioStream {
    index: usize,
    encoder: SendFfi<ffmpeg::codec::encoder::audio::Encoder>,
    converter: Option<SendFfi<swr::Context>>,
    time_base: Rational,
    sample_rate: u32,
    channels: u32,
    /// Interleaved samples not yet filling one fixed-size codec frame.
    pending: Vec<f32>,
    pts: i64,
}

/// FFmpeg-based encoder / muxer.
///
/// Structurally `Send` via [`SendFfi`] wrappers around the raw FFmpeg handles.
pub struct FfmpegEncoder {
    output_ctx: SendFfi<ffmpeg::format::context::Output>,
    video: Option<VideoStream>,
    audio: Option<AudioStream>,
    finalized: bool,
}

impl MediaWriter for FfmpegEncoder {
    fn create(path: &Path, config: &EncoderConfig) -> MediaResult<Self> {
        crate::decoder::init_ffmpeg();

        let mut output_ctx = ffmpeg::format::output(path)
            .map_err(|e| MediaError::Other(format!("cannot create {}: {e}", path.display())))?;

        let video = if let Some(ref vcfg) = config.video {
            let result = create_video_stream(&mut output_ctx, vcfg)?;
            Some(VideoStream {
                index: result.stream_index,
                encoder: SendFfi(result.encoder),
                scaler: SendFfi(result.scaler),
                time_base: result.time_base,
                rgba_frame: SendFfi(frame::Video::new(PixelFmt::RGBA, vcfg.width, vcfg.height)),
                yuv_frame: SendFfi(frame::Video::empty()),
                pts: 0,
            })
        } else {
            None
        };

        let audio = if let Some(ref acfg) = config.audio {
            let result = create_audio_stream(&mut output_ctx, acfg)?;
            let converter = if result.sample_format != SampleFmt::F32(SampleType::Packed) {
                let layout = ChannelLayout::default_for_channels(acfg.channels);
                Some(SendFfi(
                    swr::Context::get2(
                        SampleFmt::F32(SampleType::Packed),
                        layout.clone(),
                        acfg.sample_rate,
                        result.sample_format,
                        layout,
                        acfg.sample_rate,
                    )
                    .map_err(|e| {
                        MediaError::EncodeError(format!("create audio format converter: {e}"))
                    })?,
                ))
            } else {
                None
            };
            Some(AudioStream {
                index: result.stream_index,
                encoder: SendFfi(result.encoder),
                converter,
                time_base: result.time_base,
                sample_rate: acfg.sample_rate,
                channels: acfg.channels,
                pending: Vec::new(),
                pts: 0,
            })
        } else {
            None
        };

        // Write header.
        output_ctx
            .write_header()
            .map_err(|e| MediaError::EncodeError(format!("write header: {e}")))?;

        Ok(Self {
            output_ctx: SendFfi(output_ctx),
            video,
            audio,
            finalized: false,
        })
    }

    fn write_video_frame(&mut self, frame_buf: &FrameBuffer) -> MediaResult<()> {
        if self.finalized {
            return Err(MediaError::EncodeError(
                "cannot write video frame: encoder already finalized".into(),
            ));
        }
        let video = self
            .video
            .as_mut()
            .ok_or_else(|| MediaError::EncodeError("no video encoder configured".into()))?;

        let width = frame_buf.width;
        let height = frame_buf.height;

        // Build RGBA u8 frame from f32 data. The loop below indexes four
        // components per pixel, so a single-channel buffer (or one whose
        // length disagrees with its size) is refused rather than read past
        // its end.
        let px = frame_buf
            .as_rgba_f32()
            .map_err(|e| MediaError::EncodeError(e.to_string()))?;

        // Reuse the staging RGBA frame across frames, reallocating only when
        // dimensions change (`MED-MED-12`).
        if video.rgba_frame.0.width() != width || video.rgba_frame.0.height() != height {
            video.rgba_frame.0 = frame::Video::new(PixelFmt::RGBA, width, height);
        }
        let stride = video.rgba_frame.0.stride(0);
        let row_bytes = width as usize * 4;
        if stride < row_bytes {
            return Err(MediaError::EncodeError(format!(
                "RGBA frame stride {stride} smaller than row width {row_bytes}"
            )));
        }
        {
            let data = video.rgba_frame.0.data_mut(0);
            let h = height as usize;
            let w4 = row_bytes;
            // Quantise rows in parallel with rayon (`MED-MED-12`).
            data.par_chunks_mut(stride)
                .take(h)
                .enumerate()
                .for_each(|(y, dst_row)| {
                    let src_row = &px[y * w4..(y + 1) * w4];
                    for (dst, &src) in dst_row[..w4].iter_mut().zip(src_row.iter()) {
                        *dst = quantize_u8(src);
                    }
                });
        }
        video.rgba_frame.0.set_pts(Some(video.pts));
        video.pts += 1;

        // Scale RGBA -> encoder's pixel format (typically YUV420P), reusing
        // `yuv_frame` across frames.
        video
            .scaler
            .0
            .run(&video.rgba_frame.0, &mut video.yuv_frame.0)
            .map_err(|e| MediaError::EncodeError(format!("scale frame: {e}")))?;
        video.yuv_frame.0.set_pts(video.rgba_frame.0.pts());

        // Encode.
        video
            .encoder
            .0
            .send_frame(&video.yuv_frame.0)
            .map_err(|e| MediaError::EncodeError(format!("send frame: {e}")))?;

        receive_video_packets(
            &mut video.encoder.0,
            video.index,
            video.time_base,
            &mut self.output_ctx.0,
        )?;
        Ok(())
    }

    fn write_audio_chunk(&mut self, chunk: &AudioBuffer) -> MediaResult<()> {
        if self.finalized {
            return Err(MediaError::EncodeError(
                "cannot write audio chunk: encoder already finalized".into(),
            ));
        }
        let audio = self
            .audio
            .as_mut()
            .ok_or_else(|| MediaError::EncodeError("no audio encoder configured".into()))?;
        let expected_rate = audio.sample_rate;
        let expected_channels = audio.channels;
        if chunk.sample_rate != expected_rate || chunk.channels != expected_channels {
            return Err(MediaError::EncodeError(format!(
                "audio chunk format mismatch: expected {expected_rate} Hz/{expected_channels} ch, got {} Hz/{} ch",
                chunk.sample_rate, chunk.channels
            )));
        }
        let channels = expected_channels as usize;
        if channels == 0 || !chunk.data.len().is_multiple_of(channels) {
            return Err(MediaError::EncodeError(
                "audio chunk is not frame-aligned".into(),
            ));
        }

        let frame_size = audio.encoder.0.frame_size() as usize;
        if frame_size == 0 {
            for samples in chunk.data.chunks(1_024 * channels) {
                send_audio_samples(audio, &mut self.output_ctx.0, samples)?;
            }
            return Ok(());
        }

        audio.pending.extend_from_slice(&chunk.data);
        let frame_samples = frame_size.saturating_mul(channels);
        let complete_samples = audio.pending.len() / frame_samples * frame_samples;
        if complete_samples == 0 {
            return Ok(());
        }

        let mut ready = std::mem::take(&mut audio.pending);
        audio.pending = ready.split_off(complete_samples);
        for samples in ready.chunks_exact(frame_samples) {
            send_audio_samples(audio, &mut self.output_ctx.0, samples)?;
        }
        Ok(())
    }

    fn finalize(&mut self) -> MediaResult<()> {
        if self.finalized {
            return Err(MediaError::EncodeError("encoder already finalized".into()));
        }
        self.finalized = true;

        // Flush video encoder.
        if let Some(ref mut video) = self.video {
            video
                .encoder
                .0
                .send_eof()
                .map_err(|e| MediaError::EncodeError(format!("video flush: {e}")))?;
            receive_video_packets(
                &mut video.encoder.0,
                video.index,
                video.time_base,
                &mut self.output_ctx.0,
            )?;
        }

        // Flush audio encoder.
        if let Some(ref mut audio) = self.audio {
            if !audio.pending.is_empty() {
                let pending = std::mem::take(&mut audio.pending);
                send_audio_samples(audio, &mut self.output_ctx.0, &pending)?;
            }
            audio
                .encoder
                .0
                .send_eof()
                .map_err(|e| MediaError::EncodeError(format!("audio flush: {e}")))?;
            receive_audio_packets(
                &mut audio.encoder.0,
                audio.index,
                audio.time_base,
                &mut self.output_ctx.0,
            )?;
        }

        // Write trailer.
        self.output_ctx
            .0
            .write_trailer()
            .map_err(|e| MediaError::EncodeError(format!("write trailer: {e}")))?;

        Ok(())
    }
}

fn send_audio_samples(
    audio: &mut AudioStream,
    output_ctx: &mut ffmpeg::format::context::Output,
    samples: &[f32],
) -> MediaResult<()> {
    let channels = audio.channels as usize;
    if samples.is_empty() {
        return Ok(());
    }
    let frames = samples.len() / channels;
    let layout = ChannelLayout::default_for_channels(channels as u32);
    let layout_mask = layout.mask().ok_or_else(|| {
        MediaError::EncodeError(format!("no native channel layout for {channels} channels"))
    })?;
    let mut input_frame =
        frame::Audio::new(SampleFmt::F32(SampleType::Packed), frames, layout_mask);
    input_frame.set_rate(audio.sample_rate);
    audio.pts += frames as i64;

    let plane = input_frame.data_mut(0);
    let byte_count = std::mem::size_of_val(samples);
    if plane.len() < byte_count {
        return Err(MediaError::EncodeError(format!(
            "audio frame plane too small: need {byte_count} bytes, have {}",
            plane.len()
        )));
    }
    // SAFETY: `samples` contains initialized contiguous f32 values and
    // the destination plane was checked to hold the same byte count.
    unsafe {
        std::ptr::copy_nonoverlapping(
            samples.as_ptr().cast::<u8>(),
            plane.as_mut_ptr(),
            byte_count,
        );
    }

    let mut converted_frame = frame::Audio::empty();
    let audio_frame = if let Some(converter) = audio.converter.as_mut() {
        converter
            .0
            .run(&input_frame, &mut converted_frame)
            .map_err(|e| MediaError::EncodeError(format!("convert audio frame: {e}")))?;
        &mut converted_frame
    } else {
        &mut input_frame
    };
    audio_frame.set_pts(Some(audio.pts - frames as i64));

    audio
        .encoder
        .0
        .send_frame(audio_frame)
        .map_err(|e| MediaError::EncodeError(format!("send audio frame: {e}")))?;
    receive_audio_packets(
        &mut audio.encoder.0,
        audio.index,
        audio.time_base,
        output_ctx,
    )
}

// ===========================================================================
// Packet drain helper
// ===========================================================================

/// Receive and write video packets.
fn receive_video_packets(
    encoder: &mut ffmpeg::codec::encoder::video::Encoder,
    stream_index: usize,
    encoder_time_base: Rational,
    output_ctx: &mut ffmpeg::format::context::Output,
) -> MediaResult<()> {
    let mut packet = ffmpeg::Packet::empty();
    while encoder.receive_packet(&mut packet).is_ok() {
        packet.set_stream(stream_index);
        let out_tb = output_ctx
            .stream(stream_index)
            .ok_or_else(|| {
                MediaError::EncodeError(format!("missing output video stream {stream_index}"))
            })?
            .time_base();
        packet.rescale_ts(encoder_time_base, out_tb);
        packet
            .write_interleaved(output_ctx)
            .map_err(|e| MediaError::EncodeError(format!("write video packet: {e}")))?;
    }
    Ok(())
}

/// Receive and write audio packets.
fn receive_audio_packets(
    encoder: &mut ffmpeg::codec::encoder::audio::Encoder,
    stream_index: usize,
    encoder_time_base: Rational,
    output_ctx: &mut ffmpeg::format::context::Output,
) -> MediaResult<()> {
    let mut packet = ffmpeg::Packet::empty();
    while encoder.receive_packet(&mut packet).is_ok() {
        packet.set_stream(stream_index);
        let out_tb = output_ctx
            .stream(stream_index)
            .ok_or_else(|| {
                MediaError::EncodeError(format!("missing output audio stream {stream_index}"))
            })?
            .time_base();
        packet.rescale_ts(encoder_time_base, out_tb);
        packet
            .write_interleaved(output_ctx)
            .map_err(|e| MediaError::EncodeError(format!("write audio packet: {e}")))?;
    }
    Ok(())
}

// ===========================================================================
// Stream creation helpers
// ===========================================================================

/// Map our [`VideoCodec`] enum to an FFmpeg encoder name.
fn video_encoder_name(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "libx264",
        VideoCodec::H265 => "libx265",
        VideoCodec::Av1 => "libsvtav1",
        VideoCodec::ProRes => "prores_ks",
        VideoCodec::DnxHr => "dnxhd",
        VideoCodec::Vp8 => "libvpx",
        VideoCodec::Vp9 => "libvpx-vp9",
    }
}

/// Result of creating a video stream.
struct VideoStreamResult {
    encoder: ffmpeg::codec::encoder::video::Encoder,
    stream_index: usize,
    time_base: Rational,
    scaler: sws::Context,
}

/// Result of creating an audio stream.
struct AudioStreamResult {
    encoder: ffmpeg::codec::encoder::audio::Encoder,
    stream_index: usize,
    time_base: Rational,
    sample_format: SampleFmt,
}

/// Create a video output stream and encoder.
fn create_video_stream(
    output_ctx: &mut ffmpeg::format::context::Output,
    cfg: &VideoEncoderConfig,
) -> MediaResult<VideoStreamResult> {
    let encoder_name = video_encoder_name(cfg.codec);
    let codec = ffmpeg::encoder::find_by_name(encoder_name)
        .ok_or_else(|| MediaError::UnsupportedCodec(format!("encoder {encoder_name} not found")))?;

    let mut stream = output_ctx
        .add_stream(codec)
        .map_err(|e| MediaError::EncodeError(format!("add video stream: {e}")))?;
    let stream_index = stream.index();

    let encoder_ctx = ffmpeg::codec::Context::new_with_codec(codec);
    let mut video = encoder_ctx
        .encoder()
        .video()
        .map_err(|e| MediaError::EncodeError(format!("create video encoder: {e}")))?;

    let time_base = Rational::new(cfg.frame_rate.den as i32, cfg.frame_rate.num as i32);
    video.set_width(cfg.width);
    video.set_height(cfg.height);
    video.set_time_base(time_base);
    video.set_frame_rate(Some(Rational::new(
        cfg.frame_rate.num as i32,
        cfg.frame_rate.den as i32,
    )));

    // Choose pixel format based on codec.
    let pix_fmt = match cfg.codec {
        VideoCodec::ProRes => PixelFmt::YUV422P10LE,
        _ => PixelFmt::YUV420P,
    };
    video.set_format(pix_fmt);

    // Set quality / bitrate.
    if let Some(bitrate) = cfg.bitrate {
        video.set_bit_rate(bitrate as usize);
    }

    // Open encoder (with or without CRF option).
    let opened = if let Some(crf) = cfg.crf {
        let mut opts = ffmpeg::Dictionary::new();
        opts.set("crf", crf.to_string());
        video.open_with(opts)
    } else {
        video.open()
    }
    .map_err(|e| MediaError::EncodeError(format!("open video encoder: {e}")))?;

    // Copy encoder parameters to the stream.
    stream.copy_parameters_from_context(&opened);

    // Create scaler RGBA -> encoder pixel format.
    let scaler = sws::Context::get(
        PixelFmt::RGBA,
        cfg.width,
        cfg.height,
        pix_fmt,
        cfg.width,
        cfg.height,
        sws::Flags::BILINEAR,
    )
    .map_err(|e| MediaError::EncodeError(format!("create scaler: {e}")))?;

    Ok(VideoStreamResult {
        encoder: opened,
        stream_index,
        time_base,
        scaler,
    })
}

/// Create an audio output stream and encoder.
fn create_audio_stream(
    output_ctx: &mut ffmpeg::format::context::Output,
    cfg: &AudioEncoderConfig,
) -> MediaResult<AudioStreamResult> {
    let encoder_name = cfg.codec.ffmpeg_name();
    let codec = ffmpeg::encoder::find_by_name(encoder_name)
        .ok_or_else(|| MediaError::UnsupportedCodec(format!("encoder {encoder_name} not found")))?;

    let mut stream = output_ctx
        .add_stream(codec)
        .map_err(|e| MediaError::EncodeError(format!("add audio stream: {e}")))?;
    let stream_index = stream.index();

    let encoder_ctx = ffmpeg::codec::Context::new_with_codec(codec);
    let mut audio = encoder_ctx
        .encoder()
        .audio()
        .map_err(|e| MediaError::EncodeError(format!("create audio encoder: {e}")))?;

    let time_base = Rational::new(1, cfg.sample_rate as i32);
    audio.set_rate(cfg.sample_rate as i32);
    audio.set_ch_layout(ChannelLayout::default_for_channels(cfg.channels));
    let preferred = SampleFmt::F32(SampleType::Packed);
    let sample_format = codec
        .audio()
        // `formats()` is gone in FFmpeg 9; `supported_formats()` exists from 7.1 on.
        // `All` (no list) falls through to `preferred`, as the old `None` did.
        .and_then(|audio| match audio.supported_formats() {
            Supported::Specific(formats) => Some(formats.collect::<Vec<_>>()),
            Supported::All => None,
        })
        .and_then(|formats| {
            formats
                .iter()
                .copied()
                .find(|format| *format == preferred)
                .or_else(|| {
                    formats
                        .iter()
                        .copied()
                        .find(|format| *format == SampleFmt::F32(SampleType::Planar))
                })
                .or_else(|| formats.first().copied())
        })
        .unwrap_or(preferred);
    audio.set_format(sample_format);
    audio.set_time_base(time_base);

    if let Some(bitrate) = cfg.bitrate {
        audio.set_bit_rate(bitrate as usize);
    }

    let opened = audio
        .open()
        .map_err(|e| MediaError::EncodeError(format!("open audio encoder: {e}")))?;

    // Copy encoder parameters to the stream.
    stream.copy_parameters_from_context(&opened);

    Ok(AudioStreamResult {
        encoder: opened,
        stream_index,
        time_base,
        sample_format,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn ffmpeg_encoder_is_structurally_send() {
        assert_send::<FfmpegEncoder>();
    }

    #[test]
    fn double_finalize_and_write_after_finalize_return_errors() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.mp4");
        let cfg = EncoderConfig {
            container: ravel_core::media::ContainerFormat::Mp4,
            video: Some(VideoEncoderConfig {
                codec: VideoCodec::H264,
                width: 64,
                height: 64,
                frame_rate: ravel_core::types::FrameRate::new(30, 1),
                bitrate: None,
                crf: Some(23),
            }),
            audio: None,
        };
        let Ok(mut enc) = FfmpegEncoder::create(&out, &cfg) else {
            // Skip when libx264 is unavailable in a minimal FFmpeg build.
            return;
        };
        let frame = FrameBuffer::from_f32(64, 64, [0.25, 0.5, 0.75, 1.0].repeat(64 * 64));
        enc.write_video_frame(&frame).unwrap();
        enc.write_video_frame(&frame).unwrap();
        enc.finalize().unwrap();
        assert!(
            enc.finalize().is_err(),
            "second finalize must return Err rather than panicking"
        );
        assert!(
            enc.write_video_frame(&frame).is_err(),
            "write_video_frame after finalize must return Err"
        );
    }

    #[test]
    fn invalid_output_path_returns_error() {
        let cfg = EncoderConfig {
            container: ravel_core::media::ContainerFormat::Mp4,
            video: None,
            audio: None,
        };
        let missing = Path::new("/nonexistent_ravel_test_dir_12345/out.mp4");
        assert!(FfmpegEncoder::create(missing, &cfg).is_err());
    }
}
