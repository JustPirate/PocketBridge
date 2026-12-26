//! Empirical Challenger 2 Stress Test Suite for Milestone 2
//!
//! Deep stress tests covering:
//! 1. Chunk Continuity & Progression (gaps, overlaps, non-zero start, image & data analytics)
//! 2. Parameter Integrity (width, height, seed, operation, filter_min, filter_max)
//! 3. Missing Chunk Detection (start, middle, tail, empty) across all adapters
//! 4. Out-of-Order Completion & Reordering Resilience (randomized chunk completion order)
//! 5. Duplicate Chunk Rejection (same chunk submitted twice)
//! 6. XOR Accumulator & Record Count Invariant Verification (zero pass, all pass, signed bounds)
//! 7. FleetWorkQueue Out-of-Order Multi-Adapter Reassembly (raw stream vs digest fallback)
//! 8. Manifest Error & Count Mismatch Trapping (work_chunks len mismatch, record count discrepancy)

use sha2::{Digest, Sha256};

use pocketbridge_core::adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, ChunkTransformParams,
    DataAnalyticsParams, ImageBatchParams, ADAPTER_ID, DATA_ANALYTICS_ADAPTER_ID,
    IMAGE_BATCH_ADAPTER_ID,
};
use pocketbridge_core::fleet::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, AggregationError, ChunkResult, FleetWorkQueue, WorkChunk,
};

// ============================================================================
// 1. CHUNK CONTINUITY & PROGRESSION STRESS TESTS
// ============================================================================

#[test]
fn challenge_image_batch_chunk_0_non_zero_start_rejected() {
    let p_global = ImageBatchParams {
        image_count: 10,
        width: 32,
        height: 32,
        seed: 0x12345678,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    // Chunk 0 has invalid start_image_index = 1 instead of 0
    let p0_bad = ImageBatchParams {
        image_count: 5,
        start_image_index: 1,
        ..p_global.clone()
    };
    let p1 = ImageBatchParams {
        image_count: 5,
        start_image_index: 6,
        ..p_global.clone()
    };

    let (sha0, _) = execute_image_batch(&p0_bad);
    let (sha1, _) = execute_image_batch(&p1);

    let wc0 = WorkChunk::new(
        0,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p0_bad).unwrap(),
        5,
    );
    let wc1 = WorkChunk::new(
        1,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p1).unwrap(),
        5,
    );

    let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 5);
    let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 5);

    let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
    match err {
        AggregationError::ParameterContinuityViolation {
            chunk_id,
            expected,
            actual,
        } => {
            assert_eq!(chunk_id, 0);
            assert!(expected.contains("0"));
            assert!(actual.contains("1"));
        }
        other => panic!("Expected ParameterContinuityViolation on chunk 0, got {other:?}"),
    }
}

#[test]
fn challenge_data_analytics_chunk_0_non_zero_start_rejected() {
    let p_global = DataAnalyticsParams {
        record_count: 2000,
        seed: 0x99887766,
        filter_min: 0,
        filter_max: 1_000_000_000,
        start_index: 0,
    };
    // Chunk 0 has invalid start_index = 50 instead of 0
    let p0_bad = DataAnalyticsParams {
        record_count: 1000,
        start_index: 50,
        ..p_global.clone()
    };
    let p1 = DataAnalyticsParams {
        record_count: 1000,
        start_index: 1050,
        ..p_global.clone()
    };

    let (sha0, _, _) = execute_analytics(&p0_bad);
    let (sha1, _, _) = execute_analytics(&p1);

    let wc0 = WorkChunk::new(
        0,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p0_bad).unwrap(),
        1000,
    );
    let wc1 = WorkChunk::new(
        1,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p1).unwrap(),
        1000,
    );

    let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
    let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

    let err = aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
    match err {
        AggregationError::ParameterContinuityViolation {
            chunk_id,
            expected,
            actual,
        } => {
            assert_eq!(chunk_id, 0);
            assert!(expected.contains("0"));
            assert!(actual.contains("50"));
        }
        other => panic!("Expected ParameterContinuityViolation on chunk 0, got {other:?}"),
    }
}

// ============================================================================
// 2. PARAMETER INTEGRITY (HEIGHT, SEED, OP, FILTER_MIN)
// ============================================================================

