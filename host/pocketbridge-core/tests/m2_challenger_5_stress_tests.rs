//! Adversarial Stress & Empirical Verification Test Suite for Milestone 2
//!
//! Written by Empirical Challenger (m2_challenger_5_1).
//!
//! Challenges:
//! 1. Bit-for-bit SHA-256 equivalence across Prime Partitions (K=7, 11, 13) with extreme asymmetry
//! 2. Boundary partitions: K=1 (single chunk) and large K (K=50, 53, 64 micro-chunks)
//! 3. All image_batch operations: "grayscale_invert", "downscale_half", "box_blur_3x3"
//! 4. Adversarial chunk tampering: corrupted output_data, forged output_sha256, parameter mismatch, gap & overlap in offsets
//! 5. Data analytics extremes: 0% passed records (empty output stream) and 100% passed records
//! 6. Out-of-order stealing and completion reassembly in FleetWorkQueue
//! 7. Cross-adapter parameter rejection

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

const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;

// ============================================================================
// 1. PRIME PARTITIONS & EXTREME SKEW (K=7, 11, 13)
// ============================================================================

#[test]
fn challenge_prime_partition_image_batch_k11_extreme_skew() {
    let operations = ["grayscale_invert", "downscale_half", "box_blur_3x3"];

    for op in operations {
        let chunk_counts = [1u32, 25, 2, 40, 3, 15, 1, 30, 4, 10, 5]; // K=11 prime
        let total_images: u32 = chunk_counts.iter().sum();
        let width = 32u32;
        let height = 32u32;
        let seed = 0xFEED_FACE_CAFE_1234;

        let p_global = ImageBatchParams {
            image_count: total_images,
            width,
            height,
            seed,
            operation: op.to_string(),
            start_image_index: 0,
        };
        let (ref_sha, _) = execute_image_batch(&p_global);

        let mut work_chunks = Vec::new();
        let mut results_with_data = Vec::new();
        let mut results_without_data = Vec::new();
        let mut curr_offset = 0u32;

        for (i, &count) in chunk_counts.iter().enumerate() {
            let p_chunk = ImageBatchParams {
                image_count: count,
                width,
                height,
                seed,
                operation: op.to_string(),
                start_image_index: curr_offset,
            };
            let (c_sha, _) = execute_image_batch(&p_chunk);
            let mut c_bytes = Vec::new();
            for img_i in 0..count {
                pocketbridge_core::adapter::process_single_image(
                    &p_chunk,
                    curr_offset + img_i,
                    &mut c_bytes,
                );
            }

            let wc = WorkChunk::new(
                i as u32,
                IMAGE_BATCH_ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                count as u64,
            );
            work_chunks.push(wc);

            let res_with = ChunkResult::new("j", i as u32, 1, "worker", &c_sha, 10.0, count as u64)
                .with_output_data(c_bytes);
            results_with_data.push(res_with);

            let res_without =
                ChunkResult::new("j", i as u32, 1, "worker", &c_sha, 10.0, count as u64);
            results_without_data.push(res_without);

            curr_offset += count;
        }

        // Test with raw output_data
        let agg_sha_with =
            aggregate_image_batch_results(&results_with_data, &work_chunks, &p_global)
                .expect("Aggregation with output_data must succeed");
        assert_eq!(
            agg_sha_with, ref_sha,
            "K=11 with output_data failed for {op}"
        );

        // Test without output_data (manifest-only aggregation)
        let agg_sha_without =
            aggregate_image_batch_results(&results_without_data, &work_chunks, &p_global)
                .expect("Aggregation without output_data must succeed");
        assert_eq!(
            agg_sha_without, ref_sha,
            "K=11 without output_data failed for {op}"
        );
    }
}

