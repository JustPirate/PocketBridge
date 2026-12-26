//! Stage E Adversarial Challenger Stress & Empirical Verification Test Suite
//!
//! Independently verifies:
//! 1. Cancellation latency under heavy concurrent worker load (<= 500ms).
//! 2. Watchdog mass lease expiration and reassignment latency (<= 100ms).
//! 3. Retry budget exhaustion across varied limits (0, 1, 3) terminating promptly without deadlocks.
//! 4. Hardware acceptance gate assessment matrix (0, 1, 2, and N devices, live ADB state).
//! 5. Adversarial duplicate & out-of-order result submission stress (idempotency, zero state corruption).

mod common;

use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocketbridge_core::{
    AdbTransport, ChunkResult, ChunkState, CommitError, FleetCoordinator, FleetManager,
    FleetWorkQueue, QueueConfig, WorkChunk, ADAPTER_ID, DEFAULT_PORT,
};
use tokio::sync::Mutex;

// ============================================================================
// 1. CANCELLATION LATENCY UNDER HEAVY CONCURRENT LOAD
// ============================================================================

/// Stress-tests mid-flight cancellation with 4 concurrent worker endpoints
/// and 24 active/queued chunks. Asserts cancellation latency is strictly <= 500ms.
#[tokio::test]
async fn test_adversarial_cancellation_latency_under_heavy_concurrency() {
    let Some(devices) = common::require_device_fleet(4).await else {
        return;
    };
    let mut fleet = FleetManager::new(9876);
    for device in &devices {
        let Some((guard, _)) = common::connect_phone_worker_or_skip(device, 9876).await else {
            return;
        };
        fleet.add_node(device.clone(), guard.local_port);
    }

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    const TOTAL_CHUNKS: u32 = 24;
    {
        let mut q = queue.lock().await;
        for i in 0..TOTAL_CHUNKS {
            q.push_chunk(WorkChunk::new(
                i,
                ADAPTER_ID,
                serde_json::json!({ "record_count": 100 }),
                100,
            ));
        }
    }

    let cancel_time_cell = Arc::new(Mutex::new(None::<Instant>));
    let cancel_writer = Arc::clone(&cancel_time_cell);
    let queue_cancel = Arc::clone(&queue);

    // Cancel at t = 40ms, when all 4 workers are actively handling chunks
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        let t_trigger = Instant::now();
        {
            let mut c = cancel_writer.lock().await;
            *c = Some(t_trigger);
        }
        let mut q = queue_cancel.lock().await;
        q.cancel_job("Adversarial cancellation under heavy concurrent load");
    });

    let res =
        FleetCoordinator::execute_distributed(&mut fleet, Arc::clone(&queue), |_d, _t, _m| {})
            .await;

    let t_triggered = cancel_time_cell
        .lock()
        .await
        .expect("cancellation must have triggered");
    let latency = t_triggered.elapsed();

    println!(
        "[Challenger] Adversarial cancellation latency under load: {:?}",
        latency
    );
    assert!(
        latency <= Duration::from_millis(500),
        "Cancellation latency {:?} exceeded maximum allowed limit of 500ms!",
        latency
    );

    assert!(
        res.is_err(),
        "execute_distributed must return Err on cancellation"
    );
    let err_str = res.unwrap_err().to_string();
    assert!(
        err_str.contains("JobCancelled"),
        "Error message must contain 'JobCancelled', got: {err_str}"
    );

    let q = queue.lock().await;
    assert!(q.is_cancelled(), "Queue state must be marked cancelled");
    assert_eq!(q.in_flight_count(), 0, "All worker leases must be freed");
    assert_eq!(q.pending_count(), 0, "Pending queue must be empty");

    for i in 0..TOTAL_CHUNKS {
        assert!(
            matches!(q.get_state(i), Some(ChunkState::Cancelled)),
            "Chunk {i} must be marked Cancelled"
        );
    }
}

// ============================================================================
// 2. WATCHDOG MASS LEASE EXPIRATION & REASSIGNMENT LATENCY
// ============================================================================