#[test]
fn challenge_image_batch_height_seed_operation_mismatch() {
    let p_global = ImageBatchParams {
        image_count: 4,
        width: 32,
        height: 32,
        seed: 0xFEEDFACE,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };

    // Subtest A: Height mismatch
    {
        let p0 = ImageBatchParams {
            image_count: 2,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1_bad_h = ImageBatchParams {
            image_count: 2,
            start_image_index: 2,
            height: 64,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1_bad_h);
        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            2,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1_bad_h).unwrap(),
            2,
        );
        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 2);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }

    // Subtest B: Seed mismatch
    {
        let p0 = ImageBatchParams {
            image_count: 2,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1_bad_seed = ImageBatchParams {
            image_count: 2,
            start_image_index: 2,
            seed: 0x99999999,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1_bad_seed);
        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            2,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1_bad_seed).unwrap(),
            2,
        );
        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 2);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }

    // Subtest C: Operation mismatch
    {
        let p0 = ImageBatchParams {
            image_count: 2,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1_bad_op = ImageBatchParams {
            image_count: 2,
            start_image_index: 2,
            operation: "box_blur_3x3".to_string(),
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1_bad_op);
        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            2,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1_bad_op).unwrap(),
            2,
        );
        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 2);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }
}

#[test]
fn challenge_data_analytics_seed_and_filter_min_mismatch() {
    let p_global = DataAnalyticsParams {
        record_count: 2000,
        seed: 0x11223344,
        filter_min: 100,
        filter_max: 200_000_000,
        start_index: 0,
    };

    // Subtest A: Seed mismatch
    {
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        let p1_bad_seed = DataAnalyticsParams {
            record_count: 1000,
            start_index: 1000,
            seed: 0x998877,
            ..p_global.clone()
        };

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1_bad_seed);
        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1_bad_seed).unwrap(),
            1000,
        );
        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

        let err =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }

    // Subtest B: filter_min mismatch
    {
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        let p1_bad_min = DataAnalyticsParams {
            record_count: 1000,
            start_index: 1000,
            filter_min: 50,
            ..p_global.clone()
        };

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1_bad_min);
        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1_bad_min).unwrap(),
            1000,
        );
        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

        let err =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }
}

// ============================================================================
// 3. MISSING & DUPLICATE CHUNK DETECTION (DATA ANALYTICS & CHUNK TRANSFORM)
// ============================================================================

#[test]
fn challenge_data_analytics_missing_and_duplicate_chunks() {
    let p_global = DataAnalyticsParams {
        record_count: 3000,
        seed: 0x55667788,
        filter_min: 0,
        filter_max: 500_000_000,
        start_index: 0,
    };

    let p0 = DataAnalyticsParams {
        record_count: 1000,
        start_index: 0,
        ..p_global.clone()
    };
    let p1 = DataAnalyticsParams {
        record_count: 1000,
        start_index: 1000,
        ..p_global.clone()
    };
    let p2 = DataAnalyticsParams {
        record_count: 1000,
        start_index: 2000,
        ..p_global.clone()
    };

    let (sha0, _, _) = execute_analytics(&p0);
    let (sha1, _, _) = execute_analytics(&p1);
    let (sha2, _, _) = execute_analytics(&p2);

    let wc0 = WorkChunk::new(
        0,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p0).unwrap(),
        1000,
    );
    let wc1 = WorkChunk::new(
        1,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p1).unwrap(),
        1000,
    );
    let wc2 = WorkChunk::new(
        2,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p2).unwrap(),
        1000,
    );

    let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
    let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);
    let res2 = ChunkResult::new("j", 2, 1, "w3", &sha2, 5.0, 1000);

    let all_wc = [wc0.clone(), wc1.clone(), wc2.clone()];

    // 1. Missing head chunk 0
    let err = aggregate_data_analytics_results(&[res1.clone(), res2.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 0 }
    ));

    // 2. Missing middle chunk 1
    let err = aggregate_data_analytics_results(&[res0.clone(), res2.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 1 }
    ));

    // 3. Missing tail chunk 2
    let err = aggregate_data_analytics_results(&[res0.clone(), res1.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 2 }
    ));

    // 4. Duplicate chunk
    let err = aggregate_data_analytics_results(
        &[res0.clone(), res1.clone(), res1.clone()],
        &all_wc,
        &p_global,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::DuplicateChunk { chunk_id: 1 }
    ));

    // 5. Empty chunks list
    let err = aggregate_data_analytics_results(&[], &all_wc, &p_global).unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 0 }
    ));
}

