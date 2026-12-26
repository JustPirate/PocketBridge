use pocketbridge_core::{
    aggregate_chunk_transform_results, execute_chunk_transform, generate_image_batch_manifest,
    process_single_image, transform_record, validate_image_batch_manifest, AggregationError,
    ChunkResult, ChunkTransformParams, FleetWorkQueue, ImageBatchParams, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};

const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;

/// Helper to generate transformed bytes and SHA-256 for a range of records.
fn compute_transformed_bytes(count: u32, seed: u64, rounds: u32) -> (Vec<u8>, String) {
    let mut bytes = Vec::with_capacity((count as usize) * 8);
    for i in 0..count {
        let val = transform_record(i as u64, seed, rounds);
        bytes.extend_from_slice(&val.to_be_bytes());
    }
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let sha256 = format!("{:x}", hasher.finalize());
    (bytes, sha256)
}

/// Helper to construct work chunks and chunk results from arbitrary partition sizes.
fn build_partitioned_chunks(
    global_params: &ChunkTransformParams,
    partition_counts: &[u32],
    job_id: &str,
) -> (Vec<WorkChunk>, Vec<ChunkResult>, Vec<ChunkResult>) {
    let mut work_chunks = Vec::new();
    let mut results_with_data = Vec::new();
    let mut results_without_data = Vec::new();

    let mut start_idx = 0u64;
    for (chunk_id, &count) in partition_counts.iter().enumerate() {
        let chunk_seed = global_params
            .seed
            .wrapping_add(start_idx.wrapping_mul(PRNG_MULTIPLIER));

        let chunk_params = ChunkTransformParams {
            record_count: count,
            rounds: global_params.rounds,
            seed: chunk_seed,
        };

        work_chunks.push(WorkChunk::new(
            chunk_id as u32,
            ADAPTER_ID,
            serde_json::to_value(&chunk_params).unwrap(),
            count as u64,
        ));

        let (bytes, sha256) = compute_transformed_bytes(count, chunk_seed, global_params.rounds);

        results_with_data.push(
            ChunkResult::new(
                job_id,
                chunk_id as u32,
                1,
                format!("worker_{chunk_id}"),
                &sha256,
                5.0,
                count as u64,
            )
            .with_output_data(bytes),
        );

        results_without_data.push(ChunkResult::new(
            job_id,
            chunk_id as u32,
            1,
            format!("worker_{chunk_id}"),
            &sha256,
            5.0,
            count as u64,
        ));

        start_idx += count as u64;
    }

    (work_chunks, results_with_data, results_without_data)
}

// ============================================================================
// PART 1: ASYMMETRIC CHUNK PARTITION & PRIME RECORD COUNT STRESS TESTS
// ============================================================================

/// 1A. Small count edge case: 1 record in 1 chunk.
#[test]
fn test_parity_single_record() {
    let global_params = ChunkTransformParams {
        record_count: 1,
        rounds: 16,
        seed: 0x1234567890ABCDEF,
    };

    let (work_chunks, results_with_data, results_without_data) =
        build_partitioned_chunks(&global_params, &[1], "job-single-1");

    let ref_out = execute_chunk_transform(&global_params);

    // Parity with payload
    let agg_with =
        aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params)
            .expect("Single record aggregation with data must succeed");
    assert_eq!(
        agg_with, ref_out.output_sha256,
        "Single record SHA-256 with data must match reference"
    );

    // Parity without payload (deterministic reconstruction)
    let agg_without =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks, &global_params)
            .expect("Single record aggregation without data must succeed");
    assert_eq!(
        agg_without, ref_out.output_sha256,
        "Single record SHA-256 without data must match reference"
    );

    // FleetWorkQueue aggregation
    let mut queue = FleetWorkQueue::with_job_id("job-single-1");
    for w in &work_chunks {
        queue.push_chunk(w.clone());
    }
    let (stolen, att) = queue.steal_next("worker_0").unwrap();
    let mut res = results_without_data[0].clone();
    res.attempt_id = att;
    queue.commit_chunk(stolen.chunk_id, att, res).unwrap();
    let summary = queue.aggregate_results(10.0);
    assert_eq!(summary.combined_sha256, ref_out.output_sha256);
    assert_eq!(summary.total_records, 1);
}

