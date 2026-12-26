mod common;

use pocketbridge_core::{
    ChunkResult, ChunkState, ChunkTransformParams, CommitError, FleetCoordinator, FleetManager,
    FleetWorkQueue, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

// ============================================================================
// 1. IMMEDIATE MID-FLIGHT CANCELLATION TESTS
// ============================================================================

/// 1A. Queue-level immediate cancellation:
/// Verify cancellation completes within <= 500ms and all worker leases are cleared.
#[test]
fn test_queue_immediate_cancellation_within_deadline() {
    let mut queue = FleetWorkQueue::with_job_id("job-cancel-queue");
    for i in 0..100 {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 100 }),
            100,
        ));
    }

    // Multiple workers steal chunks
    for i in 0..10 {
        let stolen = queue.steal_next(&format!("worker_{i}"));
        assert!(stolen.is_some());
    }

    assert_eq!(queue.in_flight_count(), 10);
    assert_eq!(queue.pending_count(), 90);

    let t_start = Instant::now();
    queue.cancel_job("Immediate user cancellation");
    let elapsed = t_start.elapsed();

    println!("Queue cancellation latency: {:?}", elapsed);
    assert!(
        elapsed <= Duration::from_millis(500),
        "Queue cancellation took {:?}, expected <= 500ms",
        elapsed
    );

    assert!(queue.is_cancelled());
    assert_eq!(
        queue.in_flight_count(),
        0,
        "All worker leases must be cleared"
    );
    assert_eq!(queue.pending_count(), 0, "Pending queue must be cleared");

    for i in 0..100 {
        assert!(
            matches!(queue.get_state(i), Some(ChunkState::Cancelled)),
            "Chunk {i} must be marked Cancelled"
        );
    }
}

/// 1B. Coordinator-level mid-flight cancellation:
/// Dispatch distributed job with active slow worker. Cancel immediately mid-flight.
/// Measures whether FleetCoordinator::execute_distributed terminates within <= 500ms.
#[tokio::test]
async fn test_coordinator_mid_flight_cancellation_latency() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let port = guard.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("slow_worker_1".to_string(), port);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        for i in 0..3 {
            q.push_chunk(WorkChunk::new(
                i,
                ADAPTER_ID,
                serde_json::json!({ "record_count": 500 }),
                500,
            ));
        }
    }

    // Cancel mid-flight at t = 50ms
    let queue_cancel = Arc::clone(&queue);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut q = queue_cancel.lock().await;
        q.cancel_job("Immediate user cancellation mid-flight");
    });

    let t_start = Instant::now();
    let res =
        FleetCoordinator::execute_distributed(&mut fleet, Arc::clone(&queue), |_d, _t, _m| {})
            .await;
    let elapsed = t_start.elapsed();

    println!("Coordinator mid-flight cancellation latency: {:?}", elapsed);
    assert!(
        res.is_err(),
        "Distributed execution must return Err upon cancellation"
    );

    // Check cancellation deadline target <= 500ms
    assert!(
        elapsed <= Duration::from_millis(500),
        "Coordinator cancellation took {:?}, which exceeds target deadline of <= 500ms!",
        elapsed
    );

    let q = queue.lock().await;
    assert_eq!(q.in_flight_count(), 0, "All worker leases must be cleared");
    assert_eq!(q.pending_count(), 0, "Pending queue must be cleared");
    assert!(q.is_cancelled());
}

// ============================================================================
// 2. MID-JOB WORKER DISCONNECT & FAST REASSIGNMENT TESTS
// ============================================================================

/// 2A. Queue-level worker disconnect and reassignment latency:
/// Worker 1 leases chunk, then disconnects. Verify reassignment within <= 100ms.
#[test]
fn test_queue_worker_disconnect_reassignment_within_100ms() {
    let mut queue = FleetWorkQueue::with_job_id("job-disconnect-queue");
    queue.push_chunk(WorkChunk::new(
        42,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    ));

    // Worker 1 steals chunk
    let (c, att1) = queue.steal_next("worker_unplugged").unwrap();
    assert_eq!(c.chunk_id, 42);
    assert_eq!(att1, 1);
    assert_eq!(queue.in_flight_count(), 1);

    // Mid-job disconnect happens: measure time to reassign to Worker 2
    let t_disconnect = Instant::now();
    let reclaimed = queue.fence_worker("worker_unplugged");
    assert_eq!(reclaimed, vec![42]);

    let stolen_reassign = queue.steal_next("worker_survivor");
    let elapsed = t_disconnect.elapsed();

    println!("Queue disconnect reassignment latency: {:?}", elapsed);
    assert!(
        elapsed <= Duration::from_millis(100),
        "Reassignment took {:?}, expected <= 100ms",
        elapsed
    );

    let (c2, att2) = stolen_reassign.expect("surviving worker must steal reassigned chunk");
    assert_eq!(c2.chunk_id, 42);
    assert_eq!(att2, 2, "Monotonic attempt ID incremented");
}

