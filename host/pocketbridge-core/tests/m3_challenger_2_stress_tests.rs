//! Empirical Challenger 2 Stress Test Suite for Milestone 3
//!
//! Deep empirical stress tests covering:
//! 1. `partition_workload_chunks` edge cases:
//!    - Single chunk K=1 (N=1 and large N) across all 3 adapters.
//!    - Small workload N=1, N=K boundary cases.
//!    - Prime chunk counts (K=7, 11, 13, 23, 29, 31) and K=24.
//!    - Mathematical invariants: sum(sizes) == N, max(size) - min(size) <= 1, contiguous offsets.
//!    - Parameter continuity and progression (seed linear PRNG, start_image_index, start_index).
//!    - Full round-trip bit-for-bit SHA-256 parity against single-worker reference execution.
//!    - Error cases: K=0, N=0, K > N, unknown adapter, malformed parameters.
//! 2. Real-time EMA throughput statistics (`WorkerThroughputStats`):
//!    - Relative speed accuracy under multi-worker simulated runs (Fast, Medium, Slow).
//!    - Step response and smooth convergence across rate transitions (speed-up, slow-down).
//!    - Extreme duration handling: 0.0ms clamping (no division by zero / NaN / Inf), microsecond, and large durations.
//!    - Three-node distributed execution: real-time EMA metrics populated in `FleetExecutionSummary`.
//! 3. Opportunistic work-stealing and straggler mitigation:
//!    - Speed hierarchy gating (fast worker can steal, slow worker cannot steal from fast).
//!    - Late result supersession idempotence on speculative steals.
//!    - Speculatively stolen chunk cannot be stolen twice.

mod common;

use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocketbridge_core::adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, AdapterRegistry,
    ChunkTransformParams, DataAnalyticsParams, ImageBatchParams, ADAPTER_ID,
    DATA_ANALYTICS_ADAPTER_ID, IMAGE_BATCH_ADAPTER_ID,
};
use pocketbridge_core::fleet::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, partition_workload_chunks, ChunkResult, CommitError,
    FleetCoordinator, FleetManager, FleetWorkQueue, PartitionError, WorkChunk,
    WorkerThroughputStats, DEFAULT_HOST_SERIAL, PRNG_MULTIPLIER,
};
use tokio::sync::Mutex;

// ============================================================================
// 1. PARTITION WORKLOAD CHUNKS EDGE CASES & INVARIANTS
// ============================================================================

