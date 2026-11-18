use pocketbridge_core::{
    aggregate_chunk_transform_results, execute_chunk_transform, generate_image_batch_manifest,
    transform_record, validate_image_batch_manifest, AggregationError, ChunkResult,
    ChunkTransformParams, FleetWorkQueue, ImageBatchParams, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};

const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;

/// Helper to generate transformed bytes for a range of records.
fn compute_transformed_bytes(_start_idx: u64, count: u32, seed: u64, rounds: u32) -> (Vec<u8>, String) {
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

#[test]
fn test_deterministic_chunk_transform_stream_parity() {
    let global_params = ChunkTransformParams {
        record_count: 20_000,
        rounds: 24,
        seed: 0xDEADBEEFCAFEBABE,
    };

    // Partition 20,000 records across 4 chunks (5,000 records each)
    let chunk_counts = [5_000u32, 5_000, 5_000, 5_000];
    let mut work_chunks = Vec::new();
    let mut chunk_results_with_data = Vec::new();
    let mut chunk_results_without_data = Vec::new();

    let mut start_idx = 0u64;
    for (chunk_id, &count) in chunk_counts.iter().enumerate() {
        // Mathematically exact chunk seed formula:
        // seed_c = seed + S_c * M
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

        let (bytes, sha256) =
            compute_transformed_bytes(start_idx, count, chunk_seed, global_params.rounds);

        chunk_results_with_data.push(
            ChunkResult::new(
                "job-parity",
                chunk_id as u32,
                1,
                format!("worker_{chunk_id}"),
                &sha256,
                15.0,
                count as u64,
            )
            .with_output_data(bytes),
        );

        chunk_results_without_data.push(ChunkResult::new(
            "job-parity",
            chunk_id as u32,
            1,
            format!("worker_{chunk_id}"),
            &sha256,
            15.0,
            count as u64,
        ));

        start_idx += count as u64;
    }

    // Reference single-worker execution
    let reference_output = execute_chunk_transform(&global_params);

    // 1. Verify parity with raw output_data payload
    let aggregated_with_data =
        aggregate_chunk_transform_results(&chunk_results_with_data, &work_chunks, &global_params)
            .expect("aggregation with data must succeed");

    assert_eq!(
        aggregated_with_data, reference_output.output_sha256,
        "Reconstructed stream SHA-256 with output_data must match single-worker reference bit-for-bit"
    );

    // 2. Verify parity with output_data: None (deterministic reconstruction path)
    let aggregated_without_data = aggregate_chunk_transform_results(
        &chunk_results_without_data,
        &work_chunks,
        &global_params,
    )
    .expect("aggregation without data must succeed");

    assert_eq!(
        aggregated_without_data, reference_output.output_sha256,
        "Reconstructed stream SHA-256 without output_data must match single-worker reference bit-for-bit"
    );

    // 3. Verify via FleetWorkQueue::aggregate_results
    let mut queue = FleetWorkQueue::with_job_id("job-parity");
    for w in &work_chunks {
        queue.push_chunk(w.clone());
    }
    for r in &chunk_results_without_data {
        let (stolen, att) = queue.steal_next(&r.worker_serial).unwrap();
        let mut res = r.clone();
        res.attempt_id = att;
        queue.commit_chunk(stolen.chunk_id, att, res).unwrap();
    }
    let summary = queue.aggregate_results(50.0);
    assert_eq!(
        summary.combined_sha256, reference_output.output_sha256,
        "FleetWorkQueue::aggregate_results must yield reference stream SHA-256"
    );
    assert_eq!(summary.total_records, 20_000);
}

#[test]
fn test_rejection_of_flawed_hex_concatenation() {
    let global_params = ChunkTransformParams {
        record_count: 8_000,
        rounds: 16,
        seed: 0x5555AAAA3333CCCC,
    };

    let chunk_counts = [2_000u32, 2_000, 2_000, 2_000];
    let mut work_chunks = Vec::new();
    let mut chunk_results = Vec::new();

    let mut start_idx = 0u64;
    for (chunk_id, &count) in chunk_counts.iter().enumerate() {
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

        let (bytes, sha256) =
            compute_transformed_bytes(start_idx, count, chunk_seed, global_params.rounds);

        chunk_results.push(
            ChunkResult::new(
                "job-hex-flaw",
                chunk_id as u32,
                1,
                format!("worker_{chunk_id}"),
                &sha256,
                10.0,
                count as u64,
            )
            .with_output_data(bytes),
        );

        start_idx += count as u64;
    }

    // Compute the flawed hash that concatenates ASCII hex strings:
    // SHA256(hex(chunk0) || hex(chunk1) || hex(chunk2) || hex(chunk3))
    let mut flawed_hasher = Sha256::new();
    for c in &chunk_results {
        flawed_hasher.update(c.output_sha256.as_bytes());
    }
    let flawed_combined_sha256 = format!("{:x}", flawed_hasher.finalize());

    // Single-worker reference
    let reference = execute_chunk_transform(&global_params);

    // Assert that the flawed hash differs from reference execution
    assert_ne!(
        flawed_combined_sha256, reference.output_sha256,
        "Flawed hex concatenation MUST NOT equal reference stream execution"
    );

    // Assert that genuine aggregate_chunk_transform_results matches reference, NOT flawed hash
    let genuine_combined =
        aggregate_chunk_transform_results(&chunk_results, &work_chunks, &global_params)
            .expect("aggregate must succeed");

    assert_eq!(
        genuine_combined, reference.output_sha256,
        "Aggregator must match single-worker reference execution"
    );
    assert_ne!(
        genuine_combined, flawed_combined_sha256,
        "Aggregator must reject/eliminate flawed hex concatenation"
    );
}

#[test]
fn test_missing_chunk_detection() {
    let global_params = ChunkTransformParams {
        record_count: 6_000,
        rounds: 10,
        seed: 0x1111222233334444,
    };

    let mut work_chunks = Vec::new();
    let mut chunk_results = Vec::new();

    for i in 0..3 {
        let chunk_seed = global_params
            .seed
            .wrapping_add((i as u64 * 2_000).wrapping_mul(PRNG_MULTIPLIER));
        let params = ChunkTransformParams {
            record_count: 2_000,
            rounds: 10,
            seed: chunk_seed,
        };
        work_chunks.push(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::to_value(&params).unwrap(),
            2_000,
        ));

        let (_bytes, sha) = compute_transformed_bytes(i as u64 * 2000, 2_000, chunk_seed, 10);
        chunk_results.push(ChunkResult::new(
            "job-missing",
            i,
            1,
            format!("w_{i}"),
            sha,
            10.0,
            2_000,
        ));
    }

    // 1. Missing middle chunk (chunk 1 missing, chunks provided: [0, 2])
    let missing_chunk_1 = vec![chunk_results[0].clone(), chunk_results[2].clone()];
    let res = aggregate_chunk_transform_results(&missing_chunk_1, &work_chunks, &global_params);
    assert_eq!(
        res,
        Err(AggregationError::MissingChunk { expected: 1 }),
        "Missing middle chunk 1 must return MissingChunk {{ expected: 1 }}"
    );

    // 2. Missing initial chunk (chunk 0 missing, chunks provided: [1, 2])
    let missing_chunk_0 = vec![chunk_results[1].clone(), chunk_results[2].clone()];
    let res = aggregate_chunk_transform_results(&missing_chunk_0, &work_chunks, &global_params);
    assert_eq!(
        res,
        Err(AggregationError::MissingChunk { expected: 0 }),
        "Missing chunk 0 must return MissingChunk {{ expected: 0 }}"
    );

    // 3. Missing trailing chunk (chunk 2 missing, chunks provided: [0, 1])
    let missing_chunk_2 = vec![chunk_results[0].clone(), chunk_results[1].clone()];
    let res = aggregate_chunk_transform_results(&missing_chunk_2, &work_chunks, &global_params);
    assert_eq!(
        res,
        Err(AggregationError::MissingChunk { expected: 2 }),
        "Missing trailing chunk 2 must return MissingChunk {{ expected: 2 }}"
    );

    // 4. Empty chunks list
    let empty_chunks: Vec<ChunkResult> = Vec::new();
    let res = aggregate_chunk_transform_results(&empty_chunks, &work_chunks, &global_params);
    assert_eq!(
        res,
        Err(AggregationError::MissingChunk { expected: 0 }),
        "Empty chunks list must report MissingChunk {{ expected: 0 }}"
    );
}

