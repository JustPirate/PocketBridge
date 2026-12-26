//! Empirical Challenger Adversarial Stress Tests for Stage B
//!
//! Empirically challenges:
//! 1. Malformed ADB device parsing (noisy banners, asterisk-prefixed lines, unauthorized, offline, unresolvable serials, extreme noise)
//! 2. Reconnect with port collision (OS socket collision, active forward collision, rapid multi-epoch session isolation)
//! 3. Teardown idempotency (`teardown_node_session`, `clean_forwarding`, `teardown_all_sessions` repeated calls, quarantined nodes, live hardware)

mod common;

use std::collections::HashSet;
use std::net::TcpListener;

use pocketbridge_core::fleet::manager::{FleetManager, NodeIdentity, NodeStatus, WorkerNodeState};
use pocketbridge_core::AdbTransport;

// ============================================================================
// AREA 1: MALFORMED ADB DEVICE PARSING & CLASSIFICATION
// ============================================================================

#[tokio::test]
async fn test_adversarial_adb_devices_parsing_asterisk_banners_and_empty_lines() {
    let banner_output = r#"
* daemon not running; starting now at tcp:5037
* daemon started successfully
List of devices attached
* daemon notice: ping received *
RZCY10KPY2L            device usb:3-5 product:pa3qxins model:SM_S938B device:pa3q transport_id:5

   * warning: port 5037 busy *   
EMULATOR5554           device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emulator64_arm64 transport_id:1
   
reconnecting...
"#;
    let devices = AdbTransport::parse_devices_output(banner_output);

    // Must extract strictly valid device serials
    assert_eq!(
        devices.len(),
        2,
        "Expected exactly 2 valid devices extracted. Found: {devices:?}"
    );
    assert_eq!(devices[0], "RZCY10KPY2L");
    assert_eq!(devices[1], "EMULATOR5554");

    // Verify strictly no whitespace and no flags in any serial
    for dev in &devices {
        assert!(
            !dev.contains(' '),
            "Serial must not contain whitespace: '{dev}'"
        );
        assert!(
            !dev.contains("device:"),
            "Serial must not contain flag: '{dev}'"
        );
        assert!(
            !dev.contains('*'),
            "Serial must not contain asterisk: '{dev}'"
        );
    }
}

/// Adversarial bug reproduction:
/// ADB diagnostic/status messages such as "error: device offline" or "adb: device 'X' not found"
/// have "error:" or "adb:" as token 0 and "device" as token 1.
/// Current implementation checks `parts.len() >= 2 && parts[1] == "device"` without validating
/// that token 0 is not an error prefix ("error:", "adb:", etc.), which causes "error:" to be
/// extracted as an active device serial or quarantined as a ghost node in FleetManager!
#[tokio::test]
async fn test_adversarial_adb_error_prefix_misclassification_bug() {
    let output_with_error_prefix = r#"
List of devices attached
error: device offline
adb: device 'ABCDEF' not found
RZCY10KPY2L            device usb:3-5 product:pa3qxins model:SM_S938B device:pa3q transport_id:5
"#;
    let devices = AdbTransport::parse_devices_output(output_with_error_prefix);

    // BUG REPRODUCTION ASSERTION:
    // Diagnostic prefixes "error:" and "adb:" must NEVER be extracted as device serials!
    assert!(
        !devices.contains(&"error:".to_string()),
        "BUG CONFIRMED: 'error:' from 'error: device offline' was falsely extracted as device serial: {devices:?}"
    );
    assert!(
        !devices.contains(&"adb:".to_string()),
        "BUG CONFIRMED: 'adb:' from 'adb: device not found' was falsely extracted as device serial: {devices:?}"
    );
    assert_eq!(devices, vec!["RZCY10KPY2L".to_string()]);

    // FleetManager check: ghost nodes "error:" or "adb:" must NOT be quarantined into fleet
    let mut fleet = FleetManager::new(18050);
    let _ = fleet.discover_and_setup().await;
    assert!(
        fleet.get_node("error:").is_none(),
        "BUG CONFIRMED: FleetManager created a ghost node for 'error:'"
    );
    assert!(
        fleet.get_node("adb:").is_none(),
        "BUG CONFIRMED: FleetManager created a ghost node for 'adb:'"
    );
}

