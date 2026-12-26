//! Milestone M2 Iteration 2 Gate Adversarial Stress Verification
//!
//! Empirical challenger test harness verifying:
//! 1. Multi-threaded concurrency resilience of dynamic port allocation in FleetManager.
//! 2. Memory telemetry detection and graceful fallbacks in LLM runner against corrupt/extreme inputs.
//! 3. Adversarial and malformed input stress on ADB pure functions (parse_devices_output, select_target_device).

use std::collections::HashSet;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::fleet::FleetManager;
use pocketbridge_core::llm::runner::read_host_meminfo;
use pocketbridge_core::transport::AdbTransport;

// ============================================================================
// 1. DYNAMIC PORT ALLOCATION MULTI-THREADED CONCURRENCY STRESS
// ============================================================================

/// Stress-test dynamic port allocation under multi-threaded concurrency.
/// Spawns 10 concurrent threads sharing an Arc<Mutex<FleetManager>>, each allocating
/// ports, binding them, asserting uniqueness, and verifying zero port collisions.
#[test]
fn test_concurrent_port_allocation_shared_fleet_zero_collision() {
    let base_port = 25000;
    let fleet = Arc::new(Mutex::new(FleetManager::new(base_port)));
    let allocated_ports = Arc::new(Mutex::new(Vec::new()));
    let active_listeners = Arc::new(Mutex::new(Vec::new()));

    let mut handles = Vec::new();
    let num_threads = 10;
    let allocations_per_thread = 5;

    for t_idx in 0..num_threads {
        let fleet_clone = Arc::clone(&fleet);
        let ports_clone = Arc::clone(&allocated_ports);
        let listeners_clone = Arc::clone(&active_listeners);

        handles.push(thread::spawn(move || {
            for step in 0..allocations_per_thread {
                // Thread acquires mutex, allocates free port, binds OS listener, and registers node
                let (port, listener) = {
                    let mut fl = fleet_clone.lock().unwrap();
                    let port = fl
                        .allocate_free_port(base_port)
                        .expect("Should allocate free port under concurrency");

                    // Immediately bind OS listener on the allocated port to hold it
                    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| {
                        panic!(
                            "Thread {t_idx} step {step}: failed to bind allocated port {port}: {e}"
                        )
                    });

                    let node_name = format!("WORKER_T{t_idx}_S{step}");
                    fl.add_node(node_name, port);
                    (port, listener)
                };

                ports_clone.lock().unwrap().push(port);
                listeners_clone.lock().unwrap().push(listener);

                // Small jitter to maximize concurrency interleaving
                thread::sleep(Duration::from_millis(2));
            }
        }));
    }

    for h in handles {
        h.join().expect("Thread should not panic");
    }

    let ports = allocated_ports.lock().unwrap();
    assert_eq!(
        ports.len(),
        num_threads * allocations_per_thread,
        "All allocations must complete successfully"
    );

    // Verify all allocated ports are strictly unique (0 collisions)
    let unique_ports: HashSet<u16> = ports.iter().copied().collect();
    assert_eq!(
        unique_ports.len(),
        ports.len(),
        "Every concurrently allocated port must be unique (0 collisions found)"
    );

    // Verify FleetManager recorded all nodes accurately
    let fl = fleet.lock().unwrap();
    assert_eq!(
        fl.active_nodes().len(),
        num_threads * allocations_per_thread,
        "FleetManager must contain all active nodes"
    );
}

/// Stress-test rapid probe-and-bind cycles on allocate_free_port.
/// Verifies whether allocate_free_port's internal bind-and-drop can cause
/// immediate AddrInUse when the caller binds to the returned port.
#[test]
fn test_rapid_port_allocation_probe_and_bind_cycles() {
    let base_port = 26000;
    let mut fleet = FleetManager::new(base_port);
    let mut held_listeners = Vec::new();

    for cycle in 0..30 {
        let port = fleet
            .allocate_free_port(base_port)
            .unwrap_or_else(|e| panic!("Cycle {cycle}: allocate_free_port failed: {e}"));

        // Immediately bind a real listener on the returned port
        let listener = TcpListener::bind(("127.0.0.1", port))
            .unwrap_or_else(|e| panic!("Cycle {cycle}: immediate bind to port {port} failed: {e}"));

        fleet.add_node(format!("WORKER_CYCLE_{cycle}"), port);
        held_listeners.push(listener);
    }

    assert_eq!(held_listeners.len(), 30);
}