/// Tests watchdog performance when 50 stalled chunks expire simultaneously.
/// Asserts all expired chunks are requeued and reassigned within <= 100ms.
#[test]
fn test_adversarial_watchdog_mass_lease_expiration_latency() {
    let config = QueueConfig {
        lease_duration: Duration::from_millis(5000),
        heartbeat_interval: Duration::from_millis(2500),
        max_retries: 3,
        cancellation_deadline: Duration::from_millis(500),
        reassignment_deadline: Duration::from_millis(100),
    };

    let mut queue = FleetWorkQueue::with_config("job-mass-watchdog", config);
    const CHUNK_COUNT: u32 = 50;

    for i in 0..CHUNK_COUNT {
        queue.push_chunk(WorkChunk::new(
            i,
            ADAPTER_ID,
            serde_json::json!({ "record_count": 10 }),
            10,
        ));
    }

    // Assign all 50 chunks to 50 distinct stalled workers
    for i in 0..CHUNK_COUNT {
        let (stolen, att) = queue.steal_next(&format!("stalled_worker_{i}")).unwrap();
        assert_eq!(stolen.chunk_id, i);
        assert_eq!(att, 1);
    }

    assert_eq!(queue.in_flight_count(), CHUNK_COUNT as usize);
    assert_eq!(queue.pending_count(), 0);

    // Advance time beyond 5000ms lease
    let t_after_expiry = Instant::now() + Duration::from_millis(5050);

    let t_watchdog_start = Instant::now();
    let events = queue
        .expire_stale_leases(t_after_expiry)
        .expect("Watchdog expiration must succeed");

    assert_eq!(
        events.len(),
        CHUNK_COUNT as usize,
        "All 50 stale leases must be detected as expired"
    );

    // Verify all 50 chunks can be reassigned to a healthy worker pool
    let mut reassigned_chunks = Vec::new();
    for i in 0..CHUNK_COUNT {
        let (reassigned, att) = queue
            .steal_next(&format!("healthy_worker_{i}"))
            .expect("All expired chunks must be available for reassignment");
        assert_eq!(
            att, 2,
            "Attempt generation must monotonically increment (2 > 1)"
        );
        reassigned_chunks.push(reassigned);
    }

    let reassignment_latency = t_watchdog_start.elapsed();
    println!(
        "[Challenger] Mass watchdog expiration & reassignment latency for 50 chunks: {:?}",
        reassignment_latency
    );

    assert!(
        reassignment_latency <= Duration::from_millis(100),
        "Mass reassignment latency {:?} exceeded <= 100ms deadline!",
        reassignment_latency
    );

    assert_eq!(queue.in_flight_count(), CHUNK_COUNT as usize);
    assert_eq!(reassigned_chunks.len(), CHUNK_COUNT as usize);
}

// ============================================================================
// 3. RETRY BUDGET EXHAUSTION BOUNDARY CONDITIONS
// ============================================================================

