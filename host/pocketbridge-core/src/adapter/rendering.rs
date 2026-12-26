//! Pluggable Rendering Dispatcher Architecture (`distributed_rendering.v1`)
//!
//! Provides spatial tile slicing, temporal frame partitioning, external CLI command
//! generation (Blender CLI, FFmpeg, Custom), and raw pixel buffer stitching.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

use super::traits::{AdapterExecutionResult, WorkloadAdapter};
use crate::error::PocketBridgeError;

/// Unique adapter identifier for the distributed rendering dispatcher.
pub const RENDERING_ADAPTER_ID: &str = "distributed_rendering.v1";

/// External renderer backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RendererBackend {
    Blender,
    Ffmpeg,
    Custom(String),
}

impl RendererBackend {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Blender => "blender",
            Self::Ffmpeg => "ffmpeg",
            Self::Custom(name) => name.as_str(),
        }
    }
}

impl fmt::Display for RendererBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl FromStr for RendererBackend {
    type Err = RenderingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "blender" => Ok(Self::Blender),
            "ffmpeg" => Ok(Self::Ffmpeg),
            "custom" => Ok(Self::Custom("custom".to_string())),
            other => {
                let name = other.strip_prefix("custom:").unwrap_or(other);
                Ok(Self::Custom(name.to_string()))
            }
        }
    }
}

impl Serialize for RendererBackend {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RendererBackend {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Ok(RendererBackend::from_str(&s).unwrap_or(RendererBackend::Custom(s)))
    }
}

/// Supported raw pixel formats for tile buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum PixelFormat {
    #[serde(rename = "rgb8")]
    Rgb8,
    #[serde(rename = "rgba8")]
    #[default]
    Rgba8,
    #[serde(rename = "bgr8")]
    Bgr8,
    #[serde(rename = "bgra8")]
    Bgra8,
    #[serde(rename = "gray8")]
    Gray8,
}

impl PixelFormat {
    #[inline]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb8 | Self::Bgr8 => 3,
            Self::Rgba8 | Self::Bgra8 => 4,
            Self::Gray8 => 1,
        }
    }

    pub fn has_alpha(self) -> bool {
        matches!(self, Self::Rgba8 | Self::Bgra8)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rgb8 => "rgb8",
            Self::Rgba8 => "rgba8",
            Self::Bgr8 => "bgr8",
            Self::Bgra8 => "bgra8",
            Self::Gray8 => "gray8",
        }
    }
}

impl fmt::Display for PixelFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl FromStr for PixelFormat {
    type Err = RenderingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "rgb8" | "rgb" => Ok(Self::Rgb8),
            "rgba8" | "rgba" => Ok(Self::Rgba8),
            "bgr8" | "bgr" => Ok(Self::Bgr8),
            "bgra8" | "bgra" => Ok(Self::Bgra8),
            "gray8" | "gray" => Ok(Self::Gray8),
            other => Err(RenderingError::UnsupportedOperation(format!(
                "Unsupported pixel format: '{other}'"
            ))),
        }
    }
}

/// 2D non-overlapping spatial tile coordinates on a canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TileCoordinates {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub tile_index: u32,
    pub total_tiles: u32,
}

impl TileCoordinates {
    pub fn new(x: u32, y: u32, width: u32, height: u32, tile_index: u32, total_tiles: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
            tile_index,
            total_tiles,
        }
    }

    #[inline]
    pub fn pixel_count(&self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    #[inline]
    pub fn expected_byte_len(&self, format: PixelFormat) -> usize {
        self.pixel_count() * format.bytes_per_pixel()
    }

    #[inline]
    pub fn is_within_bounds(&self, canvas_width: u32, canvas_height: u32) -> bool {
        (self.x as u64) + (self.width as u64) <= (canvas_width as u64)
            && (self.y as u64) + (self.height as u64) <= (canvas_height as u64)
    }
}

/// Encapsulated rendered tile buffer returned from worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TilePacket {
    pub coords: TileCoordinates,
    pub data: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
}

impl TilePacket {
    pub fn new(coords: TileCoordinates, data: Vec<u8>) -> Self {
        Self {
            coords,
            data,
            worker_id: None,
        }
    }

    pub fn with_worker(
        coords: TileCoordinates,
        data: Vec<u8>,
        worker_id: impl Into<String>,
    ) -> Self {
        Self {
            coords,
            data,
            worker_id: Some(worker_id.into()),
        }
    }
}

/// 1D contiguous frame sequence partition assigned to a worker node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FramePartition {
    pub worker_id: usize,
    pub start_frame: u32,
    pub end_frame: u32,
    pub frame_count: u32,
}

impl FramePartition {
    pub fn new(worker_id: usize, start_frame: u32, end_frame: u32) -> Self {
        let frame_count = if start_frame <= end_frame {
            let count_u64 = (end_frame as u64) - (start_frame as u64) + 1;
            u32::try_from(count_u64).unwrap_or(u32::MAX)
        } else {
            0
        };
        Self {
            worker_id,
            start_frame,
            end_frame,
            frame_count,
        }
    }
}

/// Lightweight representation of a rendering worker device node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceWorker {
    pub worker_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    pub capability_score: u32,
    pub is_local: bool,
}

impl DeviceWorker {
    pub fn new_local(worker_id: impl Into<String>) -> Self {
        Self {
            worker_id: worker_id.into(),
            serial: None,
            capability_score: 100,
            is_local: true,
        }
    }

    pub fn new_remote(
        worker_id: impl Into<String>,
        serial: impl Into<String>,
        capability_score: u32,
    ) -> Self {
        Self {
            worker_id: worker_id.into(),
            serial: Some(serial.into()),
            capability_score,
            is_local: false,
        }
    }
}

fn default_output_format() -> String {
    "PNG".to_string()
}

fn default_start_frame() -> u32 {
    1
}

fn default_end_frame() -> u32 {
    1
}

/// Comprehensive specification of a distributed render task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderJob {
    pub job_id: String,
    pub backend: RendererBackend,
    #[serde(alias = "scene_file")]
    pub scene_path: String,
    pub output_path: String,
    #[serde(default = "default_output_format", alias = "format")]
    pub output_format: String,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_start_frame")]
    pub start_frame: u32,
    #[serde(default = "default_end_frame")]
    pub end_frame: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_height: Option<u32>,
    #[serde(default)]
    pub pixel_format: PixelFormat,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl RenderJob {
    #[inline]
    pub fn scene_file(&self) -> &str {
        &self.scene_path
    }
}

impl Default for RenderJob {
    fn default() -> Self {
        Self {
            job_id: uuid::Uuid::new_v4().to_string(),
            backend: RendererBackend::Blender,
            scene_path: "scene.blend".to_string(),
            output_path: "output_####.png".to_string(),
            output_format: "PNG".to_string(),
            width: 1920,
            height: 1080,
            start_frame: 1,
            end_frame: 1,
            tile_width: Some(960),
            tile_height: Some(540),
            pixel_format: PixelFormat::Rgba8,
            extra_args: Vec::new(),
        }
    }
}

