use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use super::traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
use crate::error::PocketBridgeError;
use crate::provisioner::RuntimeProvisioner;

pub const MEDIA_FFMPEG_ADAPTER_ID: &str = "media_ffmpeg.v1";

fn default_width() -> u32 {
    320
}

fn default_height() -> u32 {
    240
}

fn default_frame_count() -> u32 {
    30
}

fn default_codec() -> String {
    "h264".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFfmpegParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_path: Option<String>,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_frame_count")]
    pub frame_count: u32,
    #[serde(default = "default_codec")]
    pub codec: String,
    #[serde(default)]
    pub start_frame: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_frame: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

impl Default for MediaFfmpegParams {
    fn default() -> Self {
        Self {
            input_path: None,
            width: default_width(),
            height: default_height(),
            frame_count: default_frame_count(),
            codec: default_codec(),
            start_frame: 0,
            end_frame: None,
            resolution: None,
        }
    }
}

impl MediaFfmpegParams {
    pub fn effective_dimensions(&self) -> (u32, u32) {
        let (raw_w, raw_h) = match self
            .resolution
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("1080p") => (1920, 1080),
            Some("720p") => (1280, 720),
            Some("480p") => (854, 480),
            _ => (self.width, self.height),
        };
        // YUV420p requires even width & height
        let w = (raw_w.clamp(16, 3840)) & !1;
        let h = (raw_h.clamp(16, 2160)) & !1;
        (w.max(16), h.max(16))
    }

    pub fn effective_frame_count(&self) -> u32 {
        if let Some(end) = self.end_frame {
            if end >= self.start_frame {
                return end
                    .saturating_sub(self.start_frame)
                    .saturating_add(1)
                    .clamp(1, 3600);
            }
        }
        self.frame_count.clamp(1, 3600)
    }

    pub fn normalized_codec(
        &self,
    ) -> Result<(&'static str, &'static str, &'static str), PocketBridgeError> {
        match self.codec.trim().to_ascii_lowercase().as_str() {
            "h264" | "avc" | "libx264" => Ok(("h264", "libx264", "h264")),
            "hevc" | "h265" | "libx265" => Ok(("hevc", "libx265", "hevc")),
            "rawvideo" | "raw" => Ok(("rawvideo", "rawvideo", "rawvideo")),
            other => Err(PocketBridgeError::AdapterError(format!(
                "Unsupported video codec '{}': expected h264, hevc, or rawvideo",
                other
            ))),
        }
    }
}

pub struct MediaFfmpegAdapter;