#[tokio::test]
async fn test_adversarial_discover_and_setup_unauthorized_offline_and_quarantine() {
    let mut fleet = FleetManager::new(18100);

    // 1. Verify unauthorized device quarantine
    fleet.quarantine_node(
        "DEV_UNAUTH_101",
        "Device is in unauthorized state: USB debugging authorization required on phone screen",
    );
    let unauth = fleet
        .get_node("DEV_UNAUTH_101")
        .expect("Unauthorized device must be tracked");
    assert!(unauth.identity.is_quarantined);
    assert_eq!(unauth.identity.status, NodeStatus::Quarantined);
    assert_eq!(unauth.state, WorkerNodeState::Quarantined);
    assert!(unauth.session.is_none());
    assert!(unauth
        .identity
        .quarantine_reason
        .as_ref()
        .unwrap()
        .contains("unauthorized"));

    // 2. Verify unresolvable serial device quarantine
    fleet.quarantine_node(
        "DEV_UNRESOLVABLE_103",
        "Failed to resolve immutable hardware serial for device: unknown",
    );
    let unres = fleet
        .get_node("DEV_UNRESOLVABLE_103")
        .expect("Unresolvable serial device must be tracked");
    assert!(unres.identity.is_quarantined);
    assert_eq!(unres.identity.status, NodeStatus::Quarantined);
    assert_eq!(unres.state, WorkerNodeState::Quarantined);
    assert!(unres.session.is_none());
    assert!(unres
        .identity
        .quarantine_reason
        .as_ref()
        .unwrap()
        .contains("immutable hardware serial"));

    // 3. Verify offline device
    fleet.add_node_with_identity(NodeIdentity::new_offline("DEV_OFFLINE_102".to_string()), 0);
    let offline = fleet
        .get_node("DEV_OFFLINE_102")
        .expect("Offline device must be tracked");
    assert!(!offline.identity.is_quarantined);
    assert_eq!(offline.identity.status, NodeStatus::Offline);
    assert_eq!(offline.state, WorkerNodeState::Disconnected);
    assert!(offline.session.is_none());

    // 4. Verify legitimate online device registered by immutable hardware serial
    fleet.add_node("HW_SERIAL_ONLINE_104".to_string(), 18100);
    let online = fleet
        .get_node("HW_SERIAL_ONLINE_104")
        .expect("Online device must be tracked by HW serial");
    assert_eq!(online.identity.status, NodeStatus::Online);
    assert_eq!(online.state, WorkerNodeState::Connected);
    assert!(!online.identity.is_quarantined);
    let sess = online
        .session
        .as_ref()
        .expect("Online node must have active session");
    assert_eq!(sess.forwarded_port, 18100);

    // 5. Verification of active_nodes vs quarantined_nodes vs offline_nodes
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].serial, "HW_SERIAL_ONLINE_104");

    let quarantined = fleet.quarantined_nodes();
    assert_eq!(quarantined.len(), 2);
    let offline_list = fleet.offline_nodes();
    assert_eq!(offline_list.len(), 1);
    assert_eq!(offline_list[0].serial, "DEV_OFFLINE_102");

    // Real system ADB verification
    let mut real_fleet = FleetManager::new(18100);
    let discovered = real_fleet
        .discover_and_setup()
        .await
        .expect("discover_and_setup must succeed against real ADB");
    let active_devices = AdbTransport::new(9876)
        .list_devices()
        .await
        .unwrap_or_default();
    assert_eq!(discovered, active_devices.len());
    let _ = real_fleet.teardown_all_sessions().await;
}

#[tokio::test]
async fn test_adversarial_adb_devices_extreme_noise_and_pathological_tokens() {
    // Generate pathological strings: thousands of spaces, control chars, non-standard states
    let mut pathological = String::new();
    pathological.push_str("List of devices attached\n");
    pathological.push_str("      \t\t   \n");
    pathological.push_str("*****************************************\n");
    pathological.push_str("* daemon not responding; retrying...\n");
    pathological.push_str("DEVICE_RECOVERY        recovery usb:1-1\n");
    pathological.push_str("DEVICE_BOOTLOADER      bootloader usb:1-2\n");
    pathological.push_str("DEVICE_SIDELOAD        sideload usb:1-3\n");
    pathological.push_str("DEVICE_AUTHORIZING     authorizing usb:1-4\n");
    pathological.push_str("DEVICE_CONNECTING      connecting\n");
    pathological.push_str("DEVICE_NO_PERM         no permissions (missing udev rules?)\n");
    pathological.push_str("ONE_TOKEN_ONLY\n");
    // Extremely long line (65KB)
    let long_line: String = "A".repeat(65536);
    pathological.push_str(&long_line);
    pathological.push('\n');
    pathological.push_str("VALID_SURVIVOR         device usb:1-5 product:survivor\n");

    let devices = AdbTransport::parse_devices_output(&pathological);
    assert_eq!(devices, vec!["VALID_SURVIVOR".to_string()]);
}

