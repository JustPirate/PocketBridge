use pocketbridge_core::adapter::rendering::{
    generate_renderer_command, partition_frame_range, partition_frames, slice_canvas_tiles,
    slice_tiles, stitch_tile_packets, stitch_tiles, DeviceWorker, DistributedRenderingAdapter,
    FramePartition, PixelFormat, RenderJob, RendererBackend, RenderingAdapter,
    RenderingAdapterImpl, RenderingError, TileCoordinates, TilePacket, RENDERING_ADAPTER_ID,
};
use pocketbridge_core::adapter::AdapterRegistry;
use std::str::FromStr;

// ============================================================================
// GROUP 1: GRID SLICING BOUNDARY & ADVERSARIAL STRESS TESTS
// ============================================================================

#[test]
fn challenge_grid_slicing_1x1_canvas_1x1_tile() {
    let tiles = slice_canvas_tiles(1, 1, 1, 1).expect("1x1 canvas with 1x1 tile must succeed");
    assert_eq!(tiles.len(), 1);
    assert_eq!(
        tiles[0],
        TileCoordinates {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            tile_index: 0,
            total_tiles: 1,
        }
    );
    assert_eq!(tiles[0].pixel_count(), 1);
    assert!(tiles[0].is_within_bounds(1, 1));
}

#[test]
fn challenge_grid_slicing_large_prime_dimensions_non_square_tiles() {
    // Large prime dimensions canvas: 997 x 1009
    // Prime non-square tile: 31 x 47
    let canvas_w = 997u32;
    let canvas_h = 1009u32;
    let tile_w = 31u32;
    let tile_h = 47u32;

    let tiles = slice_canvas_tiles(canvas_w, canvas_h, tile_w, tile_h)
        .expect("Prime dimensions slicing must succeed");

    let expected_cols = (canvas_w as u64).div_ceil(tile_w as u64) as u32; // 33
    let expected_rows = (canvas_h as u64).div_ceil(tile_h as u64) as u32; // 22
    let expected_total = expected_cols * expected_rows; // 726

    assert_eq!(expected_cols, 33);
    assert_eq!(expected_rows, 22);
    assert_eq!(tiles.len(), expected_total as usize);

    let mut covered_area: u64 = 0;
    for (idx, tile) in tiles.iter().enumerate() {
        assert_eq!(tile.tile_index, idx as u32);
        assert_eq!(tile.total_tiles, expected_total);
        assert!(
            tile.is_within_bounds(canvas_w, canvas_h),
            "Tile {idx} ({:?}) must be within canvas bounds",
            tile
        );
        covered_area += tile.pixel_count() as u64;

        let col = idx as u32 % expected_cols;
        let row = idx as u32 / expected_cols;

        // Verify boundary tile clamping
        if col == expected_cols - 1 {
            let expected_rem_w = canvas_w - (expected_cols - 1) * tile_w;
            assert_eq!(
                tile.width, expected_rem_w,
                "Right boundary tile width mismatch"
            );
        } else {
            assert_eq!(tile.width, tile_w);
        }

        if row == expected_rows - 1 {
            let expected_rem_h = canvas_h - (expected_rows - 1) * tile_h;
            assert_eq!(
                tile.height, expected_rem_h,
                "Bottom boundary tile height mismatch"
            );
        } else {
            assert_eq!(tile.height, tile_h);
        }
    }

    // Exact canvas coverage invariant
    let total_canvas_area = (canvas_w as u64) * (canvas_h as u64);
    assert_eq!(
        covered_area, total_canvas_area,
        "Total tile pixel count must equal canvas pixel count"
    );

    // Pairwise non-overlapping invariant
    for (i, a) in tiles.iter().enumerate() {
        for b in tiles.iter().skip(i + 1) {
            let overlap_x = a.x < (b.x + b.width) && b.x < (a.x + a.width);
            let overlap_y = a.y < (b.y + b.height) && b.y < (a.y + a.height);
            assert!(
                !(overlap_x && overlap_y),
                "Tiles {} and {} overlap: {:?} vs {:?}",
                a.tile_index,
                b.tile_index,
                a,
                b
            );
        }
    }
}