/// Errors specific to rendering operations.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum RenderingError {
    #[error("Invalid canvas dimensions: {width}x{height} (both must be > 0)")]
    InvalidCanvasDimensions { width: u32, height: u32 },

    #[error("Invalid tile dimensions: {tile_w}x{tile_h} (both must be > 0)")]
    InvalidTileDimensions { tile_w: u32, tile_h: u32 },

    #[error("Tile dimensions ({tile_w}x{tile_h}) exceed canvas dimensions ({width}x{height})")]
    TileLargerThanCanvas {
        tile_w: u32,
        tile_h: u32,
        width: u32,
        height: u32,
    },

    #[error("Invalid frame range: start_frame ({start}) > end_frame ({end})")]
    InvalidFrameRange { start: u32, end: u32 },

    #[error("Invalid worker count: {0} (must be > 0)")]
    InvalidWorkerCount(usize),

    #[error("Worker count must be greater than zero")]
    ZeroWorkerCount,

    #[error("Tile out of bounds: tile at ({x}, {y}) with size {width}x{height} exceeds canvas {canvas_width}x{canvas_height}")]
    TileOutOfBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        canvas_width: u32,
        canvas_height: u32,
    },

    #[error("Corrupted tile buffer: tile {tile_index} expects {expected} bytes for format {format:?}, but received {actual} bytes")]
    TileBufferLengthMismatch {
        tile_index: u32,
        expected: usize,
        actual: usize,
        format: PixelFormat,
    },

    #[error("Overlapping tiles detected between tile index {tile_a} and {tile_b}")]
    OverlappingTiles { tile_a: u32, tile_b: u32 },

    #[error("Incomplete canvas coverage: covered {covered_pixels} pixels out of {total_pixels} total canvas pixels")]
    IncompleteCanvas {
        covered_pixels: u64,
        total_pixels: u64,
    },

    #[error("No tiles provided for stitching")]
    MissingTiles,

    #[error("Renderer backend mismatch: expected {expected:?}, got {got:?}")]
    BackendMismatch {
        expected: RendererBackend,
        got: RendererBackend,
    },

    #[error("Invalid render job: {0}")]
    InvalidJob(String),

    #[error("Command generation error: {0}")]
    CommandGeneration(String),

    #[error("Renderer backend error: {0}")]
    BackendError(String),

    #[error("Calculation overflow: {0}")]
    CalculationOverflow(String),

    #[error("Unsupported rendering operation: {0}")]
    UnsupportedOperation(String),
}

impl From<RenderingError> for PocketBridgeError {
    fn from(err: RenderingError) -> Self {
        PocketBridgeError::AdapterError(err.to_string())
    }
}

/// Exact trait definition for the Pluggable Rendering Dispatcher.
pub trait RenderingAdapter: Send + Sync {
    fn adapter_id(&self) -> &str;
    fn backend(&self) -> RendererBackend;
    fn slice_tiles(
        &self,
        width: u32,
        height: u32,
        tile_w: u32,
        tile_h: u32,
    ) -> Result<Vec<TileCoordinates>, RenderingError>;
    fn partition_frames(
        &self,
        start_frame: u32,
        end_frame: u32,
        worker_count: usize,
    ) -> Result<Vec<FramePartition>, RenderingError>;
    fn build_renderer_command(
        &self,
        job: &RenderJob,
        coords: Option<&TileCoordinates>,
        frame_range: Option<(u32, u32)>,
    ) -> Result<Vec<String>, RenderingError>;
    fn stitch_tiles(
        &self,
        tiles: &[TilePacket],
        full_width: u32,
        full_height: u32,
        format: PixelFormat,
    ) -> Result<Vec<u8>, RenderingError>;
}

/// Pure function: 2D spatial grid slicing with exact boundary clamping.
pub fn slice_canvas_tiles(
    width: u32,
    height: u32,
    tile_w: u32,
    tile_h: u32,
) -> Result<Vec<TileCoordinates>, RenderingError> {
    if width == 0 || height == 0 {
        return Err(RenderingError::InvalidCanvasDimensions { width, height });
    }
    if tile_w == 0 || tile_h == 0 {
        return Err(RenderingError::InvalidTileDimensions { tile_w, tile_h });
    }
    if tile_w > width || tile_h > height {
        return Err(RenderingError::TileLargerThanCanvas {
            tile_w,
            tile_h,
            width,
            height,
        });
    }

    let cols_u64 = (width as u64).div_ceil(tile_w as u64);
    let rows_u64 = (height as u64).div_ceil(tile_h as u64);
    let total_tiles_u64 = cols_u64 * rows_u64;

    if total_tiles_u64 > u32::MAX as u64 {
        return Err(RenderingError::CalculationOverflow(format!(
            "Total tile count {total_tiles_u64} exceeds u32::MAX"
        )));
    }

    let cols = cols_u64 as u32;
    let rows = rows_u64 as u32;
    let total_tiles = total_tiles_u64 as u32;

    let mut tiles = Vec::with_capacity(total_tiles as usize);

    for j in 0..rows {
        let y = j * tile_h;
        let actual_h = std::cmp::min(tile_h, height - y);

        for i in 0..cols {
            let x = i * tile_w;
            let actual_w = std::cmp::min(tile_w, width - x);
            let tile_index = j * cols + i;

            tiles.push(TileCoordinates {
                x,
                y,
                width: actual_w,
                height: actual_h,
                tile_index,
                total_tiles,
            });
        }
    }

    Ok(tiles)
}

/// Convenience alias for `slice_canvas_tiles`.
pub fn slice_tiles(
    width: u32,
    height: u32,
    tile_w: u32,
    tile_h: u32,
) -> Result<Vec<TileCoordinates>, RenderingError> {
    slice_canvas_tiles(width, height, tile_w, tile_h)
}

/// Pure function: 1D temporal frame partitioning with fair Euclidean remainder distribution.
pub fn partition_frame_range(
    start_frame: u32,
    end_frame: u32,
    worker_count: usize,
) -> Result<Vec<FramePartition>, RenderingError> {
    if worker_count == 0 {
        return Err(RenderingError::InvalidWorkerCount(0));
    }
    if start_frame > end_frame {
        return Err(RenderingError::InvalidFrameRange {
            start: start_frame,
            end: end_frame,
        });
    }

    let total_frames_u64 = (end_frame as u64) - (start_frame as u64) + 1;
    let active_workers = std::cmp::min(worker_count as u64, total_frames_u64) as usize;
    let active_workers_u64 = active_workers as u64;

    let base_frames = total_frames_u64 / active_workers_u64;
    let remainder = total_frames_u64 % active_workers_u64;

    let mut partitions = Vec::with_capacity(active_workers);
    let mut current_frame = start_frame as u64;

    for i in 0..active_workers {
        let i_u64 = i as u64;
        let count_u64 = if i_u64 < remainder {
            base_frames + 1
        } else {
            base_frames
        };
        let frame_count = u32::try_from(count_u64).map_err(|_| {
            RenderingError::CalculationOverflow(format!(
                "Partition frame count {count_u64} exceeds u32::MAX"
            ))
        })?;

        let part_start = u32::try_from(current_frame).map_err(|_| {
            RenderingError::CalculationOverflow(format!(
                "Partition start frame {current_frame} exceeds u32::MAX"
            ))
        })?;
        let part_end = u32::try_from(current_frame + count_u64 - 1).map_err(|_| {
            RenderingError::CalculationOverflow("Partition end frame exceeds u32::MAX".into())
        })?;
        current_frame += count_u64;

        partitions.push(FramePartition {
            worker_id: i,
            start_frame: part_start,
            end_frame: part_end,
            frame_count,
        });
    }

    Ok(partitions)
}

