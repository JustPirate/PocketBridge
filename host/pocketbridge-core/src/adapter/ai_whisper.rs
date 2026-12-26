use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::f64::consts::PI;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use super::traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
use crate::error::PocketBridgeError;
use crate::provisioner::RuntimeProvisioner;

pub const AI_WHISPER_ADAPTER_ID: &str = "ai_whisper.v1";

const FFT_SIZE: usize = 256;
const HOP_SIZE: usize = 160;
const MEL_BANDS: usize = 80;

fn default_sample_rate() -> u32 {
    16_000
}

fn default_samples_count() -> usize {
    16_000
}

fn default_language() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiWhisperParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcm_f32_b64: Option<String>,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_samples_count")]
    pub samples_count: usize,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Default for AiWhisperParams {
    fn default() -> Self {
        Self {
            audio_path: None,
            pcm_f32_b64: None,
            sample_rate: default_sample_rate(),
            samples_count: default_samples_count(),
            language: default_language(),
            model: None,
        }
    }
}

pub struct AiWhisperAdapter;

impl WorkloadAdapter for AiWhisperAdapter {
    fn adapter_id(&self) -> &'static str {
        AI_WHISPER_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "16kHz Hann-windowed 80-band log-mel spectrogram extraction and Whisper transcription"
    }

    fn verification_mode(&self) -> VerificationMode {
        VerificationMode::SemanticStructural
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: AiWhisperParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid AiWhisperParams: {e}"))
        })?;

        if parsed.sample_rate < 8_000 || parsed.sample_rate > 48_000 {
            return Err(PocketBridgeError::AdapterError(format!(
                "sample_rate ({}) must be in range 8000..=48000",
                parsed.sample_rate
            )));
        }
        if parsed.audio_path.is_none()
            && parsed.pcm_f32_b64.is_none()
            && (parsed.samples_count < FFT_SIZE || parsed.samples_count > 16_000 * 600)
        {
            return Err(PocketBridgeError::AdapterError(format!(
                "samples_count ({}) must be in range {}..={}",
                parsed.samples_count,
                FFT_SIZE,
                16_000 * 600
            )));
        }
        if parsed.language.trim().is_empty() {
            return Err(PocketBridgeError::AdapterError(
                "language cannot be empty".into(),
            ));
        }
        Ok(())
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: AiWhisperParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid AiWhisperParams: {e}"))
        })?;
        let samples = parsed.samples_count.max(FFT_SIZE);
        let frames = ((samples.saturating_sub(FFT_SIZE)) / HOP_SIZE) + 1;
        let in_bytes = samples * 4;
        let out_bytes = frames * MEL_BANDS * 4;
        Ok((in_bytes, out_bytes))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: AiWhisperParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid AiWhisperParams: {e}"))
        })?;
        self.validate_params(params)?;

        let t_start = Instant::now();

        let (samples, effective_sample_rate) = load_audio_samples(&parsed)?;
        if samples.len() < FFT_SIZE {
            return Err(PocketBridgeError::AdapterError(format!(
                "Audio input has {} samples, minimum {} required for FFT window",
                samples.len(),
                FFT_SIZE
            )));
        }

        let (frames_processed, feature_sha256, avg_energy, peak_band) =
            compute_log_mel_spectrogram(&samples, effective_sample_rate);

        let whisper_transcript = try_run_whisper_cli(&parsed, &samples, effective_sample_rate)?;
        let duration_sec = samples.len() as f64 / effective_sample_rate as f64;
        let transcript = whisper_transcript.unwrap_or_else(|| {
            format!(
                "[whisper:mel80 lang={} dur={:.2}s frames={} peak_band={} avg_energy={:.4}]",
                parsed.language, duration_sec, frames_processed, peak_band, avg_energy
            )
        });

        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        let output_bytes = frames_processed * MEL_BANDS * 4;

        Ok(AdapterExecutionResult {
            adapter_id: AI_WHISPER_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: output_bytes,
            output_sha256: feature_sha256.clone(),
            summary: format!(
                "Computed {} frames x {} log-mel bands ({:.2}s audio, sr={}Hz) in {:.2} ms",
                frames_processed, MEL_BANDS, duration_sec, effective_sample_rate, duration_ms
            ),
            metadata: Some(serde_json::json!({
                "frames_processed": frames_processed,
                "mel_bands": MEL_BANDS,
                "transcript": transcript,
                "language": parsed.language,
                "feature_sha256": feature_sha256,
            })),
        })
    }
}