#[test]
fn challenge_chunk_transform_missing_and_duplicate_chunks() {
    let p_global = ChunkTransformParams {
        record_count: 3000,
        rounds: 3,
        seed: 0x1234,
    };

    let p0 = ChunkTransformParams {
        record_count: 1000,
        ..p_global.clone()
    };
    let p1 = ChunkTransformParams {
        record_count: 1000,
        ..p_global.clone()
    };
    let p2 = ChunkTransformParams {
        record_count: 1000,
        ..p_global.clone()
    };

    let ref0 = execute_chunk_transform(&p0);
    let ref1 = execute_chunk_transform(&p1);
    let ref2 = execute_chunk_transform(&p2);

    let wc0 = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p0).unwrap(), 1000);
    let wc1 = WorkChunk::new(1, ADAPTER_ID, serde_json::to_value(&p1).unwrap(), 1000);
    let wc2 = WorkChunk::new(2, ADAPTER_ID, serde_json::to_value(&p2).unwrap(), 1000);

    let res0 = ChunkResult::new("j", 0, 1, "w1", &ref0.output_sha256, 5.0, 1000);
    let res1 = ChunkResult::new("j", 1, 1, "w2", &ref1.output_sha256, 5.0, 1000);
    let res2 = ChunkResult::new("j", 2, 1, "w3", &ref2.output_sha256, 5.0, 1000);

    let all_wc = [wc0.clone(), wc1.clone(), wc2.clone()];

    // 1. Missing head chunk 0
    let err = aggregate_chunk_transform_results(&[res1.clone(), res2.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 0 }
    ));

    // 2. Missing middle chunk 1
    let err = aggregate_chunk_transform_results(&[res0.clone(), res2.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 1 }
    ));

    // 3. Missing tail chunk 2
    let err = aggregate_chunk_transform_results(&[res0.clone(), res1.clone()], &all_wc, &p_global)
        .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::MissingChunk { expected: 2 }
    ));

    // 4. Duplicate chunk
    let err = aggregate_chunk_transform_results(
        &[res0.clone(), res1.clone(), res1.clone()],
        &all_wc,
        &p_global,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        AggregationError::DuplicateChunk { chunk_id: 1 }
    ));
}

// ============================================================================
// 4. OUT-OF-ORDER RESILIENCE (ASYNCHRONOUS COMPLETION ORDER)
// ============================================================================

#[test]
fn challenge_out_of_order_chunk_completion_image_batch() {
    let p_global = ImageBatchParams {
        image_count: 8,
        width: 32,
        height: 32,
        seed: 0xCAFE1234,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };

    let (ref_sha, _) = execute_image_batch(&p_global);

    // Split into 4 chunks of 2 images each
    let mut work_chunks = Vec::new();
    let mut results = Vec::new();
    for i in 0..4 {
        let p_chunk = ImageBatchParams {
            image_count: 2,
            start_image_index: i * 2,
            ..p_global.clone()
        };
        let (chunk_sha, _) = execute_image_batch(&p_chunk);
        let wc = WorkChunk::new(
            i,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p_chunk).unwrap(),
            2,
        );
        let res = ChunkResult::new("j", i, 1, format!("w{i}"), &chunk_sha, 5.0, 2);
        work_chunks.push(wc);
        results.push(res);
    }

    // Permute results into completely scrambled order: [3, 0, 2, 1]
    let scrambled_results = vec![
        results[3].clone(),
        results[0].clone(),
        results[2].clone(),
        results[1].clone(),
    ];

    // Permute work chunks order: [2, 1, 3, 0]
    let scrambled_wc = vec![
        work_chunks[2].clone(),
        work_chunks[1].clone(),
        work_chunks[3].clone(),
        work_chunks[0].clone(),
    ];

    // Aggregator MUST sort them into strict sequence and produce identical SHA-256
    let combined_sha = aggregate_image_batch_results(&scrambled_results, &scrambled_wc, &p_global)
        .expect("Out-of-order results must be successfully sorted and aggregated");
    assert_eq!(
        combined_sha, ref_sha,
        "Scrambled order must match single-worker reference bit-for-bit"
    );
}

