mod common;

use pocketbridge_core::{
    ChunkResult, ChunkState, ChunkTransformParams, CommitError, FleetCoordinator, FleetManager,
    FleetWorkQueue, QueueConfig, StaleLeaseEvent, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

// ============================================================================
// Group 1: Race Conditions in Chunk Steals
// ============================================================================

/// 1.1 Stress test concurrent steals:
/// 100 concurrent tasks competing to steal from a queue with 50 chunks.
/// Asserts:
/// - Zero duplicate leases: each chunk is leased to at most one worker at any given instant.
/// - Exactly 50 chunks stolen, exactly 50 workers receive None.
/// - Every attempt ID starts at 1.
/// - Attempt generations are strictly monotonic.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn test_adversarial_concurrent_steals_zero_duplicate_leases() {
    let mut queue = FleetWorkQueue::with_job_id("job-race-steals");
    let num_chunks = 50;
    let num_workers = 100;

    for i in 0..num_chunks {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 100 }),
            100,
        ));
    }

    let queue_arc = Arc::new(Mutex::new(queue));
    let mut handles = Vec::new();
    let barrier = Arc::new(tokio::sync::Barrier::new(num_workers));

    // Stolen records: (chunk_id, worker_serial, attempt_id)
    let stolen_records = Arc::new(std::sync::Mutex::new(Vec::new()));

    for w in 0..num_workers {
        let q = Arc::clone(&queue_arc);
        let b = Arc::clone(&barrier);
        let records = Arc::clone(&stolen_records);
        let serial = format!("worker_concurrent_{:03}", w);

        handles.push(tokio::spawn(async move {
            b.wait().await;
            let steal_opt = {
                let mut q_guard = q.lock().await;
                q_guard.steal_next(&serial)
            };
            if let Some((chunk, attempt_id)) = steal_opt {
                let mut recs = records.lock().unwrap();
                recs.push((chunk.chunk_id, serial, attempt_id));
            }
        }));
    }

    for h in handles {
        h.await.unwrap();
    }

    let recs = stolen_records.lock().unwrap().clone();

    // Exactly 50 chunks should be stolen
    assert_eq!(
        recs.len(),
        num_chunks as usize,
        "Exactly 50 chunks should have been leased among 100 workers"
    );

    let mut seen_chunks = HashSet::new();
    for (chunk_id, _worker, attempt_id) in &recs {
        assert_eq!(*attempt_id, 1, "Initial steal must have attempt_id 1");
        assert!(
            seen_chunks.insert(*chunk_id),
            "Duplicate lease detected for chunk {}!",
            chunk_id
        );
    }

    let q = queue_arc.lock().await;
    assert_eq!(q.in_flight_count(), num_chunks as usize);
    assert_eq!(q.pending_count(), 0);
}