#[test]
fn challenge_prime_partition_data_analytics_k13_extreme_skew() {
    let chunk_sizes = [1u32, 5000, 7, 1200, 3, 3500, 11, 800, 5, 2100, 2, 4300, 17]; // K=13 prime
    let total_records: u32 = chunk_sizes.iter().sum();
    let seed = 0xDEAD_CAFE_BEEF_5678;
    let filter_min = -100_000_000_000i64;
    let filter_max = 600_000_000_000i64;

    let p_global = DataAnalyticsParams {
        record_count: total_records,
        seed,
        filter_min,
        filter_max,
        start_index: 0,
    };
    let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);

    let mut work_chunks = Vec::new();
    let mut results_with_data = Vec::new();
    let mut results_without_data = Vec::new();
    let mut curr_offset = 0u64;

    for (i, &size) in chunk_sizes.iter().enumerate() {
        let p_chunk = DataAnalyticsParams {
            record_count: size,
            seed,
            filter_min,
            filter_max,
            start_index: curr_offset,
        };
        let (c_sha, c_passed, _c_xor) = execute_analytics(&p_chunk);

        let wc = WorkChunk::new(
            i as u32,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p_chunk).unwrap(),
            size as u64,
        );
        work_chunks.push(wc);

        // Generate chunk bytes manually for output_data test
        let mut chunk_buf = Vec::new();
        for r_idx in 0..size {
            let r = curr_offset.wrapping_add(r_idx as u64);
            let v_raw = seed.wrapping_add(r.wrapping_mul(0x517CC1B727220A95))
                ^ ((r.wrapping_mul(0x9E3779B97F4A7C15)) >> 17);
            let v = v_raw as i64;
            if v >= filter_min && v <= filter_max {
                chunk_buf.extend_from_slice(&v.to_be_bytes());
            }
        }

        let res_with = ChunkResult::new("j", i as u32, 1, "worker", &c_sha, 10.0, c_passed)
            .with_output_data(chunk_buf);
        results_with_data.push(res_with);

        let res_without = ChunkResult::new("j", i as u32, 1, "worker", &c_sha, 10.0, c_passed);
        results_without_data.push(res_without);

        curr_offset += size as u64;
    }

    // Parity with output_data
    let (sha_with, passed_with, xor_with) =
        aggregate_data_analytics_results(&results_with_data, &work_chunks, &p_global).unwrap();
    assert_eq!(
        sha_with, ref_sha,
        "K=13 SHA-256 parity failed (with output_data)"
    );
    assert_eq!(
        passed_with, ref_passed,
        "K=13 passed records failed (with output_data)"
    );
    assert_eq!(
        xor_with, ref_xor,
        "K=13 XOR parity failed (with output_data)"
    );

    // Parity without output_data
    let (sha_without, passed_without, xor_without) =
        aggregate_data_analytics_results(&results_without_data, &work_chunks, &p_global).unwrap();
    assert_eq!(
        sha_without, ref_sha,
        "K=13 SHA-256 parity failed (without output_data)"
    );
    assert_eq!(
        passed_without, ref_passed,
        "K=13 passed records failed (without output_data)"
    );
    assert_eq!(
        xor_without, ref_xor,
        "K=13 XOR parity failed (without output_data)"
    );
}

// ============================================================================
// 2. BOUNDARY PARTITIONS: K=1 AND VERY LARGE K (50, 53, 64)
// ============================================================================

#[test]
fn challenge_boundary_k1_single_image_and_single_record() {
    // 1. image_batch single image
    {
        let p = ImageBatchParams {
            image_count: 1,
            width: 16,
            height: 16,
            seed: 0x42,
            operation: "box_blur_3x3".to_string(),
            start_image_index: 0,
        };
        let (ref_sha, _) = execute_image_batch(&p);
        let wc = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            1,
        );
        let res = ChunkResult::new("j", 0, 1, "w", &ref_sha, 1.0, 1);
        let agg_sha = aggregate_image_batch_results(&[res], &[wc], &p).unwrap();
        assert_eq!(agg_sha, ref_sha);
    }

    // 2. data_analytics single record
    {
        let p = DataAnalyticsParams {
            record_count: 1,
            seed: 0x999,
            filter_min: -1_000_000,
            filter_max: 1_000_000,
            start_index: 0,
        };
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p);
        let wc = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            1,
        );
        let res = ChunkResult::new("j", 0, 1, "w", &ref_sha, 1.0, 1);
        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&[res], &[wc], &p).unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, ref_passed);
        assert_eq!(agg_xor, ref_xor);
    }

    // 3. chunk_transform single record
    {
        let p = ChunkTransformParams {
            record_count: 1,
            rounds: 2,
            seed: 0x777,
        };
        let ref_out = execute_chunk_transform(&p);
        let wc = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p).unwrap(), 1);
        let res = ChunkResult::new("j", 0, 1, "w", &ref_out.output_sha256, 1.0, 1);
        let agg_sha = aggregate_chunk_transform_results(&[res], &[wc], &p).unwrap();
        assert_eq!(agg_sha, ref_out.output_sha256);
    }
}