/// Convenience alias for `partition_frame_range`.
pub fn partition_frames(
    start_frame: u32,
    end_frame: u32,
    worker_count: usize,
) -> Result<Vec<FramePartition>, RenderingError> {
    partition_frame_range(start_frame, end_frame, worker_count)
}

/// Pure function: External renderer CLI argument generator.
pub fn generate_renderer_command(
    backend: RendererBackend,
    job: &RenderJob,
    coords: Option<&TileCoordinates>,
    frame_range: Option<(u32, u32)>,
) -> Result<Vec<String>, RenderingError> {
    // 1. Validate paths
    if job.scene_path.trim().is_empty() {
        return Err(RenderingError::InvalidJob(
            "scene_path cannot be empty".into(),
        ));
    }
    if job.output_path.trim().is_empty() {
        return Err(RenderingError::InvalidJob(
            "output_path cannot be empty".into(),
        ));
    }

    // 2. Validate backend match
    if backend != job.backend {
        return Err(RenderingError::BackendMismatch {
            expected: backend,
            got: job.backend.clone(),
        });
    }

    // 3. Validate frame range if provided
    if let Some((start, end)) = frame_range {
        if start > end {
            return Err(RenderingError::InvalidFrameRange { start, end });
        }
    }

    // 4. Validate tile coordinates if provided
    if let Some(c) = coords {
        if job.width == 0 || job.height == 0 {
            return Err(RenderingError::InvalidCanvasDimensions {
                width: job.width,
                height: job.height,
            });
        }
        if c.width == 0 || c.height == 0 {
            return Err(RenderingError::InvalidTileDimensions {
                tile_w: c.width,
                tile_h: c.height,
            });
        }
        if !c.is_within_bounds(job.width, job.height) {
            return Err(RenderingError::TileOutOfBounds {
                x: c.x,
                y: c.y,
                width: c.width,
                height: c.height,
                canvas_width: job.width,
                canvas_height: job.height,
            });
        }
    }

    let mut cmd = Vec::new();

    match backend {
        RendererBackend::Blender => {
            cmd.push("blender".to_string());
            cmd.push("-b".to_string());
            cmd.push(job.scene_path.clone());
            cmd.push("-o".to_string());
            cmd.push(job.output_path.clone());
            cmd.push("-F".to_string());
            cmd.push(job.output_format.clone());

            if let Some(tc) = coords {
                let min_x = tc.x as f64 / job.width as f64;
                let max_x = (tc.x + tc.width) as f64 / job.width as f64;
                let min_y = (job.height - (tc.y + tc.height)) as f64 / job.height as f64;
                let max_y = (job.height - tc.y) as f64 / job.height as f64;

                let py_expr = format!(
                    "import bpy; r = bpy.context.scene.render; r.use_border = True; r.use_crop_to_border = True; r.border_min_x = {:.4}; r.border_max_x = {:.4}; r.border_min_y = {:.4}; r.border_max_y = {:.4}",
                    min_x, max_x, min_y, max_y
                );
                cmd.push("--python-expr".to_string());
                cmd.push(py_expr);
            }

            cmd.extend(job.extra_args.clone());

            if let Some((start, end)) = frame_range {
                cmd.push("-s".to_string());
                cmd.push(start.to_string());
                cmd.push("-e".to_string());
                cmd.push(end.to_string());
                cmd.push("-a".to_string());
            } else {
                cmd.push("-f".to_string());
                cmd.push("1".to_string());
            }
        }
        RendererBackend::Ffmpeg => {
            cmd.push("ffmpeg".to_string());
            cmd.push("-y".to_string());

            if let Some((start, end)) = frame_range {
                cmd.push("-ss".to_string());
                cmd.push(start.to_string());
                cmd.push("-to".to_string());
                cmd.push(end.to_string());
            }

            cmd.push("-i".to_string());
            cmd.push(job.scene_path.clone());

            if frame_range.is_none() {
                cmd.push("-vframes".to_string());
                cmd.push("1".to_string());
            }

            if let Some(tc) = coords {
                cmd.push("-vf".to_string());
                cmd.push(format!("crop={}:{}:{}:{}", tc.width, tc.height, tc.x, tc.y));
            }

            if !job.output_format.is_empty() {
                cmd.push("-c:v".to_string());
                cmd.push(job.output_format.to_lowercase());
            }

            cmd.extend(job.extra_args.clone());
            cmd.push(job.output_path.clone());
        }
        RendererBackend::Custom(custom_name) => {
            let binary = if custom_name == "custom" {
                "custom_render"
            } else {
                custom_name.as_str()
            };
            cmd.push(binary.to_string());
            cmd.push("--input".to_string());
            cmd.push(job.scene_path.clone());
            cmd.push("--output".to_string());
            cmd.push(job.output_path.clone());

            if let Some(tc) = coords {
                cmd.push(format!(
                    "--tile={},{},{},{}",
                    tc.x, tc.y, tc.width, tc.height
                ));
            }

            if let Some((sf, ef)) = frame_range {
                cmd.push(format!("--frames={}-{}", sf, ef));
            }

            cmd.extend(job.extra_args.clone());
        }
    }

    Ok(cmd)
}

