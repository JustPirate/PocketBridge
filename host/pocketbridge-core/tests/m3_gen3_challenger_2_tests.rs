//! Empirical Adversarial Challenger Test Suite for Milestone 3 Generation 3
//!
//! Focus: CLI Command Builders (Blender, FFmpeg) and WorkloadAdapter Integration
//! Target: `host/pocketbridge-core/src/adapter/rendering.rs`

use serde_json::json;

use pocketbridge_core::adapter::{
    AdapterRegistry, DistributedRenderingAdapter, PixelFormat, RenderJob, RendererBackend,
    RenderingAdapter, RenderingError, TileCoordinates, WorkloadAdapter, RENDERING_ADAPTER_ID,
};
use pocketbridge_core::error::PocketBridgeError;

// =========================================================================
// 1. BLENDER CLI BUILDER ADVERSARIAL VERIFICATION
// =========================================================================

#[test]
fn test_blender_cli_exact_argument_sequence_and_flags_animation() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);
    let job = RenderJob {
        job_id: "blender-anim-seq-001".to_string(),
        backend: RendererBackend::Blender,
        scene_path: "/workspace/vfx/hero_shot.blend".to_string(),
        output_path: "/workspace/renders/frame_####.png".to_string(),
        output_format: "PNG".to_string(),
        width: 3840,
        height: 2160,
        start_frame: 101,
        end_frame: 250,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgba8,
        extra_args: vec!["--threads".to_string(), "16".to_string()],
    };

    let cmd = adapter
        .build_renderer_command(&job, None, Some((101, 250)))
        .expect("Command generation should succeed for valid animation");

    // 1. Verify binary
    assert_eq!(cmd[0], "blender");

    // 2. In Blender CLI, -b <scene_file> must be at the beginning of the arguments
    assert_eq!(cmd[1], "-b");
    assert_eq!(cmd[2], "/workspace/vfx/hero_shot.blend");

    // 3. Output path and format
    assert_eq!(cmd[3], "-o");
    assert_eq!(cmd[4], "/workspace/renders/frame_####.png");
    assert_eq!(cmd[5], "-F");
    assert_eq!(cmd[6], "PNG");

    // 4. Extra args must be injected before the render action trigger
    let threads_idx = cmd
        .iter()
        .position(|r| r == "--threads")
        .expect("--threads must be present");
    assert_eq!(cmd[threads_idx + 1], "16");

    // 5. Animation render flags: -s <start> -e <end> -a
    let s_idx = cmd
        .iter()
        .position(|r| r == "-s")
        .expect("-s must be present");
    assert_eq!(cmd[s_idx + 1], "101");
    let e_idx = cmd
        .iter()
        .position(|r| r == "-e")
        .expect("-e must be present");
    assert_eq!(cmd[e_idx + 1], "250");
    let a_idx = cmd
        .iter()
        .position(|r| r == "-a")
        .expect("-a must be present");

    // In Blender CLI, the -a (render animation) flag triggers execution, so it must follow settings
    assert!(a_idx > s_idx && a_idx > e_idx && a_idx > threads_idx);
    assert_eq!(cmd.last().unwrap(), "-a");

    // Still frame flag -f must NOT be present
    assert!(!cmd.iter().any(|r| r == "-f"));
}