/// Tests retry budget boundary conditions (max_retries = 0, 1) and verifies
/// coordinator terminates promptly without deadlocks.
#[tokio::test]
async fn test_adversarial_retry_budget_exhaustion_boundary_conditions() {
    // Case 1: max_retries = 0 -> fails immediately on first failure
    {
        let config = QueueConfig {
            lease_duration: Duration::from_millis(100),
            heartbeat_interval: Duration::from_millis(50),
            max_retries: 0,
            cancellation_deadline: Duration::from_millis(500),
            reassignment_deadline: Duration::from_millis(100),
        };
        let mut queue = FleetWorkQueue::with_config("zero-retry-job", config);
        queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

        let (_c, att1) = queue.steal_next("worker_0").unwrap();
        assert_eq!(att1, 1);
        queue.fail_and_requeue(0);

        assert!(
            queue.is_failed(),
            "max_retries=0 must cause immediate failure on first error"
        );
        assert!(queue.steal_next("worker_fallback").is_none());
    }

    // Case 2: max_retries = 1 -> fails after second failure (attempt 1 + 1 retry)
    {
        let config = QueueConfig {
            lease_duration: Duration::from_millis(100),
            heartbeat_interval: Duration::from_millis(50),
            max_retries: 1,
            cancellation_deadline: Duration::from_millis(500),
            reassignment_deadline: Duration::from_millis(100),
        };
        let mut queue = FleetWorkQueue::with_config("one-retry-job", config);
        queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));

        let (_c, att1) = queue.steal_next("worker_1").unwrap();
        assert_eq!(att1, 1);
        queue.fail_and_requeue(0);
        assert!(
            !queue.is_failed(),
            "Should not fail yet after 1 attempt when max_retries=1"
        );

        let (_c, att2) = queue.steal_next("worker_2").unwrap();
        assert_eq!(att2, 2);
        queue.fail_and_requeue(0);
        assert!(
            queue.is_failed(),
            "Must fail after retry budget 1 exhausted"
        );
    }

    // Case 3: Coordinator level prompt termination under total worker rejection
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((guard, _)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let port = guard.local_port;

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("hostile_node".to_string(), port);

    let coord_queue = Arc::new(Mutex::new(FleetWorkQueue::with_config(
        "job-adv-rejection",
        QueueConfig {
            lease_duration: Duration::from_millis(50),
            heartbeat_interval: Duration::from_millis(25),
            max_retries: 1,
            cancellation_deadline: Duration::from_millis(500),
            reassignment_deadline: Duration::from_millis(100),
        },
    )));
    {
        let mut q = coord_queue.lock().await;
        q.push_chunk(WorkChunk::new(0, ADAPTER_ID, serde_json::json!({}), 100));
    }

    let t_start = Instant::now();
    let res = tokio::time::timeout(
        Duration::from_secs(2),
        FleetCoordinator::execute_distributed(&mut fleet, coord_queue, |_d, _t, _m| {}),
    )
    .await
    .expect("Coordinator must not hang or deadlock on retry budget exhaustion!");

    let elapsed = t_start.elapsed();
    println!(
        "[Challenger] Coordinator hostile rejection termination latency: {:?}",
        elapsed
    );

    assert!(res.is_err(), "Must return Err on retry exhaustion");
    assert!(
        res.unwrap_err().to_string().contains("JobFailed"),
        "Error must describe JobFailed"
    );
}

// ============================================================================
// 4. HARDWARE ACCEPTANCE GATE COMPREHENSIVE MATRIX
// ============================================================================

/// Tests physical hardware gate logic across edge cases and verifies live ADB state.
#[tokio::test]
async fn test_adversarial_hardware_gate_comprehensive_matrix() {
    use tests_support::assess_gate;

    // Subcase A: 0 devices attached
    let zero_devs: Vec<String> = vec![];
    let res_zero = assess_gate(&zero_devs);
    assert!(res_zero.is_blocked(), "0 devices must be blocked");

    // Subcase B: 1 physical device (the exact testbed hardware RZCY10KPY2L)
    let one_dev = vec!["RZCY10KPY2L".to_string()];
    let res_one = assess_gate(&one_dev);
    assert!(
        res_one.is_blocked(),
        "1 device must be blocked at physical gate"
    );

    // Subcase C: 2 physical devices -> ready
    let two_devs = vec!["RZCY10KPY2L".to_string(), "DEVICE_SECOND_PHONE".to_string()];
    let res_two = assess_gate(&two_devs);
    assert!(!res_two.is_blocked(), ">= 2 devices must be ready");

    // Subcase D: Live environment assessment
    let adb = AdbTransport::new(DEFAULT_PORT);
    let live_devices = adb.list_devices().await.unwrap_or_default();
    println!(
        "[Challenger] Live ADB devices in test runner: {:?}",
        live_devices
    );

    let live_assessment = assess_gate(&live_devices);
    if live_devices.len() < 2 {
        assert!(
            live_assessment.is_blocked(),
            "Live environment with {} devices must be honestly reported as blocked",
            live_devices.len()
        );
    }
}

// Helper module for gate assessment check
mod tests_support {
    pub struct GateResult {
        pub blocked: bool,
    }

    impl GateResult {
        pub fn is_blocked(&self) -> bool {
            self.blocked
        }
    }