#[test]
fn challenge_partition_edge_k1_n1_all_adapters() {
    let registry = AdapterRegistry::with_all_standard();

    // 1a. chunk_transform.v1: N=1, K=1
    let ct_params = ChunkTransformParams {
        record_count: 1,
        rounds: 8,
        seed: 0xABCD_1234,
    };
    let ct_val = serde_json::to_value(&ct_params).unwrap();
    let chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, 1).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].chunk_id, 0);
    assert_eq!(chunks[0].records_count, 1);
    let p0: ChunkTransformParams = serde_json::from_value(chunks[0].parameters.clone()).unwrap();
    assert_eq!(p0.record_count, 1);
    assert_eq!(p0.seed, 0xABCD_1234);
    assert_eq!(p0.rounds, 8);

    let out = registry
        .execute_local(ADAPTER_ID, &chunks[0].parameters)
        .unwrap();
    let res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker1".to_string(),
        output_sha256: out.output_sha256.clone(),
        duration_ms: out.duration_ms,
        records_processed: 1,
        attempt_id: 1,
        job_id: "job-1".to_string(),
        output_data: None,
        metadata: out.metadata,
    };
    let agg = aggregate_chunk_transform_results(&[res], &chunks, &ct_params).unwrap();
    let ref_out = execute_chunk_transform(&ct_params);
    assert_eq!(agg, ref_out.output_sha256);

    // 1b. image_batch.v1: N=1, K=1
    let img_params = ImageBatchParams {
        image_count: 1,
        width: 32,
        height: 32,
        seed: 0x5555_6666,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    let img_val = serde_json::to_value(&img_params).unwrap();
    let chunks = partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &img_val, 1).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].records_count, 1);
    let ip0: ImageBatchParams = serde_json::from_value(chunks[0].parameters.clone()).unwrap();
    assert_eq!(ip0.start_image_index, 0);
    assert_eq!(ip0.image_count, 1);

    let out = registry
        .execute_local(IMAGE_BATCH_ADAPTER_ID, &chunks[0].parameters)
        .unwrap();
    let res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker1".to_string(),
        output_sha256: out.output_sha256.clone(),
        duration_ms: out.duration_ms,
        records_processed: 1,
        attempt_id: 1,
        job_id: "job-1".to_string(),
        output_data: None,
        metadata: out.metadata,
    };
    let agg = aggregate_image_batch_results(&[res], &chunks, &img_params).unwrap();
    let (ref_sha, _) = execute_image_batch(&img_params);
    assert_eq!(agg, ref_sha);

    // Also test non-zero start offset progression for image_batch.v1
    let img_nonzero = ImageBatchParams {
        start_image_index: 42,
        ..img_params.clone()
    };
    let chunks_nz = partition_workload_chunks(
        IMAGE_BATCH_ADAPTER_ID,
        &serde_json::to_value(&img_nonzero).unwrap(),
        1,
    )
    .unwrap();
    let ip_nz: ImageBatchParams = serde_json::from_value(chunks_nz[0].parameters.clone()).unwrap();
    assert_eq!(ip_nz.start_image_index, 42);

    // 1c. data_analytics.v1: N=1, K=1
    let da_params = DataAnalyticsParams {
        record_count: 1,
        seed: 0x7777_8888,
        filter_min: 0,
        filter_max: 1000,
        start_index: 0,
    };
    let da_val = serde_json::to_value(&da_params).unwrap();
    let chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_val, 1).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].records_count, 1);
    let dp0: DataAnalyticsParams = serde_json::from_value(chunks[0].parameters.clone()).unwrap();
    assert_eq!(dp0.start_index, 0);
    assert_eq!(dp0.record_count, 1);

    let out = registry
        .execute_local(DATA_ANALYTICS_ADAPTER_ID, &chunks[0].parameters)
        .unwrap();
    let res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker1".to_string(),
        output_sha256: out.output_sha256.clone(),
        duration_ms: out.duration_ms,
        records_processed: 1,
        attempt_id: 1,
        job_id: "job-1".to_string(),
        output_data: None,
        metadata: out.metadata,
    };
    let (agg, p, x) = aggregate_data_analytics_results(&[res], &chunks, &da_params).unwrap();
    let (ref_sha, ref_p, ref_x) = execute_analytics(&da_params);
    assert_eq!(agg, ref_sha);
    assert_eq!(p, ref_p);
    assert_eq!(x, ref_x);

    // Also test non-zero start offset progression for data_analytics.v1
    let da_nonzero = DataAnalyticsParams {
        start_index: 999,
        ..da_params.clone()
    };
    let da_chunks_nz = partition_workload_chunks(
        DATA_ANALYTICS_ADAPTER_ID,
        &serde_json::to_value(&da_nonzero).unwrap(),
        1,
    )
    .unwrap();
    let dp_nz: DataAnalyticsParams =
        serde_json::from_value(da_chunks_nz[0].parameters.clone()).unwrap();
    assert_eq!(dp_nz.start_index, 999);
}

#[test]
fn challenge_partition_edge_k1_large_n() {
    let ct_params = ChunkTransformParams {
        record_count: 20_000,
        rounds: 5,
        seed: 0xDEAD_BEEF,
    };
    let ct_val = serde_json::to_value(&ct_params).unwrap();
    let chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, 1).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].records_count, 20_000);
    let p: ChunkTransformParams = serde_json::from_value(chunks[0].parameters.clone()).unwrap();
    assert_eq!(p.record_count, 20_000);
    assert_eq!(p.seed, 0xDEAD_BEEF);
}

#[test]
fn challenge_partition_edge_n_equals_k() {
    let test_ks = [1, 2, 7, 13, 24];
    for &k in &test_ks {
        let da_params = DataAnalyticsParams {
            record_count: k as u32,
            seed: 0x1234_5678,
            filter_min: 10,
            filter_max: 90,
            start_index: 100,
        };
        let da_val = serde_json::to_value(&da_params).unwrap();
        let chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_val, k).unwrap();
        assert_eq!(chunks.len(), k);

        let sum: u64 = chunks.iter().map(|c| c.records_count).sum();
        assert_eq!(sum, k as u64);

        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(c.records_count, 1, "Each chunk must have exactly size 1");
            assert_eq!(c.chunk_id, i as u32);
            let p: DataAnalyticsParams = serde_json::from_value(c.parameters.clone()).unwrap();
            assert_eq!(p.record_count, 1);
            assert_eq!(p.start_index, 100 + i as u64);
        }
    }
}