#[test]
fn challenge_out_of_order_chunk_completion_data_analytics() {
    let p_global = DataAnalyticsParams {
        record_count: 5000,
        seed: 0xDEAD_1234_BEEF_5678,
        filter_min: 100,
        filter_max: 500_000_000_000,
        start_index: 0,
    };

    let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);

    // Split into 5 chunks of 1000 records
    let mut work_chunks = Vec::new();
    let mut results = Vec::new();
    for i in 0..5 {
        let p_chunk = DataAnalyticsParams {
            record_count: 1000,
            start_index: i * 1000,
            ..p_global.clone()
        };
        let (chunk_sha, _, _) = execute_analytics(&p_chunk);
        let wc = WorkChunk::new(
            i as u32,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p_chunk).unwrap(),
            1000,
        );
        let res = ChunkResult::new("j", i as u32, 1, format!("w{i}"), &chunk_sha, 5.0, 1000);
        work_chunks.push(wc);
        results.push(res);
    }

    // Reverse order: [4, 3, 2, 1, 0]
    let reversed_results: Vec<ChunkResult> = results.into_iter().rev().collect();

    let (comb_sha, comb_passed, comb_xor) =
        aggregate_data_analytics_results(&reversed_results, &work_chunks, &p_global)
            .expect("Reversed results must be sorted and aggregated cleanly");

    assert_eq!(comb_sha, ref_sha);
    assert_eq!(comb_passed, ref_passed);
    assert_eq!(comb_xor, ref_xor);
}

// ============================================================================
// 5. XOR ACCUMULATOR & RECORD COUNT INVARIANT VERIFICATION
// ============================================================================

#[test]
fn challenge_data_analytics_filter_extremes_and_xor_invariants() {
    // Case A: Filter range where ZERO records pass
    {
        let p_global = DataAnalyticsParams {
            record_count: 10_000,
            seed: 0xCAFE_BABE,
            filter_min: 10,
            filter_max: 5, // filter_min > filter_max, no records can satisfy
            start_index: 0,
        };

        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);
        assert_eq!(ref_passed, 0);
        assert_eq!(ref_xor, 0);
        // Empty buffer SHA-256
        let empty_hasher = Sha256::new();
        assert_eq!(ref_sha, format!("{:x}", empty_hasher.finalize()));

        // Partition into 3 chunks
        let chunk_sizes = [3000u32, 4000, 3000];
        let mut work_chunks = Vec::new();
        let mut results = Vec::new();
        let mut offset = 0u64;

        for (i, &size) in chunk_sizes.iter().enumerate() {
            let p_chunk = DataAnalyticsParams {
                record_count: size,
                start_index: offset,
                ..p_global.clone()
            };
            let (c_sha, _, _) = execute_analytics(&p_chunk);
            let wc = WorkChunk::new(
                i as u32,
                DATA_ANALYTICS_ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                size as u64,
            );
            let res = ChunkResult::new("j", i as u32, 1, format!("w{i}"), &c_sha, 5.0, size as u64);
            work_chunks.push(wc);
            results.push(res);
            offset += size as u64;
        }

        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&results, &work_chunks, &p_global).unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, 0);
        assert_eq!(agg_xor, 0);
    }

    // Case B: Filter range where ALL records pass (full i64 range)
    {
        let p_global = DataAnalyticsParams {
            record_count: 12_000,
            seed: 0x1234_5678_9ABC_DEF0,
            filter_min: i64::MIN,
            filter_max: i64::MAX,
            start_index: 0,
        };

        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);
        assert_eq!(ref_passed, 12_000);
        assert_ne!(ref_xor, 0);

        // Partition into 4 prime/asymmetric chunks
        let chunk_sizes = [2113u32, 3457, 1999, 4431]; // sum = 12000
        assert_eq!(chunk_sizes.iter().sum::<u32>(), 12_000);

        let mut work_chunks = Vec::new();
        let mut results = Vec::new();
        let mut offset = 0u64;

        for (i, &size) in chunk_sizes.iter().enumerate() {
            let p_chunk = DataAnalyticsParams {
                record_count: size,
                start_index: offset,
                ..p_global.clone()
            };
            let (c_sha, _, _) = execute_analytics(&p_chunk);
            let wc = WorkChunk::new(
                i as u32,
                DATA_ANALYTICS_ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                size as u64,
            );
            let res = ChunkResult::new("j", i as u32, 1, format!("w{i}"), &c_sha, 5.0, size as u64);
            work_chunks.push(wc);
            results.push(res);
            offset += size as u64;
        }

        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&results, &work_chunks, &p_global).unwrap();
        assert_eq!(
            agg_sha, ref_sha,
            "Full-pass SHA must match reference bit-for-bit"
        );
        assert_eq!(
            agg_passed, ref_passed,
            "Full-pass total passed count must match exactly"
        );
        assert_eq!(
            agg_xor, ref_xor,
            "Full-pass total XOR sum must match exactly"
        );
    }
}

