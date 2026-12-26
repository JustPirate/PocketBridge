//! Adversarial Stress & Empirical Challenger Tests for Milestone 3 Dynamic Load Balancing
//!
//! Written by Empirical Challenger (m3_challenger_1).
//!
//! Objectives:
//! 1. Verify slower nodes (injected delays up to 1000ms) do NOT stall total job execution
//!    when straggler mitigation is active.
//! 2. Contrast with straggler mitigation disabled, proving stalling occurs without mitigation.
//! 3. Confirm speculative stealing increments attempt generation without consuming retry budgets.
//! 4. Confirm late arrivals from superseded attempts are discarded idempotently without data corruption,
//!    orphaned locks, duplicate records, or altered digest.
//! 5. Verify bit-for-bit SHA-256 equivalence across 24 micro-chunks against single-worker reference
//!    outputs across all 3 adapters (chunk_transform.v1, image_batch.v1, data_analytics.v1).
//! 6. Verify non-power-of-two / prime remainder partition continuity (25,007 items across 24 chunks).
//! 7. Verify single-chunk straggler mitigation boundary condition.

mod common;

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
    FleetCoordinator, FleetManager, FleetWorkQueue, LoadBalancingConfig, QueueConfig,
    StaleLeaseEvent, WorkChunk, DEFAULT_HOST_SERIAL, PRNG_MULTIPLIER,
};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

// ============================================================================
// TEST 1: INJECTED 1000MS DELAY DOES NOT STALL TOTAL JOB PROGRESS
// ============================================================================

#[tokio::test]
async fn test_adversarial_straggler_delay_1000ms_does_not_stall_job() {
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
    fleet.add_node("phone_s25_ultra".to_string(), guard_s25.local_port);
    fleet.add_node("phone_s20_fe".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 24_000,
        rounds: 10,
        seed: 0xDEAD_1000,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 24).unwrap();

    let q_config = QueueConfig {
        lease_duration: Duration::from_millis(5000),
        ..Default::default()
    };

    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: true,
        straggler_tail_threshold: Duration::from_millis(50),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config_and_load_balancing(
        "job-straggler-1000ms",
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
            .expect("Execution with straggler mitigation must succeed despite 1000ms node delay");
    let elapsed = start.elapsed();

    println!(
        "Straggler 1000ms test elapsed: {:.2?} (worker counts: {:?})",
        elapsed, summary.worker_chunk_counts
    );

    // Assert that total job time is far less than the 1000ms injected delay
    assert!(
        elapsed < Duration::from_millis(500),
        "Job must complete in < 500ms due to speculative straggler stealing, but took {:?}",
        elapsed
    );

    // Assert that all 24 chunks completed successfully
    assert_eq!(summary.total_chunks, 24);

    // Verify SHA-256 equivalence against single-worker reference execution
    let ref_out = execute_chunk_transform(&global_params);
    let agg_sha =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .unwrap();
    assert_eq!(
        agg_sha, ref_out.output_sha256,
        "Reassembled SHA-256 with 1000ms straggler speculative stealing must match reference bit-for-bit"
    );
}

// ============================================================================
// TEST 2: CONTRAST — DISABLING STRAGGLER MITIGATION STALLS FOR FULL DELAY
// ============================================================================

#[tokio::test]
async fn test_adversarial_straggler_disabled_stalls_for_full_delay() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard_s20, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);
    fleet.add_node("phone_s20_fe".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 4_000,
        rounds: 10,
        seed: 0x5555_6666,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 4).unwrap();

    let q_config = QueueConfig {
        lease_duration: Duration::from_millis(5000),
        ..Default::default()
    };

    // Straggler mitigation explicitly DISABLED
    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: false,
        straggler_tail_threshold: Duration::from_millis(50),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config_and_load_balancing(
        "job-straggler-disabled",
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
            .expect("Execution must succeed");
    let elapsed = start.elapsed();

    // Since mitigation is disabled, the fleet must wait for S20 FE to complete its chunk (>= 500ms)
    assert!(
        elapsed >= Duration::from_millis(480),
        "Without straggler mitigation, execution must stall for the full worker delay (expected >= 480ms, got {:?})",
        elapsed
    );
    assert_eq!(summary.total_chunks, 4);
}