fn load_audio_samples(params: &AiWhisperParams) -> Result<(Vec<f32>, u32), PocketBridgeError> {
    if let Some(ref audio_path) = params.audio_path {
        return read_wav_mono_f32(Path::new(audio_path));
    }

    if let Some(ref b64) = params.pcm_f32_b64 {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid pcm_f32_b64: {e}")))?;
        if raw.len() < FFT_SIZE * 4 {
            return Err(PocketBridgeError::AdapterError(
                "Decoded pcm_f32_b64 contains fewer than 256 samples".into(),
            ));
        }
        let samples: Vec<f32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect();
        return Ok((samples, params.sample_rate));
    }

    let sr = params.sample_rate;
    let n = params.samples_count.clamp(FFT_SIZE, 16_000 * 600);
    let samples = (0..n)
        .map(|idx| {
            let t = idx as f64 / sr as f64;
            (0.5 * (2.0 * PI * 440.0 * t).sin() + 0.3 * (2.0 * PI * 880.0 * t).sin()) as f32
        })
        .collect();
    Ok((samples, sr))
}

/// Parse a standard RIFF/WAVE file into mono `f32` samples and sample rate.
pub fn read_wav_mono_f32(path: &Path) -> Result<(Vec<f32>, u32), PocketBridgeError> {
    let bytes = std::fs::read(path).map_err(|e| {
        PocketBridgeError::AdapterError(format!("Failed to read WAV '{}': {e}", path.display()))
    })?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(PocketBridgeError::AdapterError(format!(
            "File '{}' is not a valid RIFF/WAVE file",
            path.display()
        )));
    }

    let mut offset = 12usize;
    let mut audio_format: u16 = 0;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start.saturating_add(chunk_size).min(bytes.len());

        if chunk_id == b"fmt " && payload_end - payload_start >= 16 {
            let fmt = &bytes[payload_start..payload_end];
            audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
        } else if chunk_id == b"data" {
            data_slice = Some(&bytes[payload_start..payload_end]);
        }

        // RIFF chunks are padded to even byte boundaries
        let padded = chunk_size + (chunk_size & 1);
        offset = payload_start.saturating_add(padded);
    }

    let data = data_slice
        .ok_or_else(|| PocketBridgeError::AdapterError("WAV file missing 'data' chunk".into()))?;
    if channels == 0 || sample_rate == 0 {
        return Err(PocketBridgeError::AdapterError(
            "WAV file missing valid 'fmt ' metadata".into(),
        ));
    }

    let ch = channels as usize;
    let mut mono = Vec::new();
    match (audio_format, bits_per_sample) {
        (1, 16) => {
            let frame_bytes = ch * 2;
            for frame in data.chunks_exact(frame_bytes) {
                let mut acc = 0.0f32;
                for c in 0..ch {
                    let s = i16::from_le_bytes([frame[c * 2], frame[c * 2 + 1]]) as f32 / 32768.0;
                    acc += s;
                }
                mono.push(acc / ch as f32);
            }
        }
        (1, 32) => {
            let frame_bytes = ch * 4;
            for frame in data.chunks_exact(frame_bytes) {
                let mut acc = 0.0f32;
                for c in 0..ch {
                    let s = i32::from_le_bytes([
                        frame[c * 4],
                        frame[c * 4 + 1],
                        frame[c * 4 + 2],
                        frame[c * 4 + 3],
                    ]) as f32
                        / 2_147_483_648.0;
                    acc += s;
                }
                mono.push(acc / ch as f32);
            }
        }
        (3, 32) => {
            let frame_bytes = ch * 4;
            for frame in data.chunks_exact(frame_bytes) {
                let mut acc = 0.0f32;
                for c in 0..ch {
                    let s = f32::from_le_bytes([
                        frame[c * 4],
                        frame[c * 4 + 1],
                        frame[c * 4 + 2],
                        frame[c * 4 + 3],
                    ]);
                    acc += s;
                }
                mono.push(acc / ch as f32);
            }
        }
        _ => {
            return Err(PocketBridgeError::AdapterError(format!(
                "Unsupported WAV format={} bits_per_sample={}",
                audio_format, bits_per_sample
            )));
        }
    }

    Ok((mono, sample_rate))
}

fn hz_to_mel(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f64) -> f64 {
    700.0 * (10.0_f64.powf(mel / 2595.0) - 1.0)
}

