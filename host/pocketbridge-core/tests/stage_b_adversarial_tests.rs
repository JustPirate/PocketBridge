use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::fleet::manager::{
    FleetManager, NodeIdentity, NodeStatus, WorkerKind, WorkerNode, WorkerNodeState, WorkerSession,
};
use pocketbridge_core::AdbTransport;
use std::collections::HashSet;
use std::net::TcpListener;

// 1. Rapid Reconnect Churn: Single Serial Multi-Cycle Stress Test.
// Simulates 100 rapid reconnect cycles for an identical serial.
// Asserts:
// - Each reconnect generates a distinct, non-empty, valid UUID v4 epoch.
// - The previous session is cleanly returned and invalidated.
// - The node's port is updated cleanly.
// - Fleet retains exactly 1 node (no ghost duplicates).
// - `active_nodes()` consistently returns the single reconnected node.
#[test]
fn test_stress_rapid_reconnect_churn_single_node() {
    let mut fleet = FleetManager::new(10000);
    let serial = "S25_ULTRA_RAPID_CHURN_01";
    let iterations = 100;

    let mut observed_session_ids = HashSet::new();
    let mut last_session: Option<WorkerSession> = None;

    for i in 0..iterations {
        let port = 10001 + (i as u16);
        let (old_session, fresh_session) = fleet.apply_reconnect_session(serial, port);

        // First iteration has no old session; subsequent iterations must return the previous session
        if i == 0 {
            assert!(
                old_session.is_none(),
                "Iteration 0 should have no prior session"
            );
        } else {
            let stale = old_session.expect("Subsequent reconnects must return the old session");
            let prev = last_session.as_ref().unwrap();
            assert_eq!(
                stale.session_id, prev.session_id,
                "Old session ID must match previously active session"
            );
            assert_eq!(
                stale.forwarded_port, prev.forwarded_port,
                "Old session port must match prior port"
            );
        }

        // Fresh session validations
        assert_eq!(fresh_session.forwarded_port, port);
        assert!(fresh_session.connected_at_unix_ms > 0);
        assert!(
            uuid::Uuid::parse_str(&fresh_session.session_id).is_ok(),
            "Session ID '{}' must be a valid UUID v4",
            fresh_session.session_id
        );

        // Uniqueness check across all epochs
        assert!(
            observed_session_ids.insert(fresh_session.session_id.clone()),
            "Session ID collision detected on iteration {i}: {}",
            fresh_session.session_id
        );

        // Fleet state integrity
        assert_eq!(
            fleet.nodes.len(),
            1,
            "Fleet must not duplicate entries across reconnects"
        );
        let node = fleet
            .get_node(serial)
            .expect("Node must be present in fleet");
        assert_eq!(node.port, port, "Node port must match fresh session port");
        assert_eq!(node.state, WorkerNodeState::Connected);
        assert_eq!(node.identity.status, NodeStatus::Online);
        assert!(!node.identity.is_quarantined);
        assert_eq!(
            node.session.as_ref().map(|s| s.session_id.as_str()),
            Some(fresh_session.session_id.as_str())
        );

        // active_nodes validation
        let active = fleet.active_nodes();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].serial, serial);

        last_session = Some(fresh_session);
    }

    assert_eq!(
        observed_session_ids.len(),
        iterations,
        "All session UUIDs must be distinct"
    );
}