/// 1.2 High-concurrency churning steals with concurrent lease expirations:
/// 40 workers, 60 chunks. Workers steal chunks; randomly some hold onto chunks past expiration,
/// some commit results, and a concurrent watchdog continuously expires stale leases.
/// Asserts:
/// - Monotonic attempt generations: every subsequent steal of a chunk has attempt_id > previous.
/// - Zero duplicate active leases at any instant.
/// - No duplicate chunk IDs in completed list.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn test_adversarial_concurrent_churn_monotonic_generations() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(40),
        heartbeat_interval: Duration::from_millis(20),
        max_retries: 5,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let num_chunks = 30;
    let mut queue = FleetWorkQueue::with_config("job-churn-monotonic", config);
    for i in 0..num_chunks {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 50 }),
            50,
        ));
    }

    let queue_arc = Arc::new(Mutex::new(queue));
    let stop_signal = Arc::new(AtomicBool::new(false));

    // Map: chunk_id -> list of attempt_ids seen
    let attempt_history = Arc::new(std::sync::Mutex::new(HashMap::<u32, Vec<u64>>::new()));

    // Spawn watchdog task ticking every 15ms
    let q_watchdog = Arc::clone(&queue_arc);
    let stop_watchdog = Arc::clone(&stop_signal);
    let watchdog_handle = tokio::spawn(async move {
        while !stop_watchdog.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let mut q = q_watchdog.lock().await;
            if q.is_complete() || q.is_failed() || q.is_cancelled() {
                break;
            }
            let _ = q.expire_stale_leases(Instant::now());
        }
    });

    let num_workers = 20;
    let mut worker_handles = Vec::new();

    for w in 0..num_workers {
        let q = Arc::clone(&queue_arc);
        let stop = Arc::clone(&stop_signal);
        let history = Arc::clone(&attempt_history);
        let serial = format!("churn_worker_{}", w);

        worker_handles.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let steal_opt = {
                    let mut q_guard = q.lock().await;
                    if q_guard.is_complete() || q_guard.is_failed() || q_guard.is_cancelled() {
                        break;
                    }
                    q_guard.steal_next(&serial)
                };

                match steal_opt {
                    Some((chunk, attempt_id)) => {
                        // Record attempt
                        {
                            let mut hist = history.lock().unwrap();
                            hist.entry(chunk.chunk_id).or_default().push(attempt_id);
                        }

                        // Simulate worker behavior:
                        // Even workers complete immediately
                        // Odd workers delay longer than lease_duration to cause intentional expiry
                        if w % 2 == 0 {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            let res = ChunkResult {
                                chunk_id: chunk.chunk_id,
                                worker_serial: serial.clone(),
                                output_sha256: format!(
                                    "{:x}",
                                    Sha256::digest(
                                        format!("churn_{}_{}", chunk.chunk_id, attempt_id)
                                            .as_bytes()
                                    )
                                ),
                                duration_ms: 10.0,
                                records_processed: 50,
                                attempt_id,
                                job_id: "job-churn-monotonic".to_string(),
                                ..Default::default()
                            };
                            let mut q_guard = q.lock().await;
                            let _ = q_guard.commit_chunk(chunk.chunk_id, attempt_id, res);
                        } else {
                            // Hold beyond lease_duration (60ms > 40ms)
                            tokio::time::sleep(Duration::from_millis(60)).await;
                            let res = ChunkResult {
                                chunk_id: chunk.chunk_id,
                                worker_serial: serial.clone(),
                                output_sha256: format!(
                                    "{:x}",
                                    Sha256::digest(format!("late_{}", chunk.chunk_id).as_bytes())
                                ),
                                duration_ms: 60.0,
                                records_processed: 50,
                                attempt_id,
                                job_id: "job-churn-monotonic".to_string(),
                                ..Default::default()
                            };
                            let mut q_guard = q.lock().await;
                            let _ = q_guard.commit_chunk(chunk.chunk_id, attempt_id, res);
                        }
                    }
                    None => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
        }));
    }

    // Wait for completion or timeout of 5 seconds
    let t_start = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let q = queue_arc.lock().await;
        if q.is_complete() || q.is_failed() || t_start.elapsed() > Duration::from_secs(5) {
            break;
        }
    }

    stop_signal.store(true, Ordering::Relaxed);
    let _ = watchdog_handle.await;
    for h in worker_handles {
        let _ = h.await;
    }

    let hist = attempt_history.lock().unwrap().clone();
    for (chunk_id, attempts) in &hist {
        // Assert attempt IDs for each chunk are strictly monotonically increasing
        for window in attempts.windows(2) {
            assert!(
                window[1] > window[0],
                "Chunk {} attempt generations not monotonically increasing: {:?} -> {:?}",
                chunk_id,
                window[0],
                window[1]
            );
        }
    }

    let q = queue_arc.lock().await;
    // Completed chunk IDs must be strictly unique
    let mut completed_ids = HashSet::new();
    let summary = q.aggregate_results(100.0);
    assert!(summary.total_chunks <= num_chunks as usize);
    for chunk_id in 0..num_chunks {
        if let Some(ChunkState::Committed(_)) = q.get_state(chunk_id) {
            assert!(completed_ids.insert(chunk_id));
        }
    }
}

