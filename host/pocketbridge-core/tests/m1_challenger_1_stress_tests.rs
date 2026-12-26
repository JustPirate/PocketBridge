//! Adversarial Stress & Empirical Challenge Test Suite for Milestone 1 (Challenger 1)
//!
//! Specifically validates:
//! 1. Local node duplicate registration, duplicate serials, and kind conversions
//! 2. Session lifecycle operations (teardown_all_sessions, teardown_node_session, reconnect_node) on LocalCpu nodes
//! 3. Fleet health audit (audit_fleet_health) across pure local, pure remote, and mixed fleets under stress
//! 4. Serialization integrity, port allocation collision immunity, and concurrent execution resilience

use pocketbridge_core::fleet::health::FleetHealthMonitor;
use pocketbridge_core::fleet::manager::{
    FleetManager, NodeIdentity, NodeStatus, WorkerKind, WorkerNodeState, DEFAULT_HOST_SERIAL,
};
use pocketbridge_core::fleet::work_stealing::{FleetWorkQueue, WorkChunk};
use pocketbridge_core::fleet::FleetCoordinator;
use pocketbridge_core::{ChunkTransformParams, PocketBridgeError, ADAPTER_ID};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

mod common;

// ============================================================================
// PART 1: REGISTRATION & DUPLICATE SERIAL INVARIANTS
// ============================================================================

#[tokio::test]
async fn test_local_node_idempotent_duplicate_registration() {
    let mut fleet = FleetManager::new(9876);

    // Register local node 50 times in rapid succession
    for i in 0..50 {
        let s = fleet.register_local_node_sync(
            Some(DEFAULT_HOST_SERIAL),
            8 + (i % 4),
            format!("Host CPU Rev {i}"),
        );
        assert_eq!(s, DEFAULT_HOST_SERIAL);
    }

    // Must still have exactly 1 node
    assert_eq!(
        fleet.nodes.len(),
        1,
        "Duplicate registrations must not create multiple node entries"
    );
    let node = fleet.local_node().expect("Local node must exist");
    assert_eq!(node.serial, DEFAULT_HOST_SERIAL);
    assert!(node.is_local());
    assert!(!node.is_remote());
    assert_eq!(node.port, 0);
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(node.identity.status, NodeStatus::Online);
    assert!(!node.identity.is_quarantined);
    assert!(node.session.is_some());
    assert_eq!(node.session.as_ref().unwrap().forwarded_port, 0);

    // active_nodes and active_local_nodes must only count it once
    assert_eq!(fleet.active_nodes().len(), 1);
    assert_eq!(fleet.active_local_nodes().len(), 1);
    assert_eq!(fleet.active_remote_nodes().len(), 0);
    assert!(fleet.has_local_node());
}

#[tokio::test]
async fn test_local_node_multiple_distinct_serials() {
    let mut fleet = FleetManager::new(9876);

    // Register primary local node and secondary local test node
    fleet.register_local_node_sync(Some("HOST_LOCAL_PRIMARY"), 8, "Primary CPU".to_string());
    fleet.register_local_node_sync(Some("HOST_LOCAL_SECONDARY"), 4, "Secondary CPU".to_string());

    assert_eq!(fleet.nodes.len(), 2);
    assert_eq!(fleet.active_local_nodes().len(), 2);
    assert_eq!(fleet.active_remote_nodes().len(), 0);

    let n1 = fleet.get_node("HOST_LOCAL_PRIMARY").unwrap();
    assert_eq!(n1.cpu_cores(), 8);
    assert!(n1.is_local());

    let n2 = fleet.get_node("HOST_LOCAL_SECONDARY").unwrap();
    assert_eq!(n2.cpu_cores(), 4);
    assert!(n2.is_local());

    // Both must be returned in active_nodes
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 2);
    assert!(active.iter().any(|n| n.serial == "HOST_LOCAL_PRIMARY"));
    assert!(active.iter().any(|n| n.serial == "HOST_LOCAL_SECONDARY"));
}