/// 1B. Small count edge case: 2 records across 2 chunks (1 record each).
#[test]
fn test_parity_two_records_two_chunks() {
    let global_params = ChunkTransformParams {
        record_count: 2,
        rounds: 16,
        seed: 0xFEDCBA0987654321,
    };

    let (work_chunks, results_with_data, results_without_data) =
        build_partitioned_chunks(&global_params, &[1, 1], "job-two-records");

    let ref_out = execute_chunk_transform(&global_params);

    let agg_with =
        aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params)
            .expect("2-record aggregation with data must succeed");
    assert_eq!(agg_with, ref_out.output_sha256);

    let agg_without =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks, &global_params)
            .expect("2-record aggregation without data must succeed");
    assert_eq!(agg_without, ref_out.output_sha256);
}

/// 1C. Prime record count: 17 records across 5 asymmetric chunks [4, 3, 5, 2, 3].
#[test]
fn test_parity_prime_17_records_5_asymmetric_chunks() {
    let global_params = ChunkTransformParams {
        record_count: 17,
        rounds: 20,
        seed: 0xCAFEBABE11223344,
    };

    let partitions = [4u32, 3, 5, 2, 3];
    assert_eq!(partitions.iter().sum::<u32>(), 17);

    let (work_chunks, results_with_data, results_without_data) =
        build_partitioned_chunks(&global_params, &partitions, "job-prime-17");

    let ref_out = execute_chunk_transform(&global_params);

    // Test with output_data payload
    let agg_with =
        aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params)
            .expect("17-record aggregation with data must succeed");
    assert_eq!(
        agg_with, ref_out.output_sha256,
        "Asymmetric 17 records across 5 chunks with payload must match reference"
    );

    // Test with host reconstruction (output_data: None)
    let agg_without =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks, &global_params)
            .expect("17-record aggregation without data must succeed");
    assert_eq!(
        agg_without, ref_out.output_sha256,
        "Asymmetric 17 records across 5 chunks without payload must match reference"
    );

    // Test via FleetWorkQueue
    let mut queue = FleetWorkQueue::with_job_id("job-prime-17");
    for w in &work_chunks {
        queue.push_chunk(w.clone());
    }
    for r in &results_without_data {
        let (stolen, att) = queue.steal_next(&r.worker_serial).unwrap();
        let mut commit_res = r.clone();
        commit_res.attempt_id = att;
        queue
            .commit_chunk(stolen.chunk_id, att, commit_res)
            .unwrap();
    }
    let summary = queue.aggregate_results(25.0);
    assert_eq!(summary.combined_sha256, ref_out.output_sha256);
    assert_eq!(summary.total_records, 17);
}

/// 1D. Prime record count: 101 records across 7 asymmetric chunks [13, 17, 19, 23, 7, 11, 11].
#[test]
fn test_parity_prime_101_records_7_asymmetric_chunks() {
    let global_params = ChunkTransformParams {
        record_count: 101,
        rounds: 24,
        seed: 0x9876543210FEDCBA,
    };

    let partitions = [13u32, 17, 19, 23, 7, 11, 11];
    assert_eq!(partitions.iter().sum::<u32>(), 101);

    let (work_chunks, results_with_data, results_without_data) =
        build_partitioned_chunks(&global_params, &partitions, "job-prime-101");

    let ref_out = execute_chunk_transform(&global_params);

    let agg_with =
        aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params)
            .expect("101-record aggregation with data must succeed");
    assert_eq!(agg_with, ref_out.output_sha256);

    let agg_without =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks, &global_params)
            .expect("101-record aggregation without data must succeed");
    assert_eq!(agg_without, ref_out.output_sha256);
}

