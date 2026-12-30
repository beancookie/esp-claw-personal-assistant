//! Pure-Rust MP3 -> WAV conversion.
//!
//! Edge TTS returns MP3 chunks. The personal assistant contract expects 16-bit mono
//! PCM WAV at 24 kHz by default, so we decode MP3 with Symphonia and write the
//! WAV container with Hound, entirely in memory (no temp files, no ffmpeg).

use std::io::Cursor;

use anyhow::{Context, Result, anyhow, bail};
use hound::{SampleFormat, WavSpec, WavWriter};
use rusty_mp3::{Error as Mp3Error, Mp3Encoder, Mp3EncoderConfig};
use symphonia::core::audio::sample::Sample;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::config;

/// Decode MP3 bytes and encode a 16-bit mono 24 kHz PCM WAV in memory.
pub fn mp3_to_wav(mp3: &[u8]) -> Result<Vec<u8>> {
    if mp3.is_empty() {
        bail!("empty MP3 input");
    }

    let source = Cursor::new(mp3.to_vec());
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");

    let format_opts = FormatOptions::default();
    let meta_opts = MetadataOptions::default();
    let dec_opts = AudioDecoderOptions::default();

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, format_opts, meta_opts)
        .context("probing MP3 stream failed")?;

    let (track_id, mut decoder) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| anyhow!("MP3 stream has no audio track"))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or_else(|| anyhow!("MP3 track has no audio codec parameters"))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &dec_opts)
            .context("creating MP3 decoder failed")?;
        (track.id, decoder)
    };

    let mut mono: Vec<f32> = Vec::new();
    let mut source_rate: u32 = 0;

    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                bail!("MP3 decoder requested reset");
            }
            Err(error) => return Err(anyhow!("reading MP3 packet failed: {error}")),
        };
        if packet.track_id != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(buffer) => {
                let spec = buffer.spec();
                let rate = spec.rate();
                let channels = spec.channels().count().max(1);
                let sample_count = buffer.samples_interleaved();
                if sample_count == 0 || buffer.frames() == 0 {
                    continue;
                }
                if source_rate == 0 {
                    source_rate = rate;
                } else if source_rate != rate {
                    bail!("MP3 sample rate changed mid-stream ({source_rate} -> {rate})");
                }

                let mut samples = vec![0f32; sample_count];
                buffer.copy_to_slice_interleaved(&mut samples);

                if channels == 1 {
                    mono.extend_from_slice(&samples);
                } else {
                    mono.reserve(buffer.frames());
                    for frame in samples.chunks_exact(channels) {
                        let sum: f32 = frame.iter().copied().sum();
                        mono.push(sum / channels as f32);
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(anyhow!("decoding MP3 packet failed: {error}")),
        }
    }

    if mono.is_empty() || source_rate == 0 {
        bail!("MP3 stream decoded no audio");
    }

    let mono = if source_rate == config::EDGE_SAMPLE_RATE {
        mono
    } else {
        resample_linear(&mono, source_rate, config::EDGE_SAMPLE_RATE)
    };

    validate_samples(&mono)?;

    let spec = WavSpec {
        channels: 1,
        sample_rate: config::EDGE_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut cursor, spec).context("creating WAV writer failed")?;
        for &sample in &mono {
            let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            writer
                .write_sample(value)
                .context("writing WAV sample failed")?;
        }
        writer.finalize().context("finalizing WAV failed")?;
    }

    let bytes = cursor.into_inner();
    if bytes.is_empty() {
        bail!("WAV encoder produced no audio");
    }
    Ok(bytes)
}

fn validate_samples(samples: &[f32]) -> Result<()> {
    let mut peak = 0f32;
    for &sample in samples {
        if !sample.is_finite() {
            bail!("decoded audio contains non-finite samples");
        }
        peak = peak.max(sample.abs());
    }
    if peak <= config::SILENCE_PEAK {
        bail!("decoded audio is silent");
    }
    Ok(())
}

/// Linear-interpolation resampler used if an engine returns a rate other than
/// the service's 24 kHz output contract.
pub(crate) fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if input.is_empty() || from_rate == to_rate {
        return input.to_vec();
    }
    let out_len = ((input.len() as u64 * u64::from(to_rate)) as f64 / f64::from(from_rate))
        .round()
        .max(1.0) as usize;
    let last = input.len() - 1;
    let step = f64::from(from_rate) / f64::from(to_rate);
    let mut output = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let position = index as f64 * step;
        let left = position.floor() as usize;
        if left >= last {
            output.push(input[last]);
        } else {
            let fraction = (position - left as f64) as f32;
            let a = input[left];
            let b = input[left + 1];
            output.push(a + (b - a) * fraction);
        }
    }
    output
}

/// Read a 16-bit mono WAV's key properties (used by tests and admin helpers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub data_bytes: usize,
    pub frames: u32,
}

pub fn inspect_wav(bytes: &[u8]) -> Result<WavInfo> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).context("reading WAV failed")?;
    let spec = reader.spec();
    let frames = reader.duration();
    // Drain to make sure samples are readable.
    let mut samples = 0usize;
    for sample in reader.samples::<i16>() {
        sample.context("invalid WAV sample")?;
        samples += 1;
    }
    Ok(WavInfo {
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        bits_per_sample: spec.bits_per_sample,
        data_bytes: samples * 2,
        frames,
    })
}