/// Pure function: Tile stitching from packet buffers with row-major copy.
pub fn stitch_tile_packets(
    tiles: &[TilePacket],
    full_width: u32,
    full_height: u32,
    format: PixelFormat,
) -> Result<Vec<u8>, RenderingError> {
    if full_width == 0 || full_height == 0 {
        return Err(RenderingError::InvalidCanvasDimensions {
            width: full_width,
            height: full_height,
        });
    }

    if tiles.is_empty() {
        return Err(RenderingError::MissingTiles);
    }

    let bpp = format.bytes_per_pixel();
    let total_pixels_u64 = (full_width as u64) * (full_height as u64);
    let total_bytes_u64 = total_pixels_u64.checked_mul(bpp as u64).ok_or_else(|| {
        RenderingError::CalculationOverflow("Canvas byte size overflowed u64".into())
    })?;

    if total_bytes_u64 > usize::MAX as u64 {
        return Err(RenderingError::CalculationOverflow(
            "Canvas buffer size exceeds usize::MAX".into(),
        ));
    }
    let total_bytes = total_bytes_u64 as usize;

    let mut covered_pixels: u64 = 0;

    for t in tiles {
        let c = &t.coords;
        if c.width == 0 || c.height == 0 {
            return Err(RenderingError::InvalidTileDimensions {
                tile_w: c.width,
                tile_h: c.height,
            });
        }

        if !c.is_within_bounds(full_width, full_height) {
            return Err(RenderingError::TileOutOfBounds {
                x: c.x,
                y: c.y,
                width: c.width,
                height: c.height,
                canvas_width: full_width,
                canvas_height: full_height,
            });
        }

        let expected_bytes = c.expected_byte_len(format);
        if t.data.len() != expected_bytes {
            return Err(RenderingError::TileBufferLengthMismatch {
                tile_index: c.tile_index,
                expected: expected_bytes,
                actual: t.data.len(),
                format,
            });
        }

        covered_pixels += (c.width as u64) * (c.height as u64);
    }

    // Check pairwise overlap
    for (i, t_a) in tiles.iter().enumerate() {
        let a = &t_a.coords;
        for t_b in tiles.iter().skip(i + 1) {
            let b = &t_b.coords;
            let overlap_x = a.x < (b.x + b.width) && b.x < (a.x + a.width);
            let overlap_y = a.y < (b.y + b.height) && b.y < (a.y + a.height);
            if overlap_x && overlap_y {
                return Err(RenderingError::OverlappingTiles {
                    tile_a: a.tile_index,
                    tile_b: b.tile_index,
                });
            }
        }
    }

    // Check complete coverage
    if covered_pixels != total_pixels_u64 {
        return Err(RenderingError::IncompleteCanvas {
            covered_pixels,
            total_pixels: total_pixels_u64,
        });
    }

    // Allocate canvas buffer and blit row by row
    let mut canvas = vec![0u8; total_bytes];
    let full_w_usize = full_width as usize;

    for packet in tiles {
        let c = &packet.coords;
        let tile_w_usize = c.width as usize;
        let tile_h_usize = c.height as usize;
        let row_bytes = tile_w_usize * bpp;

        for r in 0..tile_h_usize {
            let src_start = r * row_bytes;
            let src_end = src_start + row_bytes;

            let dst_y = (c.y as usize) + r;
            let dst_x = c.x as usize;
            let dst_start = (dst_y * full_w_usize + dst_x) * bpp;
            let dst_end = dst_start + row_bytes;

            canvas[dst_start..dst_end].copy_from_slice(&packet.data[src_start..src_end]);
        }
    }

    Ok(canvas)
}

/// Convenience alias for `stitch_tile_packets`.
pub fn stitch_tiles(
    tiles: &[TilePacket],
    full_width: u32,
    full_height: u32,
    format: PixelFormat,
) -> Result<Vec<u8>, RenderingError> {
    stitch_tile_packets(tiles, full_width, full_height, format)
}

/// Concrete adapter implementation for distributed rendering.
pub struct DistributedRenderingAdapter {
    pub backend: RendererBackend,
}

/// Alias for `DistributedRenderingAdapter`.
pub type RenderingAdapterImpl = DistributedRenderingAdapter;

impl Default for DistributedRenderingAdapter {
    fn default() -> Self {
        Self {
            backend: RendererBackend::Blender,
        }
    }
}

impl DistributedRenderingAdapter {
    pub fn new(backend: RendererBackend) -> Self {
        Self { backend }
    }

    #[inline]
    pub fn adapter_id(&self) -> &'static str {
        RENDERING_ADAPTER_ID
    }
}

impl RenderingAdapter for DistributedRenderingAdapter {
    fn adapter_id(&self) -> &str {
        RENDERING_ADAPTER_ID
    }

    fn backend(&self) -> RendererBackend {
        self.backend.clone()
    }

    fn slice_tiles(
        &self,
        width: u32,
        height: u32,
        tile_w: u32,
        tile_h: u32,
    ) -> Result<Vec<TileCoordinates>, RenderingError> {
        slice_canvas_tiles(width, height, tile_w, tile_h)
    }

    fn partition_frames(
        &self,
        start_frame: u32,
        end_frame: u32,
        worker_count: usize,
    ) -> Result<Vec<FramePartition>, RenderingError> {
        partition_frame_range(start_frame, end_frame, worker_count)
    }

    fn build_renderer_command(
        &self,
        job: &RenderJob,
        coords: Option<&TileCoordinates>,
        frame_range: Option<(u32, u32)>,
    ) -> Result<Vec<String>, RenderingError> {
        generate_renderer_command(self.backend.clone(), job, coords, frame_range)
    }

    fn stitch_tiles(
        &self,
        tiles: &[TilePacket],
        full_width: u32,
        full_height: u32,
        format: PixelFormat,
    ) -> Result<Vec<u8>, RenderingError> {
        stitch_tile_packets(tiles, full_width, full_height, format)
    }
}

impl WorkloadAdapter for DistributedRenderingAdapter {
    fn adapter_id(&self) -> &'static str {
        RENDERING_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Pluggable distributed rendering dispatcher supporting Blender CLI and FFmpeg spatial tile slicing and temporal frame partitioning"
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let job: RenderJob = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid RenderJob: {e}")))?;
        if job.width == 0 || job.height == 0 {
            return Err(PocketBridgeError::AdapterError(
                "Canvas width and height must be > 0".into(),
            ));
        }
        if job.start_frame > job.end_frame {
            return Err(PocketBridgeError::AdapterError(
                "start_frame cannot exceed end_frame".into(),
            ));
        }
        if job.scene_path.trim().is_empty() {
            return Err(PocketBridgeError::AdapterError(
                "scene_path cannot be empty".into(),
            ));
        }
        if job.output_path.trim().is_empty() {
            return Err(PocketBridgeError::AdapterError(
                "output_path cannot be empty".into(),
            ));
        }
        Ok(())
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let job: RenderJob = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid RenderJob: {e}")))?;
        if job.start_frame > job.end_frame {
            return Err(PocketBridgeError::AdapterError(
                "start_frame cannot exceed end_frame".into(),
            ));
        }
        let frame_count = (job.end_frame as u64) - (job.start_frame as u64) + 1;
        let frame_bytes = (job.width as u64)
            .checked_mul(job.height as u64)
            .and_then(|p| p.checked_mul(job.pixel_format.bytes_per_pixel() as u64))
            .ok_or_else(|| PocketBridgeError::AdapterError("Frame byte size overflow".into()))?;
        let out_bytes_u64 = frame_count
            .checked_mul(frame_bytes)
            .ok_or_else(|| PocketBridgeError::AdapterError("Payload byte size overflow".into()))?;
        let out_bytes = usize::try_from(out_bytes_u64).unwrap_or(usize::MAX);
        let in_size = 1024 * 1024; // Nominal 1MB for scene asset descriptors
        Ok((in_size, out_bytes))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let job: RenderJob = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid RenderJob: {e}")))?;
        self.validate_params(params)?;

