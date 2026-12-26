use pocketbridge_core::fleet::manager::{FleetManager, NodeIdentity, NodeStatus, WorkerNodeState};
use pocketbridge_core::AdbTransport;
use std::collections::HashSet;
use std::net::TcpListener;
use std::sync::atomic::{AtomicU16, Ordering};

#[test]
fn test_worker_keyed_by_immutable_serial() {
    let mut fleet = FleetManager::new(9876);
    let hardware_serial = "SM_S938B_RZCY10KPY2L".to_string();
    let port = 9880;

    fleet.add_node(hardware_serial.clone(), port);

    // Verify node is retrieved strictly by immutable serial
    let node = fleet
        .get_node(&hardware_serial)
        .expect("Node must be found by immutable serial");
    assert_eq!(node.serial, hardware_serial);
    assert_eq!(node.identity.serial, hardware_serial);
    assert_eq!(node.identity.status, NodeStatus::Online);
    assert!(!node.identity.is_quarantined);
    assert!(node.identity.quarantine_reason.is_none());
    assert_eq!(node.state, WorkerNodeState::Connected);

    // Verify active session was initialized with a valid UUID
    let session = node
        .session
        .as_ref()
        .expect("Session must be created on node addition");
    assert_eq!(session.forwarded_port, port);
    assert!(!session.session_id.is_empty());
    assert!(uuid::Uuid::parse_str(&session.session_id).is_ok());
    assert!(session.connected_at_unix_ms > 0);

    // Verify active_nodes includes this worker
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].serial, hardware_serial);

    // Transient index queries should not exist
    assert!(fleet.get_node("node_0").is_none());
    assert!(fleet.get_node("worker_0").is_none());
}

#[test]
fn test_quarantine_devices_unauthorized_and_invalid_serial() {
    let mut fleet = FleetManager::new(9876);

    // 1. Legitimate online worker
    fleet.add_node("VALID_SERIAL_001".to_string(), 9881);

    // 2. Quarantine an unauthorized device (e.g. user has not accepted ADB RSA prompt)
    let unauth_id = "UNAUTHORIZED_DEVICE_002";
    fleet.quarantine_node(
        unauth_id,
        "Device is in unauthorized state: USB debugging authorization required on phone screen",
    );

    let unauth_node = fleet
        .get_node(unauth_id)
        .expect("Quarantined node must be tracked");
    assert!(unauth_node.identity.is_quarantined);
    assert_eq!(unauth_node.identity.status, NodeStatus::Quarantined);
    assert_eq!(unauth_node.state, WorkerNodeState::Quarantined);
    assert!(unauth_node.session.is_none());
    assert!(unauth_node
        .identity
        .quarantine_reason
        .as_ref()
        .unwrap()
        .contains("unauthorized state"));

    // 3. Quarantine an unresolvable device (ro.serialno / ro.boot.serialno unavailable)
    let unresolvable_id = "UNRESOLVABLE_SERIAL_003";
    let unresolvable_identity = NodeIdentity::new_quarantined(
        unresolvable_id.to_string(),
        "Failed to resolve immutable hardware serial: ro.serialno is null".to_string(),
    );
    fleet.add_node_with_identity(unresolvable_identity, 9882);

    let unres_node = fleet
        .get_node(unresolvable_id)
        .expect("Must track unresolvable node");
    assert!(unres_node.identity.is_quarantined);
    assert_eq!(unres_node.identity.status, NodeStatus::Quarantined);
    assert_eq!(unres_node.state, WorkerNodeState::Quarantined);
    assert!(unres_node.session.is_none());

    // 4. Register an offline device
    let offline_id = "OFFLINE_DEVICE_004";
    fleet.add_node_with_identity(NodeIdentity::new_offline(offline_id.to_string()), 9883);
    let offline_node = fleet.get_node(offline_id).expect("Must track offline node");
    assert!(!offline_node.identity.is_quarantined);
    assert_eq!(offline_node.identity.status, NodeStatus::Offline);
    assert_eq!(offline_node.state, WorkerNodeState::Disconnected);
    assert!(offline_node.session.is_none());

    // Verify quarantined_nodes and offline_nodes tracking
    let quarantined = fleet.quarantined_nodes();
    assert_eq!(quarantined.len(), 2);
    let offline = fleet.offline_nodes();
    assert_eq!(offline.len(), 1);

    // CRITICAL: active_nodes() MUST strictly exclude quarantined, offline, and unauthorized workers
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].serial, "VALID_SERIAL_001");
}

