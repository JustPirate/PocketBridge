use super::traits::{AdapterExecutionResult, WorkloadAdapter};
use crate::error::PocketBridgeError;
use crate::fleet::work_stealing::AggregationError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Instant;

pub const IMAGE_BATCH_ADAPTER_ID: &str = "image_batch.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageBatchParams {
    pub image_count: u32,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub operation: String, // "grayscale_invert", "box_blur_3x3", "downscale_half"
    #[serde(default)]
    pub start_image_index: u32,
}

impl Default for ImageBatchParams {
    fn default() -> Self {
        Self {
            image_count: 50,
            width: 256,
            height: 256,
            seed: 0xCAFEBABEDEADBEEF,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        }
    }
}

pub struct ImageBatchAdapter;

impl WorkloadAdapter for ImageBatchAdapter {
    fn adapter_id(&self) -> &'static str {
        IMAGE_BATCH_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Batch parallel image processing (color space conversion, spatial convolution, and downscaling)"
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: ImageBatchParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid ImageBatchParams: {e}"))
        })?;
        if parsed.image_count == 0 || parsed.width == 0 || parsed.height == 0 {
            return Err(PocketBridgeError::AdapterError(
                "Image dimensions and count must be positive".into(),
            ));
        }
        match parsed.operation.as_str() {
            "grayscale_invert" | "box_blur_3x3" | "downscale_half" => Ok(()),
            other => Err(PocketBridgeError::AdapterError(format!(
                "Unsupported image operation: {other}"
            ))),
        }
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: ImageBatchParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid ImageBatchParams: {e}"))
        })?;
        let in_size =
            (parsed.image_count as usize) * (parsed.width as usize) * (parsed.height as usize) * 3;
        let out_size = match parsed.operation.as_str() {
            "downscale_half" => {
                (parsed.image_count as usize)
                    * ((parsed.width / 2) as usize)
                    * ((parsed.height / 2) as usize)
                    * 3
            }
            _ => in_size,
        };
        Ok((in_size, out_size))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: ImageBatchParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid ImageBatchParams: {e}"))
        })?;

        let t_start = Instant::now();
        let (output_sha256, bytes_out) = execute_image_batch(&parsed);
        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        Ok(AdapterExecutionResult {
            adapter_id: IMAGE_BATCH_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: bytes_out,
            output_sha256,
            summary: format!(
                "Transformed {} images ({}x{}, op: {}) in {:.2} ms",
                parsed.image_count, parsed.width, parsed.height, parsed.operation, duration_ms
            ),
            metadata: Some(serde_json::json!({
                "image_count": parsed.image_count,
                "width": parsed.width,
                "height": parsed.height,
                "operation": parsed.operation,
            })),
        })
    }
}

/// Execute image batch transformation locally across host CPU threads.
pub fn execute_image_batch(params: &ImageBatchParams) -> (String, usize) {
    let num_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let images_per_thread = (params.image_count as usize).div_ceil(num_threads);
    let mut thread_buffers = vec![Vec::new(); num_threads];

    std::thread::scope(|s| {
        for (t_idx, buf_slot) in thread_buffers.iter_mut().enumerate() {
            let start_img = (t_idx * images_per_thread) as u32;
            let end_img = (((t_idx + 1) * images_per_thread) as u32).min(params.image_count);
            if start_img >= end_img {
                continue;
            }

            s.spawn(move || {
                let mut local_buf = Vec::new();
                for img_idx in start_img..end_img {
                    let global_idx = params.start_image_index.wrapping_add(img_idx);
                    process_single_image(params, global_idx, &mut local_buf);
                }
                *buf_slot = local_buf;
            });
        }
    });

    let mut hasher = Sha256::new();
    let mut total_bytes = 0;
    for buf in thread_buffers {
        total_bytes += buf.len();
        hasher.update(&buf);
    }

    (format!("{:x}", hasher.finalize()), total_bytes)
}