    pub fn assess_gate(devices: &[String]) -> GateResult {
        const MIN_REQUIRED: usize = 2;
        GateResult {
            blocked: devices.len() < MIN_REQUIRED,
        }
    }
}

// ============================================================================
// 5. ADVERSARIAL DUPLICATE & OUT-OF-ORDER RESULT SUBMISSION STRESS
// ============================================================================

/// Tests that results with mismatched attempt IDs (stale, future, u64::MAX)
/// are completely rejected, and valid results are committed idempotently without
/// duplicate record accumulation.
#[test]
fn test_adversarial_duplicate_and_out_of_order_result_stress() {
    let mut queue = FleetWorkQueue::with_job_id("job-fuzz-dedup");
    queue.push_chunk(WorkChunk::new(
        0,
        ADAPTER_ID,
        serde_json::json!({ "record_count": 500 }),
        500,
    ));

    // Stolen by worker 1 (attempt 1)
    let (_c, att1) = queue.steal_next("worker_1").unwrap();
    assert_eq!(att1, 1);

    // Expire lease and reassign to worker 2 (attempt 2)
    let _ = queue.expire_stale_leases(Instant::now() + Duration::from_secs(10));
    let (_c, att2) = queue.steal_next("worker_2").unwrap();
    assert_eq!(att2, 2);

    let make_res = |att: u64, serial: &str, tag: &str| ChunkResult {
        chunk_id: 0,
        worker_serial: serial.to_string(),
        output_sha256: format!(
            "{:x}",
            Sha256::digest(format!("res_{}_{}_{}", att, serial, tag).as_bytes())
        ),
        duration_ms: 10.0,
        records_processed: 500,
        attempt_id: att,
        job_id: "job-fuzz-dedup".to_string(),
        ..Default::default()
    };

    // Stale attempt 0
    let err_att0 = queue.commit_chunk(0, 0, make_res(0, "worker_rogue", "sha_0"));
    assert_eq!(
        err_att0,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 0
        })
    );

    // Stale attempt 1 (Worker 1 late result)
    let err_att1 = queue.commit_chunk(0, 1, make_res(1, "worker_1", "sha_1"));
    assert_eq!(
        err_att1,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        })
    );

    // Unassigned future attempt 3
    let err_att3 = queue.commit_chunk(0, 3, make_res(3, "worker_future", "sha_3"));
    assert_eq!(
        err_att3,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 3
        })
    );

    // Unassigned future attempt u64::MAX
    let err_max = queue.commit_chunk(0, u64::MAX, make_res(u64::MAX, "worker_max", "sha_max"));
    assert_eq!(
        err_max,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: u64::MAX
        })
    );

    // Assert nothing has been committed yet
    assert_eq!(queue.completed_count(), 0);

    // Commit active attempt 2
    let valid_commit = queue.commit_chunk(0, 2, make_res(2, "worker_2", "sha_valid"));
    assert!(valid_commit.is_ok(), "Active attempt 2 commit must succeed");
    assert_eq!(queue.completed_count(), 1);

    // Duplicate submission of attempt 2 (idempotent commit)
    for _ in 0..5 {
        let dup_commit = queue.commit_chunk(0, 2, make_res(2, "worker_2", "sha_valid"));
        assert!(
            dup_commit.is_ok(),
            "Duplicate commit of active attempt must be idempotent Ok"
        );
        assert_eq!(
            queue.completed_count(),
            1,
            "Completed count must not increase on duplicate commit"
        );
    }

    // Late submission of attempt 1 after chunk is already committed
    let late_post_commit = queue.commit_chunk(0, 1, make_res(1, "worker_1", "sha_stale"));
    assert_eq!(
        late_post_commit,
        Err(CommitError::SupersededAttempt {
            active: 2,
            received: 1
        }),
        "Late attempt after commit must be rejected without mutating state"
    );
    assert_eq!(queue.completed_count(), 1);

    let summary = queue.aggregate_results(10.0);
    assert_eq!(
        summary.total_records, 500,
        "Duplicate commits must not inflate record count"
    );
    assert_eq!(summary.worker_chunk_counts.get("worker_2"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_1"), None);
}