/// 1E. Large prime record count: 997 records across 11 wildly asymmetric chunks.
#[test]
fn test_parity_large_prime_997_records_11_wildly_asymmetric_chunks() {
    let global_params = ChunkTransformParams {
        record_count: 997,
        rounds: 32,
        seed: 0xA5A55A5AA5A55A5A,
    };

    // Range from 1 record to 300 records
    let partitions = [1u32, 100, 3, 250, 7, 300, 13, 150, 17, 100, 56];
    assert_eq!(partitions.iter().sum::<u32>(), 997);

    let (work_chunks, results_with_data, results_without_data) =
        build_partitioned_chunks(&global_params, &partitions, "job-prime-997");

    let ref_out = execute_chunk_transform(&global_params);

    let agg_with =
        aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params)
            .expect("997-record aggregation with data must succeed");
    assert_eq!(agg_with, ref_out.output_sha256);

    let agg_without =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks, &global_params)
            .expect("997-record aggregation without data must succeed");
    assert_eq!(agg_without, ref_out.output_sha256);
}

// ============================================================================
// PART 2: ADVERSARIAL TAMPERING TESTS
// ============================================================================

/// 2A. Corrupt 1 byte in chunk payload: verify ChunkIntegrityViolation.
#[test]
fn test_adversarial_corrupt_payload_byte_in_middle_chunk() {
    let global_params = ChunkTransformParams {
        record_count: 17,
        rounds: 16,
        seed: 0x3344556677889900,
    };

    let partitions = [4u32, 3, 5, 2, 3];
    let (work_chunks, mut results_with_data, _) =
        build_partitioned_chunks(&global_params, &partitions, "job-tamper-payload");

    // Chunk 2 has 5 records = 40 bytes. Corrupt byte index 15.
    let target_chunk = &mut results_with_data[2];
    let mut data = target_chunk.output_data.take().unwrap();
    let original_byte = data[15];
    data[15] ^= 0x01; // flip 1 bit
    target_chunk.output_data = Some(data);

    let res = aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params);

    match res {
        Err(AggregationError::ChunkIntegrityViolation {
            chunk_id,
            ref expected,
            ref actual,
        }) => {
            assert_eq!(chunk_id, 2);
            assert_ne!(
                expected, actual,
                "Tampered byte must produce mismatched chunk digest"
            );
        }
        other => panic!("Expected ChunkIntegrityViolation on chunk 2, got {other:?}"),
    }

    // Also test corrupting the very first byte of chunk 0
    let (work_chunks0, mut results0, _) =
        build_partitioned_chunks(&global_params, &partitions, "job-tamper-byte0");
    let mut data0 = results0[0].output_data.take().unwrap();
    data0[0] ^= 0x80;
    results0[0].output_data = Some(data0);

    let res0 = aggregate_chunk_transform_results(&results0, &work_chunks0, &global_params);
    assert!(
        matches!(
            res0,
            Err(AggregationError::ChunkIntegrityViolation { chunk_id: 0, .. })
        ),
        "First byte corruption must trigger ChunkIntegrityViolation on chunk 0, got {res0:?}"
    );

    // Suppress unused variable warning
    let _ = original_byte;
}