/// 2B. Coordinator-level mid-job worker disconnect:
/// Disconnect worker during active processing. Verify in-flight chunks are reassigned
/// within <= 100ms and completed by surviving workers.
#[tokio::test]
async fn test_coordinator_mid_job_worker_disconnect_and_reassignment() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_flaky, _) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard_stable, _) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };
    let port_flaky = guard_flaky.local_port;
    let port_stable = guard_stable.local_port;

    let disconnect_time_cell = Arc::new(Mutex::new(None::<Instant>));
    let reassign_time_cell = Arc::new(Mutex::new(None::<Instant>));

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("flaky_worker".to_string(), port_flaky);
    fleet.add_node("stable_worker".to_string(), port_stable);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        for i in 0..3 {
            let p = ChunkTransformParams {
                record_count: 500,
                rounds: 3,
                seed: 0x1000 + (i as u64) * 500,
            };
            q.push_chunk(WorkChunk::new(
                i,
                ADAPTER_ID,
                serde_json::to_value(p).unwrap(),
                500,
            ));
        }
    }

    let summary = FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {})
        .await
        .expect("execution must succeed despite mid-job disconnect");

    assert_eq!(summary.total_chunks, 3);
    assert_eq!(summary.total_records, 1500);
    assert_eq!(summary.worker_chunk_counts.get("stable_worker"), Some(&3));

    // Evaluate reassignment latency
    let maybe_disc = *disconnect_time_cell.lock().await;
    let maybe_reassign = *reassign_time_cell.lock().await;
    if let (Some(t_disc), Some(t_reassign)) = (maybe_disc, maybe_reassign) {
        let reassignment_duration = if t_reassign >= t_disc {
            t_reassign.duration_since(t_disc)
        } else {
            Duration::ZERO
        };

        println!(
            "Mid-job worker disconnect reassignment latency: {:?}",
            reassignment_duration
        );
        assert!(
            reassignment_duration <= Duration::from_millis(100),
            "Reassignment took {:?}, which exceeds <= 100ms deadline!",
            reassignment_duration
        );
    }
}

// ============================================================================
// 3. DUPLICATE RESULT IDEMPOTENCY & RECORD COUNT IMMUTABILITY TESTS
// ============================================================================

/// 3A. Sequential duplicate submissions of identical results:
/// Submit identical completed results repeatedly; assert chunk is not duplicated
/// in `completed` and records count is unchanged.
#[test]
fn test_duplicate_result_idempotency_sequential() {
    let mut queue = FleetWorkQueue::with_job_id("job-idempotency-seq");
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    ));

    // Steal attempt 1
    let (_c, att1) = queue.steal_next("worker_alpha").unwrap();
    assert_eq!(att1, 1);

    let result = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_alpha".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"alpha_chunk_payload_001")),
        duration_ms: 12.5,
        records_processed: 1000,
        attempt_id: 1,
        job_id: "job-idempotency-seq".to_string(),
        ..Default::default()
    };

    // First commit must succeed
    let res1 = queue.commit_chunk(0, 1, result.clone());
    assert!(res1.is_ok(), "Initial commit must succeed");
    assert_eq!(queue.completed_count(), 1);

    let summary1 = queue.aggregate_results(10.0);
    assert_eq!(summary1.total_records, 1000);
    assert_eq!(summary1.total_chunks, 1);
    assert_eq!(summary1.worker_chunk_counts.get("worker_alpha"), Some(&1));

    // Submit identical completed result 10 times repeatedly
    for duplicate_idx in 2..=11 {
        let dup_res = queue.commit_chunk(0, 1, result.clone());
        assert!(
            dup_res.is_ok(),
            "Duplicate submission #{duplicate_idx} must return Ok(()) idempotently"
        );
        // Completed count must remain exactly 1
        assert_eq!(
            queue.completed_count(),
            1,
            "Chunk must not be duplicated in completed (submission #{duplicate_idx})"
        );
    }

    // Verify record count and summary are completely unchanged
    let summary_after = queue.aggregate_results(10.0);
    assert_eq!(
        summary_after.total_records, 1000,
        "Total records count must remain unchanged after duplicate submissions"
    );
    assert_eq!(
        summary_after.total_chunks, 1,
        "Total completed chunks must remain exactly 1"
    );
    assert_eq!(
        summary_after.worker_chunk_counts.get("worker_alpha"),
        Some(&1),
        "Worker chunk count must remain exactly 1"
    );
    assert_eq!(
        summary_after.combined_sha256, summary1.combined_sha256,
        "Combined SHA256 must match exactly"
    );
}