#[test]
fn challenge_partition_prime_and_composite_k_invariants() {
    // Prime K: 7, 11, 13, 23, 29, 31; Composite: 24
    let k_values = [7, 11, 13, 23, 24, 29, 31];
    let n_values = [
        37u64, // prime N
        100, 101, // prime N
        240, 1_000, 1_001, 10_007, // prime N
        50_000,
    ];

    for &k in &k_values {
        for &n in &n_values {
            if (k as u64) > n {
                continue;
            }

            let params = ChunkTransformParams {
                record_count: n as u32,
                rounds: 4,
                seed: 0x9876_5432,
            };
            let val = serde_json::to_value(&params).unwrap();
            let chunks = partition_workload_chunks(ADAPTER_ID, &val, k)
                .unwrap_or_else(|e| panic!("Failed partitioning N={n}, K={k}: {e}"));

            assert_eq!(chunks.len(), k, "Expected exactly {k} chunks");

            let sum: u64 = chunks.iter().map(|c| c.records_count).sum();
            assert_eq!(sum, n, "Sum of chunk sizes must equal N={n} (K={k})");

            let max_s = chunks.iter().map(|c| c.records_count).max().unwrap();
            let min_s = chunks.iter().map(|c| c.records_count).min().unwrap();
            assert!(
                max_s - min_s <= 1,
                "Fairness invariant violated: max({max_s}) - min({min_s}) > 1 for N={n}, K={k}"
            );

            // Remainder distribution check
            let base = n / (k as u64);
            let rem = n % (k as u64);

            let mut running_offset = 0u64;
            for (i, c) in chunks.iter().enumerate() {
                assert_eq!(c.chunk_id, i as u32);
                let expected_size = if (i as u64) < rem { base + 1 } else { base };
                assert_eq!(c.records_count, expected_size);

                let p: ChunkTransformParams = serde_json::from_value(c.parameters.clone()).unwrap();
                assert_eq!(p.record_count, expected_size as u32);
                let expected_seed =
                    0x9876_5432u64.wrapping_add(running_offset.wrapping_mul(PRNG_MULTIPLIER));
                assert_eq!(p.seed, expected_seed);

                running_offset += c.records_count;
            }
            assert_eq!(running_offset, n);
        }
    }
}

#[test]
fn challenge_partition_prime_k_full_roundtrip_parity_all_adapters() {
    let registry = AdapterRegistry::with_all_standard();

    // 1. chunk_transform.v1 with prime K=13, N=1001
    let ct_global = ChunkTransformParams {
        record_count: 1001,
        rounds: 6,
        seed: 0xCAFE_1234,
    };
    let ct_val = serde_json::to_value(&ct_global).unwrap();
    let chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, 13).unwrap();
    assert_eq!(chunks.len(), 13);
    let mut results = Vec::new();
    for c in &chunks {
        let out = registry
            .execute_local(&c.adapter_id, &c.parameters)
            .unwrap();
        results.push(ChunkResult {
            chunk_id: c.chunk_id,
            worker_serial: "w1".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: c.records_count,
            attempt_id: 1,
            job_id: "ct-prime-13".to_string(),
            output_data: None,
            metadata: out.metadata,
        });
    }
    let agg_sha = aggregate_chunk_transform_results(&results, &chunks, &ct_global).unwrap();
    let ref_out = execute_chunk_transform(&ct_global);
    assert_eq!(
        agg_sha, ref_out.output_sha256,
        "chunk_transform prime K=13 bit-for-bit parity mismatch"
    );

    // 2. image_batch.v1 with prime K=7, N=35
    let img_global = ImageBatchParams {
        image_count: 35,
        width: 32,
        height: 32,
        seed: 0x9999_AAAA,
        operation: "box_blur_3x3".to_string(),
        start_image_index: 0,
    };
    let img_val = serde_json::to_value(&img_global).unwrap();
    let chunks = partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &img_val, 7).unwrap();
    assert_eq!(chunks.len(), 7);
    let mut results = Vec::new();
    for c in &chunks {
        let out = registry
            .execute_local(&c.adapter_id, &c.parameters)
            .unwrap();
        results.push(ChunkResult {
            chunk_id: c.chunk_id,
            worker_serial: "w1".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: c.records_count,
            attempt_id: 1,
            job_id: "img-prime-7".to_string(),
            output_data: None,
            metadata: out.metadata,
        });
    }
    let agg_sha = aggregate_image_batch_results(&results, &chunks, &img_global).unwrap();
    let (ref_sha, _) = execute_image_batch(&img_global);
    assert_eq!(
        agg_sha, ref_sha,
        "image_batch prime K=7 bit-for-bit parity mismatch"
    );

    // 3. data_analytics.v1 with prime K=11, N=550
    let da_global = DataAnalyticsParams {
        record_count: 550,
        seed: 0x1111_2222,
        filter_min: 50,
        filter_max: 950,
        start_index: 0,
    };
    let da_val = serde_json::to_value(&da_global).unwrap();
    let chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_val, 11).unwrap();
    assert_eq!(chunks.len(), 11);
    let mut results = Vec::new();
    for c in &chunks {
        let out = registry
            .execute_local(&c.adapter_id, &c.parameters)
            .unwrap();
        results.push(ChunkResult {
            chunk_id: c.chunk_id,
            worker_serial: "w1".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: c.records_count,
            attempt_id: 1,
            job_id: "da-prime-11".to_string(),
            output_data: None,
            metadata: out.metadata,
        });
    }
    let (agg_sha, passed, xor) =
        aggregate_data_analytics_results(&results, &chunks, &da_global).unwrap();
    let (ref_sha, ref_p, ref_x) = execute_analytics(&da_global);
    assert_eq!(passed, ref_p);
    assert_eq!(xor, ref_x);
    assert_eq!(
        agg_sha, ref_sha,
        "data_analytics prime K=11 bit-for-bit parity mismatch"
    );
}