#[test]
fn challenge_grid_slicing_single_column_and_single_row_canvas() {
    // 1. Single column: 1 x 100 with tile 1 x 15
    {
        let tiles = slice_canvas_tiles(1, 100, 1, 15).expect("Single column slice");
        assert_eq!(tiles.len(), 7); // ceil(100/15) = 7
        for (i, t) in tiles.iter().enumerate() {
            assert_eq!(t.x, 0);
            assert_eq!(t.width, 1);
            if i < 6 {
                assert_eq!(t.height, 15);
                assert_eq!(t.y, (i as u32) * 15);
            } else {
                assert_eq!(t.height, 10);
                assert_eq!(t.y, 90);
            }
        }
        let total_h: u32 = tiles.iter().map(|t| t.height).sum();
        assert_eq!(total_h, 100);
    }

    // 2. Single row: 100 x 1 with tile 15 x 1
    {
        let tiles = slice_canvas_tiles(100, 1, 15, 1).expect("Single row slice");
        assert_eq!(tiles.len(), 7);
        for (i, t) in tiles.iter().enumerate() {
            assert_eq!(t.y, 0);
            assert_eq!(t.height, 1);
            if i < 6 {
                assert_eq!(t.width, 15);
                assert_eq!(t.x, (i as u32) * 15);
            } else {
                assert_eq!(t.width, 10);
                assert_eq!(t.x, 90);
            }
        }
        let total_w: u32 = tiles.iter().map(|t| t.width).sum();
        assert_eq!(total_w, 100);
    }
}

#[test]
fn challenge_grid_slicing_single_pixel_remainder_corner() {
    // Canvas: 101 x 101, Tile: 10 x 10
    // Remainder on both axes is 1 pixel
    let tiles = slice_canvas_tiles(101, 101, 10, 10).expect("Single pixel remainder");
    assert_eq!(tiles.len(), 11 * 11); // 121 tiles

    // Top-left tile: 10x10 at (0, 0)
    assert_eq!(tiles[0].width, 10);
    assert_eq!(tiles[0].height, 10);

    // Right-edge tile (col 10): 1x10 at (100, 0)
    assert_eq!(tiles[10].x, 100);
    assert_eq!(tiles[10].y, 0);
    assert_eq!(tiles[10].width, 1);
    assert_eq!(tiles[10].height, 10);

    // Bottom-edge tile (row 10, col 0): 10x1 at (0, 100)
    let bottom_left = &tiles[10 * 11];
    assert_eq!(bottom_left.x, 0);
    assert_eq!(bottom_left.y, 100);
    assert_eq!(bottom_left.width, 10);
    assert_eq!(bottom_left.height, 1);

    // Bottom-right corner tile (row 10, col 10): 1x1 at (100, 100)
    let corner = &tiles[120];
    assert_eq!(corner.x, 100);
    assert_eq!(corner.y, 100);
    assert_eq!(corner.width, 1);
    assert_eq!(corner.height, 1);
    assert_eq!(corner.pixel_count(), 1);

    let sum_area: u32 = tiles.iter().map(|t| t.width * t.height).sum();
    assert_eq!(sum_area, 101 * 101);
}

#[test]
fn challenge_grid_slicing_error_matrix() {
    // Zero canvas width
    assert!(matches!(
        slice_canvas_tiles(0, 100, 10, 10),
        Err(RenderingError::InvalidCanvasDimensions {
            width: 0,
            height: 100
        })
    ));
    // Zero canvas height
    assert!(matches!(
        slice_canvas_tiles(100, 0, 10, 10),
        Err(RenderingError::InvalidCanvasDimensions {
            width: 100,
            height: 0
        })
    ));
    // Zero tile width
    assert!(matches!(
        slice_canvas_tiles(100, 100, 0, 10),
        Err(RenderingError::InvalidTileDimensions {
            tile_w: 0,
            tile_h: 10
        })
    ));
    // Zero tile height
    assert!(matches!(
        slice_canvas_tiles(100, 100, 10, 0),
        Err(RenderingError::InvalidTileDimensions {
            tile_w: 10,
            tile_h: 0
        })
    ));
    // Tile width exceeds canvas
    assert!(matches!(
        slice_canvas_tiles(50, 100, 51, 10),
        Err(RenderingError::TileLargerThanCanvas {
            tile_w: 51,
            tile_h: 10,
            width: 50,
            height: 100
        })
    ));
    // Tile height exceeds canvas
    assert!(matches!(
        slice_canvas_tiles(100, 50, 10, 51),
        Err(RenderingError::TileLargerThanCanvas {
            tile_w: 10,
            tile_h: 51,
            width: 100,
            height: 50
        })
    ));
}