/// Build a tiny 16-bit mono WAV from float samples (test helper).
pub fn samples_to_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>> {
    validate_samples(samples)?;
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut cursor, spec)?;
        for &sample in samples {
            writer.write_sample((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16)?;
        }
        writer.finalize()?;
    }
    Ok(cursor.into_inner())
}

// Silence unused-import warning on platforms/builds where the trait bound is
// inferred without naming it.
#[allow(dead_code)]
fn _assert_sample_trait<T: Sample>() {}

pub const PEAK_LIMIT: f32 = 0.99;

/// Validate that synthesized float audio is finite and scale it down to the
/// peak limit when needed.
pub fn limit_peak(audio: &mut [f32]) -> std::result::Result<(), String> {
    let mut loudest = 0.0f32;
    for &sample in audio.iter() {
        if !sample.is_finite() {
            return Err("synthesized audio contained a non-finite sample".into());
        }
        let abs = sample.abs();
        if abs > loudest {
            loudest = abs;
        }
    }
    if loudest > PEAK_LIMIT {
        let scale = PEAK_LIMIT / loudest;
        for sample in audio.iter_mut() {
            *sample *= scale;
        }
    }
    Ok(())
}

/// Encode mono float PCM as a 16-bit PCM WAV (44-byte RIFF header).
pub fn encode_pcm16_mono_wav(
    samples: &[f32],
    sample_rate: u32,
) -> std::result::Result<Vec<u8>, String> {
    if sample_rate == 0 {
        return Err("sample rate must be positive".into());
    }
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| "audio exceeds WAV 32-bit size limit".to_string())?;
    let riff_size = data_bytes
        .checked_add(36)
        .ok_or_else(|| "audio exceeds WAV RIFF size limit".to_string())?;
    let byte_rate = sample_rate
        .checked_mul(2)
        .ok_or_else(|| "sample rate overflow".to_string())?;

    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");

    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());

    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }

    Ok(wav)
}

/// Encode mono float PCM as MP3 with the pure-Rust `rusty_mp3` encoder.
pub fn encode_mp3_mono(samples: &[f32], sample_rate: u32) -> std::result::Result<Vec<u8>, String> {
    if samples.is_empty() {
        return Err("MP3 encoder received no audio".into());
    }
    // Keep the codec input well-defined: NaN becomes silence and the rest is
    // clamped to the encoder's documented operating range.
    let pcm: Vec<f32> = samples
        .iter()
        .map(|&sample| {
            if sample.is_nan() {
                0.0
            } else {
                sample.clamp(-8.0, 8.0)
            }
        })
        .collect();

    let mut encoder = Mp3Encoder::new(Mp3EncoderConfig {
        bitrate_kbps: 0,
        vbr_quality: None,
    });
    encoder
        .push_pcm_f32(&pcm, 1, sample_rate)
        .map_err(|error| format!("MP3 encoding failed: {error}"))?;

    let drain = |encoder: &mut Mp3Encoder| -> std::result::Result<Vec<Vec<u8>>, String> {
        let mut packets = Vec::new();
        loop {
            match encoder.next_packet() {
                Ok(packet) => packets.push(packet),
                Err(Mp3Error::Again | Mp3Error::Eof) => break,
                Err(error) => return Err(format!("MP3 encoding failed: {error}")),
            }
        }
        Ok(packets)
    };

    let mut packets = drain(&mut encoder)?;
    encoder.finish();
    let after = drain(&mut encoder)?;
    if packets.is_empty() {
        packets = after;
    } else if !after.is_empty() {
        packets.extend(after);
    }

    if let Some(tag) = encoder.lame_tag_frame()
        && let Some(first) = packets.first_mut()
        && first.len() == tag.len()
    {
        first.copy_from_slice(tag);
    }

    if packets.is_empty() {
        return Err("MP3 encoder produced no audio".into());
    }
    Ok(packets.concat().into_iter().collect())
}

#[cfg(test)]
mod encoder_tests {
    use super::*;

    #[test]
    fn limit_peak_scales_only_above_threshold() {
        let mut quiet = [0.25f32, -0.5, 0.75];
        limit_peak(&mut quiet).unwrap();
        assert_eq!(quiet, [0.25, -0.5, 0.75]);

        let mut loud = [0.5f32, -1.98, 0.99];
        limit_peak(&mut loud).unwrap();
        assert!((loud[1].abs() - PEAK_LIMIT).abs() < 1e-6);
        assert!((loud[0] - 0.25).abs() < 1e-6);

        let mut bad = [0.0f32, f32::NAN];
        assert_eq!(
            limit_peak(&mut bad).unwrap_err(),
            "synthesized audio contained a non-finite sample"
        );
    }

    #[test]
    fn encode_pcm16_mono_wav_writes_valid_header_and_samples() {
        let samples = [0.0f32, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_pcm16_mono_wav(&samples, 24_000).unwrap();
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 10);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 10);

        let pcm: Vec<i16> = wav[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(pcm, vec![0, 16384, -16384, 32767, -32767]);
    }

    #[test]
    fn encode_mp3_mono_produces_decodable_audio() {
        let samples: Vec<f32> = (0..12_000)
            .map(|i| (i as f32 * 0.05).sin() * 0.25)
            .collect();
        let mp3 = encode_mp3_mono(&samples, 24_000).unwrap();
        assert!(!mp3.is_empty());
        let wav = mp3_to_wav(&mp3).unwrap();
        let info = inspect_wav(&wav).unwrap();
        assert_eq!(info.sample_rate, 24_000);
        assert_eq!(info.channels, 1);
        assert!(info.frames > 0);
    }
}