        let t_start = std::time::Instant::now();
        let tile_w = job.tile_width.unwrap_or(job.width);
        let tile_h = job.tile_height.unwrap_or(job.height);
        let tiles = self
            .slice_tiles(job.width, job.height, tile_w, tile_h)
            .map_err(|e| PocketBridgeError::AdapterError(e.to_string()))?;
        let cmd = self
            .build_renderer_command(&job, None, None)
            .map_err(|e| PocketBridgeError::AdapterError(e.to_string()))?;

        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        let total_bytes_u64 = (job.width as u64)
            .checked_mul(job.height as u64)
            .and_then(|p| p.checked_mul(job.pixel_format.bytes_per_pixel() as u64))
            .ok_or_else(|| PocketBridgeError::AdapterError("Canvas byte size overflow".into()))?;
        let total_bytes = usize::try_from(total_bytes_u64).map_err(|_| {
            PocketBridgeError::AdapterError("Canvas byte size exceeds usize".into())
        })?;
        let frame_count = (job.end_frame as u64) - (job.start_frame as u64) + 1;

        Ok(AdapterExecutionResult {
            adapter_id: RENDERING_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: total_bytes,
            output_sha256: "0".repeat(64),
            summary: format!(
                "Prepared render job {} ({:?}): {}x{}, {} frames, {} tiles planned",
                job.job_id,
                self.backend,
                job.width,
                job.height,
                frame_count,
                tiles.len()
            ),
            metadata: Some(serde_json::json!({
                "job_id": job.job_id,
                "backend": format!("{:?}", self.backend),
                "tiles_count": tiles.len(),
                "command": cmd.join(" "),
            })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // 1. SPATIAL GRID SLICING TESTS
    // =========================================================================

    #[test]
    fn test_slice_tiles_exact_division() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let tiles = adapter
            .slice_tiles(1920, 1080, 960, 540)
            .expect("slicing should succeed");
        assert_eq!(tiles.len(), 4);
        assert_eq!(
            tiles[0],
            TileCoordinates {
                tile_index: 0,
                total_tiles: 4,
                x: 0,
                y: 0,
                width: 960,
                height: 540
            }
        );
        assert_eq!(
            tiles[1],
            TileCoordinates {
                tile_index: 1,
                total_tiles: 4,
                x: 960,
                y: 0,
                width: 960,
                height: 540
            }
        );
        assert_eq!(
            tiles[2],
            TileCoordinates {
                tile_index: 2,
                total_tiles: 4,
                x: 0,
                y: 540,
                width: 960,
                height: 540
            }
        );
        assert_eq!(
            tiles[3],
            TileCoordinates {
                tile_index: 3,
                total_tiles: 4,
                x: 960,
                y: 540,
                width: 960,
                height: 540
            }
        );

        let covered_area: u32 = tiles.iter().map(|t| t.width * t.height).sum();
        assert_eq!(covered_area, 1920 * 1080);
    }

    #[test]
    fn test_slice_tiles_uneven_remainder() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let tiles = adapter
            .slice_tiles(1000, 1000, 300, 300)
            .expect("slicing should succeed");
        assert_eq!(tiles.len(), 16);
        for t in &tiles {
            assert_eq!(t.total_tiles, 16);
        }
        // Right edge tiles should have width 100
        assert_eq!(tiles[3].width, 100);
        assert_eq!(tiles[3].height, 300);
        // Bottom edge tiles should have height 100
        assert_eq!(tiles[12].width, 300);
        assert_eq!(tiles[12].height, 100);
        // Bottom-right corner tile should have width 100 and height 100
        assert_eq!(tiles[15].width, 100);
        assert_eq!(tiles[15].height, 100);

        let covered_area: u32 = tiles.iter().map(|t| t.width * t.height).sum();
        assert_eq!(covered_area, 1000 * 1000);
    }

    #[test]
    fn test_slice_tiles_single_tile_full_canvas() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let tiles = adapter
            .slice_tiles(800, 600, 800, 600)
            .expect("slicing should succeed");
        assert_eq!(tiles.len(), 1);
        assert_eq!(
            tiles[0],
            TileCoordinates {
                tile_index: 0,
                total_tiles: 1,
                x: 0,
                y: 0,
                width: 800,
                height: 600
            }
        );
    }