/// Stress-test allocate_free_port_excluding with extensive excluded sets.
#[test]
fn test_port_allocation_with_massive_exclusions() {
    let base_port = 27000;
    let fleet = FleetManager::new(base_port);

    // Exclude 500 contiguous ports
    let mut excluded = HashSet::new();
    for p in base_port..(base_port + 500) {
        excluded.insert(p);
    }

    let allocated = fleet
        .allocate_free_port_excluding(base_port, &excluded)
        .expect("Should skip all 500 excluded ports and allocate candidate");

    assert!(
        allocated >= base_port + 500,
        "Allocated port {allocated} must be beyond the excluded range"
    );
    assert!(!excluded.contains(&allocated));
}

/// Stress-test allocate_free_port exhaustion error.
#[test]
fn test_port_allocation_exhaustion_returns_error() {
    let base_port = 28000;
    let fleet = FleetManager::new(base_port);

    // Exclude all 2000 candidate ports in the window [base_port .. base_port + 2000]
    let mut excluded = HashSet::new();
    for p in base_port..(base_port + 2000) {
        excluded.insert(p);
    }

    let result = fleet.allocate_free_port_excluding(base_port, &excluded);
    assert!(
        result.is_err(),
        "Should return error when all candidate ports are excluded"
    );

    match result {
        Err(PocketBridgeError::FleetError(msg)) => {
            assert!(msg.contains("Failed to allocate free collision-free port"));
        }
        other => panic!("Expected PocketBridgeError::FleetError, got: {:?}", other),
    }
}

// ============================================================================
// 2. MEMORY TELEMETRY DETECTION AND CORRUPT / EXTREME INPUT STRESS
// ============================================================================

/// Live host physical memory detection sanity check.
#[test]
fn test_read_host_meminfo_live_execution() {
    let res = read_host_meminfo();
    assert!(
        res.is_ok(),
        "read_host_meminfo must succeed on host environment"
    );
    let (avail_bytes, swap_free) = res.unwrap();
    assert!(
        avail_bytes > 0,
        "Available host physical memory must be > 0 bytes (got {avail_bytes})"
    );
    // Swap free is non-negative (can be 0 if swap disabled)
    let _ = swap_free;
}