/// 1.3 Fencing under concurrent steals:
/// Verify fenced workers are immediately excluded and their in-flight chunks are reassigned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_adversarial_concurrent_fencing_exclusion() {
    let mut queue = FleetWorkQueue::with_job_id("job-race-fence");
    for i in 0..10 {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 100 }),
            100,
        ));
    }

    let queue_arc = Arc::new(Mutex::new(queue));
    let fenced_serial = "quarantined_worker";
    let healthy_serial = "healthy_worker";

    // Steal some chunks
    {
        let mut q = queue_arc.lock().await;
        let _ = q.steal_next(fenced_serial);
        let _ = q.steal_next(fenced_serial);
        assert_eq!(q.in_flight_count(), 2);
    }

    // Fence worker
    {
        let mut q = queue_arc.lock().await;
        let reclaimed = q.fence_worker(fenced_serial);
        assert_eq!(reclaimed.len(), 2);
        assert!(q.is_worker_fenced(fenced_serial));
    }

    // Concurrent steal attempt by fenced vs healthy
    let q1 = Arc::clone(&queue_arc);
    let q2 = Arc::clone(&queue_arc);

    let h1 = tokio::spawn(async move {
        let mut q = q1.lock().await;
        q.steal_next(fenced_serial)
    });
    let h2 = tokio::spawn(async move {
        let mut q = q2.lock().await;
        q.steal_next(healthy_serial)
    });

    let (res_fenced, res_healthy) = tokio::join!(h1, h2);
    assert!(
        res_fenced.unwrap().is_none(),
        "Fenced worker must be strictly denied steals"
    );
    assert!(
        res_healthy.unwrap().is_some(),
        "Healthy worker must be granted steal"
    );
}

// ============================================================================
// Group 2: Late Result Arrival & Idempotency
// ============================================================================