#[test]
fn test_blender_cli_exact_argument_sequence_and_flags_still() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);
    let job = RenderJob {
        job_id: "blender-still-seq-002".to_string(),
        backend: RendererBackend::Blender,
        scene_path: "/workspace/vfx/hero_shot.blend".to_string(),
        output_path: "/workspace/renders/hero_still.png".to_string(),
        output_format: "OPEN_EXR".to_string(),
        width: 1920,
        height: 1080,
        start_frame: 1,
        end_frame: 1,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgba8,
        extra_args: vec![],
    };

    // frame_range is None -> Still frame render
    let cmd = adapter
        .build_renderer_command(&job, None, None)
        .expect("Command generation should succeed for still frame");

    assert_eq!(cmd[0], "blender");
    assert_eq!(cmd[1], "-b");
    assert_eq!(cmd[2], "/workspace/vfx/hero_shot.blend");
    assert_eq!(cmd[3], "-o");
    assert_eq!(cmd[4], "/workspace/renders/hero_still.png");
    assert_eq!(cmd[5], "-F");
    assert_eq!(cmd[6], "OPEN_EXR");

    // Still frame flags: -f 1
    let f_idx = cmd
        .iter()
        .position(|r| r == "-f")
        .expect("-f must be present");
    assert_eq!(cmd[f_idx + 1], "1");
    assert_eq!(cmd.last().unwrap(), "1");

    // Animation flags must NOT be present
    assert!(!cmd.iter().any(|r| r == "-s"));
    assert!(!cmd.iter().any(|r| r == "-e"));
    assert!(!cmd.iter().any(|r| r == "-a"));
}

/// Helper to parse Blender Python border expression
fn extract_python_border_coords(py_expr: &str) -> (f64, f64, f64, f64) {
    let parse_val = |key: &str| -> f64 {
        let pattern = format!("{key} = ");
        let pos = py_expr
            .find(&pattern)
            .unwrap_or_else(|| panic!("Key '{key}' not found in: {py_expr}"));
        let start = pos + pattern.len();
        let end = py_expr[start..]
            .find(';')
            .map(|offset| start + offset)
            .unwrap_or(py_expr.len());
        py_expr[start..end]
            .trim()
            .parse::<f64>()
            .expect("Float parse failed")
    };

    let min_x = parse_val("r.border_min_x");
    let max_x = parse_val("r.border_max_x");
    let min_y = parse_val("r.border_min_y");
    let max_y = parse_val("r.border_max_y");
    (min_x, max_x, min_y, max_y)
}

#[test]
fn test_blender_python_expr_border_clamping_and_normalization_adversarial() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);

    // Test matrix of canvases and corner/edge tiles
    let canvas_cases = [
        (1920, 1080),
        (3840, 2160),
        (1921, 1081), // Prime/odd dimension test
        (1, 1),       // 1x1 minimal canvas
        (100, 100),
    ];

    for &(w, h) in &canvas_cases {
        let job = RenderJob {
            job_id: format!("border-clamp-test-{w}x{h}"),
            backend: RendererBackend::Blender,
            scene_path: "scene.blend".to_string(),
            output_path: "out.png".to_string(),
            output_format: "PNG".to_string(),
            width: w,
            height: h,
            ..Default::default()
        };

        let tiles_to_test = vec![
            // Full canvas
            TileCoordinates::new(0, 0, w, h, 0, 1),
            // Top-left 1x1
            TileCoordinates::new(0, 0, 1, 1, 0, 1),
            // Bottom-right 1x1
            TileCoordinates::new(w - 1, h - 1, 1, 1, 0, 1),
            // Top-right 1x1
            TileCoordinates::new(w - 1, 0, 1, 1, 0, 1),
            // Bottom-left 1x1
            TileCoordinates::new(0, h - 1, 1, 1, 0, 1),
            // Center tile (if canvas >= 4)
            if w >= 4 && h >= 4 {
                TileCoordinates::new(w / 4, h / 4, w / 2, h / 2, 0, 1)
            } else {
                TileCoordinates::new(0, 0, w, h, 0, 1)
            },
        ];

        for tile in tiles_to_test {
            let cmd = adapter
                .build_renderer_command(&job, Some(&tile), None)
                .unwrap_or_else(|e| {
                    panic!(
                        "Failed to build command for tile {:?} on {}x{}: {}",
                        tile, w, h, e
                    )
                });

            let py_expr_idx = cmd
                .iter()
                .position(|r| r == "--python-expr")
                .expect("--python-expr must be present");
            let py_expr = &cmd[py_expr_idx + 1];

            assert!(py_expr.contains("import bpy;"));
            assert!(py_expr.contains("r = bpy.context.scene.render;"));
            assert!(py_expr.contains("r.use_border = True;"));
            assert!(py_expr.contains("r.use_crop_to_border = True;"));

            let (min_x, max_x, min_y, max_y) = extract_python_border_coords(py_expr);

            // Invariant 1: Strictly within [0.0, 1.0]
            assert!(min_x >= 0.0, "min_x {min_x} must be >= 0.0");
            assert!(max_x <= 1.0001, "max_x {max_x} must be <= 1.0");
            assert!(min_y >= 0.0, "min_y {min_y} must be >= 0.0");
            assert!(max_y <= 1.0001, "max_y {max_y} must be <= 1.0");

            // Invariant 2: Monotonic ordering min <= max
            assert!(min_x <= max_x, "min_x {min_x} must be <= max_x {max_x}");
            assert!(min_y <= max_y, "min_y {min_y} must be <= max_y {max_y}");

            // Invariant 3: Neither NaN nor infinite
            assert!(!min_x.is_nan() && !min_x.is_infinite());
            assert!(!max_x.is_nan() && !max_x.is_infinite());
            assert!(!min_y.is_nan() && !min_y.is_infinite());
            assert!(!max_y.is_nan() && !max_y.is_infinite());

            // Invariant 4: Special check for full canvas
            if tile.width == w && tile.height == h && tile.x == 0 && tile.y == 0 {
                assert_eq!(min_x, 0.0);
                assert_eq!(max_x, 1.0);
                assert_eq!(min_y, 0.0);
                assert_eq!(max_y, 1.0);
            }
        }
    }
}

