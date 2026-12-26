//! Adversarial Stress & Empirical Challenger Tests for Milestone 2 Iteration 2 Remediation
//!
//! Written by Empirical Challenger (m2_challenger_iter2_1).
//!
//! Objectives:
//! 1. Adversarially challenge chunk integrity verification in `FleetWorkQueue::aggregate_results`:
//!    confirm that corrupted/forged `output_sha256` (when `output_data` is None or Some) CANNOT pass silently
//!    and always invalidates `combined_sha256` across all adapters (`chunk_transform.v1`, `image_batch.v1`, `data_analytics.v1`).
//! 2. Adversarially stress large offset execution (`start_image_index >= 12_000_000`) in `image_batch.rs`:
//!    test threshold boundaries (11_963_698), large offsets, near-u32::MAX wrapping offsets (u32::MAX - 5 with image_count = 10),
//!    and all 3 image operations (`grayscale_invert`, `downscale_half`, `box_blur_3x3`).
//! 3. Verify standalone aggregators return explicit `AggregationError::ChunkIntegrityViolation` when `output_sha256` is tampered.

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
// 1. FLEET WORK QUEUE: CORRUPTED OUTPUT_SHA256 DETECTION ACROSS ALL ADAPTERS
// ============================================================================

#[test]
fn test_adversarial_chunk_transform_corrupted_sha_cannot_pass_silently() {
    let p_global = ChunkTransformParams {
        record_count: 3000,
        rounds: 4,
        seed: 0xDEADBEEFCAFE,
    };
    let ref_summary = execute_chunk_transform(&p_global);

    let p0 = ChunkTransformParams {
        record_count: 1000,
        rounds: p_global.rounds,
        seed: p_global.seed,
    };
    let p1 = ChunkTransformParams {
        record_count: 1000,
        rounds: p_global.rounds,
        seed: p_global
            .seed
            .wrapping_add(1000u64.wrapping_mul(PRNG_MULTIPLIER)),
    };
    let p2 = ChunkTransformParams {
        record_count: 1000,
        rounds: p_global.rounds,
        seed: p_global
            .seed
            .wrapping_add(2000u64.wrapping_mul(PRNG_MULTIPLIER)),
    };

    let out0 = execute_chunk_transform(&p0);
    let out1 = execute_chunk_transform(&p1);
    let out2 = execute_chunk_transform(&p2);

    let wc0 = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p0).unwrap(), 1000);
    let wc1 = WorkChunk::new(1, ADAPTER_ID, serde_json::to_value(&p1).unwrap(), 1000);
    let wc2 = WorkChunk::new(2, ADAPTER_ID, serde_json::to_value(&p2).unwrap(), 1000);

    // Baseline: Honest queue matches reference execution
    {
        let mut q = FleetWorkQueue::with_job_id("job-ct-baseline");
        q.push_chunk(wc0.clone());
        q.push_chunk(wc1.clone());
        q.push_chunk(wc2.clone());

        let (c0, a0) = q.steal_next("worker1").unwrap();
        q.commit_chunk(
            c0.chunk_id,
            a0,
            ChunkResult::new(
                "job-ct-baseline",
                0,
                a0,
                "worker1",
                &out0.output_sha256,
                5.0,
                1000,
            ),
        )
        .unwrap();

        let (c1, a1) = q.steal_next("worker2").unwrap();
        q.commit_chunk(
            c1.chunk_id,
            a1,
            ChunkResult::new(
                "job-ct-baseline",
                1,
                a1,
                "worker2",
                &out1.output_sha256,
                5.0,
                1000,
            ),
        )
        .unwrap();

        let (c2, a2) = q.steal_next("worker3").unwrap();
        q.commit_chunk(
            c2.chunk_id,
            a2,
            ChunkResult::new(
                "job-ct-baseline",
                2,
                a2,
                "worker3",
                &out2.output_sha256,
                5.0,
                1000,
            ),
        )
        .unwrap();

        let summary = q.aggregate_results(10.0);
        assert_eq!(
            summary.combined_sha256, ref_summary.output_sha256,
            "Honest queue must produce bit-for-bit reference digest"
        );
    }

    // Adversarial: Test corruption at every chunk position (first, middle, last)
    let corrupted_hashes = [
        "0000000000000000000000000000000000000000000000000000000000000000",
        "deadbeefcafebabe0123456789abcdef0123456789abcdef0123456789abcdef",
        "invalid_hex_string_with_garbage_characters_should_still_corrupt_stream",
        "",
    ];

    for bad_sha in corrupted_hashes {
        for corrupt_pos in 0..3 {
            let mut q = FleetWorkQueue::with_job_id("job-ct-corrupt");
            q.push_chunk(wc0.clone());
            q.push_chunk(wc1.clone());
            q.push_chunk(wc2.clone());

            let sha0 = if corrupt_pos == 0 {
                bad_sha
            } else {
                &out0.output_sha256
            };
            let sha1 = if corrupt_pos == 1 {
                bad_sha
            } else {
                &out1.output_sha256
            };
            let sha2 = if corrupt_pos == 2 {
                bad_sha
            } else {
                &out2.output_sha256
            };

            let (c0, a0) = q.steal_next("w1").unwrap();
            q.commit_chunk(
                c0.chunk_id,
                a0,
                ChunkResult::new("job-ct-corrupt", 0, a0, "w1", sha0, 5.0, 1000),
            )
            .unwrap();

            let (c1, a1) = q.steal_next("w2").unwrap();
            q.commit_chunk(
                c1.chunk_id,
                a1,
                ChunkResult::new("job-ct-corrupt", 1, a1, "w2", sha1, 5.0, 1000),
            )
            .unwrap();

            let (c2, a2) = q.steal_next("w3").unwrap();
            q.commit_chunk(
                c2.chunk_id,
                a2,
                ChunkResult::new("job-ct-corrupt", 2, a2, "w3", sha2, 5.0, 1000),
            )
            .unwrap();

            let summary = q.aggregate_results(10.0);
            assert_ne!(
                summary.combined_sha256, ref_summary.output_sha256,
                "Corrupted output_sha256 at chunk {corrupt_pos} must NOT match reference digest"
            );
        }
    }
}