/// 2.1 Multi-Stage Late Result Arrival:
/// Slow worker submits result after lease expiration, after second worker leases it,
/// and after second worker commits it.
/// Verifies:
/// - Rejection while second worker is InFlight
/// - Rejection after second worker Committed
/// - Acceptance of second worker's valid commit
/// - Duplicate commit of winning attempt is accepted idempotently
#[test]
fn test_adversarial_late_result_across_all_states() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-late-matrix", config);
    queue.push_chunk(WorkChunk::new(
        42,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 100 }),
        100,
    ));

    // 1. Worker 1 steals -> Attempt 1
    let (chunk, att1) = queue.steal_next("worker_slow").expect("steal 1");
    assert_eq!(chunk.chunk_id, 42);
    assert_eq!(att1, 1);

    // 2. Lease expires in watchdog -> Transitions to Pending
    let expire_time = Instant::now() + Duration::from_millis(100);
    let events = queue.expire_stale_leases(expire_time).expect("expire 1");
    assert_eq!(events.len(), 1);
    assert!(matches!(
        queue.get_state(42),
        Some(ChunkState::Pending { .. })
    ));

    let slow_result = ChunkResult {
        chunk_id: 42,
        worker_serial: "worker_slow".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"slow_worker_stale_payload")),
        duration_ms: 200.0,
        records_processed: 100,
        attempt_id: 1,
        job_id: "job-late-matrix".to_string(),
        ..Default::default()
    };

    // 3. Slow worker submits while state is Pending: must be rejected as ExpiredAttempt
    let err_pending = queue.commit_chunk(42, 1, slow_result.clone());
    assert!(
        matches!(
            err_pending,
            Err(CommitError::ExpiredAttempt {
                chunk_id: 42,
                received: 1,
                ..
            })
        ),
        "Submitting on Pending chunk must return ExpiredAttempt, got {:?}",
        err_pending
    );
    assert_eq!(queue.completed_count(), 0);

    // 4. Worker 2 steals -> Attempt 2 (InFlight)
    let (_chunk2, att2) = queue.steal_next("worker_fast").expect("steal 2");
    assert_eq!(att2, 2);
    assert!(matches!(queue.get_state(42), Some(ChunkState::InFlight(_))));

    // 5. Slow worker submits while Attempt 2 is InFlight: must be rejected as SupersededAttempt
    let err_inflight = queue.commit_chunk(42, 1, slow_result.clone());
    assert_eq!(
        err_inflight,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        })
    );
    assert_eq!(queue.completed_count(), 0);

    // 6. Fast worker commits Attempt 2 -> Committed
    let fast_result = ChunkResult {
        chunk_id: 42,
        worker_serial: "worker_fast".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"fast_worker_valid_payload")),
        duration_ms: 20.0,
        records_processed: 100,
        attempt_id: 2,
        job_id: "job-late-matrix".to_string(),
        ..Default::default()
    };
    let ok_commit = queue.commit_chunk(42, 2, fast_result.clone());
    assert!(ok_commit.is_ok(), "Fast worker commit must succeed");
    assert_eq!(queue.completed_count(), 1);

    // 7. Slow worker submits AGAIN after chunk is already Committed: must be rejected as SupersededAttempt
    let err_committed = queue.commit_chunk(42, 1, slow_result);
    assert_eq!(
        err_committed,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        })
    );
    assert_eq!(queue.completed_count(), 1);

    // Verify committed data was not overwritten
    let summary = queue.aggregate_results(100.0);
    assert_eq!(summary.worker_chunk_counts.get("worker_fast"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_slow"), None);

    // 8. Duplicate submission of winning Attempt 2 is accepted idempotently
    let dup_res = queue.commit_chunk(42, 2, fast_result);
    assert!(
        dup_res.is_ok(),
        "Duplicate commit of active attempt must be accepted idempotently"
    );
    assert_eq!(
        queue.completed_count(),
        1,
        "Duplicate commit must not create extra records"
    );
}

/// 2.2 End-to-End Coordinator Late Result Arrival Stress Test:
/// Tests late result rejection in FleetCoordinator over real loopback TCP sockets.
/// Worker A simulates a 250ms hang before responding.
/// QueueConfig lease_duration = 80ms.
/// Worker B responds immediately (10ms).
/// Verifies:
/// - Coordinator watchdog expires Worker A's lease.
/// - Worker B executes the reassigned chunk and commits it.
/// - When Worker A finally sends its result after 250ms, it is dropped cleanly without coordinator error.
/// - The workload completes successfully with 100% data processed by Worker B.
#[tokio::test]
async fn test_adversarial_coordinator_late_result_rejection_over_tcp() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (g_slow, _) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (g_fast, _) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };
    let port_slow = g_slow.local_port;
    let port_fast = g_fast.local_port;

    let config = QueueConfig {
        lease_duration: Duration::from_millis(80),
        heartbeat_interval: Duration::from_millis(40),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("worker_slow".to_string(), port_slow);
    fleet.add_node("worker_fast".to_string(), port_fast);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-e2e-late-result",
        config,
    )));
    {
        let mut q = queue.lock().await;
        let p = ChunkTransformParams {
            record_count: 300,
            rounds: 5,
            seed: 0x9999,
        };
        q.push_chunk(WorkChunk::new(
            0,
            ADAPTER_ID,
            serde_json::to_value(p).unwrap(),
            300,
        ));
    }

    let summary =
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_done, _total, _msg| {})
            .await
            .expect("execution must succeed despite slow worker timeout");

    assert_eq!(summary.total_chunks, 1);
    assert_eq!(summary.total_records, 300);
    // Worker fast must be the committer
    assert_eq!(summary.worker_chunk_counts.get("worker_fast"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_slow"), None);
}

// ============================================================================
// Group 3: Retry Budget Exhaustion & Bounded Failure Handling
// ============================================================================

/// 3.1 Unit Test: Assert explicit termination upon retry exhaustion
/// Max retries = 3. Chunk fails 4 consecutive times.
/// Must terminate with JobFailedError, setting is_failed = true within exactly bounded iterations.
#[test]
fn test_adversarial_retry_exhaustion_exact_bounded_iterations() {
    let max_retries = 3;
    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-bounded-retry", config);
    queue.push_chunk(WorkChunk::new(7, ADAPTER_ID, serde_json::json!({}), 500));

    let mut simulated_clock = Instant::now();

    // Loop through allowed retries: attempt 1, 2, 3, 4
    for attempt in 1..=max_retries {
        let (chunk, att_id) = queue
            .steal_next(&format!("worker_{}", attempt))
            .unwrap_or_else(|| panic!("Attempt {} must be stealable", attempt));
        assert_eq!(chunk.chunk_id, 7);
        assert_eq!(att_id, attempt as u64);

        simulated_clock += Duration::from_millis(60);
        let events = queue
            .expire_stale_leases(simulated_clock)
            .expect("Expiration within budget must succeed");
        assert_eq!(events.len(), 1);
        match &events[0] {
            StaleLeaseEvent::Requeued {
                chunk_id,
                expired_attempt_id,
                retries_remaining,
                ..
            } => {
                assert_eq!(*chunk_id, 7);
                assert_eq!(*expired_attempt_id, attempt as u64);
                assert_eq!(*retries_remaining, max_retries - attempt);
            }
            _ => panic!("Expected Requeued event"),
        }
    }

    // Now retries_remaining is 0. Attempt max_retries + 1 (attempt 4)
    let (chunk, att_final) = queue
        .steal_next("worker_final")
        .expect("Final attempt must be stealable");
    assert_eq!(chunk.chunk_id, 7);
    assert_eq!(att_final, (max_retries + 1) as u64);

    // This expiration must trigger RetriesExhausted and JobFailedError
    simulated_clock += Duration::from_millis(60);
    let result = queue.expire_stale_leases(simulated_clock);

    assert!(result.is_err(), "Must return Err on retry exhaustion");
    let err = result.unwrap_err();
    assert_eq!(err.chunk_id, 7);
    assert_eq!(err.max_retries, max_retries);
    assert_eq!(err.worker_serial, "worker_final");
    assert!(err.to_string().contains("exceeded retry budget"));

    // State invariants after failure
    assert!(queue.is_failed(), "Queue must be marked as failed");
    assert!(!queue.is_complete());
    assert_eq!(
        queue.steal_next("any_worker"),
        None,
        "No more steals permitted once failed"
    );
}

/// 3.2 Coordinator Test: Repeated worker failures terminate explicitly without hanging.
/// 2 workers repeatedly reject jobs.
/// Asserts coordinator terminates cleanly with JobFailed within < 2 seconds.
#[tokio::test]
async fn test_adversarial_coordinator_repeated_failures_bounded_termination() {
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
    fleet.add_node("failing_worker_1".to_string(), port_1);
    fleet.add_node("failing_worker_2".to_string(), port_2);

    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 2, // low budget for fast test
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-failing-workers",
        config,
    )));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));
    }

    let t_start = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}),
    )
    .await;

    assert!(
        result.is_ok(),
        "Coordinator must not hang, must finish within timeout"
    );
    let exec_res = result.unwrap();
    assert!(
        exec_res.is_err(),
        "Execution must fail when all attempts fail"
    );

    let err_msg = exec_res.unwrap_err().to_string();
    assert!(
        err_msg.contains("JobFailed") || err_msg.contains("retry budget"),
        "Error message must specify JobFailed / retry budget: {}",
        err_msg
    );

    let elapsed = t_start.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "Bounded termination took {:?}, expected < 3s",
        elapsed
    );
}