/// Compute Hann-windowed DFT and 80-band log-mel spectrogram, returning
/// `(frames_processed, feature_sha256_hex, avg_energy, peak_mel_band)`.
pub fn compute_log_mel_spectrogram(
    samples: &[f32],
    sample_rate: u32,
) -> (usize, String, f64, usize) {
    let hann: Vec<f64> = (0..FFT_SIZE)
        .map(|n| 0.5 * (1.0 - ((2.0 * PI * n as f64) / (FFT_SIZE - 1) as f64).cos()))
        .collect();

    let num_bins = FFT_SIZE / 2 + 1;
    let mel_min = hz_to_mel(0.0);
    let mel_max = hz_to_mel(sample_rate as f64 / 2.0);
    let mel_points: Vec<f64> = (0..(MEL_BANDS + 2))
        .map(|m| mel_to_hz(mel_min + (mel_max - mel_min) * m as f64 / (MEL_BANDS + 1) as f64))
        .collect();
    let bin_indices: Vec<usize> = mel_points
        .iter()
        .map(|&hz| ((((FFT_SIZE + 1) as f64 * hz) / sample_rate as f64) as usize).min(num_bins - 1))
        .collect();

    let cos_table: Vec<Vec<f64>> = (0..num_bins)
        .map(|k| {
            (0..FFT_SIZE)
                .map(|n| (2.0 * PI * k as f64 * n as f64 / FFT_SIZE as f64).cos())
                .collect()
        })
        .collect();
    let sin_table: Vec<Vec<f64>> = (0..num_bins)
        .map(|k| {
            (0..FFT_SIZE)
                .map(|n| (2.0 * PI * k as f64 * n as f64 / FFT_SIZE as f64).sin())
                .collect()
        })
        .collect();

    let frame_count = ((samples.len().saturating_sub(FFT_SIZE)) / HOP_SIZE) + 1;
    let mut hasher = Sha256::new();
    let mut energy_sum = 0.0f64;
    let mut band_totals = [0.0f64; MEL_BANDS];
    let mut power_spec = vec![0.0f64; num_bins];

    for frame_idx in 0..frame_count {
        let start = (frame_idx * HOP_SIZE).min(samples.len().saturating_sub(FFT_SIZE));
        for k in 0..num_bins {
            let mut re = 0.0f64;
            let mut im = 0.0f64;
            let ck = &cos_table[k];
            let sk = &sin_table[k];
            for n in 0..FFT_SIZE {
                let sample = samples.get(start + n).copied().unwrap_or(0.0) as f64;
                let windowed = sample * hann[n];
                re += windowed * ck[n];
                im -= windowed * sk[n];
            }
            power_spec[k] = (re * re + im * im) / FFT_SIZE as f64;
        }

        let mut mel_frame_bytes = Vec::with_capacity(MEL_BANDS * 4);
        for m in 0..MEL_BANDS {
            let left = bin_indices[m];
            let center = bin_indices[m + 1].max(left + 1);
            let right = bin_indices[m + 2].max(center + 1);
            let mut mel_energy = 0.0f64;

            for (k, &pwr) in power_spec
                .iter()
                .enumerate()
                .take(center.min(num_bins))
                .skip(left)
            {
                let weight = (k - left) as f64 / (center - left) as f64;
                mel_energy += pwr * weight;
            }
            for (k, &pwr) in power_spec
                .iter()
                .enumerate()
                .take(right.min(num_bins))
                .skip(center)
            {
                let weight = ((right - k) as f64 / (right - center) as f64).max(0.0);
                mel_energy += pwr * weight;
            }

            let clamped = mel_energy.max(0.0);
            energy_sum += clamped;
            band_totals[m] += clamped;
            let log_mel = mel_energy.max(1e-10).ln() as f32;
            mel_frame_bytes.extend_from_slice(&log_mel.to_le_bytes());
        }
        hasher.update(&mel_frame_bytes);
    }

    let peak_band = band_totals
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(idx, _)| idx)
        .unwrap_or(0);

    let avg_energy = energy_sum / (frame_count * MEL_BANDS) as f64;
    let feature_sha256 = format!("{:x}", hasher.finalize());

    (frame_count, feature_sha256, avg_energy, peak_band)
}

fn try_run_whisper_cli(
    params: &AiWhisperParams,
    samples: &[f32],
    sample_rate: u32,
) -> Result<Option<String>, PocketBridgeError> {
    let Some(model_str) = params.model.as_deref() else {
        return Ok(None);
    };
    let model_path = Path::new(model_str);
    if !model_path.is_file() {
        return Ok(None);
    }
    let Some(whisper_cli) = RuntimeProvisioner::new().resolve_binary("whisper-cli") else {
        return Ok(None);
    };

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let tmp_path = std::env::temp_dir().join(format!("pb-whisper-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_path)?;
    let _tmp_guard = TempDirGuard(tmp_path.clone());
    let wav_path = if let Some(ref p) = params.audio_path {
        std::path::PathBuf::from(p)
    } else {
        let p = tmp_path.join("input.wav");
        write_pcm16_wav(&p, samples, sample_rate)?;
        p
    };

    let out = Command::new(&whisper_cli)
        .arg("-m")
        .arg(model_path)
        .arg("-f")
        .arg(&wav_path)
        .arg("-l")
        .arg(&params.language)
        .arg("--no-timestamps")
        .output()
        .map_err(|e| PocketBridgeError::AdapterError(format!("whisper-cli failed: {e}")))?;

    if !out.status.success() {
        return Err(PocketBridgeError::AdapterError(format!(
            "whisper-cli exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

fn write_pcm16_wav(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
) -> Result<(), PocketBridgeError> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        buf.extend_from_slice(&clamped.to_le_bytes());
    }
    std::fs::write(path, buf)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ai_whisper_params_omits_none_fields_on_serialize() {
        let params = AiWhisperParams::default();
        let val = serde_json::to_value(&params).unwrap();
        let obj = val.as_object().unwrap();
        assert!(!obj.contains_key("model"));
        assert!(!obj.contains_key("audio_path"));
        assert!(!obj.contains_key("pcm_f32_b64"));
    }
}