#[test]
fn test_adversarial_image_batch_corrupted_sha_cannot_pass_silently() {
    let p_global = ImageBatchParams {
        image_count: 6,
        width: 16,
        height: 16,
        seed: 0x8888_9999,
        operation: "grayscale_invert".to_string(),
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
    let p2 = ImageBatchParams {
        image_count: 2,
        start_image_index: 4,
        ..p_global.clone()
    };

    let (sha0, _) = execute_image_batch(&p0);
    let (sha1, _) = execute_image_batch(&p1);
    let (sha2, _) = execute_image_batch(&p2);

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
    let wc2 = WorkChunk::new(
        2,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p2).unwrap(),
        2,
    );

    // Honest queue baseline
    {
        let mut q = FleetWorkQueue::with_job_id("job-ib-honest");
        q.push_chunk(wc0.clone());
        q.push_chunk(wc1.clone());
        q.push_chunk(wc2.clone());

        let (c0, a0) = q.steal_next("w1").unwrap();
        q.commit_chunk(
            c0.chunk_id,
            a0,
            ChunkResult::new("job-ib-honest", 0, a0, "w1", &sha0, 5.0, 2),
        )
        .unwrap();
        let (c1, a1) = q.steal_next("w2").unwrap();
        q.commit_chunk(
            c1.chunk_id,
            a1,
            ChunkResult::new("job-ib-honest", 1, a1, "w2", &sha1, 5.0, 2),
        )
        .unwrap();
        let (c2, a2) = q.steal_next("w3").unwrap();
        q.commit_chunk(
            c2.chunk_id,
            a2,
            ChunkResult::new("job-ib-honest", 2, a2, "w3", &sha2, 5.0, 2),
        )
        .unwrap();

        let summary = q.aggregate_results(10.0);
        assert_eq!(
            summary.combined_sha256, ref_sha,
            "Honest queue must match image batch reference digest"
        );
    }

    // Adversarial: Tamper chunk 1 output_sha256
    {
        let mut q = FleetWorkQueue::with_job_id("job-ib-tampered");
        q.push_chunk(wc0.clone());
        q.push_chunk(wc1.clone());
        q.push_chunk(wc2.clone());

        let (c0, a0) = q.steal_next("w1").unwrap();
        q.commit_chunk(
            c0.chunk_id,
            a0,
            ChunkResult::new("job-ib-tampered", 0, a0, "w1", &sha0, 5.0, 2),
        )
        .unwrap();
        let (c1, a1) = q.steal_next("attacker").unwrap();
        q.commit_chunk(
            c1.chunk_id,
            a1,
            ChunkResult::new(
                "job-ib-tampered",
                1,
                a1,
                "attacker",
                "forged_sha_value_image_batch",
                5.0,
                2,
            ),
        )
        .unwrap();
        let (c2, a2) = q.steal_next("w3").unwrap();
        q.commit_chunk(
            c2.chunk_id,
            a2,
            ChunkResult::new("job-ib-tampered", 2, a2, "w3", &sha2, 5.0, 2),
        )
        .unwrap();

        let summary = q.aggregate_results(10.0);
        assert_ne!(
            summary.combined_sha256, ref_sha,
            "Tampered image batch output_sha256 must corrupt combined_sha256"
        );
    }
}