/// 2B. Alter chunk hash: verify ChunkIntegrityViolation both with and without payload.
#[test]
fn test_adversarial_alter_chunk_hash_hex() {
    let global_params = ChunkTransformParams {
        record_count: 17,
        rounds: 16,
        seed: 0x3344556677889900,
    };

    let partitions = [4u32, 3, 5, 2, 3];

    // Case 1: with output_data
    let (work_chunks, mut results_with_data, _) =
        build_partitioned_chunks(&global_params, &partitions, "job-tamper-hash-1");
    // Alter 1 character in chunk 3's output_sha256
    let original_sha = results_with_data[3].output_sha256.clone();
    let tampered_char = if original_sha.starts_with('a') {
        'b'
    } else {
        'a'
    };
    results_with_data[3].output_sha256 = format!("{}{}", tampered_char, &original_sha[1..]);

    let res1 = aggregate_chunk_transform_results(&results_with_data, &work_chunks, &global_params);
    match res1 {
        Err(AggregationError::ChunkIntegrityViolation {
            chunk_id,
            expected,
            actual,
        }) => {
            assert_eq!(chunk_id, 3);
            assert_eq!(expected, results_with_data[3].output_sha256);
            assert_eq!(actual, original_sha);
        }
        other => panic!("Expected ChunkIntegrityViolation on chunk 3 with data, got {other:?}"),
    }

    // Case 2: without output_data (deterministic host reconstruction)
    let (work_chunks2, _, mut results_without_data) =
        build_partitioned_chunks(&global_params, &partitions, "job-tamper-hash-2");
    results_without_data[3].output_sha256 = format!("{}{}", tampered_char, &original_sha[1..]);

    let res2 =
        aggregate_chunk_transform_results(&results_without_data, &work_chunks2, &global_params);
    match res2 {
        Err(AggregationError::ChunkIntegrityViolation { chunk_id, .. }) => {
            assert_eq!(chunk_id, 3);
        }
        other => panic!("Expected ChunkIntegrityViolation on chunk 3 without data, got {other:?}"),
    }
}

/// 2C. Alter global seed by 1: individual chunks pass self-integrity, but aggregate fails ReferenceDigestMismatch.
#[test]
fn test_adversarial_alter_global_seed_by_one() {
    let genuine_seed = 0x8899AABBCCDDEEFFu64;
    let altered_seed = genuine_seed.wrapping_add(1);

    let global_params_genuine = ChunkTransformParams {
        record_count: 17,
        rounds: 16,
        seed: genuine_seed,
    };

    let global_params_altered = ChunkTransformParams {
        record_count: 17,
        rounds: 16,
        seed: altered_seed,
    };

    let partitions = [4u32, 3, 5, 2, 3];
    // Chunks are computed using altered_seed
    let (work_chunks_altered, results_with_data_altered, results_without_data_altered) =
        build_partitioned_chunks(&global_params_altered, &partitions, "job-seed-tamper");

    // Aggregated against global_params_genuine
    let res_with = aggregate_chunk_transform_results(
        &results_with_data_altered,
        &work_chunks_altered,
        &global_params_genuine,
    );

    match res_with {
        Err(AggregationError::ReferenceDigestMismatch { actual, reference }) => {
            assert_ne!(
                actual, reference,
                "Actual digest from altered seed must not match genuine reference"
            );
        }
        other => {
            panic!("Expected ReferenceDigestMismatch for altered seed with data, got {other:?}")
        }
    }

    let res_without = aggregate_chunk_transform_results(
        &results_without_data_altered,
        &work_chunks_altered,
        &global_params_genuine,
    );

    match res_without {
        Err(AggregationError::ReferenceDigestMismatch { .. }) => {}
        other => {
            panic!("Expected ReferenceDigestMismatch for altered seed without data, got {other:?}")
        }
    }
}

/// 2D. Alter rounds by 1: verify ReferenceDigestMismatch.
#[test]
fn test_adversarial_alter_rounds_by_one() {
    let global_params = ChunkTransformParams {
        record_count: 17,
        rounds: 24,
        seed: 0x445566778899AABB,
    };

    let altered_params = ChunkTransformParams {
        record_count: 17,
        rounds: 25, // altered rounds
        seed: global_params.seed,
    };

    let partitions = [4u32, 3, 5, 2, 3];
    let (work_chunks_altered, results_with_data_altered, _) =
        build_partitioned_chunks(&altered_params, &partitions, "job-rounds-tamper");

    let res = aggregate_chunk_transform_results(
        &results_with_data_altered,
        &work_chunks_altered,
        &global_params,
    );

    assert!(
        matches!(res, Err(AggregationError::ReferenceDigestMismatch { .. })),
        "Rounds mismatch must trigger ReferenceDigestMismatch, got {res:?}"
    );
}