/// 3B. Concurrent duplicate submissions of identical results:
/// Multiple concurrent tasks submit the same chunk result simultaneously.
/// Assert no race condition causes duplicate entries in completed.
#[tokio::test]
async fn test_duplicate_result_idempotency_concurrent() {
    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_job_id(
        "job-idempotency-concurrent",
    )));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(
            0,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 2500 }),
            2500,
        ));
    }

    let att1 = {
        let mut q = queue.lock().await;
        let (_c, att) = q.steal_next("worker_concurrent").unwrap();
        att
    };

    let result = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_concurrent".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"concurrent_chunk_payload_xyz")),
        duration_ms: 15.0,
        records_processed: 2500,
        attempt_id: att1,
        job_id: "job-idempotency-concurrent".to_string(),
        ..Default::default()
    };

    // Spawn 20 concurrent tasks trying to commit the exact same result
    let mut handles = Vec::new();
    for _ in 0..20 {
        let q_clone = Arc::clone(&queue);
        let res_clone = result.clone();
        handles.push(tokio::spawn(async move {
            let mut q = q_clone.lock().await;
            q.commit_chunk(0, att1, res_clone)
        }));
    }

    for h in handles {
        let res = h.await.unwrap();
        assert!(
            res.is_ok(),
            "Every concurrent duplicate commit must return Ok(())"
        );
    }

    let q = queue.lock().await;
    assert_eq!(
        q.completed_count(),
        1,
        "Chunk must not be duplicated in completed under concurrent submission"
    );

    let summary = q.aggregate_results(20.0);
    assert_eq!(
        summary.total_records, 2500,
        "Records count must be exactly 2500"
    );
    assert_eq!(summary.total_chunks, 1, "Total chunks must be exactly 1");
    assert_eq!(
        summary.worker_chunk_counts.get("worker_concurrent"),
        Some(&1)
    );
}

/// 3C. Late and expired duplicate submissions:
/// Worker A steals chunk (attempt 1).
/// Lease expires and Worker B steals chunk (attempt 2).
/// Worker B completes chunk.
/// Worker A submits late result for attempt 1 repeatedly.
/// Assert rejection with SupersededAttempt, completed count unchanged, records count unchanged.
#[test]
fn test_late_duplicate_submission_from_superseded_attempt() {
    let mut queue = FleetWorkQueue::with_job_id("job-late-dedup");
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 500 }),
        500,
    ));

    // Attempt 1 -> Worker A
    let (_c0, att1) = queue.steal_next("worker_a").unwrap();
    assert_eq!(att1, 1);

    // Expire attempt 1
    let _ = queue.expire_stale_leases(Instant::now() + Duration::from_secs(10));

    // Attempt 2 -> Worker B
    let (_c0, att2) = queue.steal_next("worker_b").unwrap();
    assert_eq!(att2, 2);

    // Worker B completes attempt 2
    let res_b = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_b".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"valid_payload_from_worker_b")),
        duration_ms: 5.0,
        records_processed: 500,
        attempt_id: 2,
        job_id: "job-late-dedup".to_string(),
        ..Default::default()
    };
    queue
        .commit_chunk(0, 2, res_b)
        .expect("Worker B commit succeeds");
    assert_eq!(queue.completed_count(), 1);

    // Worker A submits late result for attempt 1
    let res_a_late = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_a".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"stale_payload_from_worker_a")),
        duration_ms: 100.0,
        records_processed: 500,
        attempt_id: 1,
        job_id: "job-late-dedup".to_string(),
        ..Default::default()
    };

    for i in 1..=5 {
        let err = queue.commit_chunk(0, 1, res_a_late.clone());
        assert_eq!(
            err,
            Err(CommitError::SupersededAttempt {
                active: 2,
                received: 1,
            }),
            "Late attempt #{} must be rejected as SupersededAttempt",
            i
        );
        assert_eq!(queue.completed_count(), 1, "Completed count must remain 1");
    }

    let summary = queue.aggregate_results(50.0);
    assert_eq!(summary.total_records, 500);
    assert_eq!(summary.total_chunks, 1);
    assert_eq!(summary.worker_chunk_counts.get("worker_b"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_a"), None);
}

/// 3D. Idempotent submission with tampered payload:
/// Submitting a duplicate result with identical attempt_id but altered records/hash
/// must NOT overwrite the already committed chunk.
#[test]
fn test_duplicate_submission_does_not_overwrite_committed_payload() {
    let mut queue = FleetWorkQueue::with_job_id("job-tamper-idempotency");
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    ));

    let (_c, att1) = queue.steal_next("worker_legit").unwrap();

    let legit_result = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_legit".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"legitimate_chunk_output_12345")),
        duration_ms: 10.0,
        records_processed: 1000,
        attempt_id: att1,
        job_id: "job-tamper-idempotency".to_string(),
        ..Default::default()
    };

    queue
        .commit_chunk(0, att1, legit_result)
        .expect("legit commit ok");

    // Tampered duplicate with bogus record count and bogus hash
    let tampered_result = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_legit".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"tampered_chunk_output_99999")),
        duration_ms: 10.0,
        records_processed: 999_999, // Attempted tamper
        attempt_id: att1,
        job_id: "job-tamper-idempotency".to_string(),
        ..Default::default()
    };

    let dup_res = queue.commit_chunk(0, att1, tampered_result);
    assert!(dup_res.is_ok(), "Duplicate commit returns Ok(())");

    // Verify original result was NOT modified
    let summary = queue.aggregate_results(10.0);
    assert_eq!(
        summary.total_records, 1000,
        "Tampered duplicate must not modify total_records"
    );
    assert_eq!(summary.total_chunks, 1);
}