#[test]
fn test_adversarial_data_analytics_corrupted_sha_cannot_pass_silently() {
    let p_global = DataAnalyticsParams {
        record_count: 3000,
        seed: 0x4321_1234,
        filter_min: 0,
        filter_max: 500_000_000_000,
        start_index: 0,
    };
    let (ref_sha, _, _) = execute_analytics(&p_global);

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

    // Honest queue baseline
    {
        let mut q = FleetWorkQueue::with_job_id("job-da-honest");
        q.push_chunk(wc0.clone());
        q.push_chunk(wc1.clone());
        q.push_chunk(wc2.clone());

        let (c0, a0) = q.steal_next("w1").unwrap();
        q.commit_chunk(
            c0.chunk_id,
            a0,
            ChunkResult::new("job-da-honest", 0, a0, "w1", &sha0, 5.0, 1000),
        )
        .unwrap();
        let (c1, a1) = q.steal_next("w2").unwrap();
        q.commit_chunk(
            c1.chunk_id,
            a1,
            ChunkResult::new("job-da-honest", 1, a1, "w2", &sha1, 5.0, 1000),
        )
        .unwrap();
        let (c2, a2) = q.steal_next("w3").unwrap();
        q.commit_chunk(
            c2.chunk_id,
            a2,
            ChunkResult::new("job-da-honest", 2, a2, "w3", &sha2, 5.0, 1000),
        )
        .unwrap();

        let summary = q.aggregate_results(10.0);
        assert_eq!(
            summary.combined_sha256, ref_sha,
            "Honest queue must match data analytics reference digest"
        );
    }

    // Adversarial: Tamper chunk 2 output_sha256
    {
        let mut q = FleetWorkQueue::with_job_id("job-da-tampered");
        q.push_chunk(wc0.clone());
        q.push_chunk(wc1.clone());
        q.push_chunk(wc2.clone());

        let (c0, a0) = q.steal_next("w1").unwrap();
        q.commit_chunk(
            c0.chunk_id,
            a0,
            ChunkResult::new("job-da-tampered", 0, a0, "w1", &sha0, 5.0, 1000),
        )
        .unwrap();
        let (c1, a1) = q.steal_next("w2").unwrap();
        q.commit_chunk(
            c1.chunk_id,
            a1,
            ChunkResult::new("job-da-tampered", 1, a1, "w2", &sha1, 5.0, 1000),
        )
        .unwrap();
        let (c2, a2) = q.steal_next("attacker").unwrap();
        q.commit_chunk(
            c2.chunk_id,
            a2,
            ChunkResult::new(
                "job-da-tampered",
                2,
                a2,
                "attacker",
                "corrupted_analytics_sha",
                5.0,
                1000,
            ),
        )
        .unwrap();

        let summary = q.aggregate_results(10.0);
        assert_ne!(
            summary.combined_sha256, ref_sha,
            "Tampered data analytics output_sha256 must corrupt combined_sha256"
        );
    }
}