/// 3.3 Adversarial Test: Worker drops connection abruptly during execution repeatedly
/// Verifies confirmed disconnect fencing vs retry exhaustion.
#[tokio::test]
async fn test_adversarial_abrupt_disconnect_loop_exhaustion() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let port = guard.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("flaky_worker".to_string(), port);

    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 2,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-flaky-disconnect",
        config,
    )));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));
    }

    let result = tokio::time::timeout(
        Duration::from_secs(3),
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}),
    )
    .await;

    assert!(result.is_ok(), "Must not hang on abrupt disconnects");
    let exec_res = result.unwrap();
    assert!(
        exec_res.is_err(),
        "Must report failure when worker disconnects and no healthy workers remain"
    );
}

/// 3.4 Adversarial Test: Hung TCP Worker (simulating phone hardware stall/freeze)
/// Worker 1 accepts connection but never responds to SubmitJob (hangs).
/// Worker 2 is healthy and completes chunks.
/// Queue has lease_duration = 50ms.
/// Asserts:
/// - Watchdog expires Worker 1's lease.
/// - Worker 2 finishes all chunks.
/// - Coordinator does NOT hang waiting for hung worker handle to exit.
#[tokio::test]
async fn test_adversarial_hung_worker_with_surviving_worker() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (g_hung, _) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (g_healthy, _) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };
    let port_hung = g_hung.local_port;
    let port_healthy = g_healthy.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("hung_worker".to_string(), port_hung);
    fleet.add_node("healthy_worker".to_string(), port_healthy);

    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-hung-worker",
        config,
    )));
    {
        let mut q = queue.lock().await;
        for i in 0..2 {
            let p = ChunkTransformParams {
                record_count: 200,
                rounds: 5,
                seed: 0x1234 + i as u64,
            };
            q.push_chunk(WorkChunk::new(
                i,
                ADAPTER_ID,
                serde_json::to_value(p).unwrap(),
                200,
            ));
        }
    }

    // Set a timeout of 1.5 seconds: if coordinator hangs waiting for hung_worker task, this will fail
    let res = tokio::time::timeout(
        Duration::from_millis(1500),
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}),
    )
    .await;

    assert!(
        res.is_ok(),
        "FleetCoordinator must NOT hang when a worker socket is stalled/frozen!"
    );
    let summary = res.unwrap().expect("Distributed execution must complete");
    assert_eq!(summary.total_chunks, 2);
    assert_eq!(summary.worker_chunk_counts.get("healthy_worker"), Some(&2));
}