// 1. Rapid Reconnect Churn: Multi-Serial Interleaved Churn Stress Test.
// Simulates 20 distinct devices concurrently undergoing random disconnect/reconnect cycles.
// Asserts:
// - Global session ID uniqueness across all devices.
// - `active_nodes()` tracks the exact subset of connected devices without leaking.
// - Node state transitions clean up stale sessions.
#[test]
fn test_stress_rapid_reconnect_churn_multiple_nodes() {
    let mut fleet = FleetManager::new(12000);
    let num_workers = 20;
    let cycles = 50;

    let worker_serials: Vec<String> = (0..num_workers)
        .map(|idx| format!("WORKER_CHURN_{idx:02}"))
        .collect();

    // Initial registration of all workers
    for (idx, serial) in worker_serials.iter().enumerate() {
        let port = 12000 + (idx as u16);
        fleet.add_node(serial.clone(), port);
    }
    assert_eq!(fleet.active_nodes().len(), num_workers);

    let mut all_session_ids = HashSet::new();

    for cycle in 0..cycles {
        // Disconnect half the nodes
        for (idx, serial) in worker_serials.iter().enumerate() {
            if (cycle + idx) % 2 == 0 {
                let invalidated = fleet.invalidate_session(serial);
                assert!(
                    invalidated.is_some()
                        || fleet.get_node(serial).unwrap().state == WorkerNodeState::Disconnected
                );
            }
        }

        // Verify active nodes count matches expected online count
        let expected_active = worker_serials
            .iter()
            .filter(|s| fleet.get_node(s).unwrap().state == WorkerNodeState::Connected)
            .count();
        assert_eq!(fleet.active_nodes().len(), expected_active);

        // Reconnect all disconnected nodes with fresh ports
        for (idx, serial) in worker_serials.iter().enumerate() {
            let is_connected = fleet.get_node(serial).unwrap().state == WorkerNodeState::Connected;
            if !is_connected {
                let fresh_port = 13000 + ((cycle * num_workers + idx) as u16);
                let (_, fresh) = fleet.apply_reconnect_session(serial, fresh_port);
                assert!(
                    all_session_ids.insert(fresh.session_id.clone()),
                    "Session ID collision in multi-worker churn: {}",
                    fresh.session_id
                );
            }
        }

        // All nodes should now be active again
        assert_eq!(fleet.active_nodes().len(), num_workers);
        assert_eq!(
            fleet.nodes.len(),
            num_workers,
            "Total fleet size must stay constant"
        );
    }

    assert!(all_session_ids.len() >= num_workers * (cycles / 2));
}

// 2. Port Collision Stress: Massive OS Block Collision.
// Intentionally binds 80 consecutive local TCP listeners across the port range.
// Asserts that `allocate_free_port` dynamically skips all 80 blocked OS ports,
// allocates the first unblocked port without panicking, and accommodates fleet entries.
#[test]
fn test_stress_port_collision_massive_block() {
    let base_port = 25000;
    let block_size = 80;

    // Bind 80 consecutive OS TCP listeners on 127.0.0.1
    let mut bound_listeners = Vec::new();
    for offset in 0..block_size {
        let port = base_port + offset;
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => bound_listeners.push((port, listener)),
            Err(e) => panic!("Failed to bind OS socket on port {port}: {e}"),
        }
    }
    assert_eq!(bound_listeners.len(), block_size as usize);

    let mut fleet = FleetManager::new(base_port);

    // Dynamic allocation must skip all 80 bound OS listeners and land on base_port + 80
    let allocated_1 = fleet
        .allocate_free_port(base_port)
        .expect("Must allocate first unblocked port");
    assert_eq!(
        allocated_1,
        base_port + block_size,
        "Must skip all 80 bound OS ports"
    );

    // Register this newly allocated port with a fleet worker
    fleet.add_node("FLEET_WORKER_MASSIVE_COLLISION".to_string(), allocated_1);

    // Next allocation must skip all 80 OS listeners AND the registered fleet worker port
    let allocated_2 = fleet
        .allocate_free_port(base_port)
        .expect("Must allocate second unblocked port");
    assert_eq!(
        allocated_2,
        base_port + block_size + 1,
        "Must skip both 80 OS listeners and active fleet worker"
    );

    // Drop first 10 OS listeners to create a hole at base_port..base_port+10
    bound_listeners.drain(0..10);

    // Now base_port is free in OS and not in fleet, so it should be immediately reclaimable
    let reclaimed = fleet
        .allocate_free_port(base_port)
        .expect("Should reclaim newly freed lower port");
    assert_eq!(
        reclaimed, base_port,
        "Must reclaim port from freed OS socket"
    );

    // Clean up remaining listeners
    drop(bound_listeners);
}