#[tokio::test]
async fn test_adversarial_hardware_serial_resolution_fallbacks() {
    // Against real ADB server, resolving serial for nonexistent devices fails cleanly with AdbError
    let res = FleetManager::resolve_hardware_serial("DEV_NONEXISTENT").await;
    assert!(
        res.is_err(),
        "Must return error when device does not exist on real ADB"
    );
}

// ============================================================================
// AREA 2: RECONNECT WITH PORT COLLISION
// ============================================================================

#[tokio::test]
async fn test_adversarial_reconnect_with_active_os_port_collision() {
    let serial = "RECONNECT_COLLISION_SERIAL";
    let mut base_port = 0;
    let mut listener_1 = None;
    let mut listener_2 = None;
    for _ in 0..10 {
        let candidate = common::get_free_port_block(3).await;
        if let Ok(l1) = TcpListener::bind(("127.0.0.1", candidate)) {
            if let Ok(l2) = TcpListener::bind(("127.0.0.1", candidate + 1)) {
                base_port = candidate;
                listener_1 = Some(l1);
                listener_2 = Some(l2);
                break;
            }
        }
    }
    let listener_1 = listener_1.expect("Bind base_port");
    let listener_2 = listener_2.expect("Bind base_port + 1");

    let mut fleet = FleetManager::new(base_port);
    fleet.add_node(serial.to_string(), base_port);

    let initial_session = fleet.get_node(serial).unwrap().session.clone().unwrap();
    assert_eq!(initial_session.forwarded_port, base_port);

    // 2. Perform port allocation with active OS port collisions
    let active_forwards = FleetManager::query_active_adb_forwards()
        .await
        .unwrap_or_default();
    let excluded: HashSet<u16> = active_forwards.into_iter().map(|(_, l, _)| l).collect();
    let new_port = fleet
        .allocate_free_port_excluding(base_port, &excluded)
        .expect("Port allocation must succeed");

    // 3. Assert collision detection hopped over occupied 18600 and 18601
    assert_eq!(new_port, base_port + 2, "Must dynamically allocate 18602");

    // 4. Assert session is cleanly updated with brand new UUID and new port
    let (old_sess, fresh_sess) = fleet.apply_reconnect_session(serial, new_port);
    assert_eq!(old_sess.unwrap().session_id, initial_session.session_id);
    assert_ne!(fresh_sess.session_id, initial_session.session_id);

    let node = fleet.get_node(serial).expect("Node must exist");
    assert_eq!(node.port, base_port + 2);
    assert_eq!(node.state, WorkerNodeState::Connected);
    assert_eq!(node.identity.status, NodeStatus::Online);
    let updated_sess = node.session.as_ref().unwrap();
    assert_eq!(updated_sess.forwarded_port, base_port + 2);

    // 5. Active nodes returns node with new port
    let active = fleet.active_nodes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].port, base_port + 2);

    // Clean up listeners
    drop(listener_1);
    drop(listener_2);
}

#[tokio::test]
async fn test_adversarial_reconnect_with_active_adb_forward_collision() {
    let serial = "ADB_COLLISION_WORKER";
    let base_port = 18700;
    let mut fleet = FleetManager::new(base_port);
    fleet.add_node(serial.to_string(), base_port);

    // Simulate active forwards in adb forward --list occupying 18700 and 18701
    let mut excluded = HashSet::new();
    excluded.insert(base_port);
    excluded.insert(base_port + 1);

    let new_port = fleet
        .allocate_free_port_excluding(base_port, &excluded)
        .expect("Port allocation must succeed");

    // Must skip active forwards 18700 and 18701 and pick 18702
    assert_eq!(new_port, base_port + 2);

    fleet.apply_reconnect_session(serial, new_port);
    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.port, base_port + 2);
    assert_eq!(node.session.as_ref().unwrap().forwarded_port, base_port + 2);
}