// ============================================================================
// GROUP 2: FRAME PARTITIONING ADVERSARIAL STRESS TESTS
// ============================================================================

#[test]
fn challenge_frame_partitioning_100k_frames_prime_workers() {
    let start_f = 1u32;
    let end_f = 100_000u32;
    let worker_count = 7usize;

    let parts =
        partition_frame_range(start_f, end_f, worker_count).expect("100k frames across 7 workers");
    assert_eq!(parts.len(), 7);

    // 100,000 / 7 = 14285 rem 5 => workers 0..4 get 14286, workers 5..6 get 14285
    let max_count = parts.iter().map(|p| p.frame_count).max().unwrap();
    let min_count = parts.iter().map(|p| p.frame_count).min().unwrap();
    assert_eq!(max_count, 14286);
    assert_eq!(min_count, 14285);
    assert!(max_count - min_count <= 1, "Fair division bound preserved");

    let total_frames: u32 = parts.iter().map(|p| p.frame_count).sum();
    assert_eq!(total_frames, 100_000);

    // Sequence continuity
    assert_eq!(parts[0].start_frame, 1);
    assert_eq!(parts[6].end_frame, 100_000);
    for i in 1..parts.len() {
        assert_eq!(
            parts[i].start_frame,
            parts[i - 1].end_frame + 1,
            "Frame gap detected between workers {} and {}",
            i - 1,
            i
        );
        assert_eq!(parts[i].worker_id, i);
    }
}

#[test]
fn challenge_frame_partitioning_workers_exceed_frames_and_single_frame() {
    // 3 frames across 50 workers => exactly 3 partitions with 1 frame each
    let parts3 = partition_frame_range(1, 3, 50).expect("3 frames across 50 workers");
    assert_eq!(parts3.len(), 3);
    for (i, p) in parts3.iter().enumerate() {
        assert_eq!(p.worker_id, i);
        assert_eq!(p.start_frame, (i + 1) as u32);
        assert_eq!(p.end_frame, (i + 1) as u32);
        assert_eq!(p.frame_count, 1);
    }

    // 1 frame across 10 workers => exactly 1 partition
    let parts1 = partition_frame_range(42, 42, 10).expect("1 frame across 10 workers");
    assert_eq!(parts1.len(), 1);
    assert_eq!(parts1[0].worker_id, 0);
    assert_eq!(parts1[0].start_frame, 42);
    assert_eq!(parts1[0].end_frame, 42);
    assert_eq!(parts1[0].frame_count, 1);
}

#[test]
fn challenge_frame_partitioning_zero_indexed_range() {
    // Frames 0 to 10 (11 frames) across 4 workers: 11 / 4 = 2 rem 3 => 3, 3, 3, 2
    let parts = partition_frame_range(0, 10, 4).expect("0-indexed frame range");
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0].start_frame, 0);
    assert_eq!(parts[0].end_frame, 2); // 3 frames: 0, 1, 2
    assert_eq!(parts[0].frame_count, 3);

    assert_eq!(parts[1].start_frame, 3);
    assert_eq!(parts[1].end_frame, 5); // 3 frames: 3, 4, 5
    assert_eq!(parts[1].frame_count, 3);

    assert_eq!(parts[2].start_frame, 6);
    assert_eq!(parts[2].end_frame, 8); // 3 frames: 6, 7, 8
    assert_eq!(parts[2].frame_count, 3);

    assert_eq!(parts[3].start_frame, 9);
    assert_eq!(parts[3].end_frame, 10); // 2 frames: 9, 10
    assert_eq!(parts[3].frame_count, 2);

    let sum: u32 = parts.iter().map(|p| p.frame_count).sum();
    assert_eq!(sum, 11);
}

#[test]
fn challenge_frame_partitioning_error_matrix() {
    // Zero workers
    assert!(matches!(
        partition_frame_range(1, 100, 0),
        Err(RenderingError::InvalidWorkerCount(0))
    ));
    // Inverted frame range
    assert!(matches!(
        partition_frame_range(50, 49, 4),
        Err(RenderingError::InvalidFrameRange { start: 50, end: 49 })
    ));
}