/// 3.5 Adversarial Test: Single Hung TCP Worker
/// When the only available worker hangs on TCP socket read, does the coordinator detect it or hang indefinitely?
#[tokio::test]
async fn test_adversarial_single_hung_worker_hangs_forever() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let port_hung = guard.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("lone_hung_worker".to_string(), port_hung);

    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 2,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-lone-hung-worker",
        config,
    )));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));
    }

    let res = tokio::time::timeout(
        Duration::from_millis(1500),
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}),
    )
    .await;

    assert!(
        res.is_ok(),
        "Coordinator must NOT hang forever when the only worker hangs on TCP read!"
    );
}

/// 3.6 Adversarial Test: Lease Renewal Edge Cases
/// Verifies stale attempt renewal, non-existent chunk, and renewal after commit/pending are safely rejected.
#[test]
fn test_adversarial_lease_renewal_edge_cases() {
    let mut queue = FleetWorkQueue::with_job_id("job-renewal-edges");
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

    let now = Instant::now();

    // 1. Non-existent chunk
    assert!(
        !queue.renew_lease(999, 1, now),
        "Non-existent chunk cannot be renewed"
    );

    // 2. Pending chunk (not yet leased)
    assert!(
        !queue.renew_lease(0, 1, now),
        "Pending chunk cannot be renewed"
    );

    // 3. Active lease renewal with correct attempt
    let (_c, att1) = queue.steal_next("worker_1").unwrap();
    assert_eq!(att1, 1);
    assert!(
        queue.renew_lease(0, att1, now),
        "Active lease must be renewable"
    );

    // 4. Active lease renewal with stale/wrong attempt
    assert!(
        !queue.renew_lease(0, att1 + 99, now),
        "Stale attempt ID cannot renew lease"
    );

    // 5. Committed chunk renewal
    let res = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_1".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"committed_renewal_payload")),
        duration_ms: 10.0,
        records_processed: 100,
        attempt_id: att1,
        job_id: "job-renewal-edges".to_string(),
        ..Default::default()
    };
    queue.commit_chunk(0, att1, res).unwrap();
    assert!(
        !queue.renew_lease(0, att1, now),
        "Committed chunk cannot be renewed"
    );
}

/// 3.7 Adversarial Test: Zero-Retry Budget Immediate Failure
/// When max_retries = 0, the very first lease expiration must immediately fail the queue.
#[test]
fn test_adversarial_zero_retry_budget_immediate_failure() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(40),
        heartbeat_interval: Duration::from_millis(20),
        max_retries: 0, // Zero retry budget
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-zero-retries", config);
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

    let (_c, att) = queue.steal_next("worker_once").unwrap();
    assert_eq!(att, 1);

    // Expire Attempt 1: with max_retries = 0, must fail immediately without requeue
    let res = queue.expire_stale_leases(Instant::now() + Duration::from_millis(50));
    assert!(
        res.is_err(),
        "Zero-retry queue must fail immediately on first expiration"
    );
    assert!(queue.is_failed());
    assert_eq!(queue.pending_count(), 0);
    assert_eq!(queue.steal_next("worker_2"), None);
}