#[test]
fn test_blender_cli_boundary_and_error_cases() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);

    // 1. Empty scene path
    let job_empty_scene = RenderJob {
        scene_path: "   ".to_string(),
        output_path: "out.png".to_string(),
        backend: RendererBackend::Blender,
        ..Default::default()
    };
    let err = adapter
        .build_renderer_command(&job_empty_scene, None, None)
        .unwrap_err();
    assert!(matches!(err, RenderingError::InvalidJob(_)));

    // 2. Empty output path
    let job_empty_out = RenderJob {
        scene_path: "scene.blend".to_string(),
        output_path: "".to_string(),
        backend: RendererBackend::Blender,
        ..Default::default()
    };
    let err = adapter
        .build_renderer_command(&job_empty_out, None, None)
        .unwrap_err();
    assert!(matches!(err, RenderingError::InvalidJob(_)));

    // 3. Inverted frame range
    let job_valid = RenderJob {
        scene_path: "scene.blend".to_string(),
        output_path: "out.png".to_string(),
        backend: RendererBackend::Blender,
        ..Default::default()
    };
    let err = adapter
        .build_renderer_command(&job_valid, None, Some((100, 99)))
        .unwrap_err();
    assert!(matches!(
        err,
        RenderingError::InvalidFrameRange {
            start: 100,
            end: 99
        }
    ));

    // 4. Tile out of bounds (x + width > canvas_width)
    let bad_tile_x = TileCoordinates::new(1900, 0, 100, 540, 0, 1);
    let err = adapter
        .build_renderer_command(&job_valid, Some(&bad_tile_x), None)
        .unwrap_err();
    assert!(matches!(err, RenderingError::TileOutOfBounds { .. }));

    // 5. Tile out of bounds (y + height > canvas_height)
    let bad_tile_y = TileCoordinates::new(0, 1000, 960, 100, 0, 1);
    let err = adapter
        .build_renderer_command(&job_valid, Some(&bad_tile_y), None)
        .unwrap_err();
    assert!(matches!(err, RenderingError::TileOutOfBounds { .. }));

    // 6. Backend mismatch
    let job_ffmpeg = RenderJob {
        scene_path: "scene.blend".to_string(),
        output_path: "out.png".to_string(),
        backend: RendererBackend::Ffmpeg,
        ..Default::default()
    };
    let err = adapter
        .build_renderer_command(&job_ffmpeg, None, None)
        .unwrap_err();
    assert!(matches!(err, RenderingError::BackendMismatch { .. }));
}