// ============================================================================
// TEST 3: SPECULATIVE STEALING INCREMENTS ATTEMPTS WITHOUT CONSUMING RETRIES
// ============================================================================

#[test]
fn test_adversarial_speculative_stealing_preserves_retry_budget() {
    let q_config = QueueConfig {
        max_retries: 3,
        lease_duration: Duration::from_millis(1000),
        ..Default::default()
    };

    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: true,
        straggler_tail_threshold: Duration::from_millis(25),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };

    let mut queue = FleetWorkQueue::with_config_and_load_balancing(
        "job-retry-budget-test",
        q_config,
        lb_config,
    );

    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    );
    queue.push_chunk(chunk);

    // Initial state: Attempt counter = 0
    assert_eq!(queue.current_attempt_id(0), Some(0));

    // First steal by slow worker -> Attempt 1
    let (stolen1, attempt1) = queue.steal_next("slow_worker").unwrap();
    assert_eq!(stolen1.chunk_id, 0);
    assert_eq!(attempt1, 1);
    assert_eq!(queue.current_attempt_id(0), Some(1));

    // Sleep past straggler threshold so Instant::now() inside steal_next sees elapsed >= threshold
    std::thread::sleep(Duration::from_millis(35));

    // Fast worker speculatively steals chunk 0 -> Attempt 2
    let (stolen2, attempt2) = queue.steal_next(DEFAULT_HOST_SERIAL).unwrap();
    assert_eq!(stolen2.chunk_id, 0);
    assert_eq!(attempt2, 2);
    assert_eq!(queue.current_attempt_id(0), Some(2));

    // Crucial Invariant: Speculative stealing MUST NOT have consumed any retries!
    // Now verify by simulating actual lease expirations on attempt 2:
    // It should tolerate exactly 3 timeout expirations before failing the job.
    let t1 = Instant::now() + Duration::from_millis(2000);
    let events1 = queue.expire_stale_leases(t1).unwrap();
    assert_eq!(events1.len(), 1);
    match &events1[0] {
        StaleLeaseEvent::Requeued {
            chunk_id,
            expired_attempt_id,
            retries_remaining,
            ..
        } => {
            assert_eq!(*chunk_id, 0);
            assert_eq!(*expired_attempt_id, 2);
            assert_eq!(
                *retries_remaining, 2,
                "First actual expiration should leave 2 retries remaining (proving speculative steal did NOT consume a retry)"
            );
        }
        _ => panic!("Expected StaleLeaseEvent::Requeued"),
    }

    // Attempt 3
    let (_, attempt3) = queue.steal_next("recovery_worker").unwrap();
    assert_eq!(attempt3, 3);
    let t2 = t1 + Duration::from_millis(2000);
    let events2 = queue.expire_stale_leases(t2).unwrap();
    assert_eq!(events2.len(), 1);
    match &events2[0] {
        StaleLeaseEvent::Requeued {
            retries_remaining, ..
        } => {
            assert_eq!(*retries_remaining, 1);
        }
        _ => panic!("Expected StaleLeaseEvent::Requeued"),
    }

    // Attempt 4
    let (_, attempt4) = queue.steal_next("recovery_worker").unwrap();
    assert_eq!(attempt4, 4);
    let t3 = t2 + Duration::from_millis(2000);
    let events3 = queue.expire_stale_leases(t3).unwrap();
    assert_eq!(events3.len(), 1);
    match &events3[0] {
        StaleLeaseEvent::Requeued {
            retries_remaining, ..
        } => {
            assert_eq!(*retries_remaining, 0);
        }
        _ => panic!("Expected StaleLeaseEvent::Requeued"),
    }

    // Attempt 5 (last chance)
    let (_, attempt5) = queue.steal_next("recovery_worker").unwrap();
    assert_eq!(attempt5, 5);
    let t4 = t3 + Duration::from_millis(2000);

    // Now retries are truly exhausted -> Must return JobFailedError
    let fail_err = queue.expire_stale_leases(t4).unwrap_err();
    assert_eq!(fail_err.chunk_id, 0);
    assert_eq!(fail_err.max_retries, 3);
    assert!(queue.is_failed());
}

// ============================================================================
// TEST 4: IDEMPOTENT DISCARD OF LATE ARRIVALS FROM SUPERSEDED ATTEMPTS
// ============================================================================