#[test]
fn challenge_partition_error_handling_matrix() {
    let valid_ct = serde_json::to_value(ChunkTransformParams {
        record_count: 10,
        rounds: 5,
        seed: 12345,
    })
    .unwrap();

    // 1. K = 0 error
    assert_eq!(
        partition_workload_chunks(ADAPTER_ID, &valid_ct, 0).unwrap_err(),
        PartitionError::ZeroChunkCount
    );

    // 2. N = 0 error across all adapters
    let zero_ct = serde_json::json!({ "record_count": 0, "rounds": 5, "seed": 123 });
    assert_eq!(
        partition_workload_chunks(ADAPTER_ID, &zero_ct, 4).unwrap_err(),
        PartitionError::ZeroWorkloadSize { total_items: 0 }
    );
    let zero_img = serde_json::json!({
        "image_count": 0,
        "width": 32,
        "height": 32,
        "seed": 1,
        "operation": "box_blur_3x3",
        "start_image_index": 0
    });
    assert_eq!(
        partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &zero_img, 4).unwrap_err(),
        PartitionError::ZeroWorkloadSize { total_items: 0 }
    );
    let zero_da = serde_json::json!({
        "record_count": 0,
        "seed": 1,
        "filter_min": 0,
        "filter_max": 100,
        "start_index": 0
    });
    assert_eq!(
        partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &zero_da, 4).unwrap_err(),
        PartitionError::ZeroWorkloadSize { total_items: 0 }
    );

    // 3. K > N error
    let k_gt_n = partition_workload_chunks(ADAPTER_ID, &valid_ct, 11).unwrap_err();
    assert_eq!(
        k_gt_n,
        PartitionError::ChunkCountExceedsWorkload {
            requested: 11,
            available: 10
        }
    );
    let k100_n1 = partition_workload_chunks(
        ADAPTER_ID,
        &serde_json::json!({"record_count": 1, "rounds": 1, "seed": 1}),
        100,
    )
    .unwrap_err();
    assert_eq!(
        k100_n1,
        PartitionError::ChunkCountExceedsWorkload {
            requested: 100,
            available: 1
        }
    );

    // 4. Unknown adapter strings
    for bad_adapter in &[
        "",
        "unknown",
        "chunk_transform.v2",
        "image_batch.v0",
        "llm_split",
    ] {
        assert_eq!(
            partition_workload_chunks(bad_adapter, &valid_ct, 2).unwrap_err(),
            PartitionError::UnknownAdapter(bad_adapter.to_string())
        );
    }

    // 5. Malformed parameter JSON
    let bad_json_cases = vec![
        serde_json::json!({}),
        serde_json::json!("a raw string"),
        serde_json::json!(true),
        serde_json::json!([1, 2]), // missing 3rd field
        serde_json::Value::Null,
        serde_json::json!({ "record_count": "string_not_int" }),
        serde_json::json!({ "record_count": -5 }),
    ];
    for bad_params in bad_json_cases {
        let err = partition_workload_chunks(ADAPTER_ID, &bad_params, 2).unwrap_err();
        assert!(
            matches!(err, PartitionError::InvalidParameters { .. }),
            "Expected InvalidParameters for {:?}",
            bad_params
        );
    }

    // Serde positional sequence: [1, 2, 3] parses as record_count=1, rounds=2, seed=3.
    // Partitioning with K=2 then fails with ChunkCountExceedsWorkload(requested=2, available=1).
    let tuple_err =
        partition_workload_chunks(ADAPTER_ID, &serde_json::json!([1, 2, 3]), 2).unwrap_err();
    assert_eq!(
        tuple_err,
        PartitionError::ChunkCountExceedsWorkload {
            requested: 2,
            available: 1
        }
    );
}