#[tokio::test]
async fn test_local_node_overwriting_remote_node_with_duplicate_serial() {
    let mut fleet = FleetManager::new(9876);
    let duplicate_serial = "AMBIGUOUS_SERIAL_X";

    // 1. Initially added as remote worker on port 9880
    fleet.add_node(duplicate_serial.to_string(), 9880);
    assert_eq!(fleet.nodes.len(), 1);
    assert!(fleet.get_node(duplicate_serial).unwrap().is_remote());
    assert_eq!(fleet.get_node(duplicate_serial).unwrap().port, 9880);

    // 2. Later re-registered as a LocalCpu node
    fleet.register_local_node_sync(Some(duplicate_serial), 12, "Promoted Local CPU".to_string());

    // Invariant: node count remains 1, kind is updated to LocalCpu, port is 0
    assert_eq!(fleet.nodes.len(), 1);
    let node = fleet.get_node(duplicate_serial).unwrap();
    assert!(node.is_local());
    assert!(!node.is_remote());
    assert_eq!(node.port, 0);
    assert_eq!(node.cpu_cores(), 12);
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(node.session.as_ref().unwrap().forwarded_port, 0);

    // Invariant: Port 9880 is no longer blocked by this node in dynamic allocation!
    let allocated = fleet
        .allocate_free_port(9880)
        .expect("Port 9880 should be free now");
    assert_eq!(allocated, 9880);
}

#[tokio::test]
async fn test_remote_add_node_on_existing_local_serial_retains_kind() {
    let mut fleet = FleetManager::new(9876);
    let serial = "HOST_LOCAL_CPU";

    fleet.register_local_node_sync(Some(serial), 8, "Local CPU".to_string());
    assert!(fleet.get_node(serial).unwrap().is_local());

    // Calling add_node with the same serial
    fleet.add_node(serial.to_string(), 9999);

    let node = fleet.get_node(serial).unwrap();
    // Verify state after add_node on local serial:
    // Kind remains LocalCpu
    assert!(node.is_local(), "WorkerKind must remain LocalCpu");
    // State is Connected
    assert_eq!(node.state, WorkerNodeState::Connected);
}

// ============================================================================
// PART 2: TEARDOWN & RECONNECT OPERATIONS ON LOCAL NODES
// ============================================================================

#[tokio::test]
async fn test_teardown_all_sessions_preserves_local_node() {
    let mut fleet = FleetManager::new(9876);

    // Register 1 local node and 2 remote nodes
    fleet.register_local_node_sync(Some("HOST_LOCAL_CPU"), 8, "Local CPU".to_string());
    fleet.add_node("REMOTE_PHONE_1".to_string(), 9881);
    fleet.add_node("REMOTE_PHONE_2".to_string(), 9882);

    assert_eq!(fleet.active_nodes().len(), 3);
    assert_eq!(fleet.active_local_nodes().len(), 1);
    assert_eq!(fleet.active_remote_nodes().len(), 2);

    // Call teardown_all_sessions
    let res = fleet.teardown_all_sessions().await;
    assert!(res.is_ok(), "teardown_all_sessions must succeed");

    // Remote nodes must be Disconnected, sessions cleared
    let r1 = fleet.get_node("REMOTE_PHONE_1").unwrap();
    assert_eq!(r1.state, WorkerNodeState::Disconnected);
    assert_eq!(r1.identity.status, NodeStatus::Offline);
    assert!(r1.session.is_none());

    let r2 = fleet.get_node("REMOTE_PHONE_2").unwrap();
    assert_eq!(r2.state, WorkerNodeState::Disconnected);
    assert_eq!(r2.identity.status, NodeStatus::Offline);
    assert!(r2.session.is_none());

    // LOCAL NODE MUST REMAIN CONNECTED WITH ACTIVE SESSION
    let local = fleet.get_node("HOST_LOCAL_CPU").unwrap();
    assert_eq!(
        local.state,
        WorkerNodeState::Connected,
        "Local node must not be disconnected by teardown_all_sessions"
    );
    assert_eq!(local.identity.status, NodeStatus::Online);
    assert!(
        local.session.is_some(),
        "Local node session must remain intact"
    );

    // Active counts
    assert_eq!(fleet.active_nodes().len(), 1);
    assert_eq!(fleet.active_local_nodes().len(), 1);
    assert_eq!(fleet.active_remote_nodes().len(), 0);
}

#[tokio::test]
async fn test_teardown_node_session_explicitly_on_local_node() {
    let mut fleet = FleetManager::new(9876);
    let serial = "HOST_LOCAL_CPU";

    fleet.register_local_node_sync(Some(serial), 8, "Local CPU".to_string());
    assert_eq!(fleet.active_nodes().len(), 1);

    // Explicitly tear down the local node session
    let res = fleet.teardown_node_session(serial).await;
    assert!(
        res.is_ok(),
        "teardown_node_session on local node must succeed cleanly without ADB"
    );

    // Local node must now be Disconnected, session None
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Disconnected);
    assert_eq!(node.identity.status, NodeStatus::Offline);
    assert!(node.session.is_none());
    assert_eq!(fleet.active_nodes().len(), 0);
    assert_eq!(fleet.active_local_nodes().len(), 0);

    // Calling teardown_node_session again must be idempotent
    let res2 = fleet.teardown_node_session(serial).await;
    assert!(
        res2.is_ok(),
        "Repeated teardown_node_session must be idempotent"
    );

    // Re-registering revives the local node cleanly
    fleet.register_local_node_sync(Some(serial), 8, "Local CPU".to_string());
    let revived = fleet.get_node(serial).unwrap();
    assert_eq!(revived.state, WorkerNodeState::Connected);
    assert_eq!(revived.identity.status, NodeStatus::Online);
    assert!(revived.session.is_some());
    assert_eq!(fleet.active_nodes().len(), 1);
}

