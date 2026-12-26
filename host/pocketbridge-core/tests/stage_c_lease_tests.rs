mod common;

use pocketbridge_core::{
    ChunkResult, ChunkState, ChunkTransformParams, CommitError, FleetCoordinator, FleetManager,
    FleetWorkQueue, QueueConfig, StaleLeaseEvent, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[test]
fn test_unique_job_chunk_attempt_tracking() {
    let mut queue = FleetWorkQueue::with_job_id("job-alpha-99");
    assert_eq!(queue.job_id(), "job-alpha-99");

    for i in 0..3 {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 500 }),
            500,
        ));
    }

    assert_eq!(queue.pending_count(), 3);

    // Verify ChunkKey tagging
    let k0 = queue.chunk_key(0);
    assert_eq!(k0.job_id, "job-alpha-99");
    assert_eq!(k0.chunk_id, 0);

    // Worker 1 steals chunk 0 -> attempt 1
    let (c0, att1) = queue.steal_next("worker_1").expect("steal chunk 0");
    assert_eq!(c0.chunk_id, 0);
    assert_eq!(att1, 1);
    assert_eq!(queue.current_attempt_id(0), Some(1));

    let att_key1 = queue.active_attempt_key(0).expect("active attempt key");
    assert_eq!(att_key1.job_id, "job-alpha-99");
    assert_eq!(att_key1.chunk_id, 0);
    assert_eq!(att_key1.attempt_id, 1);

    // Expire lease for chunk 0
    let events = queue
        .expire_stale_leases(Instant::now() + Duration::from_secs(10))
        .expect("expire succeeds");
    assert_eq!(events.len(), 1);

    // Worker 2 steals chunk 0 -> attempt 2 (monotonic increase)
    let (c0_retry, att2) = queue.steal_next("worker_2").expect("steal chunk 0 retry");
    assert_eq!(c0_retry.chunk_id, 0);
    assert_eq!(att2, 2);
    assert_eq!(queue.current_attempt_id(0), Some(2));

    let att_key2 = queue.active_attempt_key(0).expect("active attempt key");
    assert_eq!(att_key2.attempt_id, 2);
    assert_ne!(att_key1, att_key2);
}

#[test]
fn test_monotonic_attempt_generations_and_lease_timeout_expiration() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(80),
        heartbeat_interval: Duration::from_millis(40),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-monotonic", config);
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 100 }),
        100,
    ));

    // Attempt 1
    let (chunk, att1) = queue.steal_next("worker_a").expect("steal att 1");
    assert_eq!(chunk.chunk_id, 0);
    assert_eq!(att1, 1);
    assert!(
        matches!(queue.get_state(0), Some(ChunkState::InFlight(lease)) if lease.attempt_id == 1)
    );

    // Expire Attempt 1
    let now = Instant::now() + Duration::from_millis(100);
    let events = queue.expire_stale_leases(now).expect("expire att 1");
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0],
        StaleLeaseEvent::Requeued {
            chunk_id: 0,
            expired_attempt_id: 1,
            worker_serial: "worker_a".to_string(),
            retries_remaining: 2,
        }
    );

    // Attempt 2
    let (chunk, att2) = queue.steal_next("worker_b").expect("steal att 2");
    assert_eq!(chunk.chunk_id, 0);
    assert_eq!(att2, 2);
    assert!(att2 > att1, "Attempt IDs must be monotonically increasing");

    // Expire Attempt 2
    let now2 = Instant::now() + Duration::from_millis(200);
    let events2 = queue.expire_stale_leases(now2).expect("expire att 2");
    assert_eq!(events2.len(), 1);
    assert_eq!(
        events2[0],
        StaleLeaseEvent::Requeued {
            chunk_id: 0,
            expired_attempt_id: 2,
            worker_serial: "worker_b".to_string(),
            retries_remaining: 1,
        }
    );

    // Attempt 3
    let (chunk, att3) = queue.steal_next("worker_c").expect("steal att 3");
    assert_eq!(chunk.chunk_id, 0);
    assert_eq!(att3, 3);
    assert!(att3 > att2);
}

#[test]
fn test_reassignment_of_timed_out_chunks_within_deadline() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-reassign", config);
    queue.push_chunk(WorkChunk::new(
        10,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 200 }),
        200,
    ));

    // Worker 1 steals chunk 10
    let (c10, att1) = queue.steal_next("worker_slow").expect("steal");
    assert_eq!(c10.chunk_id, 10);
    assert_eq!(att1, 1);

    // Simulate expiration
    let future_time = Instant::now() + Duration::from_millis(60);

    // Measure reassignment time to healthy worker
    let t_start = Instant::now();
    let events = queue
        .expire_stale_leases(future_time)
        .expect("expiration ok");
    assert_eq!(events.len(), 1);

    let stolen = queue.steal_next("worker_fast");
    let elapsed = t_start.elapsed();

    // Must be reassigned within <= 100 ms target
    assert!(
        elapsed <= Duration::from_millis(100),
        "Reassignment latency was {:?}, expected <= 100ms",
        elapsed
    );

    let (reassigned_chunk, att2) = stolen.expect("reassigned immediately");
    assert_eq!(reassigned_chunk.chunk_id, 10);
    assert_eq!(att2, 2);
}