// =========================================================================
// 2. FFMPEG CLI BUILDER ADVERSARIAL VERIFICATION
// =========================================================================

#[test]
fn test_ffmpeg_cli_full_frame_single() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Ffmpeg);
    let job = RenderJob {
        job_id: "ff-single-001".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/storage/input_video.mp4".to_string(),
        output_path: "/storage/snap.jpg".to_string(),
        output_format: "mjpeg".to_string(),
        width: 1920,
        height: 1080,
        start_frame: 1,
        end_frame: 1,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgb8,
        extra_args: vec!["-q:v".to_string(), "2".to_string()],
    };

    let cmd = adapter
        .build_renderer_command(&job, None, None)
        .expect("FFmpeg single frame command should succeed");

    assert_eq!(cmd[0], "ffmpeg");
    assert_eq!(cmd[1], "-y");

    // Seeking should NOT be present when frame_range is None
    assert!(!cmd.iter().any(|r| r == "-ss"));
    assert!(!cmd.iter().any(|r| r == "-to"));

    // Input file flag
    let i_idx = cmd
        .iter()
        .position(|r| r == "-i")
        .expect("-i must be present");
    assert_eq!(cmd[i_idx + 1], "/storage/input_video.mp4");

    // Single frame extraction flag -vframes 1
    let vf_idx = cmd
        .iter()
        .position(|r| r == "-vframes")
        .expect("-vframes must be present");
    assert_eq!(cmd[vf_idx + 1], "1");

    // Codec flag
    let cv_idx = cmd
        .iter()
        .position(|r| r == "-c:v")
        .expect("-c:v must be present");
    assert_eq!(cmd[cv_idx + 1], "mjpeg");

    // Extra args
    let qv_idx = cmd
        .iter()
        .position(|r| r == "-q:v")
        .expect("-q:v must be present");
    assert_eq!(cmd[qv_idx + 1], "2");

    // Output placement: must be the very last argument
    assert_eq!(cmd.last().unwrap(), "/storage/snap.jpg");

    // Crop filter must NOT be present
    assert!(!cmd.iter().any(|r| r == "-vf"));
}

#[test]
fn test_ffmpeg_cli_cropped_stream_seeking_and_codec() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Ffmpeg);
    let job = RenderJob {
        job_id: "ff-crop-seek-002".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/storage/input_video.mp4".to_string(),
        output_path: "/storage/tile_chunk.nut".to_string(),
        output_format: "RAWVIDEO".to_string(), // will test lowercase conversion
        width: 1920,
        height: 1080,
        start_frame: 300,
        end_frame: 600,
        tile_width: Some(480),
        tile_height: Some(270),
        pixel_format: PixelFormat::Rgba8,
        extra_args: vec![],
    };

    let tile = TileCoordinates::new(480, 270, 480, 270, 5, 16);
    let cmd = adapter
        .build_renderer_command(&job, Some(&tile), Some((300, 600)))
        .expect("FFmpeg cropped command should succeed");

    assert_eq!(cmd[0], "ffmpeg");
    assert_eq!(cmd[1], "-y");

    // Stream seeking before -i for fast input seeking
    let ss_idx = cmd
        .iter()
        .position(|r| r == "-ss")
        .expect("-ss must be present");
    assert_eq!(cmd[ss_idx + 1], "300");
    let to_idx = cmd
        .iter()
        .position(|r| r == "-to")
        .expect("-to must be present");
    assert_eq!(cmd[to_idx + 1], "600");

    let i_idx = cmd
        .iter()
        .position(|r| r == "-i")
        .expect("-i must be present");
    assert!(
        ss_idx < i_idx && to_idx < i_idx,
        "Seeking flags must appear before -i"
    );

    // -vframes 1 must NOT appear when frame_range is Some
    assert!(!cmd.iter().any(|r| r == "-vframes"));

    // Crop filter format: -vf crop=w:h:x:y
    let vf_idx = cmd
        .iter()
        .position(|r| r == "-vf")
        .expect("-vf must be present");
    assert_eq!(cmd[vf_idx + 1], "crop=480:270:480:270");

    // Codec flag in lowercase
    let cv_idx = cmd
        .iter()
        .position(|r| r == "-c:v")
        .expect("-c:v must be present");
    assert_eq!(cmd[cv_idx + 1], "rawvideo");

    // Final output placement
    assert_eq!(cmd.last().unwrap(), "/storage/tile_chunk.nut");
}