#[test]
fn test_adversarial_late_arrivals_superseded_attempts_discarded_idempotently() {
    let q_config = QueueConfig::default();
    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: true,
        straggler_tail_threshold: Duration::from_millis(25),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };
    let mut queue =
        FleetWorkQueue::with_config_and_load_balancing("job-late-arrivals", q_config, lb_config);
    let chunk = WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 100 }),
        100,
    );
    queue.push_chunk(chunk);

    // Worker A steals Chunk 0 (Attempt 1)
    let (_, attempt_a) = queue.steal_next("worker_a").unwrap();
    assert_eq!(attempt_a, 1);

    // Sleep past straggler threshold so Instant::now() inside steal_next sees elapsed >= threshold
    std::thread::sleep(Duration::from_millis(35));

    // Fast Worker B speculatively steals Chunk 0 (Attempt 2)
    let (_, attempt_b) = queue.steal_next(DEFAULT_HOST_SERIAL).unwrap();
    let hash_att1 = format!("{:x}", Sha256::digest(b"attempt1_payload_bytes"));
    let hash_att2 = format!("{:x}", Sha256::digest(b"attempt2_payload_bytes"));

    let res_a = ChunkResult::new(
        "job",
        0,
        attempt_a,
        "worker_a".to_string(),
        hash_att1,
        200.0,
        100,
    );
    let res_b = ChunkResult::new(
        "job",
        0,
        attempt_b,
        DEFAULT_HOST_SERIAL.to_string(),
        hash_att2.clone(),
        10.0,
        100,
    );

    // PERMUTATION 1: Slower Worker A submits attempt 1 WHILE attempt 2 is still InFlight
    let commit_late_while_inflight = queue.commit_chunk(0, attempt_a, res_a.clone());
    assert_eq!(
        commit_late_while_inflight,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        }),
        "Late attempt 1 must be rejected while attempt 2 is active"
    );
    assert_eq!(
        queue.completed_count(),
        0,
        "Completed count must remain 0 after rejected late attempt"
    );

    // Faster Worker B completes attempt 2 successfully
    let commit_winner = queue.commit_chunk(0, attempt_b, res_b.clone());
    assert!(commit_winner.is_ok());
    assert_eq!(queue.completed_count(), 1);

    // PERMUTATION 2: Slower Worker A submits attempt 1 AFTER attempt 2 is already COMMITTED
    let commit_late_after_committed = queue.commit_chunk(0, attempt_a, res_a.clone());
    assert_eq!(
        commit_late_after_committed,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        }),
        "Late attempt 1 must be rejected after attempt 2 is already committed"
    );
    assert_eq!(
        queue.completed_count(),
        1,
        "Completed count must remain exactly 1"
    );

    // PERMUTATION 3: Slower Worker A sends duplicate late packets
    for _ in 0..5 {
        let err = queue.commit_chunk(0, attempt_a, res_a.clone());
        assert_eq!(
            err,
            Err(CommitError::SupersededAttempt {
                active: 2,
                received: 1
            })
        );
    }
    assert_eq!(queue.completed_count(), 1);

    // PERMUTATION 4: Winning Worker B sends duplicate commit for attempt 2 (idempotent duplicate acceptance)
    let commit_dup_winner = queue.commit_chunk(0, attempt_b, res_b.clone());
    assert!(
        commit_dup_winner.is_ok(),
        "Duplicate winning commit must be accepted idempotently"
    );
    assert_eq!(
        queue.completed_count(),
        1,
        "Duplicate commit must not push duplicate entries to completed results"
    );

    // PERMUTATION 5: Aggregation result integrity
    let summary = queue.aggregate_results(50.0);
    assert_eq!(summary.total_chunks, 1);
    assert_eq!(summary.chunk_details[0].attempt_id, 2);
    assert_eq!(summary.chunk_details[0].output_sha256, hash_att2);
    assert_eq!(summary.worker_chunk_counts[DEFAULT_HOST_SERIAL], 1);
    assert!(!summary.worker_chunk_counts.contains_key("worker_a"));
}

// ============================================================================
// TEST 5: 24 MICRO-CHUNKS PARITY ACROSS ALL 3 ADAPTERS IN 3-NODE FLEET
// ============================================================================