#[test]
fn test_idempotent_rejection_of_late_superseded_and_expired_attempts() {
    let mut queue = FleetWorkQueue::with_job_id("job-dedup");
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 1000 }),
        1000,
    ));

    // Attempt 1 leased to worker_a
    let (_c0, att1) = queue.steal_next("worker_a").unwrap();
    assert_eq!(att1, 1);

    // Attempt 1 expires and is requeued
    let _ = queue.expire_stale_leases(Instant::now() + Duration::from_secs(10));

    // Attempt 2 leased to worker_b
    let (_c0, att2) = queue.steal_next("worker_b").unwrap();
    assert_eq!(att2, 2);

    let hash_a = format!("{:x}", Sha256::digest(b"payload_from_worker_a"));
    let hash_b = format!("{:x}", Sha256::digest(b"payload_from_worker_b"));

    let result_a = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_a".to_string(),
        output_sha256: hash_a,
        duration_ms: 10.0,
        records_processed: 1000,
        attempt_id: 1,
        job_id: "job-dedup".to_string(),
        ..Default::default()
    };

    // Late result from superseded attempt 1 must be rejected idempotently
    let res = queue.commit_chunk(0, 1, result_a.clone());
    assert_eq!(
        res,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1,
        })
    );
    assert_eq!(queue.completed_count(), 0);

    // Valid result from active attempt 2 commits successfully
    let result_b = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_b".to_string(),
        output_sha256: hash_b.clone(),
        duration_ms: 8.0,
        records_processed: 1000,
        attempt_id: 2,
        job_id: "job-dedup".to_string(),
        ..Default::default()
    };

    let res_b = queue.commit_chunk(0, 2, result_b);
    assert!(res_b.is_ok(), "Commit from active attempt 2 must succeed");
    assert_eq!(queue.completed_count(), 1);

    // Now chunk 0 is Committed. Late result from attempt 1 arrives AGAIN:
    let res_late = queue.commit_chunk(0, 1, result_a);
    assert_eq!(
        res_late,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1,
        })
    );

    // Verify committed result remains permanent and was not overwritten
    assert_eq!(queue.completed_count(), 1);
    let summary = queue.aggregate_results(100.0);
    assert_eq!(summary.worker_chunk_counts.get("worker_b"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_a"), None);

    // Duplicate submission of successful attempt 2 is accepted idempotently
    let duplicate_b = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_b".to_string(),
        output_sha256: hash_b,
        duration_ms: 8.0,
        records_processed: 1000,
        attempt_id: 2,
        job_id: "job-dedup".to_string(),
        ..Default::default()
    };
    let res_dup = queue.commit_chunk(0, 2, duplicate_b);
    assert!(
        res_dup.is_ok(),
        "Duplicate commit of same attempt is idempotent Ok"
    );
    assert_eq!(
        queue.completed_count(),
        1,
        "Duplicate commit does not increment count"
    );
}

#[test]
fn test_worker_mismatch_rejection() {
    let mut queue = FleetWorkQueue::with_job_id("job-mismatch");
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

    let (_chunk, att) = queue.steal_next("worker_authorized").unwrap();

    let bogus_result = ChunkResult {
        chunk_id: 0,
        worker_serial: "worker_imposter".to_string(),
        output_sha256: format!("{:x}", Sha256::digest(b"imposter_unauthorized_payload")),
        duration_ms: 1.0,
        records_processed: 100,
        attempt_id: att,
        job_id: "job-mismatch".to_string(),
        ..Default::default()
    };

    let res = queue.commit_chunk(0, att, bogus_result);
    assert_eq!(
        res,
        Err(CommitError::WorkerMismatch {
            active_worker: "worker_authorized".to_string(),
            submitted_worker: "worker_imposter".to_string(),
        })
    );
    assert_eq!(queue.completed_count(), 0);
}