#[tokio::test]
async fn test_adversarial_rapid_multi_epoch_reconnect_session_isolation() {
    let mut fleet = FleetManager::new(18800);
    let serial = "MULTI_EPOCH_SERIAL";
    let mut occupied_listeners = Vec::new();
    let mut observed_session_ids = HashSet::new();

    fleet.add_node(serial.to_string(), 18800);
    let mut last_session_id = fleet
        .get_node(serial)
        .unwrap()
        .session
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    observed_session_ids.insert(last_session_id.clone());

    for epoch in 1..=10 {
        // Dynamically occupy the current port before reconnecting
        let current_port = fleet.get_node(serial).unwrap().port;
        if let Ok(l) = TcpListener::bind(("127.0.0.1", current_port)) {
            occupied_listeners.push(l);
        }

        let free_port = fleet
            .allocate_free_port(18800)
            .expect("Should find free port");
        let (old_sess, fresh_sess) = fleet.apply_reconnect_session(serial, free_port);

        // Previous session must match last seen
        assert_eq!(old_sess.unwrap().session_id, last_session_id);

        // Fresh session must be strictly unique (never observed before)
        assert!(
            observed_session_ids.insert(fresh_sess.session_id.clone()),
            "Session ID collision detected in epoch {epoch}!"
        );
        last_session_id = fresh_sess.session_id;

        // Verify node consistency
        let node = fleet.get_node(serial).unwrap();
        assert_eq!(node.port, free_port);
        assert_eq!(node.state, WorkerNodeState::Connected);
        assert_eq!(node.session.as_ref().unwrap().forwarded_port, free_port);
    }

    assert_eq!(
        observed_session_ids.len(),
        11,
        "All 11 sessions across epochs must be unique"
    );
    drop(occupied_listeners);
}

// ============================================================================
// AREA 3: TEARDOWN IDEMPOTENCY & FAULT TOLERANCE
// ============================================================================

#[tokio::test]
async fn test_adversarial_teardown_node_session_idempotency_repeated_calls() {
    common::ensure_adb_on_path();
    let serial = "IDEMPOTENT_TEARDOWN_WORKER";
    let mut fleet = FleetManager::new(18900);
    fleet.add_node(serial.to_string(), 18900);
    assert_eq!(fleet.active_nodes().len(), 1);

    // First teardown
    let res1 = fleet.teardown_node_session(serial).await;
    assert!(res1.is_ok(), "First teardown must succeed");

    let node = fleet.get_node(serial).unwrap();
    assert_eq!(node.state, WorkerNodeState::Disconnected);
    assert_eq!(node.identity.status, NodeStatus::Offline);
    assert!(node.session.is_none());
    assert_eq!(fleet.active_nodes().len(), 0);

    // Second teardown on the same already-disconnected node: MUST BE IDEMPOTENT AND RETURN OK
    let res2 = fleet.teardown_node_session(serial).await;
    assert!(
        res2.is_ok(),
        "Second teardown must succeed without error or panic"
    );

    // Repeat 10 times consecutively
    for i in 3..=12 {
        let res = fleet.teardown_node_session(serial).await;
        assert!(
            res.is_ok(),
            "Teardown iteration {i} must succeed idempotently"
        );
    }

    // Fleet state remains clean
    let node_final = fleet.get_node(serial).unwrap();
    assert_eq!(node_final.state, WorkerNodeState::Disconnected);
    assert!(node_final.session.is_none());
}

#[tokio::test]
async fn test_adversarial_clean_forwarding_idempotency_and_empty_fleet() {
    // 1. Call on completely empty fleet: must not panic
    let empty_fleet = FleetManager::new(9876);
    empty_fleet.clean_forwarding().await;
    empty_fleet.clean_forwarding().await;

    // 2. Call on populated fleet
    let mut populated = FleetManager::new(19000);
    populated.add_node("NODE_CF_1".to_string(), 19001);
    populated.add_node("NODE_CF_2".to_string(), 19002);
    populated.add_node("NODE_CF_3".to_string(), 19003);

    // Call 10 times consecutively
    for _ in 0..10 {
        populated.clean_forwarding().await;
    }

    // Interleave teardown_all_sessions and clean_forwarding
    let td_res = populated.teardown_all_sessions().await;
    assert!(td_res.is_ok());

    for _ in 0..5 {
        populated.clean_forwarding().await;
    }
}