impl WorkloadAdapter for MediaFfmpegAdapter {
    fn adapter_id(&self) -> &'static str {
        MEDIA_FFMPEG_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Video encoding and transcoding pipeline via ffmpeg (H.264, HEVC, rawvideo)"
    }

    fn verification_mode(&self) -> VerificationMode {
        VerificationMode::SemanticStructural
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: MediaFfmpegParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid MediaFfmpegParams: {e}"))
        })?;

        if parsed.width < 16 || parsed.height < 16 || parsed.width > 3840 || parsed.height > 2160 {
            return Err(PocketBridgeError::AdapterError(format!(
                "Dimensions {}x{} out of range (16..=3840 x 16..=2160)",
                parsed.width, parsed.height
            )));
        }
        if parsed.frame_count == 0 || parsed.frame_count > 3600 {
            return Err(PocketBridgeError::AdapterError(format!(
                "frame_count ({}) must be in range 1..=3600",
                parsed.frame_count
            )));
        }
        if let Some(end_frame) = parsed.end_frame {
            if parsed.start_frame > end_frame {
                return Err(PocketBridgeError::AdapterError(format!(
                    "Invalid frame range: start_frame ({}) > end_frame ({})",
                    parsed.start_frame, end_frame
                )));
            }
        }
        let _ = parsed.normalized_codec()?;
        Ok(())
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: MediaFfmpegParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid MediaFfmpegParams: {e}"))
        })?;
        let (w, h) = parsed.effective_dimensions();
        let frames = parsed.effective_frame_count() as usize;
        let raw_yuv = (w as usize) * (h as usize) * 3 / 2 * frames;
        let est_out = (raw_yuv / 10).max(1024);
        Ok((raw_yuv, est_out))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: MediaFfmpegParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid MediaFfmpegParams: {e}"))
        })?;
        self.validate_params(params)?;

        let t_start = Instant::now();

        let ffmpeg_bin = RuntimeProvisioner::new().resolve_ffmpeg().ok_or_else(|| {
            PocketBridgeError::AdapterError(
                "ffmpeg binary not found. Install ffmpeg or run `pocketbridge setup`.".into(),
            )
        })?;

        let (norm_codec, ffmpeg_encoder, container_fmt) = parsed.normalized_codec()?;
        let (w, h) = parsed.effective_dimensions();
        let frames_count = parsed.effective_frame_count();

        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let tmp_dir = std::env::temp_dir().join(format!("pb-ffmpeg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir)?;
        let _guard = TempDirGuard(tmp_dir.clone());
        let out_file = tmp_dir.join(format!("out.{container_fmt}"));

        let encoded = if let Some(ref input_path) = parsed.input_path {
            let in_path = Path::new(input_path);
            if !in_path.is_file() {
                return Err(PocketBridgeError::AdapterError(format!(
                    "Input media file not found: {}",
                    in_path.display()
                )));
            }
            run_ffmpeg_file_input(
                &ffmpeg_bin,
                in_path,
                &out_file,
                w,
                h,
                frames_count,
                ffmpeg_encoder,
                container_fmt,
            )?
        } else {
            run_ffmpeg_y4m_pipe(
                &ffmpeg_bin,
                &out_file,
                w,
                h,
                parsed.start_frame,
                frames_count,
                ffmpeg_encoder,
                container_fmt,
            )?
        };

        if encoded.is_empty() {
            return Err(PocketBridgeError::AdapterError(
                "ffmpeg completed but produced an empty bitstream".into(),
            ));
        }

        let mut hasher = Sha256::new();
        hasher.update(&encoded);
        let bitstream_sha256 = format!("{:x}", hasher.finalize());
        let encoded_bytes = encoded.len();
        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        Ok(AdapterExecutionResult {
            adapter_id: MEDIA_FFMPEG_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: encoded_bytes,
            output_sha256: bitstream_sha256.clone(),
            summary: format!(
                "Encoded {} frames ({}x{}, codec={}, fmt={}) -> {} bytes in {:.2} ms",
                frames_count, w, h, norm_codec, container_fmt, encoded_bytes, duration_ms
            ),
            metadata: Some(serde_json::json!({
                "encoded_bytes": encoded_bytes,
                "codec": norm_codec,
                "frames_encoded": frames_count,
                "container_format": container_fmt,
                "bitstream_sha256": bitstream_sha256,
            })),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_file_input(
    ffmpeg_bin: &Path,
    input_path: &Path,
    out_file: &Path,
    width: u32,
    height: u32,
    frames_count: u32,
    encoder: &str,
    container_fmt: &str,
) -> Result<Vec<u8>, PocketBridgeError> {
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(input_path)
        .arg("-vf")
        .arg(format!("scale={width}:{height},format=yuv420p"))
        .arg("-frames:v")
        .arg(frames_count.to_string())
        .arg("-c:v")
        .arg(encoder);

    if encoder == "libx264" || encoder == "libx265" {
        cmd.args(["-preset", "ultrafast"]);
    }
    if encoder == "libx265" {
        cmd.args(["-x265-params", "log-level=error"]);
    }

    cmd.arg("-f").arg(container_fmt).arg(out_file);

    let out = cmd
        .output()
        .map_err(|e| PocketBridgeError::AdapterError(format!("Failed to execute ffmpeg: {e}")))?;
    if !out.status.success() {
        return Err(PocketBridgeError::AdapterError(format!(
            "ffmpeg transcode failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(std::fs::read(out_file)?)
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_y4m_pipe(
    ffmpeg_bin: &Path,
    out_file: &Path,
    width: u32,
    height: u32,
    start_frame: u32,
    frames_count: u32,
    encoder: &str,
    container_fmt: &str,
) -> Result<Vec<u8>, PocketBridgeError> {
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-f")
        .arg("yuv4mpegpipe")
        .arg("-i")
        .arg("pipe:0")
        .arg("-c:v")
        .arg(encoder);

    if encoder == "libx264" || encoder == "libx265" {
        cmd.args(["-preset", "ultrafast"]);
    }
    if encoder == "libx265" {
        cmd.args(["-x265-params", "log-level=error"]);
    }

    cmd.arg("-f")
        .arg(container_fmt)
        .arg(out_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| PocketBridgeError::AdapterError(format!("Failed to spawn ffmpeg: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let header = format!("YUV4MPEG2 W{width} H{height} F30:1 Ip A0:0 C420jpeg\n");
        stdin.write_all(header.as_bytes())?;

        let y_len = (width * height) as usize;
        let uv_len = y_len / 2;
        let mut frame_buf = vec![0u8; y_len + uv_len];

        for i in 0..frames_count {
            let f_idx = start_frame.wrapping_add(i);
            fill_deterministic_yuv420(&mut frame_buf, width as usize, height as usize, f_idx);
            stdin.write_all(b"FRAME\n")?;
            stdin.write_all(&frame_buf)?;
        }
        stdin.flush()?;
    }

    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(PocketBridgeError::AdapterError(format!(
            "ffmpeg pipe encode failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    Ok(std::fs::read(out_file)?)
}

fn fill_deterministic_yuv420(buf: &mut [u8], width: usize, height: usize, frame_index: u32) {
    let y_size = width * height;
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            buf[row + x] = ((x as u32 + y as u32 + frame_index.wrapping_mul(7)) & 0xFF) as u8;
        }
    }
    for (i, byte) in buf[y_size..].iter_mut().enumerate() {
        *byte = (128u32.wrapping_add((i as u32 + frame_index.wrapping_mul(3)) & 0x3F) & 0xFF) as u8;
    }
}