#[test]
fn test_completed_chunks_remain_permanent_after_worker_disconnect() {
    let mut queue = FleetWorkQueue::with_job_id("job-permanent");
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));
    queue.push_chunk(WorkChunk::new(1, ADAPTER_ID, serde_json::json!({}), 100));

    // Worker A steals and completes Chunk 0
    let (_c0, att0) = queue.steal_next("worker_a").unwrap();
    queue
        .commit_chunk(
            0,
            att0,
            ChunkResult {
                chunk_id: 0,
                worker_serial: "worker_a".to_string(),
                output_sha256: format!("{:x}", Sha256::digest(b"permanent_chunk_0")),
                duration_ms: 5.0,
                records_processed: 100,
                attempt_id: att0,
                job_id: "job-permanent".to_string(),
                ..Default::default()
            },
        )
        .expect("commit chunk 0");

    assert_eq!(queue.completed_count(), 1);

    // Worker A steals Chunk 1
    let (_c1, _att1) = queue.steal_next("worker_a").unwrap();
    assert_eq!(queue.in_flight_count(), 1);

    // Worker A disconnects -> worker fenced
    let reclaimed = queue.fence_worker("worker_a");
    assert_eq!(reclaimed, vec![1], "Only in-flight chunk 1 is reclaimed");

    // Chunk 0 MUST remain permanent in Committed state
    assert!(
        matches!(queue.get_state(0), Some(ChunkState::Committed(_))),
        "Chunk 0 must remain Committed"
    );
    assert_eq!(queue.completed_count(), 1);

    // Worker B steals Chunk 1 and completes it
    let (c1_b, att1_b) = queue
        .steal_next("worker_b")
        .expect("worker B steals chunk 1");
    assert_eq!(c1_b.chunk_id, 1);
    queue
        .commit_chunk(
            1,
            att1_b,
            ChunkResult {
                chunk_id: 1,
                worker_serial: "worker_b".to_string(),
                output_sha256: format!("{:x}", Sha256::digest(b"permanent_chunk_1")),
                duration_ms: 4.0,
                records_processed: 100,
                attempt_id: att1_b,
                job_id: "job-permanent".to_string(),
                ..Default::default()
            },
        )
        .expect("commit chunk 1");

    assert!(queue.is_complete());
    assert_eq!(queue.completed_count(), 2);
}

#[test]
fn test_retry_budget_exhaustion_fails_explicitly_without_hanging() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(50),
        heartbeat_interval: Duration::from_millis(25),
        max_retries: 2,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-retry-exhaustion", config);
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 500));

    // Attempt 1 -> timeout
    let (_c, att1) = queue.steal_next("worker_1").unwrap();
    assert_eq!(att1, 1);
    let _ = queue.expire_stale_leases(Instant::now() + Duration::from_millis(60));

    // Attempt 2 -> timeout
    let (_c, att2) = queue.steal_next("worker_2").unwrap();
    assert_eq!(att2, 2);
    let _ = queue.expire_stale_leases(Instant::now() + Duration::from_millis(120));

    // Attempt 3 -> timeout (retries exhausted, max_retries = 2)
    let (_c, att3) = queue.steal_next("worker_3").unwrap();
    assert_eq!(att3, 3);
    let res = queue.expire_stale_leases(Instant::now() + Duration::from_millis(180));

    // Must return JobFailedError
    assert!(res.is_err());
    let err = res.unwrap_err();
    assert_eq!(err.chunk_id, 0);
    assert_eq!(err.max_retries, 2);

    assert!(queue.is_failed());
    assert!(queue.failure_reason().is_some());

    // Subsequent steals must return None
    assert!(queue.steal_next("worker_4").is_none());
    assert!(!queue.is_complete());
}