/// Deterministically generates and processes a single image according to parameters.
pub fn process_single_image(params: &ImageBatchParams, img_idx: u32, out_buf: &mut Vec<u8>) {
    let w = params.width;
    let h = params.height;

    // 1. Generate deterministic raw RGB pixels
    let mut raw_pixels = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 3) as usize;
            raw_pixels[idx] =
                (((x * 131) ^ (y * 197) ^ img_idx.wrapping_mul(283) ^ (params.seed as u32)) % 256)
                    as u8;
            raw_pixels[idx + 1] =
                (((x * 173) ^ (y * 151) ^ img_idx.wrapping_mul(311) ^ ((params.seed >> 8) as u32))
                    % 256) as u8;
            raw_pixels[idx + 2] =
                (((x * 199) ^ (y * 223) ^ img_idx.wrapping_mul(359) ^ ((params.seed >> 16) as u32))
                    % 256) as u8;
        }
    }

    // 2. Apply requested operation
    match params.operation.as_str() {
        "grayscale_invert" => {
            for i in 0..(w * h) as usize {
                let idx = i * 3;
                let r = raw_pixels[idx] as u32;
                let g = raw_pixels[idx + 1] as u32;
                let b = raw_pixels[idx + 2] as u32;
                let lum = (299 * r + 587 * g + 114 * b) / 1000;
                let inv = (255 - lum) as u8;
                out_buf.push(inv);
                out_buf.push(inv);
                out_buf.push(inv);
            }
        }
        "downscale_half" => {
            let w_half = w / 2;
            let h_half = h / 2;
            for y in 0..h_half {
                for x in 0..w_half {
                    let mut sum_r = 0u32;
                    let mut sum_g = 0u32;
                    let mut sum_b = 0u32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let src_x = x * 2 + dx;
                            let src_y = y * 2 + dy;
                            let idx = ((src_y * w + src_x) * 3) as usize;
                            sum_r += raw_pixels[idx] as u32;
                            sum_g += raw_pixels[idx + 1] as u32;
                            sum_b += raw_pixels[idx + 2] as u32;
                        }
                    }
                    out_buf.push((sum_r / 4) as u8);
                    out_buf.push((sum_g / 4) as u8);
                    out_buf.push((sum_b / 4) as u8);
                }
            }
        }
        "box_blur_3x3" => {
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let mut sum_r = 0u32;
                    let mut sum_g = 0u32;
                    let mut sum_b = 0u32;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let px = (x + dx).clamp(0, w as i32 - 1) as u32;
                            let py = (y + dy).clamp(0, h as i32 - 1) as u32;
                            let idx = ((py * w + px) * 3) as usize;
                            sum_r += raw_pixels[idx] as u32;
                            sum_g += raw_pixels[idx + 1] as u32;
                            sum_b += raw_pixels[idx + 2] as u32;
                        }
                    }
                    out_buf.push((sum_r / 9) as u8);
                    out_buf.push((sum_g / 9) as u8);
                    out_buf.push((sum_b / 9) as u8);
                }
            }
        }
        _ => {
            out_buf.extend_from_slice(&raw_pixels);
        }
    }
}

/// Metadata describing a single processed image within an ImageBatchManifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageItemManifest {
    pub image_index: u32,
    pub width: u32,
    pub height: u32,
    pub format: String, // "rgb8"
    pub bytes_size: usize,
    pub sha256: String,
}

/// Manifest describing the complete output of an image batch transformation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageBatchManifest {
    pub total_images: u32,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub operation: String,
    pub images: Vec<ImageItemManifest>,
}