#[test]
fn test_reconnect_session_invalidation_and_stale_forward_cleanup() {
    let mut fleet = FleetManager::new(9876);
    let serial = "RECONNECTING_WORKER_01";
    let initial_port = 9885;

    // Initial connection
    fleet.add_node(serial.to_string(), initial_port);
    let initial_session = fleet
        .get_node(serial)
        .unwrap()
        .session
        .clone()
        .expect("Initial session must be present");
    assert_eq!(initial_session.forwarded_port, initial_port);

    // Reconnect simulation: known serial reconnects with a fresh port
    let new_port = 9886;
    let (old_session, fresh_session) = fleet.apply_reconnect_session(serial, new_port);

    // Verify old session was invalidated and returned
    let old_session = old_session.expect("Previous residual session must be returned on reconnect");
    assert_eq!(old_session.session_id, initial_session.session_id);
    assert_eq!(old_session.forwarded_port, initial_port);

    // Verify fresh session has a brand new UUID and updated port
    assert_ne!(fresh_session.session_id, initial_session.session_id);
    assert_eq!(fresh_session.forwarded_port, new_port);

    // Verify node state in fleet is completely renewed
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.port, new_port);
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(node.identity.status, NodeStatus::Online);
    assert!(!node.identity.is_quarantined);
    assert_eq!(
        node.session.as_ref().unwrap().session_id,
        fresh_session.session_id
    );

    // Multiple rapid reconnect epochs
    let mut prev_session_id = fresh_session.session_id;
    for epoch in 0..5 {
        let epoch_port = 9890 + epoch;
        let (stale, current) = fleet.apply_reconnect_session(serial, epoch_port);
        assert_eq!(stale.unwrap().session_id, prev_session_id);
        assert_ne!(current.session_id, prev_session_id);
        prev_session_id = current.session_id;
    }
}