// ============================================================================
// 2. REAL-TIME EMA THROUGHPUT METRICS STRESS TESTS
// ============================================================================

#[test]
fn challenge_ema_multi_worker_relative_speed_accuracy() {
    // Worker 1 (Fast): 10ms per chunk (nominal ~100 chunks/sec)
    // Worker 2 (Medium): 40ms per chunk (nominal ~25 chunks/sec)
    // Worker 3 (Slow): 100ms per chunk (nominal ~10 chunks/sec)
    let mut stats_fast = WorkerThroughputStats::new("worker_fast");
    let mut stats_med = WorkerThroughputStats::new("worker_medium");
    let mut stats_slow = WorkerThroughputStats::new("worker_slow");

    let alpha = 0.3;
    for _ in 0..25 {
        stats_fast.update(10.0, 1000, 8000, alpha);
        stats_med.update(40.0, 1000, 8000, alpha);
        stats_slow.update(100.0, 1000, 8000, alpha);
    }

    assert_eq!(stats_fast.completed_chunks, 25);
    assert_eq!(stats_med.completed_chunks, 25);
    assert_eq!(stats_slow.completed_chunks, 25);

    // Theoretical chunks/sec:
    // Fast: 100.0 chunks/sec
    // Med: 25.0 chunks/sec
    // Slow: 10.0 chunks/sec
    assert!(
        (stats_fast.ema_chunks_per_sec - 100.0).abs() < 1.0,
        "Fast worker EMA chunks/sec should be ~100, got {}",
        stats_fast.ema_chunks_per_sec
    );
    assert!(
        (stats_med.ema_chunks_per_sec - 25.0).abs() < 0.5,
        "Med worker EMA chunks/sec should be ~25, got {}",
        stats_med.ema_chunks_per_sec
    );
    assert!(
        (stats_slow.ema_chunks_per_sec - 10.0).abs() < 0.2,
        "Slow worker EMA chunks/sec should be ~10, got {}",
        stats_slow.ema_chunks_per_sec
    );

    // Verify relative speed ratios:
    // Fast / Med should be ~4.0
    let ratio_fast_med = stats_fast.ema_chunks_per_sec / stats_med.ema_chunks_per_sec;
    assert!(
        (ratio_fast_med - 4.0).abs() < 0.1,
        "Fast/Med ratio should be ~4.0, got {ratio_fast_med}"
    );

    // Med / Slow should be ~2.5
    let ratio_med_slow = stats_med.ema_chunks_per_sec / stats_slow.ema_chunks_per_sec;
    assert!(
        (ratio_med_slow - 2.5).abs() < 0.1,
        "Med/Slow ratio should be ~2.5, got {ratio_med_slow}"
    );

    // Fast / Slow should be ~10.0
    let ratio_fast_slow = stats_fast.ema_chunks_per_sec / stats_slow.ema_chunks_per_sec;
    assert!(
        (ratio_fast_slow - 10.0).abs() < 0.2,
        "Fast/Slow ratio should be ~10.0, got {ratio_fast_slow}"
    );
}