/// Adversarial pure simulation of /proc/meminfo parsing logic against corrupt and extreme inputs.
/// Tests behavior of meminfo line parsing under overflow, corruption, missing keys, and invalid tokens.
#[test]
fn test_adversarial_meminfo_parsing_stress() {
    // Helper replicating the exact parsing logic of runner.rs:200-217
    fn parse_meminfo_content(content: &str) -> (Option<u64>, Option<u64>) {
        let mut avail = None;
        let mut swap = None;
        for line in content.lines() {
            if line.starts_with("MemAvailable:") {
                avail = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|kb| kb.parse::<u64>().ok())
                    .map(|kb| kb.saturating_mul(1024));
            } else if line.starts_with("SwapFree:") {
                swap = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|kb| kb.parse::<u64>().ok())
                    .map(|kb| kb.saturating_mul(1024));
            }
        }
        (avail, swap)
    }

    // Case 1: Empty input
    assert_eq!(parse_meminfo_content(""), (None, None));

    // Case 2: Whitespace only
    assert_eq!(parse_meminfo_content("   \n\t\n  \r\n"), (None, None));

    // Case 3: Missing value tokens
    assert_eq!(
        parse_meminfo_content("MemAvailable:\nSwapFree:"),
        (None, None)
    );

    // Case 4: Non-numeric and negative values
    assert_eq!(
        parse_meminfo_content("MemAvailable: -1000 kB\nSwapFree: NaN kB"),
        (None, None)
    );

    // Case 5: Float and hex values
    assert_eq!(
        parse_meminfo_content("MemAvailable: 1234.56 kB\nSwapFree: 0xDEAD kB"),
        (None, None)
    );

    // Case 6: Standard valid values
    let valid_input = "MemTotal:       32644264 kB\n\
                       MemFree:         4123456 kB\n\
                       MemAvailable:   21567890 kB\n\
                       SwapFree:        8388604 kB\n";
    let (avail, swap) = parse_meminfo_content(valid_input);
    assert_eq!(avail, Some(21567890 * 1024));
    assert_eq!(swap, Some(8388604 * 1024));

    // Case 7: Extreme value (u64::MAX) - saturating multiplication prevents overflow panic
    let max_kb_input = format!("MemAvailable: {} kB\nSwapFree: {} kB\n", u64::MAX, u64::MAX);
    let (avail_max, swap_max) = parse_meminfo_content(&max_kb_input);
    assert_eq!(avail_max, Some(u64::MAX));
    assert_eq!(swap_max, Some(u64::MAX));

    // Case 8: Zero memory available
    let zero_input = "MemAvailable: 0 kB\nSwapFree: 0 kB\n";
    let (avail_zero, swap_zero) = parse_meminfo_content(zero_input);
    assert_eq!(avail_zero, Some(0));
    assert_eq!(swap_zero, Some(0));
}

// ============================================================================
// 3. ADB PURE FUNCTIONS ADVERSARIAL STRESS (parse_devices_output)
// ============================================================================

#[test]
fn test_parse_devices_output_completely_empty() {
    assert!(AdbTransport::parse_devices_output("").is_empty());
    assert!(AdbTransport::parse_devices_output("   \n\t\n  \r\n").is_empty());
}

#[test]
fn test_parse_devices_output_daemon_startup_banners_filtered() {
    let stdout = "* daemon not running; starting now at tcp:5037\n\
                  * daemon started successfully\n\
                  List of devices attached\n";
    assert!(AdbTransport::parse_devices_output(stdout).is_empty());
}

#[test]
fn test_parse_devices_output_error_and_warning_lines_filtered() {
    let stdout = "List of devices attached\n\
                  error: could not connect to adb server\n\
                  adb: failed to check server version\n\
                  warning: device R5CT10ABCDE not responding\n";
    assert!(AdbTransport::parse_devices_output(stdout).is_empty());
}

#[test]
fn test_parse_devices_output_unauthorized_offline_recovery_filtered() {
    let stdout = "List of devices attached\n\
                  DEV_UNAUTH        unauthorized usb:1-1\n\
                  DEV_OFFLINE       offline\n\
                  DEV_RECOVERY      recovery\n\
                  DEV_SIDELOAD      sideload\n\
                  DEV_BOOTLOADER    bootloader\n\
                  DEV_AUTHORIZING   authorizing\n\
                  DEV_NO_PERM       no permissions (missing udev rules?)\n";
    assert!(AdbTransport::parse_devices_output(stdout).is_empty());
}

#[test]
fn test_parse_devices_output_mixed_authorized_and_unauthorized() {
    let stdout = "List of devices attached\n\
                  DEV_OFFLINE       offline\n\
                  GALAXY_S25_ULTRA  device usb:1-1 product:dm3q model:SM_S928B device:dm3q transport_id:1\n\
                  DEV_UNAUTH        unauthorized\n\
                  192.168.1.150:5555 device product:cloud model:pixel device:pixel transport_id:2\n";
    let parsed = AdbTransport::parse_devices_output(stdout);
    assert_eq!(parsed, vec!["GALAXY_S25_ULTRA", "192.168.1.150:5555"]);
}