#[test]
fn test_duplicate_chunk_detection() {
    let global_params = ChunkTransformParams {
        record_count: 4_000,
        rounds: 10,
        seed: 0x9999888877776666,
    };

    let mut work_chunks = Vec::new();
    for i in 0..2 {
        let chunk_seed = global_params
            .seed
            .wrapping_add((i as u64 * 2_000).wrapping_mul(PRNG_MULTIPLIER));
        work_chunks.push(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::to_value(&ChunkTransformParams {
                record_count: 2_000,
                rounds: 10,
                seed: chunk_seed,
            })
            .unwrap(),
            2_000,
        ));
    }

    let (_bytes0, sha0) = compute_transformed_bytes(0, 2000, global_params.seed, 10);
    let chunk0 = ChunkResult::new("job-dup", 0, 1, "w0", sha0, 10.0, 2000);

    // Chunks with duplicate chunk 0: [0, 0]
    let dup_chunks = vec![chunk0.clone(), chunk0];
    let res = aggregate_chunk_transform_results(&dup_chunks, &work_chunks, &global_params);
    assert_eq!(
        res,
        Err(AggregationError::DuplicateChunk { chunk_id: 0 }),
        "Duplicate chunk 0 must return DuplicateChunk {{ chunk_id: 0 }}"
    );
}