#[tokio::test]
async fn test_reconnect_node_on_local_node_fails_safely_with_explicit_error() {
    let mut fleet = FleetManager::new(9876);
    let serial = "HOST_LOCAL_CPU";

    fleet.register_local_node_sync(Some(serial), 8, "Local CPU".to_string());
    let original_session_id = fleet
        .get_node(serial)
        .unwrap()
        .session
        .as_ref()
        .unwrap()
        .session_id
        .clone();

    // Attempting reconnect_node on LocalCpu node must fail with PocketBridgeError::FleetError
    let res = fleet.reconnect_node(serial, 9876).await;
    assert!(res.is_err(), "reconnect_node on LocalCpu must return error");

    match res {
        Err(PocketBridgeError::FleetError(msg)) => {
            assert!(
                msg.contains("Cannot reconnect local CPU worker"),
                "Error message must specify local CPU cannot be reconnected via ADB: {msg}"
            );
        }
        other => panic!("Expected FleetError, got {other:?}"),
    }

    // Invariant: Failed reconnect attempt must NOT alter local node state, port, or session
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(node.identity.status, NodeStatus::Online);
    assert_eq!(node.port, 0);
    assert_eq!(
        node.session.as_ref().unwrap().session_id,
        original_session_id
    );
}

// ============================================================================
// PART 3: AUDIT FLEET HEALTH MATRIX (LOCAL, REMOTE, MIXED)
// ============================================================================

#[tokio::test]
async fn test_audit_fleet_health_pure_local_fleet() {
    let mut fleet = FleetManager::new(9876);
    fleet.register_local_node_sync(Some("HOST_LOCAL_0"), 4, "Host Core 0".to_string());
    fleet.register_local_node_sync(Some("HOST_LOCAL_1"), 4, "Host Core 1".to_string());
    fleet.register_local_node_sync(Some("HOST_LOCAL_2"), 4, "Host Core 2".to_string());

    let mut queue = FleetWorkQueue::new();
    let chunk = WorkChunk::new(
        1,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 100,
            seed: 42,
            rounds: 2,
        })
        .unwrap(),
        100,
    );
    queue.push_chunk(chunk);

    // Steal chunk on local node
    let (stolen, _) = queue
        .steal_next("HOST_LOCAL_0")
        .expect("Should steal chunk");
    assert_eq!(stolen.chunk_id, 1);
    assert_eq!(queue.in_flight_count(), 1);

    // Audit health with small timeout
    let t0 = Instant::now();
    let recovered =
        FleetHealthMonitor::audit_fleet_health(&mut fleet, &mut queue, Duration::from_millis(15))
            .await;
    let elapsed = t0.elapsed();

    // Must be near instantaneous (< 5ms) because local nodes are skipped without network I/O
    assert!(
        elapsed < Duration::from_millis(50),
        "Pure local fleet audit took too long: {elapsed:?}"
    );
    assert_eq!(
        recovered, 0,
        "No chunks should be recovered from healthy local nodes"
    );

    // All local nodes must remain Connected with 0 failures
    for serial in &["HOST_LOCAL_0", "HOST_LOCAL_1", "HOST_LOCAL_2"] {
        let node = fleet.get_node(serial).unwrap();
        assert_eq!(node.state, WorkerNodeState::Connected);
        assert_eq!(node.failed_chunks, 0);
    }

    // In-flight chunk must STILL be in flight for HOST_LOCAL_0
    assert_eq!(queue.in_flight_count(), 1);
    assert_eq!(queue.pending_count(), 0);
}