#[test]
fn test_ffmpeg_cli_empty_format_and_custom_extra_args() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Ffmpeg);
    let job = RenderJob {
        job_id: "ff-empty-format-003".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "in.mov".to_string(),
        output_path: "out.mkv".to_string(),
        output_format: "".to_string(), // Empty format
        width: 1280,
        height: 720,
        extra_args: vec!["-an".to_string(), "-sn".to_string()],
        ..Default::default()
    };

    let cmd = adapter.build_renderer_command(&job, None, None).unwrap();

    // -c:v must NOT be included if output_format is empty
    assert!(!cmd.iter().any(|r| r == "-c:v"));

    // Extra args preserved
    assert!(cmd.contains(&"-an".to_string()));
    assert!(cmd.contains(&"-sn".to_string()));
    assert_eq!(cmd.last().unwrap(), "out.mkv");
}

// =========================================================================
// 3. WORKLOAD ADAPTER JSON VALIDATION & EXECUTION ADVERSARIAL VERIFICATION
// =========================================================================

#[test]
fn test_workload_adapter_empty_and_missing_json() {
    let adapter = DistributedRenderingAdapter::default();

    // 1. Completely empty JSON object
    let err = adapter.validate_params(&json!({})).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));

    // 2. Missing width
    let json_missing_width = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "height": 1080
    });
    let err = adapter.validate_params(&json_missing_width).unwrap_err();
    assert!(err.to_string().contains("missing field `width`"));

    // 3. Missing height
    let json_missing_height = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920
    });
    let err = adapter.validate_params(&json_missing_height).unwrap_err();
    assert!(err.to_string().contains("missing field `height`"));

    // 4. Missing scene_path
    let json_missing_scene = json!({
        "job_id": "test",
        "backend": "blender",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_missing_scene).unwrap_err();
    assert!(err.to_string().contains("missing field `scene_path`"));

    // 5. Missing output_path
    let json_missing_out = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "width": 1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_missing_out).unwrap_err();
    assert!(err.to_string().contains("missing field `output_path`"));

    // 6. Missing backend
    let json_missing_backend = json!({
        "job_id": "test",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_missing_backend).unwrap_err();
    assert!(err.to_string().contains("missing field `backend`"));
}

#[test]
fn test_workload_adapter_negative_and_zero_dimensions() {
    let adapter = DistributedRenderingAdapter::default();

    // 1. Negative width (fails serde u32 deserialization)
    let json_neg_width = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": -1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_neg_width).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));

    // 2. Negative height
    let json_neg_height = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": -1080
    });
    let err = adapter.validate_params(&json_neg_height).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));

    // 3. Zero width
    let json_zero_width = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 0,
        "height": 1080
    });
    let err = adapter.validate_params(&json_zero_width).unwrap_err();
    assert!(err
        .to_string()
        .contains("Canvas width and height must be > 0"));

    // 4. Zero height
    let json_zero_height = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 0
    });
    let err = adapter.validate_params(&json_zero_height).unwrap_err();
    assert!(err
        .to_string()
        .contains("Canvas width and height must be > 0"));
}