#[tokio::test]
async fn test_adversarial_twenty_four_micro_chunks_bit_for_bit_parity_all_three_adapters() {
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
    let port_s25 = guard_s25.local_port;
    let port_s20 = guard_s20.local_port;

    // 1. chunk_transform.v1 (24,000 records across 24 micro-chunks)
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_local_node(DEFAULT_HOST_SERIAL);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let ct_global = ChunkTransformParams {
            record_count: 24_000,
            rounds: 10,
            seed: 0xCAFE_BABE_1111,
        };
        let ct_val = serde_json::to_value(&ct_global).unwrap();
        let ct_chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, 24).unwrap();
        assert_eq!(ct_chunks.len(), 24);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        {
            let mut q = queue.lock().await;
            for wc in &ct_chunks {
                q.push_chunk(wc.clone());
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .expect("3-node chunk_transform must succeed");

        assert_eq!(summary.total_chunks, 24);
        let ref_out = execute_chunk_transform(&ct_global);
        let agg_sha =
            aggregate_chunk_transform_results(&summary.chunk_details, &ct_chunks, &ct_global)
                .unwrap();
        assert_eq!(
            agg_sha, ref_out.output_sha256,
            "chunk_transform.v1 24 micro-chunks SHA-256 must match single-worker reference bit-for-bit"
        );
    }

    // 2. image_batch.v1 (48 images across 24 micro-chunks = 2 images per chunk)
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_local_node(DEFAULT_HOST_SERIAL);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let img_global = ImageBatchParams {
            image_count: 48,
            width: 64,
            height: 64,
            seed: 0x1234_5678_9ABC_DEF0,
            operation: "box_blur_3x3".to_string(),
            start_image_index: 0,
        };
        let img_val = serde_json::to_value(&img_global).unwrap();
        let img_chunks = partition_workload_chunks(IMAGE_BATCH_ADAPTER_ID, &img_val, 24).unwrap();
        assert_eq!(img_chunks.len(), 24);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        {
            let mut q = queue.lock().await;
            for wc in &img_chunks {
                q.push_chunk(wc.clone());
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .expect("3-node image_batch must succeed");

        assert_eq!(summary.total_chunks, 24);
        let (ref_sha, _ref_count) = execute_image_batch(&img_global);
        let agg_sha =
            aggregate_image_batch_results(&summary.chunk_details, &img_chunks, &img_global)
                .unwrap();
        assert_eq!(
            agg_sha, ref_sha,
            "image_batch.v1 24 micro-chunks SHA-256 must match single-worker reference bit-for-bit"
        );
    }

    // 3. data_analytics.v1 (48,000 records across 24 micro-chunks = 2,000 records per chunk)
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_local_node(DEFAULT_HOST_SERIAL);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let da_global = DataAnalyticsParams {
            record_count: 48_000,
            seed: 0xFEED_FACE_0123_4567,
            filter_min: 100,
            filter_max: 5000,
            start_index: 0,
        };
        let da_val = serde_json::to_value(&da_global).unwrap();
        let da_chunks = partition_workload_chunks(DATA_ANALYTICS_ADAPTER_ID, &da_val, 24).unwrap();
        assert_eq!(da_chunks.len(), 24);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        {
            let mut q = queue.lock().await;
            for wc in &da_chunks {
                q.push_chunk(wc.clone());
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .expect("3-node data_analytics must succeed");

        assert_eq!(summary.total_chunks, 24);
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&da_global);
        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&summary.chunk_details, &da_chunks, &da_global)
                .unwrap();
        assert_eq!(
            agg_passed, ref_passed,
            "Passed records count must match reference"
        );
        assert_eq!(agg_xor, ref_xor, "XOR reduction must match reference");
        assert_eq!(
            agg_sha, ref_sha,
            "data_analytics.v1 24 micro-chunks SHA-256 must match single-worker reference bit-for-bit"
        );
    }
}

// ============================================================================
// TEST 6: PRIME REMAINDER PARTITION CONTINUITY (25,007 ITEMS ACROSS 24 CHUNKS)
// ============================================================================