#[tokio::test]
async fn test_adversarial_teardown_all_sessions_idempotency() {
    let mut fleet = FleetManager::new(19100);
    for i in 1..=5 {
        fleet.add_node(format!("MULTI_NODE_{i}"), 19100 + i);
    }
    assert_eq!(fleet.active_nodes().len(), 5);

    // First teardown_all_sessions
    let res1 = fleet.teardown_all_sessions().await;
    assert!(res1.is_ok());
    assert_eq!(fleet.active_nodes().len(), 0);

    for node in &fleet.nodes {
        assert_eq!(node.state, WorkerNodeState::Disconnected);
        assert_eq!(node.identity.status, NodeStatus::Offline);
        assert!(node.session.is_none());
    }

    // Repeat 10 times consecutively
    for i in 2..=11 {
        let res = fleet.teardown_all_sessions().await;
        assert!(
            res.is_ok(),
            "teardown_all_sessions call {i} must succeed idempotently"
        );
    }
}

#[tokio::test]
async fn test_adversarial_teardown_quarantined_and_unhealthy_nodes() {
    common::ensure_adb_on_path();
    let mut fleet = FleetManager::new(19200);

    // 1. Quarantined node
    fleet.quarantine_node("QUARANTINED_DEV", "Unauthorized device");
    let td_q = fleet.teardown_node_session("QUARANTINED_DEV").await;
    assert!(
        td_q.is_ok(),
        "Teardown on quarantined node must not panic or error"
    );

    // 2. Unhealthy node
    fleet.add_node("UNHEALTHY_DEV".to_string(), 19201);
    fleet.record_failure("UNHEALTHY_DEV");
    let td_u = fleet.teardown_node_session("UNHEALTHY_DEV").await;
    assert!(
        td_u.is_ok(),
        "Teardown on unhealthy node must not panic or error"
    );

    // 3. Nonexistent node: should return Err(FleetError), NOT panic
    let td_none = fleet.teardown_node_session("NONEXISTENT_DEVICE").await;
    assert!(
        td_none.is_err(),
        "Teardown on nonexistent node must return error"
    );
    assert!(td_none.unwrap_err().to_string().contains("not found"));
}

#[tokio::test]
async fn test_adversarial_live_hardware_forward_teardown_idempotency() {
    // If the physical phone (e.g. Samsung Galaxy S25 Ultra "RZCY10KPY2L") is attached,
    // verify actual adb forward creation and repeated teardowns against real ADB server!
    let adb = AdbTransport::new(9876);
    let real_devices = adb.list_devices().await.unwrap_or_default();
    if real_devices.is_empty() {
        eprintln!("Skipping live hardware test: no physical ADB device connected");
        return;
    }

    let real_serial = &real_devices[0];
    let test_port = 19995;

    // 1. Setup real forward
    let setup_res = FleetManager::setup_forward(real_serial, test_port, 9876).await;
    assert!(
        setup_res.is_ok(),
        "Real ADB forward must succeed for attached device"
    );

    // 2. Call remove_forward 5 times consecutively on real ADB server
    for i in 1..=5 {
        let rem_res = FleetManager::remove_forward(real_serial, test_port).await;
        assert!(
            rem_res.is_ok(),
            "remove_forward call {i} must succeed idempotently against live ADB server"
        );
    }
}