#[test]
fn test_parse_devices_output_adversarial_malformed_lines() {
    let stdout = "List of devices attached\n\
                  SINGLE_TOKEN\n\
                  device: device\n\
                  device:dm3q device\n\
                  DEV_OK    device\n\
                  DEV_EXTRA device a b c d e f g h i j k l m n o p q r s t u v w x y z\n\
                  DEV_SPACE   device   \n\
                  DEV_TABS\tdevice\tmodel:SM\n\
                  DEV_CASE  Device\n\
                  DEV_CASE2 DEVICE\n";
    let parsed = AdbTransport::parse_devices_output(stdout);
    // Note: "device:dm3q device" has parts[0] = "device:dm3q" which does not end with ':', so it's parsed as serial.
    // "device: device" has parts[0] = "device:" which ends with ':', so it's skipped.
    // "DEV_CASE" has parts[1] == "Device" (not "device"), so it's skipped.
    assert!(parsed.contains(&"DEV_OK".to_string()));
    assert!(parsed.contains(&"DEV_EXTRA".to_string()));
    assert!(parsed.contains(&"DEV_SPACE".to_string()));
    assert!(parsed.contains(&"DEV_TABS".to_string()));
    assert!(!parsed.contains(&"SINGLE_TOKEN".to_string()));
    assert!(!parsed.contains(&"DEV_CASE".to_string()));
    assert!(!parsed.contains(&"DEV_CASE2".to_string()));
    assert!(!parsed.contains(&"device:".to_string()));
}

#[test]
fn test_parse_devices_output_massive_input_resilience() {
    // 5000 lines of mixed input
    let mut big_stdout = String::from("List of devices attached\n");
    for i in 0..5000 {
        if i % 10 == 0 {
            big_stdout.push_str(&format!("DEVICE_{i} device usb:1-{i}\n"));
        } else if i % 2 == 0 {
            big_stdout.push_str(&format!("OFFLINE_{i} offline\n"));
        } else {
            big_stdout.push_str(&format!("* banner line {i} *\n"));
        }
    }

    let parsed = AdbTransport::parse_devices_output(&big_stdout);
    assert_eq!(parsed.len(), 500); // exactly 500 device entries
    assert_eq!(parsed[0], "DEVICE_0");
    assert_eq!(parsed[499], "DEVICE_4990");
}

// ============================================================================
// 4. ADB PURE FUNCTIONS ADVERSARIAL STRESS (select_target_device)
// ============================================================================

#[test]
fn test_select_target_device_zero_devices_all_configurations() {
    let empty: Vec<String> = vec![];

    // No target, no env
    let r1 = AdbTransport::select_target_device(&empty, None, None);
    assert!(r1.is_err());
    assert!(r1
        .unwrap_err()
        .to_string()
        .contains("No connected ADB devices found"));

    // Target provided, device missing
    let r2 = AdbTransport::select_target_device(&empty, Some("TARGET_1"), None);
    assert!(r2.is_err());
    assert!(r2
        .unwrap_err()
        .to_string()
        .contains("Target ADB device 'TARGET_1' is disconnected"));

    // Empty target provided
    let r3 = AdbTransport::select_target_device(&empty, Some(""), None);
    assert!(r3.is_err());
    assert!(r3
        .unwrap_err()
        .to_string()
        .contains("Target ADB device '' is disconnected"));

    // Env provided, device missing
    let r4 = AdbTransport::select_target_device(&empty, None, Some("ENV_1"));
    assert!(r4.is_err());
    assert!(r4
        .unwrap_err()
        .to_string()
        .contains("No connected ADB devices found"));
}