#[test]
fn challenge_ema_step_response_and_smooth_convergence() {
    let mut stats = WorkerThroughputStats::new("phone_throttled");
    let alpha = 0.3;

    // Phase 1: Throttled at 200ms per chunk (5 chunks/sec) for 15 chunks
    for _ in 0..15 {
        stats.update(200.0, 500, 4000, alpha);
    }
    assert!((stats.ema_chunks_per_sec - 5.0).abs() < 0.1);
    assert!((stats.ema_duration_ms - 200.0).abs() < 0.5);

    // Phase 2: Burst speedup to 20ms per chunk (50 chunks/sec)
    // Verify each update increases ema_chunks_per_sec monotonically towards 50
    let mut prev_rate = stats.ema_chunks_per_sec;
    for _ in 0..15 {
        stats.update(20.0, 500, 4000, alpha);
        assert!(
            stats.ema_chunks_per_sec > prev_rate,
            "EMA rate must increase monotonically during speedup phase"
        );
        prev_rate = stats.ema_chunks_per_sec;
    }
    // After 15 steps of alpha=0.3, residual is (1 - 0.3)^15 = 0.0047, so rate should be > 49.5
    assert!(
        stats.ema_chunks_per_sec > 49.0,
        "EMA rate should have converged close to 50 chunks/sec, got {}",
        stats.ema_chunks_per_sec
    );

    // Phase 3: Deceleration back to 200ms
    prev_rate = stats.ema_chunks_per_sec;
    for _ in 0..15 {
        stats.update(200.0, 500, 4000, alpha);
        assert!(
            stats.ema_chunks_per_sec < prev_rate,
            "EMA rate must decrease monotonically during slowdown phase"
        );
        prev_rate = stats.ema_chunks_per_sec;
    }
    assert!(
        stats.ema_chunks_per_sec < 6.0,
        "EMA rate should have decayed back towards 5 chunks/sec, got {}",
        stats.ema_chunks_per_sec
    );
}

#[test]
fn challenge_ema_zero_and_extreme_duration_resilience() {
    let mut stats = WorkerThroughputStats::new("extreme_worker");
    let alpha = 0.3;

    // 1. Duration = 0.0 ms: should clamp duration_sec to 0.0001 (10,000 chunks/sec) without NaN or Inf
    stats.update(0.0, 100, 800, alpha);
    assert!(!stats.ema_chunks_per_sec.is_nan());
    assert!(!stats.ema_chunks_per_sec.is_infinite());
    assert!((stats.ema_chunks_per_sec - 10_000.0).abs() < 1e-3);
    assert_eq!(stats.completed_chunks, 1);

    // 2. Microsecond duration: 0.01 ms
    stats.update(0.01, 100, 800, alpha);
    assert!(!stats.ema_chunks_per_sec.is_nan());
    assert!(!stats.ema_chunks_per_sec.is_infinite());
    assert!(stats.ema_chunks_per_sec > 0.0);

    // 3. Huge duration: 1,000,000 ms (1,000 seconds)
    stats.update(1_000_000.0, 100, 800, alpha);
    assert!(!stats.ema_chunks_per_sec.is_nan());
    assert!(!stats.ema_chunks_per_sec.is_infinite());
    assert!(stats.ema_chunks_per_sec > 0.0);

    // 4. Zero records and zero bytes
    let mut stats_zero = WorkerThroughputStats::new("zero_work");
    stats_zero.update(100.0, 0, 0, alpha);
    assert_eq!(stats_zero.total_records, 0);
    assert_eq!(stats_zero.ema_records_per_sec, 0.0);
    assert_eq!(stats_zero.ema_bytes_per_sec, 0.0);
    assert!((stats_zero.ema_chunks_per_sec - 10.0).abs() < 1e-4);

    // 5. Massive records (10^9)
    let mut stats_huge = WorkerThroughputStats::new("huge_records");
    stats_huge.update(100.0, 1_000_000_000, 8_000_000_000, alpha);
    assert!(!stats_huge.ema_records_per_sec.is_nan());
    assert!(!stats_huge.ema_records_per_sec.is_infinite());
    assert_eq!(stats_huge.total_records, 1_000_000_000);
}

