use std::sync::Arc;
use std::time::{Duration, Instant};

use pocketbridge_core::adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, AdapterRegistry,
    ChunkTransformParams, DataAnalyticsParams, ImageBatchParams, ADAPTER_ID,
    DATA_ANALYTICS_ADAPTER_ID, IMAGE_BATCH_ADAPTER_ID,
};
use pocketbridge_core::fleet::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, partition_workload_chunks, ChunkResult, FleetCoordinator,
    FleetManager, FleetWorkQueue, LoadBalancingConfig, PartitionError, QueueConfig, WorkChunk,
    WorkerThroughputStats, DEFAULT_HOST_SERIAL, PRNG_MULTIPLIER,
};
use tokio::sync::Mutex;

mod common;

// ============================================================================
// TEST 1: MATHEMATICAL PARTITION INVARIANTS AND ERROR HANDLING
// ============================================================================

#[tokio::test]
async fn test_partition_mathematical_invariants_and_error_handling() {
    // 1. Invariant testing across various (N, K) pairs
    let test_cases = vec![
        (100u64, 24usize),
        (25, 6),
        (17, 3),
        (1000, 1),
        (7, 7),
        (13, 4),
        (50000, 24),
    ];

    for (total_n, chunk_k) in test_cases {
        let params = serde_json::to_value(ChunkTransformParams {
            record_count: total_n as u32,
            rounds: 10,
            seed: 0x1234_5678,
        })
        .unwrap();

        let chunks = partition_workload_chunks(ADAPTER_ID, &params, chunk_k)
            .expect("Partition should succeed for valid inputs");

        assert_eq!(chunks.len(), chunk_k);

        let sum_records: u64 = chunks.iter().map(|c| c.records_count).sum();
        assert_eq!(
            sum_records, total_n,
            "Sum of chunk records must equal total workload records"
        );

        let max_size = chunks.iter().map(|c| c.records_count).max().unwrap();
        let min_size = chunks.iter().map(|c| c.records_count).min().unwrap();
        assert!(
            max_size - min_size <= 1,
            "Max chunk size - min chunk size must be <= 1 for fair distribution"
        );

        let base_size = total_n / (chunk_k as u64);
        let remainder = total_n % (chunk_k as u64);

        for (i, chunk) in chunks.iter().enumerate() {
            let expected_size = if (i as u64) < remainder {
                base_size + 1
            } else {
                base_size
            };
            assert_eq!(
                chunk.records_count, expected_size,
                "Chunk {i} has unexpected size"
            );
        }
    }

    // 2. Exact Contiguous Offsets for all 3 adapters
    // 2a. chunk_transform.v1
    let ct_params = serde_json::to_value(ChunkTransformParams {
        record_count: 25,
        rounds: 10,
        seed: 0x1000,
    })
    .unwrap();
    let ct_chunks = partition_workload_chunks(ADAPTER_ID, &ct_params, 4).unwrap();
    let mut expected_offset = 0u64;
    for chunk in ct_chunks {
        let p: ChunkTransformParams = serde_json::from_value(chunk.parameters).unwrap();
        let expected_seed = 0x1000u64.wrapping_add(expected_offset.wrapping_mul(PRNG_MULTIPLIER));
        assert_eq!(p.seed, expected_seed);
        expected_offset += chunk.records_count;
    }

    // 2b. image_batch.v1
    let img_params = serde_json::to_value(ImageBatchParams {
        image_count: 50,
        width: 128,
        height: 128,
        seed: 0x2000,
        operation: "box_blur_3x3".to_string(),
        start_image_index: 10,
    })
    .unwrap();
    let img_chunks = partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &img_params, 6).unwrap();
    let mut expected_img_start = 10u32;
    for chunk in img_chunks {
        let p: ImageBatchParams = serde_json::from_value(chunk.parameters).unwrap();
        assert_eq!(p.start_image_index, expected_img_start);
        assert_eq!(p.operation, "box_blur_3x3");
        assert_eq!(p.seed, 0x2000);
        expected_img_start += chunk.records_count as u32;
    }

    // 2c. data_analytics.v1
    let da_params = serde_json::to_value(DataAnalyticsParams {
        record_count: 100,
        seed: 0x3000,
        filter_min: 10,
        filter_max: 90,
        start_index: 500,
    })
    .unwrap();
    let da_chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_params, 5).unwrap();
    let mut expected_da_start = 500u64;
    for chunk in da_chunks {
        let p: DataAnalyticsParams = serde_json::from_value(chunk.parameters).unwrap();
        assert_eq!(p.start_index, expected_da_start);
        assert_eq!(p.seed, 0x3000);
        assert_eq!(p.filter_min, 10);
        assert_eq!(p.filter_max, 90);
        expected_da_start += chunk.records_count;
    }

    // 3. Error Handling
    // K = 0
    let err_k0 = partition_workload_chunks(ADAPTER_ID, &ct_params, 0);
    assert_eq!(err_k0.unwrap_err(), PartitionError::ZeroChunkCount);

    // N = 0
    let zero_n_params = serde_json::to_value(ChunkTransformParams {
        record_count: 0,
        rounds: 10,
        seed: 0x1000,
    })
    .unwrap();
    let err_n0 = partition_workload_chunks(ADAPTER_ID, &zero_n_params, 4);
    assert_eq!(
        err_n0.unwrap_err(),
        PartitionError::ZeroWorkloadSize { total_items: 0 }
    );

    // K > N
    let small_n_params = serde_json::to_value(ChunkTransformParams {
        record_count: 5,
        rounds: 10,
        seed: 0x1000,
    })
    .unwrap();
    let err_k_gt_n = partition_workload_chunks(ADAPTER_ID, &small_n_params, 10);
    assert_eq!(
        err_k_gt_n.unwrap_err(),
        PartitionError::ChunkCountExceedsWorkload {
            requested: 10,
            available: 5
        }
    );

    // Unknown adapter
    let err_unknown = partition_workload_chunks("unsupported_adapter.v99", &ct_params, 4);
    assert_eq!(
        err_unknown.unwrap_err(),
        PartitionError::UnknownAdapter("unsupported_adapter.v99".to_string())
    );

    // Malformed JSON parameters
    let malformed_params = serde_json::json!({ "record_count": "not_an_integer" });
    let err_malformed = partition_workload_chunks(ADAPTER_ID, &malformed_params, 4);
    assert!(matches!(
        err_malformed.unwrap_err(),
        PartitionError::InvalidParameters { .. }
    ));
}