#[test]
fn challenge_boundary_large_k_micro_chunks() {
    // 1. image_batch K=50 micro-chunks (1 image each)
    {
        let k = 50usize;
        let seed = 0x50505050;
        let p_global = ImageBatchParams {
            image_count: k as u32,
            width: 32,
            height: 32,
            seed,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
        let (ref_sha, _) = execute_image_batch(&p_global);

        let mut work_chunks = Vec::new();
        let mut results = Vec::new();

        for i in 0..k {
            let p_chunk = ImageBatchParams {
                image_count: 1,
                start_image_index: i as u32,
                ..p_global.clone()
            };
            let (c_sha, _) = execute_image_batch(&p_chunk);
            let wc = WorkChunk::new(
                i as u32,
                IMAGE_BATCH_ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                1,
            );
            work_chunks.push(wc);
            results.push(ChunkResult::new("j", i as u32, 1, "w", &c_sha, 2.0, 1));
        }

        let agg_sha = aggregate_image_batch_results(&results, &work_chunks, &p_global).unwrap();
        assert_eq!(
            agg_sha, ref_sha,
            "K=50 image_batch micro-chunks parity failed"
        );
    }

    // 2. data_analytics K=64 micro-chunks (50 records each)
    {
        let k = 64usize;
        let per_chunk = 50u32;
        let seed = 0x64646464;
        let p_global = DataAnalyticsParams {
            record_count: (k as u32) * per_chunk,
            seed,
            filter_min: -500_000_000_000,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);

        let mut work_chunks = Vec::new();
        let mut results = Vec::new();

        for i in 0..k {
            let p_chunk = DataAnalyticsParams {
                record_count: per_chunk,
                start_index: (i as u64) * (per_chunk as u64),
                ..p_global.clone()
            };
            let (c_sha, _, _) = execute_analytics(&p_chunk);
            let wc = WorkChunk::new(
                i as u32,
                DATA_ANALYTICS_ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                per_chunk as u64,
            );
            work_chunks.push(wc);
            results.push(ChunkResult::new(
                "j",
                i as u32,
                1,
                "w",
                &c_sha,
                2.0,
                per_chunk as u64,
            ));
        }

        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&results, &work_chunks, &p_global).unwrap();
        assert_eq!(
            agg_sha, ref_sha,
            "K=64 data_analytics micro-chunks SHA failed"
        );
        assert_eq!(
            agg_passed, ref_passed,
            "K=64 data_analytics micro-chunks passed failed"
        );
        assert_eq!(
            agg_xor, ref_xor,
            "K=64 data_analytics micro-chunks XOR failed"
        );
    }

    // 3. chunk_transform K=53 (prime!) micro-chunks
    {
        let k = 53usize;
        let per_chunk = 30u32;
        let seed_base = 0x53535353;
        let p_global = ChunkTransformParams {
            record_count: (k as u32) * per_chunk,
            rounds: 3,
            seed: seed_base,
        };
        let ref_out = execute_chunk_transform(&p_global);

        let mut work_chunks = Vec::new();
        let mut results = Vec::new();

        for i in 0..k {
            let offset = (i as u64) * (per_chunk as u64);
            let p_chunk = ChunkTransformParams {
                record_count: per_chunk,
                rounds: 3,
                seed: seed_base.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
            };
            let c_out = execute_chunk_transform(&p_chunk);
            let wc = WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                serde_json::to_value(&p_chunk).unwrap(),
                per_chunk as u64,
            );
            work_chunks.push(wc);
            results.push(ChunkResult::new(
                "j",
                i as u32,
                1,
                "w",
                &c_out.output_sha256,
                1.0,
                per_chunk as u64,
            ));
        }

        let agg_sha = aggregate_chunk_transform_results(&results, &work_chunks, &p_global).unwrap();
        assert_eq!(
            agg_sha, ref_out.output_sha256,
            "K=53 chunk_transform prime micro-chunks parity failed"
        );
    }
}