#[tokio::test]
async fn challenge_fleet_three_node_real_time_ema_proportionality() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_s25, _) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard_s20, _) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);
    fleet.add_node("s25_ultra_emp".to_string(), guard_s25.local_port);
    fleet.add_node("s20_fe_emp".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 24_000,
        rounds: 10,
        seed: 0xDEAD_CAFE,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 24).unwrap();

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        for wc in &work_chunks {
            q.push_chunk(wc.clone());
        }
    }

    let summary =
        FleetCoordinator::execute_distributed_with_host(&mut fleet, queue, true, |_d, _t, _m| {})
            .await
            .expect("Distributed execution should succeed");

    // All three nodes must be present in worker_stats
    assert!(summary.worker_stats.contains_key(DEFAULT_HOST_SERIAL));
    assert!(summary.worker_stats.contains_key("s25_ultra_emp"));
    assert!(summary.worker_stats.contains_key("s20_fe_emp"));

    let host_stats = &summary.worker_stats[DEFAULT_HOST_SERIAL];
    let s25_stats = &summary.worker_stats["s25_ultra_emp"];
    let s20_stats = &summary.worker_stats["s20_fe_emp"];

    println!(
        "Challenger EMA verification: Host={:.2} chunks/s, S25={:.2} chunks/s, S20={:.2} chunks/s",
        host_stats.ema_chunks_per_sec, s25_stats.ema_chunks_per_sec, s20_stats.ema_chunks_per_sec
    );

    // Host CPU (in-process, 0ms delay) must have higher completion rate than S25 Ultra (8ms)
    assert!(
        host_stats.ema_chunks_per_sec > s25_stats.ema_chunks_per_sec,
        "Host CPU throughput ({:.2}) must exceed S25 Ultra ({:.2})",
        host_stats.ema_chunks_per_sec,
        s25_stats.ema_chunks_per_sec
    );

    // S25 Ultra (8ms delay) must have higher completion rate than S20 FE (35ms delay)
    assert!(
        s25_stats.ema_chunks_per_sec > s20_stats.ema_chunks_per_sec,
        "S25 Ultra throughput ({:.2}) must exceed S20 FE ({:.2})",
        s25_stats.ema_chunks_per_sec,
        s20_stats.ema_chunks_per_sec
    );

    // Verify SHA-256 bit-for-bit parity against reference execution
    let ref_out = execute_chunk_transform(&global_params);
    let agg =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .unwrap();
    assert_eq!(agg, ref_out.output_sha256);
}

// ============================================================================
// 3. WORK-STEALING, STRAGGLER MITIGATION & SUPERSESSION STRESS TESTS
// ============================================================================

#[test]
fn challenge_straggler_stealing_speed_hierarchy_enforcement() {
    let mut queue = FleetWorkQueue::new();
    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    );

    // Seed worker stats:
    // Fast worker: 100 chunks/sec
    // Slow worker: 10 chunks/sec
    // We simulate commits on dummy chunks to populate stats in queue
    {
        // worker_fast committed some chunk in 10ms
        let mut f_stats = WorkerThroughputStats::new("worker_fast");
        f_stats.update(10.0, 1000, 8000, 0.3);
        // worker_slow committed some chunk in 100ms
        let mut s_stats = WorkerThroughputStats::new("worker_slow");
        s_stats.update(100.0, 1000, 8000, 0.3);

        // Commit probe chunk 99 for fast
        let probe_chunk_99 = WorkChunk::new(
            99,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 1000 }),
            1000,
        );
        queue.push_chunk(probe_chunk_99);
        let (_, att) = queue.steal_next("worker_fast").unwrap();
        let res = ChunkResult {
            chunk_id: 99,
            worker_serial: "worker_fast".to_string(),
            output_sha256: format!("{:x}", Sha256::digest(b"chunk_99_output")),
            duration_ms: 10.0,
            records_processed: 1000,
            attempt_id: att,
            job_id: "j".to_string(),
            output_data: None,
            metadata: None,
        };
        queue.commit_chunk(99, att, res).unwrap();

        // Commit chunk 98 for slow
        let probe_chunk_98 = WorkChunk::new(
            98,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 1000 }),
            1000,
        );
        queue.push_chunk(probe_chunk_98);
        let (_, att) = queue.steal_next("worker_slow").unwrap();
        let res = ChunkResult {
            chunk_id: 98,
            worker_serial: "worker_slow".to_string(),
            output_sha256: format!("{:x}", Sha256::digest(b"chunk_98_output")),
            duration_ms: 100.0,
            records_processed: 1000,
            attempt_id: att,
            job_id: "j".to_string(),
            output_data: None,
            metadata: None,
        };
        queue.commit_chunk(98, att, res).unwrap();
    }

    // Now chunk 0 is pushed and stolen by worker_slow
    queue.push_chunk(chunk);
    let (chunk0, attempt1) = queue.steal_next("worker_slow").unwrap();
    assert_eq!(chunk0.chunk_id, 0);
    assert_eq!(attempt1, 1);

    // Advance simulated time by 250ms (exceeds straggler_tail_threshold=100ms and 2x holder_ema=200ms)
    let future = Instant::now() + Duration::from_millis(250);

    // 1. Slow worker tries to steal chunk 0 from itself: must return None
    assert_eq!(queue.find_straggler_chunk("worker_slow", future), None);

    // 2. Another slow worker (rate 10 chunks/sec) tries to steal: must return None (not 1.5x faster)
    assert_eq!(queue.find_straggler_chunk("worker_slow_2", future), None);

    // 3. Fast worker (rate 100 chunks/sec > 1.5 * 10 = 15 chunks/sec) tries to steal: must succeed!
    assert_eq!(queue.find_straggler_chunk("worker_fast", future), Some(0));

    // 4. Host CPU worker (DEFAULT_HOST_SERIAL): always eligible to steal straggler!
    assert_eq!(
        queue.find_straggler_chunk(DEFAULT_HOST_SERIAL, future),
        Some(0)
    );
}