// ============================================================================
// 6. FLEET WORK QUEUE OUT-OF-ORDER STREAM REASSEMBLY
// ============================================================================

#[test]
fn challenge_fleet_work_queue_out_of_order_stream_reassembly() {
    let p_global = ImageBatchParams {
        image_count: 6,
        width: 32,
        height: 32,
        seed: 0x77778888,
        operation: "downscale_half".to_string(),
        start_image_index: 0,
    };

    let (ref_sha, _) = execute_image_batch(&p_global);

    let mut queue = FleetWorkQueue::new();
    let mut chunks = Vec::new();

    for i in 0..3 {
        let p_chunk = ImageBatchParams {
            image_count: 2,
            start_image_index: i * 2,
            ..p_global.clone()
        };
        let wc = WorkChunk::new(
            i,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p_chunk).unwrap(),
            2,
        );
        chunks.push((i, p_chunk, wc.clone()));
        queue.push_chunk(wc);
    }

    // Steal all chunks
    let mut leases = Vec::new();
    while let Some((chunk, attempt_id)) = queue.steal_next("worker_1") {
        leases.push((chunk, attempt_id));
    }
    assert_eq!(leases.len(), 3);

    // Complete chunks in out-of-order sequence: 2, 0, 1
    for idx in [2, 0, 1] {
        let (ref chunk, attempt_id) = leases[idx];
        let (_, ref p_chunk, _) = chunks
            .iter()
            .find(|(id, _, _)| *id == chunk.chunk_id)
            .unwrap();
        let (c_sha, _) = execute_image_batch(p_chunk);
        let cr = ChunkResult::new(
            "test_job",
            chunk.chunk_id,
            attempt_id,
            "worker_1",
            &c_sha,
            10.0,
            2,
        );
        assert!(queue.commit_chunk(chunk.chunk_id, attempt_id, cr).is_ok());
    }

    let summary = queue.aggregate_results(50.0);
    assert_eq!(summary.total_chunks, 3);
    assert_eq!(
        summary.combined_sha256, ref_sha,
        "FleetWorkQueue out-of-order reassembly must match reference"
    );
}

#[test]
fn challenge_manifest_total_count_mismatch_trapped() {
    // Image batch count mismatch
    {
        let p_global = ImageBatchParams {
            image_count: 10,
            width: 32,
            height: 32,
            seed: 0x1111,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
        // 2 chunks of 4 images = 8 images, but global expected is 10!
        let p0 = ImageBatchParams {
            image_count: 4,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1 = ImageBatchParams {
            image_count: 4,
            start_image_index: 4,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1);

        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            4,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1).unwrap(),
            4,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 4);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 4);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(
            matches!(err, AggregationError::ManifestError(ref msg) if msg.contains("mismatch"))
        );
    }

    // Data analytics count mismatch
    {
        let p_global = DataAnalyticsParams {
            record_count: 3000,
            seed: 0x2222,
            filter_min: 0,
            filter_max: 1_000_000,
            start_index: 0,
        };
        // 2 chunks of 1000 = 2000, but global expected is 3000!
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        let p1 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 1000,
            ..p_global.clone()
        };

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1);

        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1).unwrap(),
            1000,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

        let err =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(
            matches!(err, AggregationError::ManifestError(ref msg) if msg.contains("mismatch"))
        );
    }
}