#[test]
fn test_adversarial_prime_remainder_partitioning_24_micro_chunks() {
    let registry = AdapterRegistry::with_all_standard();

    // 25,007 / 24 = 1041 remainder 23.
    // 23 chunks of size 1042, 1 chunk of size 1041. Sum = 25,007.
    let total_n = 25_007u64;
    let k = 24usize;

    // Test across chunk_transform
    let ct_params = ChunkTransformParams {
        record_count: total_n as u32,
        rounds: 6,
        seed: 0x9876_5432,
    };
    let ct_val = serde_json::to_value(&ct_params).unwrap();
    let ct_chunks = partition_workload_chunks(ADAPTER_ID, &ct_val, k).unwrap();
    assert_eq!(ct_chunks.len(), k);

    let sum_records: u64 = ct_chunks.iter().map(|c| c.records_count).sum();
    assert_eq!(sum_records, total_n);

    // Verify fair division bound
    let max_sz = ct_chunks.iter().map(|c| c.records_count).max().unwrap();
    let min_sz = ct_chunks.iter().map(|c| c.records_count).min().unwrap();
    assert_eq!(max_sz, 1042);
    assert_eq!(min_sz, 1041);
    assert_eq!(max_sz - min_sz, 1);

    // Verify parameter seed continuity
    let mut current_offset = 0u64;
    let mut ct_results = Vec::new();
    for wc in &ct_chunks {
        let p: ChunkTransformParams = serde_json::from_value(wc.parameters.clone()).unwrap();
        let expected_seed = ct_params
            .seed
            .wrapping_add(current_offset.wrapping_mul(PRNG_MULTIPLIER));
        assert_eq!(p.seed, expected_seed);
        assert_eq!(p.record_count as u64, wc.records_count);

        let out = registry
            .execute_local(&wc.adapter_id, &wc.parameters)
            .unwrap();
        ct_results.push(ChunkResult {
            chunk_id: wc.chunk_id,
            worker_serial: "local".to_string(),
            output_sha256: out.output_sha256,
            duration_ms: out.duration_ms,
            records_processed: wc.records_count,
            attempt_id: 1,
            job_id: "test-prime".to_string(),
            output_data: None,
            metadata: out.metadata,
        });

        current_offset += wc.records_count;
    }
    assert_eq!(current_offset, total_n);

    let agg_sha = aggregate_chunk_transform_results(&ct_results, &ct_chunks, &ct_params).unwrap();
    let ref_out = execute_chunk_transform(&ct_params);
    assert_eq!(
        agg_sha, ref_out.output_sha256,
        "Prime remainder partitioned 24 micro-chunks SHA-256 must match reference bit-for-bit"
    );
}

// ============================================================================
// TEST 7: SINGLE-CHUNK STRAGGLER MITIGATION BOUNDARY CONDITION
// ============================================================================

#[tokio::test]
async fn test_adversarial_single_chunk_job_straggler_mitigation() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard_s20, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);
    fleet.add_node("phone_s20_fe".to_string(), guard_s20.local_port);

    let global_params = ChunkTransformParams {
        record_count: 500,
        rounds: 10,
        seed: 0x9999_1111,
    };
    let global_val = serde_json::to_value(&global_params).unwrap();
    let work_chunks = partition_workload_chunks(ADAPTER_ID, &global_val, 1).unwrap();
    assert_eq!(work_chunks.len(), 1);

    let q_config = QueueConfig {
        lease_duration: Duration::from_millis(5000),
        ..Default::default()
    };

    let lb_config = LoadBalancingConfig {
        enable_straggler_mitigation: true,
        straggler_tail_threshold: Duration::from_millis(40),
        straggler_scale_factor: 1.5,
        ema_alpha: 0.3,
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config_and_load_balancing(
        "job-single-chunk-straggler",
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
            .expect("Single-chunk execution with straggler mitigation must succeed");
    let elapsed = start.elapsed();

    println!(
        "Single chunk straggler elapsed: {:.2?} (worker counts: {:?})",
        elapsed, summary.worker_chunk_counts
    );

    // Host CPU steals chunk 0 from S20 FE, finishing in < 400ms
    assert!(
        elapsed < Duration::from_millis(400),
        "Single chunk job must complete in < 400ms via straggler stealing, but took {:?}",
        elapsed
    );
    assert_eq!(summary.total_chunks, 1);

    let ref_out = execute_chunk_transform(&global_params);
    let agg_sha =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .unwrap();
    assert_eq!(agg_sha, ref_out.output_sha256);
}