#[test]
fn test_corrupted_chunk_data_detection() {
    let global_params = ChunkTransformParams {
        record_count: 2_000,
        rounds: 12,
        seed: 0xCAFEBABE00001111,
    };

    let (mut bytes, genuine_sha) =
        compute_transformed_bytes(0, 2000, global_params.seed, global_params.rounds);

    let work_chunks = vec![WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::to_value(&global_params).unwrap(),
        2_000,
    )];

    // 1. Bit flip in output_data payload while retaining genuine SHA-256
    bytes[42] ^= 0xFF;
    let corrupted_result = ChunkResult::new(
        "job-corrupt",
        0,
        1,
        "worker_malicious",
        &genuine_sha,
        5.0,
        2_000,
    )
    .with_output_data(bytes);

    let res = aggregate_chunk_transform_results(
        &[corrupted_result],
        &work_chunks,
        &global_params,
    );

    assert!(
        matches!(
            res,
            Err(AggregationError::ChunkIntegrityViolation {
                chunk_id: 0,
                ref expected,
                ref actual
            }) if expected == &genuine_sha && actual != &genuine_sha
        ),
        "Tampered payload must trigger ChunkIntegrityViolation, got {:?}",
        res
    );

    // 2. Bogus output_sha256 with deterministic reconstruction (output_data: None)
    let bogus_hash_result = ChunkResult::new(
        "job-corrupt",
        0,
        1,
        "worker_bogus",
        "0000000000000000000000000000000000000000000000000000000000000000",
        5.0,
        2_000,
    );

    let res_bogus = aggregate_chunk_transform_results(
        &[bogus_hash_result],
        &work_chunks,
        &global_params,
    );

    assert!(
        matches!(
            res_bogus,
            Err(AggregationError::ChunkIntegrityViolation {
                chunk_id: 0,
                ..
            })
        ),
        "Bogus hash must trigger ChunkIntegrityViolation, got {:?}",
        res_bogus
    );
}

#[test]
fn test_reference_digest_mismatch_detection() {
    let global_params = ChunkTransformParams {
        record_count: 4_000,
        rounds: 16,
        seed: 0x777788889999AAAA,
    };

    // Partition using flawed seed formula:
    // Flawed: seed + S_c (omitting multiplication by PRNG_MULTIPLIER)
    let mut work_chunks = Vec::new();
    let mut chunk_results = Vec::new();

    for i in 0..2 {
        let start = (i * 2_000) as u64;
        let flawed_seed = global_params.seed.wrapping_add(start); // FLAW: missing * PRNG_MULTIPLIER
        let params = ChunkTransformParams {
            record_count: 2_000,
            rounds: 16,
            seed: flawed_seed,
        };

        work_chunks.push(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::to_value(&params).unwrap(),
            2_000,
        ));

        let (bytes, sha) = compute_transformed_bytes(start, 2_000, flawed_seed, 16);
        chunk_results.push(
            ChunkResult::new(
                "job-mismatch",
                i,
                1,
                format!("w_{i}"),
                sha,
                10.0,
                2_000,
            )
            .with_output_data(bytes),
        );
    }

    // Chunk self-integrity passes because chunk bytes match chunk SHA-256.
    // However, the assembled stream will NOT match single-worker reference execution!
    let res = aggregate_chunk_transform_results(&chunk_results, &work_chunks, &global_params);

    assert!(
        matches!(
            res,
            Err(AggregationError::ReferenceDigestMismatch { .. })
        ),
        "Workload with wrong seed formula must return ReferenceDigestMismatch, got {:?}",
        res
    );
}