/// Dynamically discover a contiguous block of `total_count` free TCP ports on 127.0.0.1,
/// retaining active `TcpListener` handles for the first `occupied_count` ports.
///
/// Retaining active listener handles eliminates the Linux kernel socket table recycling
/// race (drop-and-rebind `AddrInUse` Os code 98). Selecting candidate ports from the
/// registered non-ephemeral range (22000..31000) avoids collisions with Linux kernel
/// ephemeral port allocations (32768..60999) used by concurrent test processes.
/// Initializing the cursor with PID and clock entropy ensures rapid successive test
/// runs across processes do not collide on ports undergoing kernel TCP cleanup.
fn reserve_port_range_listeners(occupied_count: u16, total_count: u16) -> (u16, Vec<TcpListener>) {
    static PORT_CURSOR: AtomicU16 = AtomicU16::new(0);

    if PORT_CURSOR.load(Ordering::Relaxed) == 0 {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let seed = ((pid as u32 ^ (nanos / 1_000)) % 800) as u16;
        let _ =
            PORT_CURSOR.compare_exchange(0, 22000 + seed * 10, Ordering::SeqCst, Ordering::Relaxed);
    }

    for _ in 0..1000 {
        let base = PORT_CURSOR.fetch_add(total_count, Ordering::Relaxed);
        let base = if !(22000..=31000).contains(&base) {
            PORT_CURSOR.store(22000 + total_count, Ordering::Relaxed);
            22000
        } else {
            base
        };

        // 1. Bind and retain occupied_count listeners
        let mut occupied = Vec::with_capacity(occupied_count as usize);
        let mut ok = true;
        for offset in 0..occupied_count {
            match TcpListener::bind(("127.0.0.1", base + offset)) {
                Ok(l) => occupied.push(l),
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }

        // Return base and occupied listeners. The remaining ports (occupied_count..total_count)
        // are left pristine (not bound and dropped) to prevent kernel AddrInUse recycling delays.
        return (base, occupied);
    }
    panic!("Could not find a free contiguous port block of size {total_count}");
}

#[test]
fn test_dynamic_collision_free_port_allocation() {
    // Retain active OS listeners for base_port and base_port + 1 to avoid drop-and-rebind race
    let (base_port, mut os_listeners) = reserve_port_range_listeners(2, 6);
    let mut fleet = FleetManager::new(base_port);

    // 1. Occupy base_port by genuine OS socket binding (retained active handle)
    let os_listener_1 = os_listeners.remove(0);

    // 2. Occupy base_port + 1 by genuine OS socket binding (retained active handle)
    let os_listener_2 = os_listeners.remove(0);

    // 3. Allocate free port: must detect base_port and base_port + 1 are occupied in OS and skip them!
    let allocated_port = fleet
        .allocate_free_port(base_port)
        .expect("Should allocate free port");
    assert_eq!(allocated_port, base_port + 2);

    // 4. Assign base_port + 2 to a fleet worker
    fleet.add_node("WORKER_PORT_TEST".to_string(), allocated_port);

    // 5. Allocate again: must skip base_port (OS), base_port + 1 (OS), and base_port + 2 (Fleet Worker)
    let next_port = fleet
        .allocate_free_port(base_port)
        .expect("Should allocate next free port");
    assert_eq!(next_port, base_port + 3);

    // 6. Test with extra excluded ports (e.g. active ADB forwards)
    let mut extra_excluded = HashSet::new();
    extra_excluded.insert(base_port + 3);
    extra_excluded.insert(base_port + 4);

    let excluded_test_port = fleet
        .allocate_free_port_excluding(base_port, &extra_excluded)
        .expect("Should allocate skipping excluded set");
    assert_eq!(excluded_test_port, base_port + 5);

    // Clean up OS listeners
    drop(os_listener_1);
    drop(os_listener_2);

    // Once listener base_port is dropped and not in fleet, it can become eligible again.
    // Poll briefly to allow OS kernel socket recycling to complete deterministically without TIME_WAIT race:
    let mut reopened = None;
    for _ in 0..20 {
        if let Ok(port) = fleet.allocate_free_port(base_port) {
            if port == base_port {
                reopened = Some(port);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(reopened, Some(base_port));
}

#[test]
fn test_clean_session_teardown_and_socket_lifecycle() {
    let mut fleet = FleetManager::new(9876);
    fleet.add_node("WORKER_TEARDOWN_A".to_string(), 18001);
    fleet.add_node("WORKER_TEARDOWN_B".to_string(), 18002);

    assert_eq!(fleet.active_nodes().len(), 2);

    // Teardown worker A session
    let invalidated_a = fleet.invalidate_session("WORKER_TEARDOWN_A");
    assert!(invalidated_a.is_some());
    assert_eq!(invalidated_a.unwrap().forwarded_port, 18001);

    let node_a = fleet.get_node("WORKER_TEARDOWN_A").unwrap();
    assert!(node_a.session.is_none());
    assert_eq!(node_a.state, WorkerNodeState::Disconnected);
    assert_eq!(node_a.identity.status, NodeStatus::Offline);

    // Worker A must now be excluded from active_nodes, Worker B must remain
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].serial, "WORKER_TEARDOWN_B");

    // Fail worker B and verify it is excluded as well
    fleet.record_failure("WORKER_TEARDOWN_B");
    let node_b = fleet.get_node("WORKER_TEARDOWN_B").unwrap();
    assert_eq!(node_b.state, WorkerNodeState::Failed);
    assert_eq!(node_b.identity.status, NodeStatus::Unhealthy);

    assert_eq!(fleet.active_nodes().len(), 0);
}

#[tokio::test]
async fn test_adb_serial_parsing_clean_extraction() {
    let adb = AdbTransport::new(9876);
    let devices = adb.list_devices().await.unwrap_or_default();

    // If an ADB device is physically connected (e.g. Samsung Galaxy S25 Ultra):
    for serial in &devices {
        // Must contain NO whitespace
        assert!(
            !serial.contains(' '),
            "Serial must not contain whitespace: '{serial}'"
        );
        // Must NOT contain flag tokens
        assert!(
            !serial.contains("device:"),
            "Serial must not contain 'device:' flag: '{serial}'"
        );
        assert!(
            !serial.contains("usb:"),
            "Serial must not contain 'usb:' flag: '{serial}'"
        );
        assert!(
            !serial.contains("product:"),
            "Serial must not contain 'product:' flag: '{serial}'"
        );
        assert!(
            !serial.contains("model:"),
            "Serial must not contain 'model:' flag: '{serial}'"
        );
        assert!(
            !serial.contains("transport_id:"),
            "Serial must not contain 'transport_id:' flag: '{serial}'"
        );
    }
}