/// 2E. Reorder, duplicate, missing, and bogus chunk IDs.
#[test]
fn test_adversarial_disordered_and_reordered_chunk_ids() {
    let global_params = ChunkTransformParams {
        record_count: 17,
        rounds: 16,
        seed: 0x1122334455667788,
    };

    let partitions = [4u32, 3, 5, 2, 3];
    let (work_chunks, results_with_data, _) =
        build_partitioned_chunks(&global_params, &partitions, "job-reorder");

    let ref_out = execute_chunk_transform(&global_params);

    // 1. Reordered input: [4, 2, 0, 3, 1] (all 5 present but shuffled)
    // Aggregator sorts by chunk_id, so stream reassembly MUST succeed deterministically!
    let shuffled_results = vec![
        results_with_data[4].clone(),
        results_with_data[2].clone(),
        results_with_data[0].clone(),
        results_with_data[3].clone(),
        results_with_data[1].clone(),
    ];
    let res_shuffled =
        aggregate_chunk_transform_results(&shuffled_results, &work_chunks, &global_params)
            .expect("Shuffled arrival order must be correctly sorted and reassembled");
    assert_eq!(
        res_shuffled, ref_out.output_sha256,
        "Shuffled chunk results must reassemble bit-for-bit"
    );

    // 2. Duplicate chunk ID: [0, 1, 2, 2, 4]
    let dup_results = vec![
        results_with_data[0].clone(),
        results_with_data[1].clone(),
        results_with_data[2].clone(),
        results_with_data[2].clone(),
        results_with_data[4].clone(),
    ];
    let res_dup = aggregate_chunk_transform_results(&dup_results, &work_chunks, &global_params);
    assert_eq!(
        res_dup,
        Err(AggregationError::DuplicateChunk { chunk_id: 2 }),
        "Duplicate chunk 2 must return DuplicateChunk {{ chunk_id: 2 }}"
    );

    // 3. Gap in chunk ID: [0, 1, 3, 4] (missing chunk 2)
    let missing_mid = vec![
        results_with_data[0].clone(),
        results_with_data[1].clone(),
        results_with_data[3].clone(),
        results_with_data[4].clone(),
    ];
    let res_missing_mid =
        aggregate_chunk_transform_results(&missing_mid, &work_chunks, &global_params);
    assert_eq!(
        res_missing_mid,
        Err(AggregationError::MissingChunk { expected: 2 }),
        "Missing middle chunk 2 must return MissingChunk {{ expected: 2 }}"
    );

    // 4. Missing first chunk: [1, 2, 3, 4]
    let missing_first = vec![
        results_with_data[1].clone(),
        results_with_data[2].clone(),
        results_with_data[3].clone(),
        results_with_data[4].clone(),
    ];
    let res_missing_first =
        aggregate_chunk_transform_results(&missing_first, &work_chunks, &global_params);
    assert_eq!(
        res_missing_first,
        Err(AggregationError::MissingChunk { expected: 0 }),
        "Missing first chunk must return MissingChunk {{ expected: 0 }}"
    );

    // 5. Missing last chunk: [0, 1, 2, 3] (chunk 4 missing from 5 work chunks)
    let missing_last = vec![
        results_with_data[0].clone(),
        results_with_data[1].clone(),
        results_with_data[2].clone(),
        results_with_data[3].clone(),
    ];
    let res_missing_last =
        aggregate_chunk_transform_results(&missing_last, &work_chunks, &global_params);
    assert_eq!(
        res_missing_last,
        Err(AggregationError::MissingChunk { expected: 4 }),
        "Missing last chunk must return MissingChunk {{ expected: 4 }}"
    );

    // 6. Unknown chunk ID not in work_chunks: chunk_id = 99
    let mut bogus_chunk = results_with_data[0].clone();
    bogus_chunk.chunk_id = 99;
    let res_bogus = aggregate_chunk_transform_results(&[bogus_chunk], &work_chunks, &global_params);
    assert_eq!(
        res_bogus,
        Err(AggregationError::MissingChunk { expected: 0 }),
        "Sequence starting at 99 instead of 0 must report MissingChunk {{ expected: 0 }}"
    );
}