// ============================================================================
// GROUP 3: TILE STITCHING & MEMORY BLITTING ADVERSARIAL CHALLENGE
// ============================================================================

/// Helper: generates a ground-truth raster canvas with a deterministic pattern
/// and slices it into tile packets, then returns the ground truth and packets.
fn generate_synthetic_canvas_and_tiles(
    width: u32,
    height: u32,
    tile_w: u32,
    tile_h: u32,
    format: PixelFormat,
) -> (Vec<u8>, Vec<TilePacket>) {
    let bpp = format.bytes_per_pixel();
    let total_bytes = (width as usize) * (height as usize) * bpp;
    let mut ground_truth = vec![0u8; total_bytes];

    // Populate ground truth with deterministic non-repeating pattern
    for y in 0..height as usize {
        for x in 0..width as usize {
            let offset = (y * (width as usize) + x) * bpp;
            match format {
                PixelFormat::Rgb8 | PixelFormat::Bgr8 => {
                    ground_truth[offset] = ((x * 13 + y * 7) % 256) as u8;
                    ground_truth[offset + 1] = ((x * 29 + y * 19 + 5) % 256) as u8;
                    ground_truth[offset + 2] = ((x * 43 + y * 31 + 11) % 256) as u8;
                }
                PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
                    ground_truth[offset] = ((x * 13 + y * 7) % 256) as u8;
                    ground_truth[offset + 1] = ((x * 29 + y * 19 + 5) % 256) as u8;
                    ground_truth[offset + 2] = ((x * 43 + y * 31 + 11) % 256) as u8;
                    ground_truth[offset + 3] = ((x * 17 + y * 23 + 200) % 256) as u8;
                }
                PixelFormat::Gray8 => {
                    ground_truth[offset] = ((x * 37 + y * 41 + 1) % 256) as u8;
                }
            }
        }
    }

    // Slice using slice_canvas_tiles
    let tile_coords = slice_canvas_tiles(width, height, tile_w, tile_h).unwrap();
    let mut packets = Vec::with_capacity(tile_coords.len());

    for tc in &tile_coords {
        let tile_bytes = tc.expected_byte_len(format);
        let mut data = vec![0u8; tile_bytes];
        let row_bytes = (tc.width as usize) * bpp;

        for r in 0..tc.height as usize {
            let src_y = (tc.y as usize) + r;
            let src_x = tc.x as usize;
            let src_start = (src_y * (width as usize) + src_x) * bpp;
            let src_end = src_start + row_bytes;

            let dst_start = r * row_bytes;
            let dst_end = dst_start + row_bytes;

            data[dst_start..dst_end].copy_from_slice(&ground_truth[src_start..src_end]);
        }

        packets.push(TilePacket::with_worker(
            *tc,
            data,
            format!("worker_{}", tc.tile_index % 3),
        ));
    }

    (ground_truth, packets)
}

#[test]
fn challenge_tile_stitching_rgb8_prime_dimensions_bit_for_bit_parity() {
    // 29 x 37 prime dimensions canvas with 7 x 11 prime tiles
    let (ground_truth, packets) =
        generate_synthetic_canvas_and_tiles(29, 37, 7, 11, PixelFormat::Rgb8);

    let stitched = stitch_tile_packets(&packets, 29, 37, PixelFormat::Rgb8)
        .expect("RGB8 prime canvas stitching must succeed");

    assert_eq!(
        stitched.len(),
        ground_truth.len(),
        "Stitched buffer length must match ground truth"
    );
    assert_eq!(
        stitched, ground_truth,
        "Stitched RGB8 buffer must be 100% bit-for-bit identical to ground truth raster"
    );
}

#[test]
fn challenge_tile_stitching_rgba8_prime_dimensions_bit_for_bit_parity() {
    // 31 x 23 prime dimensions canvas with 8 x 6 non-square tiles
    let (ground_truth, packets) =
        generate_synthetic_canvas_and_tiles(31, 23, 8, 6, PixelFormat::Rgba8);

    let stitched = stitch_tile_packets(&packets, 31, 23, PixelFormat::Rgba8)
        .expect("RGBA8 prime canvas stitching must succeed");

    assert_eq!(stitched.len(), ground_truth.len());
    assert_eq!(
        stitched, ground_truth,
        "Stitched RGBA8 buffer must be 100% bit-for-bit identical to ground truth raster"
    );
}