    #[test]
    fn test_slice_tiles_zero_dimensions_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert!(matches!(
            adapter.slice_tiles(0, 1080, 960, 540),
            Err(RenderingError::InvalidCanvasDimensions {
                width: 0,
                height: 1080
            })
        ));
        assert!(matches!(
            adapter.slice_tiles(1920, 0, 960, 540),
            Err(RenderingError::InvalidCanvasDimensions {
                width: 1920,
                height: 0
            })
        ));
    }

    #[test]
    fn test_slice_tiles_zero_tile_dimensions_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert!(matches!(
            adapter.slice_tiles(1920, 1080, 0, 540),
            Err(RenderingError::InvalidTileDimensions {
                tile_w: 0,
                tile_h: 540
            })
        ));
        assert!(matches!(
            adapter.slice_tiles(1920, 1080, 960, 0),
            Err(RenderingError::InvalidTileDimensions {
                tile_w: 960,
                tile_h: 0
            })
        ));
    }

    #[test]
    fn test_slice_tiles_tile_larger_than_canvas_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert!(matches!(
            adapter.slice_tiles(100, 100, 150, 50),
            Err(RenderingError::TileLargerThanCanvas {
                tile_w: 150,
                tile_h: 50,
                width: 100,
                height: 100
            })
        ));
        assert!(matches!(
            adapter.slice_tiles(100, 100, 50, 150),
            Err(RenderingError::TileLargerThanCanvas {
                tile_w: 50,
                tile_h: 150,
                width: 100,
                height: 100
            })
        ));
    }

    // =========================================================================
    // 2. 1D TEMPORAL FRAME PARTITIONING TESTS
    // =========================================================================

    #[test]
    fn test_partition_frames_equal_workers() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let partitions = adapter
            .partition_frames(1, 100, 4)
            .expect("partitioning should succeed");
        assert_eq!(partitions.len(), 4);
        assert_eq!(
            partitions[0],
            FramePartition {
                worker_id: 0,
                start_frame: 1,
                end_frame: 25,
                frame_count: 25
            }
        );
        assert_eq!(
            partitions[1],
            FramePartition {
                worker_id: 1,
                start_frame: 26,
                end_frame: 50,
                frame_count: 25
            }
        );
        assert_eq!(
            partitions[2],
            FramePartition {
                worker_id: 2,
                start_frame: 51,
                end_frame: 75,
                frame_count: 25
            }
        );
        assert_eq!(
            partitions[3],
            FramePartition {
                worker_id: 3,
                start_frame: 76,
                end_frame: 100,
                frame_count: 25
            }
        );
    }

    #[test]
    fn test_partition_frames_with_remainder() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let partitions = adapter
            .partition_frames(1, 10, 3)
            .expect("partitioning should succeed");
        assert_eq!(partitions.len(), 3);
        // 10 / 3 = 3 rem 1 => worker 0 gets 4, workers 1 and 2 get 3
        assert_eq!(
            partitions[0],
            FramePartition {
                worker_id: 0,
                start_frame: 1,
                end_frame: 4,
                frame_count: 4
            }
        );
        assert_eq!(
            partitions[1],
            FramePartition {
                worker_id: 1,
                start_frame: 5,
                end_frame: 7,
                frame_count: 3
            }
        );
        assert_eq!(
            partitions[2],
            FramePartition {
                worker_id: 2,
                start_frame: 8,
                end_frame: 10,
                frame_count: 3
            }
        );
        let total_frames: u32 = partitions.iter().map(|p| p.frame_count).sum();
        assert_eq!(total_frames, 10);
    }

    #[test]
    fn test_partition_frames_workers_exceed_frames() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let partitions = adapter
            .partition_frames(1, 3, 10)
            .expect("partitioning should succeed");
        assert_eq!(partitions.len(), 3); // Active workers capped at total frames (3)
        assert_eq!(
            partitions[0],
            FramePartition {
                worker_id: 0,
                start_frame: 1,
                end_frame: 1,
                frame_count: 1
            }
        );
        assert_eq!(
            partitions[1],
            FramePartition {
                worker_id: 1,
                start_frame: 2,
                end_frame: 2,
                frame_count: 1
            }
        );
        assert_eq!(
            partitions[2],
            FramePartition {
                worker_id: 2,
                start_frame: 3,
                end_frame: 3,
                frame_count: 1
            }
        );
    }

    #[test]
    fn test_partition_frames_single_worker() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let partitions = adapter
            .partition_frames(50, 99, 1)
            .expect("partitioning should succeed");
        assert_eq!(partitions.len(), 1);
        assert_eq!(
            partitions[0],
            FramePartition {
                worker_id: 0,
                start_frame: 50,
                end_frame: 99,
                frame_count: 50
            }
        );
    }

    #[test]
    fn test_partition_frames_single_frame_single_worker() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let partitions = adapter
            .partition_frames(42, 42, 10)
            .expect("partitioning should succeed");
        assert_eq!(partitions.len(), 1);
        assert_eq!(
            partitions[0],
            FramePartition {
                worker_id: 0,
                start_frame: 42,
                end_frame: 42,
                frame_count: 1
            }
        );
    }

    #[test]
    fn test_partition_frames_zero_workers_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert!(matches!(
            adapter.partition_frames(1, 10, 0),
            Err(RenderingError::InvalidWorkerCount(0))
        ));
    }

    #[test]
    fn test_partition_frames_end_before_start_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert!(matches!(
            adapter.partition_frames(100, 50, 4),
            Err(RenderingError::InvalidFrameRange {
                start: 100,
                end: 50
            })
        ));
    }

    // =========================================================================
    // 3. TILE BUFFER STITCHING TESTS
    // =========================================================================

    #[test]
    fn test_stitch_tiles_rgb8_exact_pixel_placement() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let make_tile = |idx, x, y, r, g, b| TilePacket {
            coords: TileCoordinates {
                tile_index: idx,
                total_tiles: 4,
                x,
                y,
                width: 2,
                height: 2,
            },
            data: vec![r, g, b, r, g, b, r, g, b, r, g, b],
            worker_id: None,
        };
        let tiles = vec![
            make_tile(0, 0, 0, 255, 0, 0),
            make_tile(1, 2, 0, 0, 255, 0),
            make_tile(2, 0, 2, 0, 0, 255),
            make_tile(3, 2, 2, 255, 255, 0),
        ];

        let canvas = adapter
            .stitch_tiles(&tiles, 4, 4, PixelFormat::Rgb8)
            .expect("stitching should succeed");
        assert_eq!(canvas.len(), 4 * 4 * 3);

        let get_px = |x: usize, y: usize| {
            let offset = (y * 4 + x) * 3;
            (canvas[offset], canvas[offset + 1], canvas[offset + 2])
        };

        // Top-left: Red
        assert_eq!(get_px(0, 0), (255, 0, 0));
        assert_eq!(get_px(1, 1), (255, 0, 0));
        // Top-right: Green
        assert_eq!(get_px(2, 0), (0, 255, 0));
        assert_eq!(get_px(3, 1), (0, 255, 0));
        // Bottom-left: Blue
        assert_eq!(get_px(0, 2), (0, 0, 255));
        assert_eq!(get_px(1, 3), (0, 0, 255));
        // Bottom-right: Yellow
        assert_eq!(get_px(2, 2), (255, 255, 0));
        assert_eq!(get_px(3, 3), (255, 255, 0));
    }

    #[test]
    fn test_stitch_tiles_rgba8_exact_pixel_placement() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let make_tile = |idx, x, y, r, g, b, a| TilePacket {
            coords: TileCoordinates {
                tile_index: idx,
                total_tiles: 2,
                x,
                y,
                width: 2,
                height: 1,
            },
            data: vec![r, g, b, a, r, g, b, a],
            worker_id: None,
        };
        let tiles = vec![
            make_tile(0, 0, 0, 10, 20, 30, 200),
            make_tile(1, 2, 0, 40, 50, 60, 100),
        ];

        let canvas = adapter
            .stitch_tiles(&tiles, 4, 1, PixelFormat::Rgba8)
            .expect("stitching should succeed");
        assert_eq!(canvas.len(), 16);
        assert_eq!(&canvas[0..4], &[10, 20, 30, 200]);
        assert_eq!(&canvas[4..8], &[10, 20, 30, 200]);
        assert_eq!(&canvas[8..12], &[40, 50, 60, 100]);
        assert_eq!(&canvas[12..16], &[40, 50, 60, 100]);
    }

    #[test]
    fn test_stitch_tiles_uneven_tile_stitching() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        // Canvas: 5x5, tiles nominal 3x3 => 4 tiles: (3x3, 2x3, 3x2, 2x2)
        let t0 = TilePacket::new(TileCoordinates::new(0, 0, 3, 3, 0, 4), vec![1u8; 3 * 3 * 3]);
        let t1 = TilePacket::new(TileCoordinates::new(3, 0, 2, 3, 1, 4), vec![2u8; 2 * 3 * 3]);
        let t2 = TilePacket::new(TileCoordinates::new(0, 3, 3, 2, 2, 4), vec![3u8; 3 * 2 * 3]);
        let t3 = TilePacket::new(TileCoordinates::new(3, 3, 2, 2, 3, 4), vec![4u8; 2 * 2 * 3]);

        let canvas = adapter
            .stitch_tiles(&[t0, t1, t2, t3], 5, 5, PixelFormat::Rgb8)
            .expect("uneven stitching should succeed");
        assert_eq!(canvas.len(), 5 * 5 * 3);

        let get_px = |x: usize, y: usize| {
            let offset = (y * 5 + x) * 3;
            canvas[offset]
        };

        assert_eq!(get_px(0, 0), 1);
        assert_eq!(get_px(2, 2), 1);
        assert_eq!(get_px(3, 0), 2);
        assert_eq!(get_px(4, 2), 2);
        assert_eq!(get_px(0, 3), 3);
        assert_eq!(get_px(2, 4), 3);
        assert_eq!(get_px(3, 3), 4);
        assert_eq!(get_px(4, 4), 4);
    }

    #[test]
    fn test_stitch_tiles_out_of_order_packets() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let make_tile = |idx, x, y, val| TilePacket {
            coords: TileCoordinates {
                tile_index: idx,
                total_tiles: 2,
                x,
                y,
                width: 1,
                height: 1,
            },
            data: vec![val, val, val],
            worker_id: None,
        };
        // Provide tile 1 first, then tile 0
        let tiles = vec![make_tile(1, 1, 0, 99), make_tile(0, 0, 0, 42)];
        let canvas = adapter
            .stitch_tiles(&tiles, 2, 1, PixelFormat::Rgb8)
            .expect("stitching should succeed");
        assert_eq!(&canvas[0..3], &[42, 42, 42]);
        assert_eq!(&canvas[3..6], &[99, 99, 99]);
    }

    #[test]
    fn test_stitch_tiles_corrupted_buffer_size_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let corrupted_tile = TilePacket {
            coords: TileCoordinates {
                tile_index: 0,
                total_tiles: 1,
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            data: vec![0u8; 10], // Expected 2 * 2 * 3 = 12 bytes
            worker_id: None,
        };
        let res = adapter.stitch_tiles(&[corrupted_tile], 2, 2, PixelFormat::Rgb8);
        assert!(matches!(
            res,
            Err(RenderingError::TileBufferLengthMismatch {
                expected: 12,
                actual: 10,
                ..
            })
        ));
    }

    #[test]
    fn test_stitch_tiles_out_of_bounds_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let oob_tile = TilePacket {
            coords: TileCoordinates {
                tile_index: 0,
                total_tiles: 1,
                x: 1,
                y: 0,
                width: 2,
                height: 1,
            },
            data: vec![0u8; 6],
            worker_id: None,
        };
        // Canvas width is only 2; tile extends to x = 3
        let res = adapter.stitch_tiles(&[oob_tile], 2, 1, PixelFormat::Rgb8);
        assert!(matches!(res, Err(RenderingError::TileOutOfBounds { .. })));
    }

    #[test]
    fn test_stitch_tiles_missing_or_incomplete_tiles_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let single_tile = TilePacket {
            coords: TileCoordinates {
                tile_index: 0,
                total_tiles: 2,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            data: vec![1, 2, 3],
            worker_id: None,
        };
        // Expected 2 pixels total on 2x1 canvas, only 1 covered
        let res = adapter.stitch_tiles(&[single_tile], 2, 1, PixelFormat::Rgb8);
        assert!(matches!(
            res,
            Err(RenderingError::IncompleteCanvas {
                covered_pixels: 1,
                total_pixels: 2
            })
        ));
    }

    #[test]
    fn test_stitch_tiles_overlapping_tiles_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let tile_a = TilePacket::new(TileCoordinates::new(0, 0, 2, 2, 0, 2), vec![1u8; 2 * 2 * 3]);
        let tile_b = TilePacket::new(TileCoordinates::new(1, 0, 2, 2, 1, 2), vec![2u8; 2 * 2 * 3]);
        let res = adapter.stitch_tiles(&[tile_a, tile_b], 3, 2, PixelFormat::Rgb8);
        assert!(matches!(
            res,
            Err(RenderingError::OverlappingTiles {
                tile_a: 0,
                tile_b: 1
            })
        ));
    }

    #[test]
    fn test_stitch_tiles_zero_canvas_dimensions_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let tile = TilePacket::new(TileCoordinates::new(0, 0, 1, 1, 0, 1), vec![1, 2, 3]);
        assert!(matches!(
            adapter.stitch_tiles(std::slice::from_ref(&tile), 0, 10, PixelFormat::Rgb8),
            Err(RenderingError::InvalidCanvasDimensions {
                width: 0,
                height: 10
            })
        ));
        assert!(matches!(
            adapter.stitch_tiles(&[tile], 10, 0, PixelFormat::Rgb8),
            Err(RenderingError::InvalidCanvasDimensions {
                width: 10,
                height: 0
            })
        ));
    }

    // =========================================================================
    // 4. CLI COMMAND BUILDER TESTS
    // =========================================================================

    #[test]
    fn test_blender_command_builder_full_frame_animation() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let job = RenderJob {
            job_id: "job-001".into(),
            backend: RendererBackend::Blender,
            scene_path: "scene.blend".into(),
            output_path: "/tmp/render_".into(),
            output_format: "PNG".into(),
            width: 1920,
            height: 1080,
            start_frame: 1,
            end_frame: 50,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgba8,
            extra_args: vec![],
        };

        let cmd = adapter
            .build_renderer_command(&job, None, Some((1, 50)))
            .expect("command build should succeed");
        assert_eq!(
            cmd,
            vec![
                "blender",
                "-b",
                "scene.blend",
                "-o",
                "/tmp/render_",
                "-F",
                "PNG",
                "-s",
                "1",
                "-e",
                "50",
                "-a"
            ]
        );
    }

    #[test]
    fn test_blender_command_builder_tiled_still() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let job = RenderJob {
            job_id: "job-002".into(),
            backend: RendererBackend::Blender,
            scene_path: "scene.blend".into(),
            output_path: "/tmp/tile_00.png".into(),
            output_format: "PNG".into(),
            width: 1920,
            height: 1080,
            start_frame: 1,
            end_frame: 1,
            tile_width: Some(960),
            tile_height: Some(540),
            pixel_format: PixelFormat::Rgba8,
            extra_args: vec![],
        };
        let coords = TileCoordinates {
            tile_index: 0,
            total_tiles: 4,
            x: 0,
            y: 0,
            width: 960,
            height: 540,
        };

        let cmd = adapter
            .build_renderer_command(&job, Some(&coords), None)
            .expect("command build should succeed");
        assert_eq!(cmd[0], "blender");
        assert_eq!(cmd[1], "-b");
        assert_eq!(cmd[2], "scene.blend");
        assert_eq!(cmd[3], "-o");
        assert_eq!(cmd[4], "/tmp/tile_00.png");
        assert_eq!(cmd[5], "-F");
        assert_eq!(cmd[6], "PNG");
        assert_eq!(cmd[7], "--python-expr");
        assert!(cmd[8].contains("border_min_x = 0.0000"));
        assert!(cmd[8].contains("border_max_x = 0.5000"));
        assert!(cmd[8].contains("border_min_y = 0.5000"));
        assert!(cmd[8].contains("border_max_y = 1.0000"));
        assert_eq!(cmd[9], "-f");
        assert_eq!(cmd[10], "1");
    }

    #[test]
    fn test_blender_command_builder_backend_mismatch_error() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        let job = RenderJob {
            job_id: "job-err".into(),
            backend: RendererBackend::Ffmpeg, // Mismatched!
            scene_path: "input.mp4".into(),
            output_path: "out.mp4".into(),
            output_format: "mp4".into(),
            width: 1920,
            height: 1080,
            start_frame: 1,
            end_frame: 1,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgb8,
            extra_args: vec![],
        };
        let res = adapter.build_renderer_command(&job, None, None);
        assert!(matches!(
            res,
            Err(RenderingError::BackendMismatch {
                expected: RendererBackend::Blender,
                got: RendererBackend::Ffmpeg
            })
        ));
    }

    #[test]
    fn test_ffmpeg_command_builder_cropped_trimmed() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Ffmpeg);
        let job = RenderJob {
            job_id: "job-003".into(),
            backend: RendererBackend::Ffmpeg,
            scene_path: "input.mp4".into(),
            output_path: "output_%04d.png".into(),
            output_format: "png".into(),
            width: 1920,
            height: 1080,
            start_frame: 1,
            end_frame: 100,
            tile_width: Some(960),
            tile_height: Some(540),
            pixel_format: PixelFormat::Rgb8,
            extra_args: vec![],
        };
        let coords = TileCoordinates {
            tile_index: 1,
            total_tiles: 4,
            x: 960,
            y: 0,
            width: 960,
            height: 540,
        };

        let cmd = adapter
            .build_renderer_command(&job, Some(&coords), Some((10, 50)))
            .expect("command build should succeed");
        assert_eq!(
            cmd,
            vec![
                "ffmpeg",
                "-y",
                "-ss",
                "10",
                "-to",
                "50",
                "-i",
                "input.mp4",
                "-vf",
                "crop=960:540:960:0",
                "-c:v",
                "png",
                "output_%04d.png"
            ]
        );
    }

    #[test]
    fn test_ffmpeg_command_builder_full_frame_single() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Ffmpeg);
        let job = RenderJob {
            job_id: "job-004".into(),
            backend: RendererBackend::Ffmpeg,
            scene_path: "input.mp4".into(),
            output_path: "thumb.png".into(),
            output_format: "png".into(),
            width: 1280,
            height: 720,
            start_frame: 1,
            end_frame: 1,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgb8,
            extra_args: vec![],
        };

        let cmd = adapter
            .build_renderer_command(&job, None, None)
            .expect("command build should succeed");
        assert_eq!(
            cmd,
            vec![
                "ffmpeg",
                "-y",
                "-i",
                "input.mp4",
                "-vframes",
                "1",
                "-c:v",
                "png",
                "thumb.png"
            ]
        );
        assert!(!cmd.contains(&"-vf".to_string()));
    }

    #[test]
    fn test_command_builder_error_handling() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Ffmpeg);
        let mut job = RenderJob {
            job_id: "job-005".into(),
            backend: RendererBackend::Ffmpeg,
            scene_path: "clip.mp4".into(),
            output_path: "out.mp4".into(),
            output_format: "mp4".into(),
            width: 100,
            height: 100,
            start_frame: 1,
            end_frame: 1,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgb8,
            extra_args: vec![],
        };

        // 1. Inverted frame range
        let res = adapter.build_renderer_command(&job, None, Some((100, 50)));
        assert!(matches!(
            res,
            Err(RenderingError::InvalidFrameRange {
                start: 100,
                end: 50
            })
        ));

        // 2. Tile coordinates out of bounds
        let oob_coords = TileCoordinates {
            tile_index: 0,
            total_tiles: 1,
            x: 80,
            y: 0,
            width: 50, // 80 + 50 = 130 > 100
            height: 50,
        };
        let res = adapter.build_renderer_command(&job, Some(&oob_coords), None);
        assert!(matches!(res, Err(RenderingError::TileOutOfBounds { .. })));

        // 3. Empty scene path
        job.scene_path = "".into();
        let res = adapter.build_renderer_command(&job, None, None);
        assert!(matches!(res, Err(RenderingError::InvalidJob(_))));
    }

    #[test]
    fn test_workload_adapter_integration() {
        let adapter = RenderingAdapterImpl::new(RendererBackend::Blender);
        assert_eq!(adapter.adapter_id(), RENDERING_ADAPTER_ID);
        assert_eq!(WorkloadAdapter::adapter_id(&adapter), RENDERING_ADAPTER_ID);
        assert_eq!(RenderingAdapter::adapter_id(&adapter), RENDERING_ADAPTER_ID);
        assert!(!adapter.description().is_empty());

        let valid_params = serde_json::json!({
            "job_id": "render-42",
            "backend": "blender",
            "scene_path": "scene.blend",
            "output_path": "/tmp/out_",
            "output_format": "PNG",
            "width": 1920,
            "height": 1080
        });
        assert!(adapter.validate_params(&valid_params).is_ok());

        let (in_bytes, out_bytes) = adapter
            .estimate_payload_sizes(&valid_params)
            .expect("estimate should succeed");
        assert!(in_bytes > 0);
        assert!(out_bytes > 0);

        let exec_result = adapter
            .execute_local(&valid_params)
            .expect("local execution should succeed");
        assert_eq!(exec_result.status, "succeeded");
        assert_eq!(exec_result.adapter_id, RENDERING_ADAPTER_ID);

        let invalid_params = serde_json::json!({
            "job_id": "render-42",
            "backend": "blender",
            "scene_path": "scene.blend",
            "output_path": "/tmp/out_",
            "width": 0,
            "height": 0
        });
        assert!(adapter.validate_params(&invalid_params).is_err());
    }

    #[test]
    fn test_device_worker_creation() {
        let local_worker = DeviceWorker::new_local("worker-loc-1");
        assert!(local_worker.is_local);
        assert_eq!(local_worker.capability_score, 100);
        assert!(local_worker.serial.is_none());

        let remote_worker = DeviceWorker::new_remote("worker-phone-1", "SERIAL1234", 85);
        assert!(!remote_worker.is_local);
        assert_eq!(remote_worker.serial.as_deref(), Some("SERIAL1234"));
        assert_eq!(remote_worker.capability_score, 85);
    }

    #[test]
    fn test_pixel_format_properties() {
        assert_eq!(PixelFormat::Rgb8.bytes_per_pixel(), 3);
        assert_eq!(PixelFormat::Rgba8.bytes_per_pixel(), 4);
        assert_eq!(PixelFormat::Bgr8.bytes_per_pixel(), 3);
        assert_eq!(PixelFormat::Bgra8.bytes_per_pixel(), 4);
        assert_eq!(PixelFormat::Gray8.bytes_per_pixel(), 1);

        assert!(PixelFormat::Rgba8.has_alpha());
        assert!(PixelFormat::Bgra8.has_alpha());
        assert!(!PixelFormat::Rgb8.has_alpha());
        assert!(!PixelFormat::Gray8.has_alpha());

        assert_eq!(PixelFormat::from_str("rgb8").unwrap(), PixelFormat::Rgb8);
        assert_eq!(PixelFormat::from_str("rgba").unwrap(), PixelFormat::Rgba8);
    }

    #[test]
    fn test_renderer_backend_serialization_and_parsing() {
        assert_eq!(
            RendererBackend::from_str("blender").unwrap(),
            RendererBackend::Blender
        );
        assert_eq!(
            RendererBackend::from_str("ffmpeg").unwrap(),
            RendererBackend::Ffmpeg
        );
        assert_eq!(
            RendererBackend::from_str("custom").unwrap(),
            RendererBackend::Custom("custom".to_string())
        );
        assert_eq!(
            RendererBackend::from_str("arnold").unwrap(),
            RendererBackend::Custom("arnold".to_string())
        );

        let json = serde_json::to_string(&RendererBackend::Blender).unwrap();
        assert_eq!(json, "\"blender\"");
        let deserialized: RendererBackend = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, RendererBackend::Blender);
    }
}