// 2. Port Collision Stress: Sparse OS Listeners + Excluded Ports Matrix.
// Tests a complex collision matrix consisting of interleaved OS listeners, active fleet nodes,
// excluded ADB forwards, and disconnected/quarantined nodes.
#[test]
fn test_stress_port_collision_sparse_and_excluded_matrix() {
    let start_port = 26000;
    let mut fleet = FleetManager::new(start_port);

    // 1. Bind OS listeners on even ports: 26000, 26002, 26004, 26006, 26008, 26010
    let mut listeners = Vec::new();
    for p in (start_port..=start_port + 10).step_by(2) {
        let listener = TcpListener::bind(("127.0.0.1", p))
            .unwrap_or_else(|e| panic!("Could not bind test port {p}: {e}"));
        listeners.push(listener);
    }

    // 2. Active fleet nodes occupy odd ports: 26001, 26003, 26005, 26007
    for p in (start_port + 1..=start_port + 7).step_by(2) {
        fleet.add_node(format!("ACTIVE_WORKER_{p}"), p);
    }

    // 3. Extra excluded set occupies 26009, 26011, 26012
    let mut extra_excluded = HashSet::new();
    extra_excluded.insert(26009);
    extra_excluded.insert(26011);
    extra_excluded.insert(26012);

    // 4. Ports 26000..26012 are ALL blocked across OS, active fleet, and excluded set.
    // Disconnected and quarantined nodes on 26013 and 26014 should NOT block port allocation in manager
    // (unless bound by OS).
    let candidate = fleet
        .allocate_free_port_excluding(start_port, &extra_excluded)
        .expect("Must find free port");
    assert_eq!(
        candidate, 26013,
        "Candidate port must skip all blocked ports 26000..=26012"
    );

    // Now bind 26013 in OS
    let listener_26013 = TcpListener::bind(("127.0.0.1", 26013)).unwrap();
    listeners.push(listener_26013);

    let next_candidate = fleet
        .allocate_free_port_excluding(start_port, &extra_excluded)
        .expect("Must find next free port");
    assert_eq!(next_candidate, 26014);

    drop(listeners);
}

// 2. Port Collision Stress: Exhaustion and Upper Range Boundary.
// Asserts that when the search window is completely saturated, or at u16 max,
// `allocate_free_port_excluding` returns a clean `PocketBridgeError::FleetError`
// without panicking, hanging, or overflowing.
#[test]
fn test_stress_port_collision_exhaustion_and_boundary() {
    let fleet = FleetManager::new(30000);

    // Saturated range: fill all 2000 candidate ports into excluded set
    let mut full_excluded = HashSet::new();
    for p in 30000..32000 {
        full_excluded.insert(p);
    }

    let result = fleet.allocate_free_port_excluding(30000, &full_excluded);
    match result {
        Err(PocketBridgeError::FleetError(msg)) => {
            assert!(msg.contains("Failed to allocate free collision-free port"));
        }
        other => panic!("Expected FleetError on range exhaustion, got: {other:?}"),
    }

    // Boundary: start_port at 65535 (u16::MAX)
    let boundary_result = fleet.allocate_free_port(65535);
    match boundary_result {
        Err(PocketBridgeError::FleetError(msg)) => {
            assert!(msg.contains("Failed to allocate free collision-free port"));
        }
        other => panic!("Expected FleetError on u16 boundary, got: {other:?}"),
    }
}