// ============================================================================
// TEST 2: 24 MICRO-CHUNKS ROUND-TRIP STREAM PARITY (ALL 3 ADAPTERS)
// ============================================================================

#[tokio::test]
async fn test_twenty_four_micro_chunks_stream_parity_all_adapters() {
    let registry = AdapterRegistry::with_all_standard();

    // 1. chunk_transform.v1
    let ct_global = ChunkTransformParams {
        record_count: 24_000,
        rounds: 10,
        seed: 0x1234_5678,
    };
    let ct_val = serde_json::to_value(&ct_global).unwrap();
    let ct_work_chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, 24).unwrap();
    assert_eq!(ct_work_chunks.len(), 24);

    let mut ct_results = Vec::new();
    for wc in &ct_work_chunks {
        let out = registry
            .execute_local(&wc.adapter_id, &wc.parameters)
            .unwrap();
        let chunk_res = ChunkResult {
            chunk_id: wc.chunk_id,
            worker_serial: "local_test_worker".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: wc.records_count,
            attempt_id: 1,
            job_id: "test-ct-24".to_string(),
            output_data: None,
            metadata: out.metadata,
        };
        ct_results.push(chunk_res);
    }
    let ct_agg_sha =
        aggregate_chunk_transform_results(&ct_results, &ct_work_chunks, &ct_global).unwrap();
    let ct_ref_out = execute_chunk_transform(&ct_global);
    assert_eq!(
        ct_agg_sha, ct_ref_out.output_sha256,
        "chunk_transform 24 micro-chunks SHA-256 must match reference bit-for-bit"
    );

    // 2. image_batch.v1
    let img_global = ImageBatchParams {
        image_count: 48,
        width: 128,
        height: 128,
        seed: 0xCAFE_BABE_DEAD_BEEF,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };
    let img_val = serde_json::to_value(&img_global).unwrap();
    let img_work_chunks = partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &img_val, 24).unwrap();
    assert_eq!(img_work_chunks.len(), 24);

    let mut img_results = Vec::new();
    for wc in &img_work_chunks {
        let out = registry
            .execute_local(&wc.adapter_id, &wc.parameters)
            .unwrap();
        let chunk_res = ChunkResult {
            chunk_id: wc.chunk_id,
            worker_serial: "local_test_worker".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: wc.records_count,
            attempt_id: 1,
            job_id: "test-img-24".to_string(),
            output_data: None,
            metadata: out.metadata,
        };
        img_results.push(chunk_res);
    }
    let img_agg_sha =
        aggregate_image_batch_results(&img_results, &img_work_chunks, &img_global).unwrap();
    let (img_ref_sha, _img_ref_count) = execute_image_batch(&img_global);
    assert_eq!(
        img_agg_sha, img_ref_sha,
        "image_batch 24 micro-chunks SHA-256 must match reference bit-for-bit"
    );

    // 3. data_analytics.v1
    let da_global = DataAnalyticsParams {
        record_count: 120_000,
        seed: 0xDEAD_BEEF_0123_4567,
        filter_min: 0,
        filter_max: i64::MAX,
        start_index: 0,
    };
    let da_val = serde_json::to_value(&da_global).unwrap();
    let da_work_chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_val, 24).unwrap();
    assert_eq!(da_work_chunks.len(), 24);

    let mut da_results = Vec::new();
    for wc in &da_work_chunks {
        let out = registry
            .execute_local(&wc.adapter_id, &wc.parameters)
            .unwrap();
        let chunk_res = ChunkResult {
            chunk_id: wc.chunk_id,
            worker_serial: "local_test_worker".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: wc.records_count,
            attempt_id: 1,
            job_id: "test-da-24".to_string(),
            output_data: None,
            metadata: out.metadata,
        };
        da_results.push(chunk_res);
    }
    let (da_agg_sha, da_passed, da_xor) =
        aggregate_data_analytics_results(&da_results, &da_work_chunks, &da_global).unwrap();
    let (ref_sha, ref_passed, ref_xor) = execute_analytics(&da_global);
    assert_eq!(da_passed, ref_passed);
    assert_eq!(da_xor, ref_xor);
    assert_eq!(
        da_agg_sha, ref_sha,
        "data_analytics 24 micro-chunks SHA-256 must match reference bit-for-bit"
    );
}