#[test]
fn test_select_target_device_single_device_variations() {
    let single = vec!["PHONE_ABC".to_string()];

    // Unambiguous automatic selection
    let r1 = AdbTransport::select_target_device(&single, None, None);
    assert_eq!(r1.unwrap(), "PHONE_ABC");

    // Explicit matching target
    let r2 = AdbTransport::select_target_device(&single, Some("PHONE_ABC"), None);
    assert_eq!(r2.unwrap(), "PHONE_ABC");

    // Explicit non-matching target
    let r3 = AdbTransport::select_target_device(&single, Some("PHONE_XYZ"), None);
    assert!(r3.is_err());
    assert!(r3
        .unwrap_err()
        .to_string()
        .contains("Target ADB device 'PHONE_XYZ' is disconnected"));

    // Env matching
    let r4 = AdbTransport::select_target_device(&single, None, Some("PHONE_ABC"));
    assert_eq!(r4.unwrap(), "PHONE_ABC");

    // Env non-matching with 1 attached device: single attached device is unambiguously selected
    let r5 = AdbTransport::select_target_device(&single, None, Some("DIFFERENT_ENV"));
    assert_eq!(r5.unwrap(), "PHONE_ABC");
}

#[test]
fn test_select_target_device_multiple_devices_variations() {
    let multi = vec![
        "DEV_ALPHA".to_string(),
        "DEV_BETA".to_string(),
        "DEV_GAMMA".to_string(),
    ];

    // Ambiguous target without env or explicit target
    let r1 = AdbTransport::select_target_device(&multi, None, None);
    assert!(r1.is_err());
    assert!(r1
        .unwrap_err()
        .to_string()
        .contains("Ambiguous ADB target: multiple devices connected"));

    // Ambiguous target with empty env string
    let r2 = AdbTransport::select_target_device(&multi, None, Some(""));
    assert!(r2.is_err());
    assert!(r2.unwrap_err().to_string().contains("Ambiguous ADB target"));

    // Env serial resolves ambiguity
    let r3 = AdbTransport::select_target_device(&multi, None, Some("DEV_BETA"));
    assert_eq!(r3.unwrap(), "DEV_BETA");

    // Env serial not in list does not resolve ambiguity
    let r4 = AdbTransport::select_target_device(&multi, None, Some("DEV_DELTA"));
    assert!(r4.is_err());
    assert!(r4.unwrap_err().to_string().contains("Ambiguous ADB target"));

    // Explicit target overrides env serial
    let r5 = AdbTransport::select_target_device(&multi, Some("DEV_GAMMA"), Some("DEV_ALPHA"));
    assert_eq!(r5.unwrap(), "DEV_GAMMA");

    // Explicit target fails if not in list, even if env is valid
    let r6 = AdbTransport::select_target_device(&multi, Some("DEV_NONEXISTENT"), Some("DEV_ALPHA"));
    assert!(r6.is_err());
    assert!(r6
        .unwrap_err()
        .to_string()
        .contains("Target ADB device 'DEV_NONEXISTENT' is disconnected"));
}

#[test]
fn test_select_target_device_duplicate_serials_in_list() {
    let duplicates = vec!["DEV_DUP".to_string(), "DEV_DUP".to_string()];

    // Duplicate entries result in devices.len() > 1 -> ambiguous without explicit specifier
    let r1 = AdbTransport::select_target_device(&duplicates, None, None);
    assert!(r1.is_err());
    assert!(r1.unwrap_err().to_string().contains("Ambiguous ADB target"));

    // Resolvable with explicit target
    let r2 = AdbTransport::select_target_device(&duplicates, Some("DEV_DUP"), None);
    assert_eq!(r2.unwrap(), "DEV_DUP");

    // Resolvable with env serial
    let r3 = AdbTransport::select_target_device(&duplicates, None, Some("DEV_DUP"));
    assert_eq!(r3.unwrap(), "DEV_DUP");
}

#[test]
fn test_select_target_device_adversarial_strings() {
    let weird_serials = vec![
        "DEV;rm -rf /".to_string(),
        "DEV$(whoami)".to_string(),
        "192.168.1.1:5555".to_string(),
        "[::1]:5555".to_string(),
        "DEV WITH SPACES".to_string(),
    ];

    // Explicit selection of each weird serial works without panic or injection
    for serial in &weird_serials {
        let res = AdbTransport::select_target_device(&weird_serials, Some(serial), None);
        assert_eq!(res.unwrap(), *serial);
    }
}