// ============================================================================
// PART 3: IMAGE BATCH ADVERSARIAL TAMPERING TESTS
// ============================================================================

/// 3A. Corrupt 1 pixel in 1 image across all three operations.
#[test]
fn test_adversarial_image_batch_single_pixel_corruption_all_ops() {
    let ops = ["grayscale_invert", "box_blur_3x3", "downscale_half"];

    for op in ops {
        let params = ImageBatchParams {
            image_count: 5,
            width: 32,
            height: 32,
            seed: 0xFEEDFACECAFEBEEF,
            operation: op.to_string(),
            start_image_index: 0,
        };

        let mut manifest = generate_image_batch_manifest(&params);

        // Sanity check: untampered manifest must pass
        assert!(
            validate_image_batch_manifest(&manifest, &params).is_ok(),
            "Untampered manifest for op '{op}' must be valid"
        );

        // Tamper with exactly 1 pixel in image index 2:
        // Regenerate image 2, flip 1 pixel, compute its corrupted SHA-256
        let (w, _h) = match op {
            "downscale_half" => (params.width / 2, params.height / 2),
            _ => (params.width, params.height),
        };
        let mut tampered_buf = Vec::new();
        process_single_image(&params, 2, &mut tampered_buf);
        // Corrupt 1 pixel (channel R at coordinate (4, 4))
        let pixel_offset = ((4 * w + 4) * 3) as usize;
        tampered_buf[pixel_offset] ^= 0x01;

        let mut hasher = Sha256::new();
        hasher.update(&tampered_buf);
        let corrupted_sha = format!("{:x}", hasher.finalize());

        // Worker reports this corrupted hash in manifest for image 2
        manifest.images[2].sha256 = corrupted_sha;

        let res = validate_image_batch_manifest(&manifest, &params);
        match res {
            Err(AggregationError::ManifestError(ref msg)) => {
                assert!(
                    msg.contains("Per-image digest mismatch on image 2"),
                    "Error for op '{op}' must specify image 2 mismatch, got: {msg}"
                );
            }
            other => panic!("Expected ManifestError for op '{op}', got {other:?}"),
        }
    }
}

/// 3B. Corrupt pixel at boundary coordinates: (0,0), (w-1, h-1), and center.
#[test]
fn test_adversarial_image_batch_boundary_pixel_tampering() {
    let params = ImageBatchParams {
        image_count: 3,
        width: 16,
        height: 16,
        seed: 0x9988776655443322,
        operation: "box_blur_3x3".to_string(),
        start_image_index: 0,
    };

    let w = params.width;
    let h = params.height;
    let boundary_coords = [
        (0, 0),         // Top-left
        (w - 1, h - 1), // Bottom-right
        (w / 2, h / 2), // Center
    ];

    for (img_idx, &(x, y)) in boundary_coords.iter().enumerate() {
        let mut manifest = generate_image_batch_manifest(&params);

        let mut tampered_buf = Vec::new();
        process_single_image(&params, img_idx as u32, &mut tampered_buf);

        let pixel_offset = ((y * w + x) * 3) as usize;
        tampered_buf[pixel_offset] ^= 0xFF; // Invert entire byte

        let mut hasher = Sha256::new();
        hasher.update(&tampered_buf);
        manifest.images[img_idx].sha256 = format!("{:x}", hasher.finalize());

        let res = validate_image_batch_manifest(&manifest, &params);
        assert!(
            matches!(res, Err(AggregationError::ManifestError(ref msg)) if msg.contains(&format!("Per-image digest mismatch on image {img_idx}"))),
            "Tampering at coordinate ({x}, {y}) for image {img_idx} must be detected, got {res:?}"
        );
    }
}