#[tokio::test]
async fn test_audit_fleet_health_pure_remote_fleet() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let (guard, _stream) = match common::connect_phone_worker_or_skip(&serial, 9876).await {
        Some(g) => g,
        None => return,
    };
    let mut fleet = FleetManager::new(9876);
    fleet.add_node("REMOTE_LIVE".to_string(), guard.local_port);

    // Dead remote node (bind and immediately close socket to get closed port)
    let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    fleet.add_node("REMOTE_DEAD".to_string(), dead_port);

    let mut queue = FleetWorkQueue::new();
    queue.push_chunk(WorkChunk::new(
        10,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 50,
            seed: 1,
            rounds: 1,
        })
        .unwrap(),
        50,
    ));
    queue.push_chunk(WorkChunk::new(
        20,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 50,
            seed: 2,
            rounds: 1,
        })
        .unwrap(),
        50,
    ));

    // Steal chunk 10 on REMOTE_LIVE, chunk 20 on REMOTE_DEAD
    let _ = queue.steal_next("REMOTE_LIVE");
    let _ = queue.steal_next("REMOTE_DEAD");
    assert_eq!(queue.in_flight_count(), 2);

    let recovered =
        FleetHealthMonitor::audit_fleet_health(&mut fleet, &mut queue, Duration::from_millis(50))
            .await;

    // Exactly 1 chunk should be recovered from REMOTE_DEAD
    assert_eq!(recovered, 1);

    // REMOTE_LIVE remains Connected
    let live_node = fleet.get_node("REMOTE_LIVE").unwrap();
    assert_eq!(live_node.state, WorkerNodeState::Connected);
    assert_eq!(live_node.failed_chunks, 0);

    // REMOTE_DEAD is Disconnected with incremented failed_chunks
    let dead_node = fleet.get_node("REMOTE_DEAD").unwrap();
    assert_eq!(dead_node.state, WorkerNodeState::Disconnected);
    assert_eq!(dead_node.failed_chunks, 1);

    // In queue: chunk 20 is requeued to pending, chunk 10 is still in-flight
    assert_eq!(queue.pending_count(), 1);
    assert_eq!(queue.in_flight_count(), 1);
}

#[tokio::test]
async fn test_audit_fleet_health_mixed_fleet_comprehensive() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let (guard, _stream) = match common::connect_phone_worker_or_skip(&serial, 9876).await {
        Some(g) => g,
        None => return,
    };
    let mut fleet = FleetManager::new(9876);

    // 1. Local CPU node
    fleet.register_local_node_sync(Some("HOST_LOCAL_CPU"), 8, "Local Host CPU".to_string());

    // 2. Responsive remote node
    fleet.add_node("REMOTE_LIVE".to_string(), guard.local_port);

    // 3. Unresponsive remote node
    let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    fleet.add_node("REMOTE_DEAD".to_string(), dead_port);

    // 4. Offline remote node
    fleet.add_node_with_identity(
        NodeIdentity::new_offline("REMOTE_OFFLINE".to_string()),
        9991,
    );

    // 5. Failed remote node
    fleet.add_node_with_identity(
        NodeIdentity::new_unhealthy("REMOTE_FAILED".to_string(), None),
        9992,
    );

    let mut queue = FleetWorkQueue::new();
    queue.push_chunk(WorkChunk::new(
        100,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 10,
            seed: 1,
            rounds: 1,
        })
        .unwrap(),
        10,
    ));
    queue.push_chunk(WorkChunk::new(
        200,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 10,
            seed: 2,
            rounds: 1,
        })
        .unwrap(),
        10,
    ));
    queue.push_chunk(WorkChunk::new(
        300,
        ADAPTER_ID,
        serde_json::to_value(ChunkTransformParams {
            record_count: 10,
            seed: 3,
            rounds: 1,
        })
        .unwrap(),
        10,
    ));

    // Assign: chunk 100 to HOST_LOCAL_CPU, chunk 200 to REMOTE_LIVE, chunk 300 to REMOTE_DEAD
    let _ = queue.steal_next("HOST_LOCAL_CPU");
    let _ = queue.steal_next("REMOTE_LIVE");
    let _ = queue.steal_next("REMOTE_DEAD");
    assert_eq!(queue.in_flight_count(), 3);

    let recovered =
        FleetHealthMonitor::audit_fleet_health(&mut fleet, &mut queue, Duration::from_millis(50))
            .await;

    // Only chunk 300 from REMOTE_DEAD recovered
    assert_eq!(recovered, 1);

    // HOST_LOCAL_CPU must be 100% unaffected
    let local = fleet.get_node("HOST_LOCAL_CPU").unwrap();
    assert_eq!(local.state, WorkerNodeState::Connected);
    assert_eq!(local.failed_chunks, 0);

    // REMOTE_LIVE unaffected
    let live = fleet.get_node("REMOTE_LIVE").unwrap();
    assert_eq!(live.state, WorkerNodeState::Connected);
    assert_eq!(live.failed_chunks, 0);

    // REMOTE_DEAD marked Disconnected
    let dead = fleet.get_node("REMOTE_DEAD").unwrap();
    assert_eq!(dead.state, WorkerNodeState::Disconnected);
    assert_eq!(dead.failed_chunks, 1);

    // Offline and Failed nodes must remain in their existing states
    assert_eq!(
        fleet.get_node("REMOTE_OFFLINE").unwrap().state,
        WorkerNodeState::Disconnected
    );
    assert_eq!(
        fleet.get_node("REMOTE_FAILED").unwrap().state,
        WorkerNodeState::Failed
    );

    // Queue verification: chunk 100 (local) and 200 (live) remain in flight
    assert_eq!(queue.in_flight_count(), 2);
    assert_eq!(queue.pending_count(), 1);
}