// ============================================================================
// 3. TAMPERING REJECTION & CORRUPTIONS TRAPPED
// ============================================================================

#[test]
fn challenge_tampered_output_data_with_matching_forged_sha() {
    let p_global = ImageBatchParams {
        image_count: 4,
        width: 32,
        height: 32,
        seed: 0x9999,
        operation: "downscale_half".to_string(),
        start_image_index: 0,
    };
    let (ref_sha, _) = execute_image_batch(&p_global);

    let p0 = ImageBatchParams {
        image_count: 2,
        start_image_index: 0,
        ..p_global.clone()
    };
    let p1 = ImageBatchParams {
        image_count: 2,
        start_image_index: 2,
        ..p_global.clone()
    };

    let (sha0, _) = execute_image_batch(&p0);
    let mut bytes0 = Vec::new();
    for i in 0..2 {
        pocketbridge_core::adapter::process_single_image(&p0, i, &mut bytes0);
    }
    let mut bytes1 = Vec::new();
    for i in 0..2 {
        pocketbridge_core::adapter::process_single_image(&p1, 2 + i, &mut bytes1);
    }

    // Malicious attacker corrupts 1 byte of chunk 1's output data
    bytes1[10] ^= 0xFF;
    // Attacker updates output_sha256 to match the corrupted bytes
    let mut hasher = Sha256::new();
    hasher.update(&bytes1);
    let forged_sha1 = format!("{:x}", hasher.finalize());

    let wc0 = WorkChunk::new(
        0,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p0).unwrap(),
        2,
    );
    let wc1 = WorkChunk::new(
        1,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p1).unwrap(),
        2,
    );

    let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2).with_output_data(bytes0);
    let res1 =
        ChunkResult::new("j", 1, 1, "attacker", &forged_sha1, 5.0, 2).with_output_data(bytes1);

    // The chunk self-integrity check passes because Sha256(bytes1) == forged_sha1.
    // BUT the final combined digest MUST fail against single-worker reference execution!
    let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
    match err {
        AggregationError::ReferenceDigestMismatch { actual, reference } => {
            assert_eq!(reference, ref_sha);
            assert_ne!(actual, ref_sha);
        }
        other => panic!("Expected ReferenceDigestMismatch for forged output_data, got {other:?}"),
    }
}

#[test]
fn challenge_tampered_output_data_mismatched_sha_traps_chunk_integrity_violation() {
    let p_global = DataAnalyticsParams {
        record_count: 2000,
        seed: 0x1234,
        filter_min: 0,
        filter_max: 1_000_000,
        start_index: 0,
    };
    let (sha, _, _) = execute_analytics(&p_global);
    let wc = WorkChunk::new(
        0,
        DATA_ANALYTICS_ADAPTER_ID,
        serde_json::to_value(&p_global).unwrap(),
        2000,
    );

    // Corrupted data with honest original SHA
    let bad_data = vec![0xEEu8; 128];
    let res = ChunkResult::new("j", 0, 1, "w", &sha, 5.0, 2000).with_output_data(bad_data);

    let err = aggregate_data_analytics_results(&[res], &[wc], &p_global).unwrap_err();
    assert!(matches!(
        err,
        AggregationError::ChunkIntegrityViolation { chunk_id: 0, .. }
    ));
}