#[test]
fn challenge_tile_stitching_gray8_bit_for_bit_parity() {
    // 50 x 25 canvas with 13 x 17 tiles in 1-byte-per-pixel Gray8 format
    let (ground_truth, packets) =
        generate_synthetic_canvas_and_tiles(50, 25, 13, 17, PixelFormat::Gray8);

    let stitched = stitch_tile_packets(&packets, 50, 25, PixelFormat::Gray8)
        .expect("Gray8 canvas stitching must succeed");

    assert_eq!(stitched.len(), ground_truth.len());
    assert_eq!(
        stitched, ground_truth,
        "Stitched Gray8 buffer must be 100% bit-for-bit identical to ground truth raster"
    );
}

#[test]
fn challenge_tile_stitching_out_of_order_arrival_invariance() {
    let (ground_truth, packets) =
        generate_synthetic_canvas_and_tiles(40, 40, 10, 10, PixelFormat::Rgba8);
    assert_eq!(packets.len(), 16);

    // Permutation 1: Reversed order
    let mut rev_packets = packets.clone();
    rev_packets.reverse();
    let stitched_rev = stitch_tile_packets(&rev_packets, 40, 40, PixelFormat::Rgba8)
        .expect("Reversed packets stitch");
    assert_eq!(
        stitched_rev, ground_truth,
        "Reversed packet arrival order must produce bit-for-bit identical canvas"
    );

    // Permutation 2: Evens then odds
    let mut mixed_packets = Vec::new();
    for p in packets.iter().step_by(2) {
        mixed_packets.push(p.clone());
    }
    for p in packets.iter().skip(1).step_by(2) {
        mixed_packets.push(p.clone());
    }
    let stitched_mixed = stitch_tile_packets(&mixed_packets, 40, 40, PixelFormat::Rgba8)
        .expect("Mixed packets stitch");
    assert_eq!(
        stitched_mixed, ground_truth,
        "Permuted packet arrival order must produce bit-for-bit identical canvas"
    );

    // Permutation 3: Pseudo-random stride permutation
    let mut permuted = Vec::new();
    let mut visited = vec![false; packets.len()];
    let mut cur = 0;
    for _ in 0..packets.len() {
        while visited[cur] {
            cur = (cur + 1) % packets.len();
        }
        visited[cur] = true;
        permuted.push(packets[cur].clone());
        cur = (cur + 7) % packets.len();
    }
    let stitched_permuted = stitch_tile_packets(&permuted, 40, 40, PixelFormat::Rgba8)
        .expect("Permuted packets stitch");
    assert_eq!(
        stitched_permuted, ground_truth,
        "Pseudo-random stride permutation must produce bit-for-bit identical canvas"
    );
}

#[test]
fn challenge_tile_stitching_corrupted_buffer_lengths() {
    let tc = TileCoordinates::new(0, 0, 4, 4, 0, 1);
    let expected_len = 4 * 4 * 3; // 48 bytes for Rgb8

    // 1. One byte too short
    let short_packet = TilePacket::new(tc, vec![0u8; expected_len - 1]);
    let err_short = stitch_tile_packets(&[short_packet], 4, 4, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err_short,
        RenderingError::TileBufferLengthMismatch {
            tile_index: 0,
            expected: 48,
            actual: 47,
            format: PixelFormat::Rgb8,
        }
    );

    // 2. One byte too long
    let long_packet = TilePacket::new(tc, vec![0u8; expected_len + 1]);
    let err_long = stitch_tile_packets(&[long_packet], 4, 4, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err_long,
        RenderingError::TileBufferLengthMismatch {
            tile_index: 0,
            expected: 48,
            actual: 49,
            format: PixelFormat::Rgb8,
        }
    );

    // 3. Zero length payload
    let empty_packet = TilePacket::new(tc, vec![]);
    let err_empty = stitch_tile_packets(&[empty_packet], 4, 4, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err_empty,
        RenderingError::TileBufferLengthMismatch {
            tile_index: 0,
            expected: 48,
            actual: 0,
            format: PixelFormat::Rgb8,
        }
    );
}