#[test]
fn test_workload_adapter_inverted_frames_and_blank_paths() {
    let adapter = DistributedRenderingAdapter::default();

    // 1. Inverted frame range
    let json_inverted_frames = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "start_frame": 100,
        "end_frame": 50
    });
    let err = adapter.validate_params(&json_inverted_frames).unwrap_err();
    assert!(err
        .to_string()
        .contains("start_frame cannot exceed end_frame"));

    // 2. Blank whitespace-only scene path
    let json_blank_scene = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "   \t ",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_blank_scene).unwrap_err();
    assert!(err.to_string().contains("scene_path cannot be empty"));

    // 3. Blank whitespace-only output path
    let json_blank_out = json!({
        "job_id": "test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "  \n  ",
        "width": 1920,
        "height": 1080
    });
    let err = adapter.validate_params(&json_blank_out).unwrap_err();
    assert!(err.to_string().contains("output_path cannot be empty"));
}

#[test]
fn test_workload_adapter_invalid_backend_types() {
    let adapter = DistributedRenderingAdapter::default();

    // 1. Integer backend
    let json_int_backend = json!({
        "job_id": "test",
        "backend": 42,
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    assert!(adapter.validate_params(&json_int_backend).is_err());

    // 2. Null backend
    let json_null_backend = json!({
        "job_id": "test",
        "backend": null,
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    assert!(adapter.validate_params(&json_null_backend).is_err());

    // 3. Array backend
    let json_array_backend = json!({
        "job_id": "test",
        "backend": ["blender"],
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    assert!(adapter.validate_params(&json_array_backend).is_err());

    // 4. Unknown string backend parses into Custom("engine_xyz") and validates successfully
    let json_custom_backend = json!({
        "job_id": "test",
        "backend": "engine_xyz",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    assert!(adapter.validate_params(&json_custom_backend).is_ok());
}

#[test]
fn test_workload_adapter_estimate_payload_sizes() {
    let adapter = DistributedRenderingAdapter::default();

    // 1920 x 1080, RGBA8 (4 bytes), frames 10 to 14 (5 frames total)
    let params = json!({
        "job_id": "estimate-test",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "start_frame": 10,
        "end_frame": 14,
        "pixel_format": "rgba8"
    });

    let (in_bytes, out_bytes) = adapter
        .estimate_payload_sizes(&params)
        .expect("Estimation should succeed");

    assert_eq!(in_bytes, 1024 * 1024); // Nominal 1MB
    let expected_out = 5 * 1920 * 1080 * 4;
    assert_eq!(out_bytes, expected_out);
}

#[test]
fn test_workload_adapter_execute_local_success() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);

    let params = json!({
        "job_id": "local-exec-job-001",
        "backend": "blender",
        "scene_path": "/scene.blend",
        "output_path": "/out_####.png",
        "output_format": "PNG",
        "width": 1920,
        "height": 1080,
        "tile_width": 960,
        "tile_height": 540,
        "start_frame": 1,
        "end_frame": 1,
        "pixel_format": "rgba8"
    });

    let result = adapter
        .execute_local(&params)
        .expect("Local execution should succeed");

    assert_eq!(result.adapter_id, RENDERING_ADAPTER_ID);
    assert_eq!(result.status, "succeeded");
    assert_eq!(result.bytes_processed, 1920 * 1080 * 4);
    assert_eq!(result.output_sha256, "0".repeat(64));
    assert!(result.summary.contains("4 tiles planned"));

    let meta = result.metadata.expect("Metadata must be present");
    assert_eq!(meta["job_id"], "local-exec-job-001");
    assert_eq!(meta["tiles_count"], 4);
    assert!(meta["command"]
        .as_str()
        .unwrap()
        .starts_with("blender -b /scene.blend"));
}

#[test]
fn test_workload_adapter_execute_local_backend_mismatch() {
    // Default adapter is Blender backend
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);

    // Job specifies FFmpeg backend
    let params = json!({
        "job_id": "local-exec-mismatch",
        "backend": "ffmpeg",
        "scene_path": "/video.mp4",
        "output_path": "/out.mp4",
        "width": 1920,
        "height": 1080
    });

    let err = adapter.execute_local(&params).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));
    assert!(err.to_string().contains("Renderer backend mismatch"));
}

#[test]
fn test_adapter_registry_standard_integration() {
    // 1. AdapterRegistry::with_all_standard() must register distributed_rendering.v1
    let registry = AdapterRegistry::with_all_standard();
    assert!(
        registry.get(RENDERING_ADAPTER_ID).is_some(),
        "distributed_rendering.v1 must be registered in with_all_standard()"
    );

    // 2. Verify adapter from registry supports validate_params
    let adapter = registry
        .get(RENDERING_ADAPTER_ID)
        .expect("Adapter must exist");
    let valid_job = json!({
        "job_id": "reg-job-01",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080
    });
    assert!(adapter.validate_params(&valid_job).is_ok());

    let invalid_job = json!({
        "job_id": "reg-job-02",
        "backend": "blender",
        "scene_path": "",
        "output_path": "out.png",
        "width": 0,
        "height": 1080
    });
    assert!(adapter.validate_params(&invalid_job).is_err());

    // 3. Verify adapter from registry supports estimate_payload_sizes
    let (in_size, out_size) = adapter.estimate_payload_sizes(&valid_job).unwrap();
    assert_eq!(in_size, 1024 * 1024);
    assert_eq!(out_size, 1920 * 1080 * 4);

    // 4. Verify registry dispatch of execute_local directly (executes validate_params + execute_local)
    let exec_res = registry
        .execute_local(RENDERING_ADAPTER_ID, &valid_job)
        .unwrap();
    assert_eq!(exec_res.status, "succeeded");
    assert_eq!(exec_res.adapter_id, RENDERING_ADAPTER_ID);

    // 5. Microkernel decoupling invariant: default() registry must NOT contain distributed_rendering
    let default_reg = AdapterRegistry::default();
    assert!(
        default_reg.get(RENDERING_ADAPTER_ID).is_none(),
        "Microkernel default registry must remain minimal and not contain distributed_rendering.v1"
    );
}

// =========================================================================
// 4. DEEP ADVERSARIAL STRESS & CORNER-CASE TESTS
// =========================================================================

#[test]
fn test_custom_renderer_backend_command_generation() {
    let adapter =
        DistributedRenderingAdapter::new(RendererBackend::Custom("octane_cli".to_string()));
    let job = RenderJob {
        job_id: "custom-job-001".to_string(),
        backend: RendererBackend::Custom("octane_cli".to_string()),
        scene_path: "/project/scene.orbx".to_string(),
        output_path: "/project/out.exr".to_string(),
        width: 1920,
        height: 1080,
        extra_args: vec!["--gpu".to_string(), "0".to_string()],
        ..Default::default()
    };

    let tile = TileCoordinates::new(0, 540, 960, 540, 2, 4);
    let cmd = adapter
        .build_renderer_command(&job, Some(&tile), Some((1, 50)))
        .expect("Custom command generation should succeed");

    assert_eq!(cmd[0], "octane_cli");
    assert_eq!(cmd[1], "--input");
    assert_eq!(cmd[2], "/project/scene.orbx");
    assert_eq!(cmd[3], "--output");
    assert_eq!(cmd[4], "/project/out.exr");
    assert!(cmd.contains(&"--tile=0,540,960,540".to_string()));
    assert!(cmd.contains(&"--frames=1-50".to_string()));
    assert!(cmd.contains(&"--gpu".to_string()));
    assert!(cmd.contains(&"0".to_string()));

    // Test default "custom" name fallback to "custom_render"
    let adapter_def_custom =
        DistributedRenderingAdapter::new(RendererBackend::Custom("custom".to_string()));
    let job_def_custom = RenderJob {
        backend: RendererBackend::Custom("custom".to_string()),
        ..job.clone()
    };
    let cmd_def = adapter_def_custom
        .build_renderer_command(&job_def_custom, None, None)
        .unwrap();
    assert_eq!(cmd_def[0], "custom_render");
}

#[test]
fn test_workload_adapter_invalid_pixel_format() {
    let adapter = DistributedRenderingAdapter::default();

    let json_invalid_pix = json!({
        "job_id": "test-pix",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "pixel_format": "yuv420p" // Not supported enum variant
    });

    let err = adapter.validate_params(&json_invalid_pix).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));
    assert!(err.to_string().contains("unknown variant `yuv420p`"));
}

#[test]
fn test_workload_adapter_tile_dimensions_larger_than_canvas_in_execute_local() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);

    // Tile width (2000) > Canvas width (1920)
    let json_tile_too_wide = json!({
        "job_id": "test-tile-large",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "tile_width": 2000,
        "tile_height": 540
    });

    let err = adapter.execute_local(&json_tile_too_wide).unwrap_err();
    assert!(matches!(err, PocketBridgeError::AdapterError(_)));
    assert!(err.to_string().contains("exceed canvas dimensions"));

    // Tile height (1200) > Canvas height (1080)
    let json_tile_too_high = json!({
        "job_id": "test-tile-high",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "tile_width": 960,
        "tile_height": 1200
    });

    let err_high = adapter.execute_local(&json_tile_too_high).unwrap_err();
    assert!(matches!(err_high, PocketBridgeError::AdapterError(_)));
    assert!(err_high.to_string().contains("exceed canvas dimensions"));

    // Tile dimension 0
    let json_tile_zero = json!({
        "job_id": "test-tile-zero",
        "backend": "blender",
        "scene_path": "scene.blend",
        "output_path": "out.png",
        "width": 1920,
        "height": 1080,
        "tile_width": 0,
        "tile_height": 540
    });
    let err_zero = adapter.execute_local(&json_tile_zero).unwrap_err();
    assert!(matches!(err_zero, PocketBridgeError::AdapterError(_)));
    assert!(err_zero.to_string().contains("Invalid tile dimensions"));
}