#[test]
fn test_adversarial_chunk_with_payload_data_sha_mismatch() {
    // When output_data is Some(bytes), if output_sha256 does NOT match hash(bytes),
    // aggregate_results must invalidate combined_sha256.
    let p = ImageBatchParams {
        image_count: 2,
        width: 16,
        height: 16,
        seed: 0x9999,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    let (sha_honest, _) = execute_image_batch(&p);
    let wc0 = WorkChunk::new(
        0,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p).unwrap(),
        2,
    );

    let mut q = FleetWorkQueue::with_job_id("job-payload-mismatch");
    q.push_chunk(wc0);

    let (c0, a0) = q.steal_next("w1").unwrap();
    let mut res = ChunkResult::new(
        "job-payload-mismatch",
        0,
        a0,
        "w1",
        "forged_sha_but_honest_data",
        5.0,
        2,
    );
    // Provide actual honest bytes, but dishonest output_sha256
    let mut buf = Vec::new();
    pocketbridge_core::adapter::process_single_image(&p, 0, &mut buf);
    pocketbridge_core::adapter::process_single_image(&p, 1, &mut buf);
    res.output_data = Some(buf);

    q.commit_chunk(c0.chunk_id, a0, res).unwrap();

    let summary = q.aggregate_results(5.0);
    assert_ne!(
        summary.combined_sha256, sha_honest,
        "Mismatch between output_data and output_sha256 must invalidate combined_sha256"
    );
}

// ============================================================================
// 2. LARGE OFFSET EXECUTION IN IMAGE BATCH (start_image_index >= 12_000_000)
// ============================================================================

#[test]
fn test_large_offset_multiplication_threshold_boundaries() {
    // The arithmetic overflow in process_single_image occurred when:
    // img_idx * 359 >= 2^32 => img_idx >= 4_294_967_296 / 359 = 11_963_697.2
    // Threshold is 11_963_698.
    let boundary_offsets = [
        11_963_696,
        11_963_697,
        11_963_698, // Exact overflow threshold in 32-bit math
        11_963_699,
        12_000_000, // Remediation target
        12_500_000,
        50_000_000,
        100_000_000,
        1_000_000_000,
    ];

    let operations = ["grayscale_invert", "downscale_half", "box_blur_3x3"];

    for op in operations {
        for &offset in &boundary_offsets {
            let params = ImageBatchParams {
                image_count: 2,
                width: 16,
                height: 16,
                seed: 0xCAFEBABE,
                operation: op.to_string(),
                start_image_index: offset,
            };

            // execute_image_batch runs multi-threaded locally
            let (sha, bytes) = execute_image_batch(&params);
            assert!(
                !sha.is_empty(),
                "Large offset {offset} (op: {op}) must produce non-empty digest"
            );
            assert!(
                bytes > 0,
                "Large offset {offset} (op: {op}) must process bytes"
            );
        }
    }
}

#[test]
fn test_large_offset_near_u32_max_wrapping() {
    // Stress test extreme boundary: start_image_index near u32::MAX
    // img_idx.wrapping_add(i) wraps past 0.
    let params = ImageBatchParams {
        image_count: 10,
        width: 16,
        height: 16,
        seed: 0x1234_5678,
        operation: "grayscale_invert".to_string(),
        start_image_index: u32::MAX - 4, // indices wrap: MAX-4, MAX-3, MAX-2, MAX-1, MAX, 0, 1, 2, 3, 4
    };

    let (sha, bytes) = execute_image_batch(&params);
    assert!(
        !sha.is_empty(),
        "Near u32::MAX wrapping must produce valid digest without panic"
    );
    assert_eq!(bytes, 10 * 16 * 16 * 3);
}