#[test]
fn challenge_speculative_stealing_superseded_attempt_idempotence() {
    let mut queue = FleetWorkQueue::new();
    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 500 }),
        500,
    );
    queue.push_chunk(chunk);

    // Attempt 1: slow worker steals chunk 0
    let (_, attempt_1) = queue.steal_next("worker_slow").unwrap();
    assert_eq!(attempt_1, 1);

    // Time advances past straggler tail threshold (150ms)
    // Fast host CPU steals chunk 0 opportunistically as attempt 2
    let future = Instant::now() + Duration::from_millis(150);
    assert_eq!(
        queue.find_straggler_chunk(DEFAULT_HOST_SERIAL, future),
        Some(0)
    );

    // Host steals next
    // Note: pending queue is empty, so steal_next activates find_straggler_chunk
    // But steal_next uses Instant::now() internally, so let's sleep 105ms
    std::thread::sleep(Duration::from_millis(105));
    let (stolen, attempt_2) = queue.steal_next(DEFAULT_HOST_SERIAL).unwrap();
    assert_eq!(stolen.chunk_id, 0);
    assert_eq!(attempt_2, 2);

    let host_hash = format!("{:x}", Sha256::digest(b"host_sha256_result_bytes"));
    let slow_hash = format!("{:x}", Sha256::digest(b"slow_sha256_result_bytes"));

    // Fast host commits attempt 2
    let host_res = ChunkResult {
        chunk_id: 0,
        worker_serial: DEFAULT_HOST_SERIAL.to_string(),
        output_sha256: host_hash.clone(),
        duration_ms: 2.0,
        records_processed: 500,
        attempt_id: 2,
        job_id: "test-superseded".to_string(),
        output_data: None,
        metadata: None,
    };
    assert!(queue.commit_chunk(0, 2, host_res).is_ok());
    assert_eq!(queue.completed_count(), 1);

    // Now slow worker tries to commit late result for attempt 1
    let slow_res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_slow".to_string(),
        output_sha256: slow_hash,
        duration_ms: 200.0,
        records_processed: 500,
        attempt_id: 1, // outdated!
        job_id: "test-superseded".to_string(),
        output_data: None,
        metadata: None,
    };
    let err = queue.commit_chunk(0, 1, slow_res).unwrap_err();
    assert_eq!(
        err,
        CommitError::SupersededAttempt {
            active: 2,
            received: 1
        },
        "Outdated attempt on already committed chunk must return SupersededAttempt"
    );

    // Completed state remains unchanged with Host CPU result
    assert_eq!(queue.completed_count(), 1);
    let summary = queue.aggregate_results(10.0);
    let completed_chunks = &summary.chunk_details;
    assert_eq!(completed_chunks.len(), 1);
    assert_eq!(completed_chunks[0].worker_serial, DEFAULT_HOST_SERIAL);
    assert_eq!(completed_chunks[0].output_sha256, host_hash);
}

#[test]
fn challenge_double_speculative_stealing_prevention() {
    let mut queue = FleetWorkQueue::new();
    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 500 }),
        500,
    );
    queue.push_chunk(chunk);

    // Attempt 1: slow worker steals chunk 0
    let _ = queue.steal_next("worker_slow").unwrap();

    std::thread::sleep(Duration::from_millis(105));

    // Fast worker 1 speculatively steals chunk 0 (attempt 2)
    let (_, att2) = queue.steal_next(DEFAULT_HOST_SERIAL).unwrap();
    assert_eq!(att2, 2);

    // Fast worker 2 tries to steal chunk 0 again: must return None because it's already speculatively stolen!
    let next_steal = queue.steal_next("worker_fast_2");
    assert_eq!(
        next_steal, None,
        "Chunk cannot be speculatively stolen more than once"
    );
}