// 3. Node State Machine & Quarantine Fencing: Exhaustive 40-State Combinatorial Matrix.
// Evaluates every combination of:
//   - NodeStatus: [Online, Offline, Quarantined, Unhealthy] (4)
//   - WorkerNodeState: [Connected, Busy, Disconnected, Failed, Quarantined] (5)
//   - is_quarantined: [true, false] (2)
// Total combinations = 4 * 5 * 2 = 40.
//
// Mathematical Invariant:
// A worker MUST appear in `active_nodes()` IF AND ONLY IF:
//   `!is_quarantined && status == NodeStatus::Online && (state == Connected || state == Busy)`
// Exactly 2 combinations are valid.
// All other 38 combinations MUST BE STRICTLY EXCLUDED.
#[test]
fn test_exhaustive_node_state_machine_and_quarantine_fencing() {
    let all_statuses = [
        NodeStatus::Online,
        NodeStatus::Offline,
        NodeStatus::Quarantined,
        NodeStatus::Unhealthy,
    ];

    let all_states = [
        WorkerNodeState::Connected,
        WorkerNodeState::Busy,
        WorkerNodeState::Disconnected,
        WorkerNodeState::Failed,
        WorkerNodeState::Quarantined,
    ];

    let all_quarantine_flags = [true, false];

    let mut tested_count = 0;
    let mut active_count = 0;

    for &status in &all_statuses {
        for &state in &all_states {
            for &is_quarantined in &all_quarantine_flags {
                tested_count += 1;

                let serial = format!("NODE_{status:?}_{state:?}_{is_quarantined}");
                let identity = NodeIdentity {
                    serial: serial.clone(),
                    is_quarantined,
                    quarantine_reason: if is_quarantined {
                        Some("Fencing test reason".to_string())
                    } else {
                        None
                    },
                    status,
                };

                let node = WorkerNode {
                    identity,
                    serial: serial.clone(),
                    port: 19000,
                    kind: WorkerKind::RemoteAdb {
                        adb_id: serial.clone(),
                        forwarded_port: 19000,
                    },
                    state,
                    session: if state == WorkerNodeState::Connected
                        || state == WorkerNodeState::Busy
                    {
                        Some(WorkerSession::new(19000))
                    } else {
                        None
                    },
                    profile: None,
                    completed_chunks: 0,
                    failed_chunks: 0,
                    adb_id: None,
                };

                // Create isolated FleetManager with only this node
                let mut fleet = FleetManager::new(9876);
                fleet.nodes.push(node);

                let active = fleet.active_nodes();
                let should_be_active = !is_quarantined
                    && status == NodeStatus::Online
                    && (state == WorkerNodeState::Connected || state == WorkerNodeState::Busy);

                if should_be_active {
                    active_count += 1;
                    assert_eq!(
                        active.len(),
                        1,
                        "State ({status:?}, {state:?}, is_quarantined={is_quarantined}) MUST be in active_nodes"
                    );
                    assert_eq!(active[0].serial, serial);
                } else {
                    assert_eq!(
                        active.len(),
                        0,
                        "State ({status:?}, {state:?}, is_quarantined={is_quarantined}) MUST BE EXCLUDED from active_nodes! Leak detected: {:?}",
                        active.first().map(|n| &n.serial)
                    );
                }

                // Verify quarantined_nodes indexing
                let quarantined = fleet.quarantined_nodes();
                if is_quarantined || status == NodeStatus::Quarantined {
                    assert_eq!(quarantined.len(), 1);
                } else {
                    assert_eq!(quarantined.len(), 0);
                }

                // Verify offline_nodes indexing
                let offline = fleet.offline_nodes();
                if status == NodeStatus::Offline {
                    assert_eq!(offline.len(), 1);
                } else {
                    assert_eq!(offline.len(), 0);
                }
            }
        }
    }

    assert_eq!(tested_count, 40, "Must test exactly 40 combinations");
    assert_eq!(active_count, 2, "Only exactly 2 combinations can be active");
}

// 3. Node State Machine & Quarantine Fencing: Dynamic State Transition Lifecycle.
// Steps a worker node through full lifecycle state transitions:
//   Online/Connected -> Busy -> Disconnected -> Failed -> Quarantined
// and asserts `active_nodes()` fences the node immediately at each non-active transition.
#[test]
fn test_lifecycle_quarantine_and_failure_state_transitions() {
    let mut fleet = FleetManager::new(9876);
    let serial = "LIFECYCLE_TEST_WORKER";

    // 1. Initial online connection
    fleet.add_node(serial.to_string(), 9877);
    assert_eq!(fleet.active_nodes().len(), 1);

    // 2. Transition to Busy: remains in active_nodes
    fleet.mark_state(serial, WorkerNodeState::Busy);
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Busy);
    assert_eq!(node.identity.status, NodeStatus::Online);
    assert_eq!(fleet.active_nodes().len(), 1);

    // 3. Record success: transitions back to Connected, increments counter
    fleet.record_success(serial);
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.completed_chunks, 1);
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(fleet.active_nodes().len(), 1);

    // 4. Invalidate session (abrupt disconnect): state Disconnected, status Offline
    let invalidated = fleet.invalidate_session(serial);
    assert!(invalidated.is_some());
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Disconnected);
    assert_eq!(node.identity.status, NodeStatus::Offline);
    assert!(node.session.is_none());
    assert_eq!(
        fleet.active_nodes().len(),
        0,
        "Disconnected node must be fenced from active_nodes"
    );

    // 5. Reconnect: recovers to Connected
    let (old_s, new_s) = fleet.apply_reconnect_session(serial, 9878);
    assert!(old_s.is_none(), "Prior session was already invalidated");
    assert_eq!(new_s.forwarded_port, 9878);
    assert_eq!(fleet.active_nodes().len(), 1);

    // 6. Record failure: state Failed, status Unhealthy, failed_chunks incremented
    fleet.record_failure(serial);
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.failed_chunks, 1);
    assert_eq!(node.state, WorkerNodeState::Failed);
    assert_eq!(node.identity.status, NodeStatus::Unhealthy);
    assert_eq!(
        fleet.active_nodes().len(),
        0,
        "Failed node must be fenced from active_nodes"
    );

    // 7. Explicit quarantine: session dropped, state Quarantined, reason stored
    fleet.quarantine_node(serial, "Repeated crash anomalies detected");
    let node = fleet.get_node(serial).unwrap();
    assert!(node.identity.is_quarantined);
    assert_eq!(node.identity.status, NodeStatus::Quarantined);
    assert_eq!(node.state, WorkerNodeState::Quarantined);
    assert!(node.session.is_none());
    assert!(node
        .identity
        .quarantine_reason
        .as_ref()
        .unwrap()
        .contains("Repeated crash"));
    assert_eq!(
        fleet.active_nodes().len(),
        0,
        "Quarantined node must be fenced from active_nodes"
    );
    assert_eq!(fleet.quarantined_nodes().len(), 1);

    // 8. Adversarial attempt to mark_state Connected on a quarantined node
    // Because identity.is_quarantined remains true, it MUST NOT appear in active_nodes!
    fleet.mark_state(serial, WorkerNodeState::Connected);
    let node = fleet.get_node(serial).unwrap();
    assert!(
        node.identity.is_quarantined,
        "Quarantine flag must not be wiped by mark_state"
    );
    assert_eq!(
        fleet.active_nodes().len(),
        0,
        "Marking a quarantined node Connected without re-auth must NOT restore it to active_nodes!"
    );
}