#[test]
fn test_job_cancellation_within_deadline_frees_all_leases() {
    let mut queue = FleetWorkQueue::with_job_id("job-cancel");
    for i in 0..10 {
        queue.push_chunk(WorkChunk::new(i, ADAPTER_ID, serde_json::json!({}), 100));
    }

    // Steal 3 chunks
    let _ = queue.steal_next("worker_1");
    let _ = queue.steal_next("worker_2");
    let _ = queue.steal_next("worker_3");

    assert_eq!(queue.in_flight_count(), 3);
    assert_eq!(queue.pending_count(), 7);

    let t_start = Instant::now();
    queue.cancel_job("Operator requested immediate stop");
    let elapsed = t_start.elapsed();

    // Cancellation deadline target: <= 500 ms
    assert!(
        elapsed <= Duration::from_millis(500),
        "Cancellation took {:?}, expected <= 500ms",
        elapsed
    );

    assert!(queue.is_cancelled());
    assert_eq!(
        queue.cancel_reason(),
        Some("Operator requested immediate stop")
    );
    assert_eq!(
        queue.in_flight_count(),
        0,
        "All worker leases must be freed"
    );
    assert_eq!(queue.pending_count(), 0, "Pending queue must be cleared");

    // All chunk states must be Cancelled
    for i in 0..10 {
        assert!(matches!(queue.get_state(i), Some(ChunkState::Cancelled)));
    }

    // Steals and commits fail on cancelled job
    assert!(queue.steal_next("worker_1").is_none());
    let res = queue.commit_chunk(
        0,
        1,
        ChunkResult {
            chunk_id: 0,
            worker_serial: "worker_1".to_string(),
            output_sha256: format!("{:x}", Sha256::digest(b"cancelled_chunk_payload")),
            duration_ms: 1.0,
            records_processed: 100,
            attempt_id: 1,
            job_id: "job-cancel".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(res, Err(CommitError::Cancelled(0)));
}

#[test]
fn test_health_fencing_prevents_unhealthy_workers() {
    let mut queue = FleetWorkQueue::with_job_id("job-fence");
    for i in 0..5 {
        queue.push_chunk(WorkChunk::new(i, ADAPTER_ID, serde_json::json!({}), 100));
    }

    // Worker 1 steals chunk 0
    let (_c0, _att) = queue.steal_next("unhealthy_phone").unwrap();
    assert_eq!(queue.in_flight_count(), 1);

    // Fence unhealthy_phone
    let reclaimed = queue.fence_worker("unhealthy_phone");
    assert_eq!(reclaimed, vec![0]);
    assert!(queue.is_worker_fenced("unhealthy_phone"));

    // Fenced worker cannot steal any work
    assert!(queue.steal_next("unhealthy_phone").is_none());

    // Healthy worker CAN steal reclaimed chunk 0
    let (c, _att) = queue
        .steal_next("healthy_phone")
        .expect("healthy worker steals");
    assert_eq!(c.chunk_id, 0);

    // Unfencing restores stealing capability
    queue.unfence_worker("unhealthy_phone");
    assert!(!queue.is_worker_fenced("unhealthy_phone"));
    let (c1, _att) = queue
        .steal_next("unhealthy_phone")
        .expect("unfenced worker steals");
    assert_eq!(c1.chunk_id, 1);
}

#[test]
fn test_lease_renewal_via_heartbeat() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(100),
        heartbeat_interval: Duration::from_millis(50),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-heartbeat", config);
    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

    let (_chunk, att) = queue.steal_next("worker_hb").unwrap();

    // At t = 60ms, worker sends heartbeat -> renew lease
    let t_hb = Instant::now() + Duration::from_millis(60);
    assert!(queue.renew_lease(0, att, t_hb));

    // At t = 110ms (past original 100ms expiration, but within renewed lease):
    let t_check = Instant::now() + Duration::from_millis(110);
    let events = queue.expire_stale_leases(t_check).unwrap();
    assert!(
        events.is_empty(),
        "Chunk must not expire while lease is renewed"
    );

    // At t = 180ms (past renewed expiration of 160ms):
    let t_expired = Instant::now() + Duration::from_millis(180);
    let events_expired = queue.expire_stale_leases(t_expired).unwrap();
    assert_eq!(
        events_expired.len(),
        1,
        "Chunk must expire after renewed deadline passes"
    );
}

#[tokio::test]
async fn test_coordinator_all_workers_disconnected_fails_explicitly() {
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
    fleet.add_node("offline_worker_1".to_string(), port_1);
    fleet.add_node("offline_worker_2".to_string(), port_2);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 1000));
    }

    // Must fail explicitly without hanging
    let result = FleetCoordinator::execute_distributed(&mut fleet, queue, |_d, _t, _m| {}).await;

    assert!(
        result.is_err(),
        "Coordinator must fail when all workers disconnect"
    );
    let err_msg = result.unwrap_err().to_string();
    assert!(
        err_msg.contains("JobFailed") || err_msg.contains("all active workers failed"),
        "Error message should contain detailed failure report: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_coordinator_mid_job_disconnect_surviving_worker_finishes() {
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
    let port_flaky = g1.local_port;
    let port_stable = g2.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("flaky_worker".to_string(), port_flaky);
    fleet.add_node("stable_worker".to_string(), port_stable);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    {
        let mut q = queue.lock().await;
        for i in 0..4 {
            let p = ChunkTransformParams {
                record_count: 500,
                rounds: 5,
                seed: 0x3000 + (i as u64) * 500,
            };
            q.push_chunk(WorkChunk::new(
                i,
                ADAPTER_ID,
                serde_json::to_value(p).unwrap(),
                500,
            ));
        }
    }

    let summary =
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_done, _total, _msg| {})
            .await
            .expect("distributed execution must succeed despite flaky worker unplug");

    assert_eq!(summary.total_chunks, 4);
    assert_eq!(summary.total_records, 2000);
    assert_eq!(summary.worker_chunk_counts.get("flaky_worker"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("stable_worker"), Some(&3));
}