// ============================================================================
// PART 4: STRESS & CONCURRENT EXECUTION INVARIANTS
// ============================================================================

#[tokio::test]
async fn test_adversarial_rapid_lifecycle_churn_and_reconnect_matrix() {
    let mut fleet = FleetManager::new(18500);

    // Rapid churn loop: 30 iterations of registering, tearing down, checking, and re-registering
    for i in 0..30 {
        let serial = format!("CHURN_LOCAL_{i}");
        fleet.register_local_node_sync(Some(&serial), 4, "Churn CPU".to_string());
        assert!(fleet.get_node(&serial).unwrap().is_local());

        // Teardown
        fleet.teardown_node_session(&serial).await.unwrap();
        assert_eq!(
            fleet.get_node(&serial).unwrap().state,
            WorkerNodeState::Disconnected
        );

        // Teardown all (should be no-op for local)
        fleet.teardown_all_sessions().await.unwrap();

        // Reconnect_node must fail
        assert!(fleet.reconnect_node(&serial, 9876).await.is_err());

        // Re-register
        fleet.register_local_node_sync(Some(&serial), 8, "Revived CPU".to_string());
        assert_eq!(
            fleet.get_node(&serial).unwrap().state,
            WorkerNodeState::Connected
        );
        assert_eq!(fleet.get_node(&serial).unwrap().cpu_cores(), 8);
    }
}

#[tokio::test]
async fn test_heterogeneous_concurrent_execution_with_health_audit_stress() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard1, _stream1) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard2, _stream2) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.register_local_node_sync(Some("HOST_LOCAL_CPU"), 8, "Laptop CPU".to_string());
    fleet.add_node("phone_s25_ultra".to_string(), guard1.local_port);
    fleet.add_node("phone_s20_fe".to_string(), guard2.local_port);

    let total_chunks = 24;
    let mut q = FleetWorkQueue::new();
    for i in 0..total_chunks {
        q.push_chunk(WorkChunk::new(
            i as u32,
            ADAPTER_ID,
            serde_json::to_value(ChunkTransformParams {
                record_count: 50,
                seed: 0x1234 + i as u64,
                rounds: 2,
            })
            .unwrap(),
            50,
        ));
    }

    let queue = Arc::new(Mutex::new(q));

    // Run distributed execution across host + 2 phones
    let summary = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        true,
        |_comp, _tot, _msg| {},
    )
    .await
    .expect("Heterogeneous distributed execution must succeed");

    assert_eq!(summary.total_chunks, total_chunks);
    assert_eq!(summary.chunk_details.len(), total_chunks);

    // Invariant: Non-zero completion by host local CPU
    let host_chunks = summary
        .worker_chunk_counts
        .get("HOST_LOCAL_CPU")
        .copied()
        .unwrap_or(0);
    assert!(
        host_chunks > 0,
        "Host local CPU must complete non-zero chunks: {host_chunks}"
    );
}

#[test]
fn test_worker_kind_json_serde_roundtrip() {
    let local = WorkerKind::LocalCpu {
        cpu_cores: 12,
        cpu_model: "Intel i5-13420H".to_string(),
    };
    let json_local = serde_json::to_string(&local).unwrap();
    let deser_local: WorkerKind = serde_json::from_str(&json_local).unwrap();
    assert_eq!(local, deser_local);
    assert!(deser_local.is_local());
    assert_eq!(deser_local.forwarded_port(), None);

    let remote = WorkerKind::RemoteAdb {
        adb_id: "RZCY10KPY2L".to_string(),
        forwarded_port: 9876,
    };
    let json_remote = serde_json::to_string(&remote).unwrap();
    let deser_remote: WorkerKind = serde_json::from_str(&json_remote).unwrap();
    assert_eq!(remote, deser_remote);
    assert!(deser_remote.is_remote());
    assert_eq!(deser_remote.forwarded_port(), Some(9876));
}