// ============================================================================
// TEST 3: HETEROGENEOUS 3-NODE COMPLETION DISTRIBUTION (PROPORTIONAL PULL)
// ============================================================================

#[tokio::test]
async fn test_heterogeneous_completion_distribution_proportional_pull() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_s25, _stream_s25) =
        match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
            Some(g) => g,
            None => return,
        };
    let (guard_s20, _stream_s20) =
        match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
            Some(g) => g,
            None => return,
        };

    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);
    fleet.add_node("phone_s25_ultra".to_string(), guard_s25.local_port);
    fleet.add_node("phone_s20_fe".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 24_000,
        rounds: 10,
        seed: 0x9999_8888,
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
            .expect("Three-node distributed execution must succeed");

    println!(
        "Worker completion counts: {:?}",
        summary.worker_chunk_counts
    );

    // All 3 nodes must participate
    assert!(
        summary
            .worker_chunk_counts
            .contains_key(DEFAULT_HOST_SERIAL),
        "Host CPU must participate"
    );
    assert!(
        summary.worker_chunk_counts.contains_key("phone_s25_ultra"),
        "S25 Ultra must participate"
    );
    assert!(
        summary.worker_chunk_counts.contains_key("phone_s20_fe"),
        "S20 FE must participate"
    );

    let host_count = summary.worker_chunk_counts[DEFAULT_HOST_SERIAL];
    let s25_count = summary.worker_chunk_counts["phone_s25_ultra"];
    let s20_count = summary.worker_chunk_counts["phone_s20_fe"];

    // Proportional pulling based on speed: Host CPU > mobile nodes, both mobile nodes active
    assert!(
        host_count > s25_count && host_count > s20_count,
        "Host CPU must process more chunks than mobile nodes"
    );
    assert!(
        s25_count >= 1 && s20_count >= 1,
        "Both mobile nodes must process at least 1 chunk without starvation"
    );
    // Compare throughput rates via real-time EMA stats:
    let s25_rate = summary.worker_stats["phone_s25_ultra"].ema_chunks_per_sec;
    let s20_rate = summary.worker_stats["phone_s20_fe"].ema_chunks_per_sec;
    assert!(
        s25_rate > s20_rate,
        "S25 Ultra EMA rate ({s25_rate}) must exceed S20 FE rate ({s20_rate})"
    );
    assert_eq!(
        host_count + s25_count + s20_count,
        24,
        "Total chunks processed across nodes must equal 24"
    );

    // Verify bit-for-bit SHA-256 equivalence against reference execution
    let ref_out = execute_chunk_transform(&global_params);
    let agg_sha =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .unwrap();
    assert_eq!(
        agg_sha, ref_out.output_sha256,
        "Three-node heterogeneous result SHA-256 must match single-worker reference bit-for-bit"
    );
}