#[test]
fn test_image_batch_manifest_validation() {
    // 1. Valid manifests across all three operations
    let ops = ["grayscale_invert", "box_blur_3x3", "downscale_half"];
    for op in ops {
        let params = ImageBatchParams {
            image_count: 4,
            width: 32,
            height: 32,
            seed: 0xABCD1234EF567890,
            operation: op.to_string(),
            start_image_index: 0,
        };

        let manifest = generate_image_batch_manifest(&params);
        let res = validate_image_batch_manifest(&manifest, &params);
        assert!(
            res.is_ok(),
            "Valid manifest for operation '{op}' must pass validation, got {:?}",
            res
        );
    }

    // 2. Error Case: Wrong image count
    let valid_params = ImageBatchParams {
        image_count: 4,
        width: 32,
        height: 32,
        seed: 0x1234,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    let mut manifest = generate_image_batch_manifest(&valid_params);
    manifest.total_images = 5;
    let err_count = validate_image_batch_manifest(&manifest, &valid_params);
    assert!(
        matches!(err_count, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Total images mismatch")),
        "Wrong image count must fail with ManifestError, got {:?}",
        err_count
    );

    // 3. Error Case: Wrong dimensions
    let mut manifest_dim = generate_image_batch_manifest(&valid_params);
    manifest_dim.width = 64;
    let err_dim = validate_image_batch_manifest(&manifest_dim, &valid_params);
    assert!(
        matches!(err_dim, Err(AggregationError::ManifestError(ref msg)) if msg.contains("dimensions mismatch")),
        "Wrong dimensions must fail with ManifestError, got {:?}",
        err_dim
    );

    // 4. Error Case: Tampered per-image SHA-256
    let mut manifest_tamper = generate_image_batch_manifest(&valid_params);
    manifest_tamper.images[1].sha256 = "0000000000000000000000000000000000000000000000000000000000000000".to_string();
    let err_tamper = validate_image_batch_manifest(&manifest_tamper, &valid_params);
    assert!(
        matches!(err_tamper, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Per-image digest mismatch")),
        "Tampered per-image SHA-256 must fail with ManifestError, got {:?}",
        err_tamper
    );

    // 5. Error Case: Non-contiguous index
    let mut manifest_gap = generate_image_batch_manifest(&valid_params);
    manifest_gap.images[1].image_index = 2; // Jump index from 0 directly to 2
    let err_gap = validate_image_batch_manifest(&manifest_gap, &valid_params);
    assert!(
        matches!(err_gap, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Non-contiguous")),
        "Non-contiguous image index must fail with ManifestError, got {:?}",
        err_gap
    );

    // 6. Error Case: Format mismatch
    let mut manifest_fmt = generate_image_batch_manifest(&valid_params);
    manifest_fmt.format = "rgba8".to_string();
    let err_fmt = validate_image_batch_manifest(&manifest_fmt, &valid_params);
    assert!(
        matches!(err_fmt, Err(AggregationError::ManifestError(ref msg)) if msg.contains("Format mismatch")),
        "Format mismatch must fail with ManifestError, got {:?}",
        err_fmt
    );

    // 7. Error Case: Downscale dimension integrity
    let downscale_params = ImageBatchParams {
        image_count: 2,
        width: 32,
        height: 32,
        seed: 0x9876,
        operation: "downscale_half".to_string(),
        start_image_index: 0,
    };
    let mut downscale_manifest = generate_image_batch_manifest(&downscale_params);
    // Downscale must have 16x16, let's inject original 32x32
    downscale_manifest.width = 32;
    let err_downscale = validate_image_batch_manifest(&downscale_manifest, &downscale_params);
    assert!(
        matches!(err_downscale, Err(AggregationError::ManifestError(ref msg)) if msg.contains("dimensions mismatch")),
        "Downscale without halved dimensions must fail, got {:?}",
        err_downscale
    );
}