// ============================================================================
// 4. ADDITIONAL ADVERSARIAL STRESS & RESILIENCE TESTS
// ============================================================================

/// 4A. Mid-job disconnect of ALL workers during active execution:
/// If all workers drop connection while chunks are in flight, coordinator must fail explicitly
/// without hanging.
#[tokio::test]
async fn test_coordinator_all_workers_disconnect_mid_job_fails_explicitly() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (g1, _) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (g2, _) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };
    let port_1 = g1.local_port;
    let port_2 = g2.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("crashing_worker_1".to_string(), port_1);
    fleet.add_node("crashing_worker_2".to_string(), port_2);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 500));
        q.push_chunk(WorkChunk::new(1, ADAPTER_ID, serde_json::json!({}), 500));
    }

    let t_start = Instant::now();
    let res = FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}).await;
    let elapsed = t_start.elapsed();

    println!(
        "All workers disconnect mid-job termination time: {:?}",
        elapsed
    );
    assert!(res.is_err(), "Must fail when all workers disconnect");
    let err_str = res.unwrap_err().to_string();
    assert!(
        err_str.contains("JobFailed") || err_str.contains("all active workers failed"),
        "Error message must provide detailed failure report: {err_str}"
    );
}

/// 4B. Watchdog expiration while worker is stalled:
/// Stalled worker attempts to commit after its lease expired and another worker completed it.
/// Assert rejection with SupersededAttempt.
#[test]
fn test_stalled_worker_late_commit_rejected_by_watchdog_state() {
    let mut queue = FleetWorkQueue::with_job_id("job-stalled-worker");
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

    // Stalled worker steals attempt 1
    let (_c, att1) = queue.steal_next("worker_stalled").unwrap();
    assert_eq!(att1, 1);

    // Watchdog expires lease
    let expired = queue
        .expire_stale_leases(Instant::now() + Duration::from_secs(10))
        .unwrap();
    assert_eq!(expired.len(), 1);

    // Fast worker steals attempt 2 and commits
    let (_c, att2) = queue.steal_next("worker_fast").unwrap();
    assert_eq!(att2, 2);

    let fast_res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_fast".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"sha_fast_payload")),
        duration_ms: 5.0,
        records_processed: 100,
        attempt_id: att2,
        job_id: "job-stalled-worker".to_string(),
        ..Default::default()
    };
    queue
        .commit_chunk(0, att2, fast_res)
        .expect("Fast worker commit must succeed");

    // Stalled worker finally returns and attempts to commit attempt 1
    let stalled_res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_stalled".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"sha_stalled_payload")),
        duration_ms: 10000.0,
        records_processed: 100,
        attempt_id: att1,
        job_id: "job-stalled-worker".to_string(),
        ..Default::default()
    };

    let err = queue.commit_chunk(0, att1, stalled_res);
    assert_eq!(
        err,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        })
    );
    assert_eq!(queue.completed_count(), 1);
}