// ============================================================================
// TEST 4: STRAGGLER MITIGATION SPECULATIVE WORK-STEALING
// ============================================================================

#[tokio::test]
async fn test_straggler_mitigation_speculative_stealing() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let (guard_s20, _stream_s20) = match common::connect_phone_worker_or_skip(&serial, 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);
    fleet.add_node("phone_s20_fe".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 12_000,
        rounds: 10,
        seed: 0x4444_5555,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 12).unwrap();

    let q_config = QueueConfig {
        lease_duration: Duration::from_millis(5000),
        ..Default::default()
    };

    // Configure fast tail threshold (40ms) for deterministic straggler detection
    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: true,
        straggler_tail_threshold: Duration::from_millis(40),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config_and_load_balancing(
        "job-straggler-mitigation",
        q_config,
        lb_config,
    )));

    {
        let mut q = queue.lock().await;
        for wc in &work_chunks {
            q.push_chunk(wc.clone());
        }
    }

    let start = Instant::now();
    let summary =
        FleetCoordinator::execute_distributed_with_host(&mut fleet, queue, true, |_d, _t, _m| {})
            .await
            .expect("Execution with straggler mitigation must succeed");
    let elapsed = start.elapsed();

    println!(
        "Straggler test elapsed time: {:.2?} (worker counts: {:?})",
        elapsed, summary.worker_chunk_counts
    );

    // Because Host CPU speculatively steals chunk 0 when S20 FE straggles,
    // the total wall-clock time must complete far sooner than the 600ms S20 FE stall!
    assert!(
        elapsed < Duration::from_millis(450),
        "Job should complete in < 450ms due to straggler speculative stealing, but took {:?}",
        elapsed
    );

    // Reassembled SHA-256 must still match reference execution bit-for-bit
    let ref_out = execute_chunk_transform(&global_params);
    let agg_sha =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .unwrap();
    assert_eq!(
        agg_sha, ref_out.output_sha256,
        "Output SHA-256 with speculative stealing must match reference bit-for-bit"
    );
}

// ============================================================================
// TEST 5: REAL-TIME EMA METRICS VERIFICATION
// ============================================================================