#[test]
fn challenge_tile_stitching_out_of_bounds_detection() {
    // 1. X overflow (tile starts at x=3 with width=3 on canvas_w=5 -> right edge 6 > 5)
    let oob_x = TilePacket::new(TileCoordinates::new(3, 0, 3, 2, 0, 1), vec![0u8; 3 * 2 * 3]);
    let err_x = stitch_tile_packets(&[oob_x], 5, 5, PixelFormat::Rgb8).unwrap_err();
    assert!(matches!(
        err_x,
        RenderingError::TileOutOfBounds {
            x: 3,
            y: 0,
            width: 3,
            height: 2,
            canvas_width: 5,
            canvas_height: 5,
        }
    ));

    // 2. Y overflow (tile starts at y=4 with height=2 on canvas_h=5 -> bottom edge 6 > 5)
    let oob_y = TilePacket::new(TileCoordinates::new(0, 4, 2, 2, 0, 1), vec![0u8; 2 * 2 * 3]);
    let err_y = stitch_tile_packets(&[oob_y], 5, 5, PixelFormat::Rgb8).unwrap_err();
    assert!(matches!(
        err_y,
        RenderingError::TileOutOfBounds {
            x: 0,
            y: 4,
            width: 2,
            height: 2,
            canvas_width: 5,
            canvas_height: 5,
        }
    ));
}