/// 3C. Downscale odd dimensions (e.g. 33x33 -> 16x16) and downscale dimension tampering.
#[test]
fn test_adversarial_image_batch_odd_dimensions_downscale() {
    let odd_params = ImageBatchParams {
        image_count: 2,
        width: 33, // 33 / 2 = 16
        height: 33,
        seed: 0x7777111122223333,
        operation: "downscale_half".to_string(),
        start_image_index: 0,
    };

    let manifest = generate_image_batch_manifest(&odd_params);
    assert_eq!(manifest.width, 16);
    assert_eq!(manifest.height, 16);

    // Genuine odd downscale must validate
    assert!(
        validate_image_batch_manifest(&manifest, &odd_params).is_ok(),
        "Odd-dimension downscale (33x33 -> 16x16) must validate cleanly"
    );

    // Tamper 1: Manifest claims width 17 instead of 16
    let mut manifest_tamper_w = manifest.clone();
    manifest_tamper_w.width = 17;
    let res_w = validate_image_batch_manifest(&manifest_tamper_w, &odd_params);
    assert!(
        matches!(res_w, Err(AggregationError::ManifestError(ref msg)) if msg.contains("dimensions mismatch")),
        "Downscale width mismatch must fail: {res_w:?}"
    );

    // Tamper 2: Item 0 claims width 17 instead of 16
    let mut manifest_tamper_item_w = manifest.clone();
    manifest_tamper_item_w.images[0].width = 17;
    let res_item_w = validate_image_batch_manifest(&manifest_tamper_item_w, &odd_params);
    assert!(
        matches!(res_item_w, Err(AggregationError::ManifestError(ref msg)) if msg.contains("dimensions mismatch")),
        "Downscale item width mismatch must fail: {res_item_w:?}"
    );

    // Tamper 3: Item 1 byte size tampered
    let mut manifest_tamper_size = manifest;
    manifest_tamper_size.images[1].bytes_size = (16 * 16 * 3) + 1;
    let res_size = validate_image_batch_manifest(&manifest_tamper_size, &odd_params);
    assert!(
        matches!(res_size, Err(AggregationError::ManifestError(ref msg)) if msg.contains("byte size mismatch")),
        "Downscale item byte size mismatch must fail: {res_size:?}"
    );
}

/// 3D. Comprehensive metadata tampering: total images, format, operation, non-contiguous indices.
#[test]
fn test_adversarial_image_batch_metadata_tampering() {
    let params = ImageBatchParams {
        image_count: 4,
        width: 16,
        height: 16,
        seed: 0xABCDEF0123456789,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };

    let manifest = generate_image_batch_manifest(&params);

    // 1. Total images count header tampered
    let mut m1 = manifest.clone();
    m1.total_images = 3;
    let r1 = validate_image_batch_manifest(&m1, &params);
    assert!(
        matches!(r1, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Total images mismatch"))
    );

    // 2. Images array truncated (manifest.total_images = 4, but images.len() = 3)
    let mut m2 = manifest.clone();
    m2.images.pop();
    let r2 = validate_image_batch_manifest(&m2, &params);
    assert!(
        matches!(r2, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Manifest image items count 3 != expected 4"))
    );

    // 3. Format mismatch in header
    let mut m3 = manifest.clone();
    m3.format = "bgr8".to_string();
    let r3 = validate_image_batch_manifest(&m3, &params);
    assert!(
        matches!(r3, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Format mismatch: expected 'rgb8'"))
    );

    // 4. Format mismatch in item[2]
    let mut m4 = manifest.clone();
    m4.images[2].format = "rgba8".to_string();
    let r4 = validate_image_batch_manifest(&m4, &params);
    assert!(
        matches!(r4, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Image 2 format mismatch"))
    );

    // 5. Operation mismatch in header
    let mut m5 = manifest.clone();
    m5.operation = "box_blur_3x3".to_string();
    let r5 = validate_image_batch_manifest(&m5, &params);
    assert!(
        matches!(r5, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Operation mismatch"))
    );

    // 6. Non-contiguous image indices: [0, 1, 3, 3]
    let mut m6 = manifest;
    m6.images[2].image_index = 3;
    let r6 = validate_image_batch_manifest(&m6, &params);
    assert!(
        matches!(r6, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Non-contiguous image index: expected 2, got 3"))
    );
}