#[tokio::test]
async fn test_adversarial_adb_extreme_noisy_formats_and_bypasses() {
    let noisy_output = "\
* daemon not running; starting now at tcp:5037\r\n\
* daemon started successfully\r\n\
adb server version (41) doesn't match this client (40); killing...\r\n\
* daemon not running. starting it now on port 5037 *\r\n\
* daemon restarted successfully *\r\n\
cannot connect to daemon at tcp:5037: Connection refused\r\n\
could not read ok from ADB Server\r\n\
failed to start daemon\r\n\
* daemon notice: server restart triggered *\r\n\
List of devices attached\r\n\
\r\n\
   \t   \t   \r\n\
DEV_UNAUTH_COLON: unauthorized\r\n\
DEV_UNAUTH_COLON_2   unauthorized:\r\n\
device unauthorized: approval required\r\n\
device: unauthorized\r\n\
unauthorized: device approval pending\r\n\
error: device unauthorized\r\n\
adb: device unauthorized\r\n\
warning: device unauthorized\r\n\
Error: device offline\r\n\
ADB: device 'UNKNOWN' not found\r\n\
Warning: device connecting\r\n\
\t   VALID_DEVICE_1     device product:model transport_id:1\r\n\
VALID_DEVICE_2\t\t\tdevice\t\tusb:1-2\r\n\
192.168.1.150:5555    device product:wifi_phone transport_id:3\r\n\
LEGIT_UNAUTH_101   unauthorized usb:1-3\r\n\
LEGIT_OFFLINE_102    offline usb:1-4\r\n\
\r\n";

    // 1. Verify AdbTransport::parse_devices_output()
    let devices = AdbTransport::parse_devices_output(noisy_output);

    assert_eq!(
        devices,
        vec![
            "VALID_DEVICE_1".to_string(),
            "VALID_DEVICE_2".to_string(),
            "192.168.1.150:5555".to_string()
        ],
        "parse_devices_output must extract strictly valid online devices, excluding all noise and colons. Got: {devices:?}"
    );

    // Explicitly assert that no noise tokens were extracted
    for forbidden in [
        "error:",
        "adb:",
        "warning:",
        "Error:",
        "ADB:",
        "Warning:",
        "device",
        "device:",
        "unauthorized:",
        "DEV_UNAUTH_COLON:",
        "DEV_UNAUTH_COLON_2",
        "daemon",
        "cannot",
        "could",
        "failed",
        "LEGIT_UNAUTH_101",
        "LEGIT_OFFLINE_102",
    ] {
        assert!(
            !devices.contains(&forbidden.to_string()),
            "parse_devices_output falsely included noise token '{forbidden}': {devices:?}"
        );
    }

    // 2. Verify FleetManager state separation with genuine node states
    let mut fleet = FleetManager::new(18300);
    fleet.add_node("HW_VALID_DEVICE_1".to_string(), 18301);
    fleet.add_node("HW_VALID_DEVICE_2".to_string(), 18302);
    fleet.add_node("HW_WIFI_DEVICE".to_string(), 18303);
    fleet.quarantine_node("LEGIT_UNAUTH_101", "unauthorized");
    fleet.add_node_with_identity(
        NodeIdentity::new_offline("LEGIT_OFFLINE_102".to_string()),
        0,
    );

    let active = fleet.active_nodes();
    assert_eq!(active.len(), 3, "Expected exactly 3 active nodes");
    let active_serials: Vec<String> = active.iter().map(|n| n.serial.clone()).collect();
    assert!(active_serials.contains(&"HW_VALID_DEVICE_1".to_string()));
    assert!(active_serials.contains(&"HW_VALID_DEVICE_2".to_string()));
    assert!(active_serials.contains(&"HW_WIFI_DEVICE".to_string()));

    // Quarantined nodes: strictly LEGIT_UNAUTH_101
    let quarantined = fleet.quarantined_nodes();
    assert_eq!(
        quarantined.len(),
        1,
        "Expected exactly 1 quarantined node (LEGIT_UNAUTH_101). Found: {quarantined:?}"
    );
    assert_eq!(quarantined[0].serial, "LEGIT_UNAUTH_101");

    // Offline nodes: strictly LEGIT_OFFLINE_102
    let offline = fleet.offline_nodes();
    assert_eq!(
        offline.len(),
        1,
        "Expected exactly 1 offline node (LEGIT_OFFLINE_102). Found: {offline:?}"
    );
    assert_eq!(offline[0].serial, "LEGIT_OFFLINE_102");

    // Ghost nodes check
    for forbidden in [
        "error:",
        "adb:",
        "warning:",
        "Error:",
        "ADB:",
        "Warning:",
        "device",
        "device:",
        "unauthorized:",
        "DEV_UNAUTH_COLON:",
        "DEV_UNAUTH_COLON_2",
        "daemon",
        "cannot",
        "could",
        "failed",
    ] {
        assert!(
            fleet.get_node(forbidden).is_none(),
            "FleetManager created a ghost node for noise token '{forbidden}'"
        );
    }
}