#[test]
fn test_real_time_ema_throughput_metrics_unit() {
    let mut stats = WorkerThroughputStats::new("phone_s25_ultra");
    assert_eq!(stats.completed_chunks, 0);
    assert_eq!(stats.total_records, 0);

    // Chunk 1: 100 ms, 1,000 records, 8,000 bytes
    // Instantaneous rate: 10 chunks/sec, 10,000 records/sec, 80,000 bytes/sec
    stats.update(100.0, 1000, 8000, 0.3);
    assert_eq!(stats.completed_chunks, 1);
    assert_eq!(stats.total_records, 1000);
    assert!((stats.ema_duration_ms - 100.0).abs() < 1e-4);
    assert!((stats.ema_chunks_per_sec - 10.0).abs() < 1e-4);
    assert!((stats.ema_records_per_sec - 10_000.0).abs() < 1e-4);
    assert!((stats.ema_bytes_per_sec - 80_000.0).abs() < 1e-4);

    // Chunk 2: 50 ms, 1,000 records, 8,000 bytes (alpha = 0.3)
    // Instantaneous rate: 20 chunks/sec, 20,000 records/sec, 160,000 bytes/sec
    // Expected EMA duration: 0.3 * 50 + 0.7 * 100 = 15 + 70 = 85.0 ms
    // Expected EMA chunks/sec: 0.3 * 20 + 0.7 * 10 = 6 + 7 = 13.0 chunks/sec
    // Expected EMA records/sec: 0.3 * 20000 + 0.7 * 10000 = 6000 + 7000 = 13000 records/sec
    stats.update(50.0, 1000, 8000, 0.3);
    assert_eq!(stats.completed_chunks, 2);
    assert_eq!(stats.total_records, 2000);
    assert!((stats.ema_duration_ms - 85.0).abs() < 1e-4);
    assert!((stats.ema_chunks_per_sec - 13.0).abs() < 1e-4);
    assert!((stats.ema_records_per_sec - 13_000.0).abs() < 1e-4);
    assert!((stats.ema_bytes_per_sec - 104_000.0).abs() < 1e-4);
}

#[tokio::test]
async fn test_real_time_ema_metrics_in_fleet_summary() {
    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);

    let global_params = ChunkTransformParams {
        record_count: 5_000,
        rounds: 10,
        seed: 0x7777_8888,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 5).unwrap();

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
            .expect("Host execution must succeed");

    assert!(
        summary.worker_stats.contains_key(DEFAULT_HOST_SERIAL),
        "Summary must contain worker throughput stats for HOST_LOCAL_CPU"
    );
    let host_stats = &summary.worker_stats[DEFAULT_HOST_SERIAL];
    assert_eq!(host_stats.completed_chunks, 5);
    assert_eq!(host_stats.total_records, 5_000);
    assert!(host_stats.ema_duration_ms > 0.0);
    assert!(host_stats.ema_chunks_per_sec > 0.0);
    assert!(host_stats.ema_records_per_sec > 0.0);
}

// ============================================================================
// TEST 6: STRAGGLER MITIGATION CAN BE DISABLED VIA CONFIG
// ============================================================================

#[test]
fn test_straggler_mitigation_disabled_when_flag_false() {
    let mut queue = FleetWorkQueue::new();
    queue.set_straggler_mitigation(false);
    assert!(!queue.load_balancing_config().enable_straggler_mitigation);

    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 100 }),
        100,
    );
    queue.push_chunk(chunk);

    // Slow worker claims chunk 0
    let (stolen, attempt_id) = queue.steal_next("phone_s20_fe").unwrap();
    assert_eq!(stolen.chunk_id, 0);
    assert_eq!(attempt_id, 1);

    // Fast worker tries to steal in tail phase 10 seconds later
    let now = Instant::now() + Duration::from_secs(10);
    assert_eq!(
        queue.find_straggler_chunk(DEFAULT_HOST_SERIAL, now),
        None,
        "find_straggler_chunk must return None when straggler mitigation is disabled"
    );
    assert_eq!(
        queue.steal_next(DEFAULT_HOST_SERIAL),
        None,
        "steal_next must return None when straggler mitigation is disabled and pending queue is empty"
    );
}