/// Generates a complete ImageBatchManifest reference from parameters.
pub fn generate_image_batch_manifest(params: &ImageBatchParams) -> ImageBatchManifest {
    let (w, h) = match params.operation.as_str() {
        "downscale_half" => (params.width / 2, params.height / 2),
        _ => (params.width, params.height),
    };
    let bytes_per_image = (w * h * 3) as usize;
    let mut images = Vec::with_capacity(params.image_count as usize);

    for idx in 0..params.image_count {
        let mut buf = Vec::with_capacity(bytes_per_image);
        let global_idx = params.start_image_index.wrapping_add(idx);
        process_single_image(params, global_idx, &mut buf);
        let mut hasher = Sha256::new();
        hasher.update(&buf);
        let sha256 = format!("{:x}", hasher.finalize());

        images.push(ImageItemManifest {
            image_index: idx,
            width: w,
            height: h,
            format: "rgb8".to_string(),
            bytes_size: buf.len(),
            sha256,
        });
    }

    ImageBatchManifest {
        total_images: params.image_count,
        width: w,
        height: h,
        format: "rgb8".to_string(),
        operation: params.operation.clone(),
        images,
    }
}

/// Validate image_batch manifest across total count, dimensions, formats, and per-image digests.
pub fn validate_image_batch_manifest(
    manifest: &ImageBatchManifest,
    expected_params: &ImageBatchParams,
) -> Result<(), AggregationError> {
    if manifest.total_images != expected_params.image_count {
        return Err(AggregationError::ManifestError(format!(
            "Total images mismatch: expected {}, got {}",
            expected_params.image_count, manifest.total_images
        )));
    }

    let (expected_w, expected_h) = match expected_params.operation.as_str() {
        "downscale_half" => (expected_params.width / 2, expected_params.height / 2),
        _ => (expected_params.width, expected_params.height),
    };

    if manifest.width != expected_w || manifest.height != expected_h {
        return Err(AggregationError::ManifestError(format!(
            "Image dimensions mismatch: expected {}x{}, got {}x{}",
            expected_w, expected_h, manifest.width, manifest.height
        )));
    }

    if manifest.format != "rgb8" {
        return Err(AggregationError::ManifestError(format!(
            "Format mismatch: expected 'rgb8', got '{}'",
            manifest.format
        )));
    }

    if manifest.operation != expected_params.operation {
        return Err(AggregationError::ManifestError(format!(
            "Operation mismatch: expected '{}', got '{}'",
            expected_params.operation, manifest.operation
        )));
    }

    if manifest.images.len() != expected_params.image_count as usize {
        return Err(AggregationError::ManifestError(format!(
            "Manifest image items count {} != expected {}",
            manifest.images.len(),
            expected_params.image_count
        )));
    }

    // Verify per-image transform digests against reference generator
    let expected_bytes_per_image = (expected_w * expected_h * 3) as usize;
    for (idx, item) in manifest.images.iter().enumerate() {
        if item.image_index != idx as u32 {
            return Err(AggregationError::ManifestError(format!(
                "Non-contiguous image index: expected {}, got {}",
                idx, item.image_index
            )));
        }
        if item.format != "rgb8" {
            return Err(AggregationError::ManifestError(format!(
                "Image {} format mismatch: expected 'rgb8', got '{}'",
                idx, item.format
            )));
        }
        if item.width != expected_w || item.height != expected_h {
            return Err(AggregationError::ManifestError(format!(
                "Image {} dimensions mismatch: expected {}x{}, got {}x{}",
                idx, expected_w, expected_h, item.width, item.height
            )));
        }
        if item.bytes_size != expected_bytes_per_image {
            return Err(AggregationError::ManifestError(format!(
                "Image {} byte size mismatch: expected {}, got {}",
                idx, expected_bytes_per_image, item.bytes_size
            )));
        }

        let global_idx = expected_params.start_image_index.wrapping_add(idx as u32);
        let mut ref_buf = Vec::with_capacity(expected_bytes_per_image);
        process_single_image(expected_params, global_idx, &mut ref_buf);
        let mut img_hasher = Sha256::new();
        img_hasher.update(&ref_buf);
        let expected_sha = format!("{:x}", img_hasher.finalize());

        if item.sha256 != expected_sha {
            return Err(AggregationError::ManifestError(format!(
                "Per-image digest mismatch on image {}: got {}, expected {}",
                idx, item.sha256, expected_sha
            )));
        }
    }

    Ok(())
}