#[test]
fn test_image_batch_mathematical_period_256_consistency() {
    // In process_single_image, the raw pixel formula modulo 256 has period 256:
    // raw_pixels[idx] = (((x * 131) ^ (y * 197) ^ img_idx.wrapping_mul(283) ^ seed) % 256) as u8
    // Since 256 = 2^8, (A ^ B) % 256 == (A % 256) ^ (B % 256), and (img_idx * 283) % 256 == ((img_idx % 256) * 27) % 256.
    // Therefore, any offset congruent modulo 256 MUST produce identical digests.
    // 12_000_000 % 256 == 0.
    let p_zero = ImageBatchParams {
        image_count: 2,
        width: 16,
        height: 16,
        seed: 0xABCD_EF01,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    let (sha_zero, _) = execute_image_batch(&p_zero);

    let p_12m = ImageBatchParams {
        start_image_index: 12_000_000,
        ..p_zero.clone()
    };
    let (sha_12m, _) = execute_image_batch(&p_12m);

    let p_256 = ImageBatchParams {
        start_image_index: 256,
        ..p_zero.clone()
    };
    let (sha_256, _) = execute_image_batch(&p_256);

    assert_eq!(
        sha_zero, sha_12m,
        "Offset 0 and 12_000_000 (both multiples of 256) must be identical"
    );
    assert_eq!(
        sha_zero, sha_256,
        "Offset 0 and 256 must be identical due to mod 256 periodicity"
    );

    // Non-congruent offset (e.g., 12_000_001) MUST differ
    let p_12m_plus_1 = ImageBatchParams {
        start_image_index: 12_000_001,
        ..p_zero.clone()
    };
    let (sha_diff, _) = execute_image_batch(&p_12m_plus_1);
    assert_ne!(
        sha_zero, sha_diff,
        "Non-congruent offset must produce different digest"
    );
}

// ============================================================================
// 3. STANDALONE AGGREGATORS ADVERSARIAL INTEGRITY VERIFICATION
// ============================================================================

#[test]
fn test_standalone_aggregators_reject_corrupted_chunk_sha() {
    // 1. aggregate_image_batch_results
    {
        let p_global = ImageBatchParams {
            image_count: 4,
            width: 16,
            height: 16,
            seed: 0x5555,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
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
        let (_sha1, _) = execute_image_batch(&p1);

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

        let cr0 = ChunkResult::new("j", 0, 1u64, "w1", &sha0, 5.0, 2);
        let cr1_corrupt = ChunkResult::new("j", 1, 1u64, "attacker", "corrupted_chunk_sha", 5.0, 2);

        let res = aggregate_image_batch_results(&[cr0, cr1_corrupt], &[wc0, wc1], &p_global);
        match res {
            Err(AggregationError::ChunkIntegrityViolation {
                chunk_id, expected, ..
            }) => {
                assert_eq!(chunk_id, 1);
                assert_eq!(expected, "corrupted_chunk_sha");
            }
            other => panic!("Expected ChunkIntegrityViolation, got {other:?}"),
        }
    }

    // 2. aggregate_data_analytics_results
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x7777,
            filter_min: 0,
            filter_max: 500_000_000_000,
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

        let (sha0, _, _) = execute_analytics(&p0);
        let (_sha1, _, _) = execute_analytics(&p1);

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

        let cr0 = ChunkResult::new("j", 0, 1u64, "w1", &sha0, 5.0, 1000);
        let cr1_corrupt =
            ChunkResult::new("j", 1, 1u64, "attacker", "bad_analytics_sha", 5.0, 1000);

        let res = aggregate_data_analytics_results(&[cr0, cr1_corrupt], &[wc0, wc1], &p_global);
        match res {
            Err(AggregationError::ChunkIntegrityViolation {
                chunk_id, expected, ..
            }) => {
                assert_eq!(chunk_id, 1);
                assert_eq!(expected, "bad_analytics_sha");
            }
            other => panic!("Expected ChunkIntegrityViolation, got {other:?}"),
        }
    }

    // 3. aggregate_chunk_transform_results
    {
        let p_global = ChunkTransformParams {
            record_count: 2000,
            rounds: 4,
            seed: 0x1234,
        };
        let p0 = ChunkTransformParams {
            record_count: 1000,
            rounds: 4,
            seed: 0x1234,
        };
        let p1 = ChunkTransformParams {
            record_count: 1000,
            rounds: 4,
            seed: 0x1234u64.wrapping_add(1000u64.wrapping_mul(PRNG_MULTIPLIER)),
        };

        let out0 = execute_chunk_transform(&p0);
        let _out1 = execute_chunk_transform(&p1);

        let wc0 = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p0).unwrap(), 1000);
        let wc1 = WorkChunk::new(1, ADAPTER_ID, serde_json::to_value(&p1).unwrap(), 1000);

        let cr0 = ChunkResult::new("j", 0, 1u64, "w1", &out0.output_sha256, 5.0, 1000);
        let cr1_corrupt = ChunkResult::new("j", 1, 1u64, "attacker", "bad_ct_sha", 5.0, 1000);

        let res = aggregate_chunk_transform_results(&[cr0, cr1_corrupt], &[wc0, wc1], &p_global);
        match res {
            Err(AggregationError::ChunkIntegrityViolation {
                chunk_id, expected, ..
            }) => {
                assert_eq!(chunk_id, 1);
                assert_eq!(expected, "bad_ct_sha");
            }
            other => panic!("Expected ChunkIntegrityViolation, got {other:?}"),
        }
    }
}