#[test]
fn test_blender_cli_single_frame_animation_boundary() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Blender);
    let job = RenderJob {
        scene_path: "scene.blend".to_string(),
        output_path: "out_####.png".to_string(),
        backend: RendererBackend::Blender,
        ..Default::default()
    };

    // Single frame animation: start_frame == end_frame == 42
    let cmd = adapter
        .build_renderer_command(&job, None, Some((42, 42)))
        .expect("Single frame animation should succeed");

    assert!(cmd.contains(&"-s".to_string()));
    assert!(cmd.contains(&"42".to_string()));
    assert!(cmd.contains(&"-e".to_string()));
    assert!(cmd.contains(&"-a".to_string()));
    assert!(!cmd.contains(&"-f".to_string()));
}

#[test]
fn test_ffmpeg_paths_with_spaces_and_special_chars() {
    let adapter = DistributedRenderingAdapter::new(RendererBackend::Ffmpeg);
    let job = RenderJob {
        job_id: "space-test".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/Volumes/Media Files/Project 2026/Raw Footage #1.mp4".to_string(),
        output_path: "/Volumes/Media Files/Render Output/Tile (0,0).nut".to_string(),
        output_format: "rawvideo".to_string(),
        width: 1920,
        height: 1080,
        ..Default::default()
    };

    let tile = TileCoordinates::new(0, 0, 960, 540, 0, 4);
    let cmd = adapter
        .build_renderer_command(&job, Some(&tile), Some((0, 100)))
        .unwrap();

    // Verify uncorrupted exact string preservation in arguments vector
    let i_pos = cmd.iter().position(|r| r == "-i").unwrap();
    assert_eq!(
        cmd[i_pos + 1],
        "/Volumes/Media Files/Project 2026/Raw Footage #1.mp4"
    );
    assert_eq!(
        cmd.last().unwrap(),
        "/Volumes/Media Files/Render Output/Tile (0,0).nut"
    );
}