#[test]
fn challenge_tile_stitching_missing_and_incomplete_tiles() {
    let (_, packets) = generate_synthetic_canvas_and_tiles(10, 10, 5, 5, PixelFormat::Rgb8);
    assert_eq!(packets.len(), 4); // 4 tiles covering 100 pixels

    // 1. Drop 1 tile: 3 tiles covering 75 pixels
    let missing_one = vec![packets[0].clone(), packets[1].clone(), packets[3].clone()];
    let err = stitch_tile_packets(&missing_one, 10, 10, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err,
        RenderingError::IncompleteCanvas {
            covered_pixels: 75,
            total_pixels: 100,
        }
    );

    // 2. Empty packet array
    let empty_packets: Vec<TilePacket> = vec![];
    let err_empty = stitch_tile_packets(&empty_packets, 10, 10, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(err_empty, RenderingError::MissingTiles);
}

#[test]
fn challenge_tile_stitching_overlapping_tiles_rejection() {
    // 1. Partial horizontal overlap: Tile A [0..3], Tile B [2..5]
    let t_a = TilePacket::new(
        TileCoordinates::new(0, 0, 3, 2, 10, 2),
        vec![0u8; 3 * 2 * 3],
    );
    let t_b = TilePacket::new(
        TileCoordinates::new(2, 0, 3, 2, 20, 2),
        vec![0u8; 3 * 2 * 3],
    );
    let err_overlap =
        stitch_tile_packets(&[t_a.clone(), t_b], 5, 2, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err_overlap,
        RenderingError::OverlappingTiles {
            tile_a: 10,
            tile_b: 20
        }
    );

    // 2. Duplicate tile: Same tile included twice
    let err_dup = stitch_tile_packets(&[t_a.clone(), t_a], 5, 2, PixelFormat::Rgb8).unwrap_err();
    assert_eq!(
        err_dup,
        RenderingError::OverlappingTiles {
            tile_a: 10,
            tile_b: 10
        }
    );
}

// ============================================================================
// GROUP 4: CLI COMMAND GENERATION ADVERSARIAL CHALLENGE
// ============================================================================

#[test]
fn challenge_command_builder_blender_border_normalized_coordinates() {
    let job = RenderJob {
        job_id: "blender-border-test".into(),
        backend: RendererBackend::Blender,
        scene_path: "/data/scene.blend".into(),
        output_path: "/tmp/out_tile.png".into(),
        output_format: "PNG".into(),
        width: 1000,
        height: 800,
        start_frame: 1,
        end_frame: 1,
        tile_width: Some(500),
        tile_height: Some(400),
        pixel_format: PixelFormat::Rgba8,
        extra_args: vec!["--threads".into(), "4".into()],
    };

    // Tile at x=500, y=400 (bottom-right tile in image coordinates)
    // In Blender coordinates (origin at bottom-left):
    // min_x = 500 / 1000 = 0.5000
    // max_x = (500 + 500) / 1000 = 1.0000
    // min_y = (800 - (400 + 400)) / 800 = 0 / 800 = 0.0000
    // max_y = (800 - 400) / 800 = 400 / 800 = 0.5000
    let tc = TileCoordinates::new(500, 400, 500, 400, 3, 4);

    let cmd = generate_renderer_command(RendererBackend::Blender, &job, Some(&tc), None)
        .expect("Blender command gen");

    assert_eq!(cmd[0], "blender");
    assert_eq!(cmd[1], "-b");
    assert_eq!(cmd[2], "/data/scene.blend");
    assert_eq!(cmd[3], "-o");
    assert_eq!(cmd[4], "/tmp/out_tile.png");
    assert_eq!(cmd[5], "-F");
    assert_eq!(cmd[6], "PNG");
    assert_eq!(cmd[7], "--python-expr");
    assert!(cmd[8].contains("border_min_x = 0.5000"));
    assert!(cmd[8].contains("border_max_x = 1.0000"));
    assert!(cmd[8].contains("border_min_y = 0.0000"));
    assert!(cmd[8].contains("border_max_y = 0.5000"));
    // Extra args must be passed
    assert!(cmd.contains(&"--threads".to_string()));
    assert!(cmd.contains(&"4".to_string()));
    // Still render flag
    assert_eq!(cmd[cmd.len() - 2], "-f");
    assert_eq!(cmd[cmd.len() - 1], "1");
}

#[test]
fn challenge_command_builder_ffmpeg_crop_and_seek_precision() {
    let job = RenderJob {
        job_id: "ffmpeg-test".into(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "source_video.mov".into(),
        output_path: "tile_output_%03d.png".into(),
        output_format: "png".into(),
        width: 1920,
        height: 1080,
        start_frame: 1,
        end_frame: 300,
        tile_width: Some(640),
        tile_height: Some(360),
        pixel_format: PixelFormat::Rgb8,
        extra_args: vec!["-preset".into(), "ultrafast".into()],
    };

    let tc = TileCoordinates::new(640, 360, 640, 360, 4, 9);

    let cmd = generate_renderer_command(RendererBackend::Ffmpeg, &job, Some(&tc), Some((50, 150)))
        .expect("FFmpeg command gen");

    assert_eq!(cmd[0], "ffmpeg");
    assert_eq!(cmd[1], "-y");
    assert_eq!(cmd[2], "-ss");
    assert_eq!(cmd[3], "50");
    assert_eq!(cmd[4], "-to");
    assert_eq!(cmd[5], "150");
    assert_eq!(cmd[6], "-i");
    assert_eq!(cmd[7], "source_video.mov");
    assert_eq!(cmd[8], "-vf");
    assert_eq!(cmd[9], "crop=640:360:640:360");
    assert_eq!(cmd[10], "-c:v");
    assert_eq!(cmd[11], "png");
    assert!(cmd.contains(&"-preset".to_string()));
    assert!(cmd.contains(&"ultrafast".to_string()));
    assert_eq!(cmd.last().unwrap(), "tile_output_%03d.png");
}

#[test]
fn challenge_command_builder_custom_backend() {
    let backend = RendererBackend::Custom("octane_cli".into());
    let job = RenderJob {
        job_id: "custom-test".into(),
        backend: backend.clone(),
        scene_path: "scene.ocs".into(),
        output_path: "render.exr".into(),
        output_format: "EXR".into(),
        width: 1024,
        height: 768,
        start_frame: 1,
        end_frame: 10,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgba8,
        extra_args: vec![],
    };

    let tc = TileCoordinates::new(0, 0, 512, 384, 0, 4);
    let cmd = generate_renderer_command(backend, &job, Some(&tc), Some((1, 5))).unwrap();

    assert_eq!(cmd[0], "octane_cli");
    assert_eq!(cmd[1], "--input");
    assert_eq!(cmd[2], "scene.ocs");
    assert_eq!(cmd[3], "--output");
    assert_eq!(cmd[4], "render.exr");
    assert_eq!(cmd[5], "--tile=0,0,512,384");
    assert_eq!(cmd[6], "--frames=1-5");
}

// ============================================================================
// GROUP 5: SYSTEM & REGISTRY INTEGRATION ROUNDTRIP
// ============================================================================

#[test]
fn challenge_registry_and_workload_adapter_full_roundtrip() {
    let registry = AdapterRegistry::with_all_standard();

    // Check adapter discovery under RENDERING_ADAPTER_ID
    let adapter_opt = registry.get(RENDERING_ADAPTER_ID);
    assert!(
        adapter_opt.is_some(),
        "AdapterRegistry::with_all_standard() must contain '{}'",
        RENDERING_ADAPTER_ID
    );
    let adapter = adapter_opt.unwrap();
    assert_eq!(adapter.adapter_id(), RENDERING_ADAPTER_ID);
    assert!(!adapter.description().is_empty());

    // Execute validate_params with valid parameters
    let valid_job = serde_json::json!({
        "job_id": "test-job-42",
        "backend": "blender",
        "scene_path": "model.blend",
        "output_path": "frame_####.png",
        "output_format": "PNG",
        "width": 1280,
        "height": 720,
        "start_frame": 1,
        "end_frame": 10,
        "tile_width": 640,
        "tile_height": 360,
        "pixel_format": "rgba8"
    });
    assert!(adapter.validate_params(&valid_job).is_ok());

    // Execute estimate_payload_sizes
    let (in_sz, out_sz) = adapter.estimate_payload_sizes(&valid_job).unwrap();
    assert!(in_sz > 0);
    // 10 frames * 1280 * 720 * 4 bytes = 36,864,000 bytes
    assert_eq!(out_sz, 10 * 1280 * 720 * 4);

    // Execute local execution
    let exec_res = adapter.execute_local(&valid_job).unwrap();
    assert_eq!(exec_res.adapter_id, RENDERING_ADAPTER_ID);
    assert_eq!(exec_res.status, "succeeded");
    assert_eq!(exec_res.bytes_processed, 1280 * 720 * 4);
    assert!(exec_res.summary.contains("4 tiles planned"));
    assert!(exec_res.metadata.is_some());
}

// ============================================================================
// GROUP 6: TRAIT DISPATCH, ALIASES & AUXILIARY TYPE PARSING
// ============================================================================

#[test]
fn challenge_rendering_adapter_trait_dispatch_and_aliases() {
    let adapter: Box<dyn RenderingAdapter> =
        Box::new(DistributedRenderingAdapter::new(RendererBackend::Blender));
    assert_eq!(adapter.adapter_id(), RENDERING_ADAPTER_ID);
    assert_eq!(adapter.backend(), RendererBackend::Blender);

    // Convenience function aliases
    let tiles = slice_tiles(100, 100, 50, 50).unwrap();
    assert_eq!(tiles.len(), 4);

    let parts = partition_frames(1, 10, 2).unwrap();
    assert_eq!(parts.len(), 2);

    let tp = TilePacket::new(TileCoordinates::new(0, 0, 10, 10, 0, 1), vec![0u8; 100 * 3]);
    let canvas = stitch_tiles(&[tp], 10, 10, PixelFormat::Rgb8).unwrap();
    assert_eq!(canvas.len(), 300);

    // FramePartition constructor
    let fp = FramePartition::new(0, 1, 10);
    assert_eq!(fp.frame_count, 10);
    let fp_empty = FramePartition::new(0, 10, 1);
    assert_eq!(fp_empty.frame_count, 0);

    // DeviceWorker constructors
    let local = DeviceWorker::new_local("local_host");
    assert!(local.is_local);
    assert_eq!(local.capability_score, 100);

    let remote = DeviceWorker::new_remote("remote_phone", "SN123456", 80);
    assert!(!remote.is_local);
    assert_eq!(remote.serial.as_deref(), Some("SN123456"));

    // FromStr parsing
    assert_eq!(
        RendererBackend::from_str("blender").unwrap(),
        RendererBackend::Blender
    );
    assert_eq!(
        RendererBackend::from_str("ffmpeg").unwrap(),
        RendererBackend::Ffmpeg
    );
    assert_eq!(
        RendererBackend::from_str("custom:luxcore").unwrap(),
        RendererBackend::Custom("luxcore".into())
    );

    assert_eq!(PixelFormat::from_str("rgb8").unwrap(), PixelFormat::Rgb8);
    assert_eq!(PixelFormat::from_str("rgba8").unwrap(), PixelFormat::Rgba8);
    assert_eq!(PixelFormat::from_str("bgr8").unwrap(), PixelFormat::Bgr8);
    assert_eq!(PixelFormat::from_str("bgra8").unwrap(), PixelFormat::Bgra8);
    assert_eq!(PixelFormat::from_str("gray8").unwrap(), PixelFormat::Gray8);

    let _alias_impl: RenderingAdapterImpl = DistributedRenderingAdapter::default();
}