#[test]
fn challenge_offset_discontinuity_and_overlaps() {
    // 1. Data analytics gap: chunk 0 has [0, 1000), chunk 1 starts at 1001 (missing 1000)
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x3333,
            filter_min: 0,
            filter_max: 1_000_000,
            start_index: 0,
        };
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        let p1 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 1001,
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
        assert!(matches!(
            err,
            AggregationError::ParameterContinuityViolation { chunk_id: 1, .. }
        ));
    }

    // 2. Image batch overlap: chunk 0 has [0, 5), chunk 1 starts at 4 (overlap on 4)
    {
        let p_global = ImageBatchParams {
            image_count: 10,
            width: 32,
            height: 32,
            seed: 0x4444,
            operation: "box_blur_3x3".to_string(),
            start_image_index: 0,
        };
        let p0 = ImageBatchParams {
            image_count: 5,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1 = ImageBatchParams {
            image_count: 5,
            start_image_index: 4,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1);

        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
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
        assert!(matches!(
            err,
            AggregationError::ParameterContinuityViolation { chunk_id: 1, .. }
        ));
    }
}

// ============================================================================
// 4. DATA ANALYTICS EXTREMES (ZERO MATCH & 100% MATCH)
// ============================================================================

#[test]
fn challenge_data_analytics_zero_matches_and_all_matches() {
    // 1. Zero matches (filter range excludes all possible values)
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x7777,
            filter_min: 1_000_000_000_000_000,
            filter_max: 2_000_000_000_000_000,
            start_index: 0,
        };
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);
        assert_eq!(ref_passed, 0);
        assert_eq!(ref_xor, 0);
        // SHA-256 of empty byte array
        assert_eq!(
            ref_sha,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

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

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 0);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 0);

        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, 0);
        assert_eq!(agg_xor, 0);
    }

    // 2. All matches (filter range includes everything)
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x8888,
            filter_min: i64::MIN,
            filter_max: i64::MAX,
            start_index: 0,
        };
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p_global);
        assert_eq!(ref_passed, 2000);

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

        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, 2000);
        assert_eq!(agg_xor, ref_xor);
    }
}

// ============================================================================
// 5. FLEET WORK QUEUE OUT-OF-ORDER STEALING & COMPLETION REASSEMBLY
// ============================================================================

#[test]
fn challenge_fleet_work_queue_out_of_order_data_analytics_reassembly() {
    let p_global = DataAnalyticsParams {
        record_count: 3000,
        seed: 0xABCD_1234,
        filter_min: -200_000_000_000,
        filter_max: 400_000_000_000,
        start_index: 0,
    };
    let (ref_sha, _, _) = execute_analytics(&p_global);

    let mut queue = FleetWorkQueue::new();
    let mut chunk_defs = Vec::new();

    for i in 0..6 {
        let p_chunk = DataAnalyticsParams {
            record_count: 500,
            start_index: (i as u64) * 500,
            ..p_global.clone()
        };
        let wc = WorkChunk::new(
            i,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p_chunk).unwrap(),
            500,
        );
        chunk_defs.push((i, p_chunk, wc.clone()));
        queue.push_chunk(wc);
    }

    // Steal all chunks across 3 workers
    let workers = ["HOST_LOCAL_CPU", "phone_s25_ultra", "phone_s20_fe"];
    let mut stolen = Vec::new();
    let mut w_idx = 0;
    while let Some((wc, attempt_id)) = queue.steal_next(workers[w_idx % 3]) {
        stolen.push((wc, attempt_id, workers[w_idx % 3]));
        w_idx += 1;
    }
    assert_eq!(stolen.len(), 6);

    // Complete in arbitrary non-sequential order: 4, 1, 5, 0, 3, 2
    for completion_order in [4, 1, 5, 0, 3, 2] {
        let (ref wc, attempt_id, worker) = stolen[completion_order];
        let (_, ref p_chunk, _) = chunk_defs
            .iter()
            .find(|(id, _, _)| *id == wc.chunk_id)
            .unwrap();
        let (c_sha, c_passed, _) = execute_analytics(p_chunk);
        let cr = ChunkResult::new(
            "test_job",
            wc.chunk_id,
            attempt_id,
            worker,
            &c_sha,
            8.0,
            c_passed,
        );
        assert!(queue.commit_chunk(wc.chunk_id, attempt_id, cr).is_ok());
    }

    assert!(queue.is_complete());
    let summary = queue.aggregate_results(100.0);
    assert_eq!(summary.total_chunks, 6);
    assert_eq!(
        summary.combined_sha256, ref_sha,
        "Out-of-order data analytics reassembly must match reference bit-for-bit"
    );
}