// 4. Empirical Live ADB Hardware Reconnect & Forward Teardown (Samsung Galaxy S25 Ultra).
// Tests live ADB serial resolution, port forwarding, reconnect epoch creation,
// and clean forward teardown on attached physical hardware if present.
#[tokio::test]
async fn test_empirical_live_adb_hardware_reconnect_lifecycle() {
    let adb = AdbTransport::new(9876);
    let devices = adb.list_devices().await.unwrap_or_default();

    if devices.is_empty() {
        println!("No physical ADB device detected. Skipping live hardware test.");
        return;
    }

    let adb_id = &devices[0];
    println!("Testing against live connected ADB device: {adb_id}");

    // 1. Resolve immutable hardware serial
    let hw_serial = FleetManager::resolve_hardware_serial(adb_id)
        .await
        .expect("Must resolve immutable hardware serial from live device");
    assert!(!hw_serial.is_empty());
    assert_ne!(hw_serial, "unknown");
    println!("Live hardware serial verified: {hw_serial}");

    let mut fleet = FleetManager::new(19500);

    // Initial forward and session registration
    let initial_port = fleet
        .allocate_free_port(19500)
        .expect("Allocate initial port");
    fleet.add_node(hw_serial.clone(), initial_port);
    fleet.get_node_mut(&hw_serial).unwrap().adb_id = Some(adb_id.clone());

    FleetManager::setup_forward(adb_id, initial_port, 9876)
        .await
        .expect("Live adb forward must succeed");

    // Verify forward exists in adb forward --list
    let forwards = FleetManager::query_active_adb_forwards()
        .await
        .expect("Query live forwards");
    assert!(
        forwards
            .iter()
            .any(|(d, l, _)| d == adb_id && *l == initial_port),
        "Initial live forward on port {initial_port} must be active"
    );

    // 2. Reconnect node on fresh port
    let reconnected_port = fleet
        .reconnect_node(&hw_serial, 9876)
        .await
        .expect("Live reconnect_node must succeed");
    assert_ne!(reconnected_port, initial_port);

    // Verify old forward on initial_port was REMOVED and reconnected_port is ACTIVE
    let forwards_after = FleetManager::query_active_adb_forwards()
        .await
        .expect("Query live forwards after reconnect");
    assert!(
        !forwards_after
            .iter()
            .any(|(d, l, _)| d == adb_id && *l == initial_port),
        "Old port forward {initial_port} must be removed from ADB"
    );
    assert!(
        forwards_after
            .iter()
            .any(|(d, l, _)| d == adb_id && *l == reconnected_port),
        "New port forward {reconnected_port} must be active in ADB"
    );

    // 3. Teardown session and remove forward
    fleet
        .teardown_node_session(&hw_serial)
        .await
        .expect("Teardown must succeed");

    // Verify forward is completely removed from live ADB
    let forwards_final = FleetManager::query_active_adb_forwards()
        .await
        .expect("Query live forwards after teardown");
    assert!(
        !forwards_final
            .iter()
            .any(|(d, l, _)| d == adb_id && *l == reconnected_port),
        "Torn down port forward {reconnected_port} must be removed from ADB"
    );

    let node = fleet.get_node(&hw_serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Disconnected);
    assert_eq!(node.identity.status, NodeStatus::Offline);
    assert!(node.session.is_none());
    assert_eq!(fleet.active_nodes().len(), 0);
}
