//! Live Hardware Integration Tests for Samsung Galaxy S25 Ultra (RZCY10KPY2L, SM-S938B)
//!
//! Directly exercises the live physical device attached via ADB:
//! - Device detection and model verification
//! - Hardware properties and Snapdragon 8 Elite (SM8750) identification
//! - Memory telemetry query via `/proc/meminfo`
//! - Battery & thermal status query via `dumpsys battery`
//! - Storage availability via `df -k /data`
//! - ADB port forward lifecycle management via RAII `AdbForwardGuard`
//! - On-device PocketBridge binary and runtime library verification in `/data/local/tmp/pocketbridge`
//! - Clean dynamic multi-device fleet gating verification

use pocketbridge_core::transport::AdbTransport;
use tokio::process::Command;

mod common;
use common::{require_device_fleet, require_s25_ultra, AdbForwardGuard};

#[tokio::test]
async fn test_live_s25_ultra_detection() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let resolved_serial = adb
        .check_device()
        .await
        .expect("ADB device resolution failed");
    assert_eq!(
        resolved_serial, serial,
        "Resolved device serial must match connected target"
    );
}

#[tokio::test]
async fn test_live_s25_ultra_properties() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let props = adb.query_getprop().await.expect("query_getprop failed");

    let model = props.get("ro.product.model").map(|s| s.as_str());
    assert_eq!(
        model,
        Some("SM-S938B"),
        "Physical device must be Samsung Galaxy S25 Ultra (SM-S938B)"
    );

    let manufacturer = props.get("ro.product.manufacturer").map(|s| s.as_str());
    assert_eq!(
        manufacturer,
        Some("samsung"),
        "Manufacturer must be samsung"
    );

    let soc = props.get("ro.soc.model").map(|s| s.as_str());
    assert_eq!(
        soc,
        Some("SM8750"),
        "SoC model must be Snapdragon 8 Elite (SM8750)"
    );
}

#[tokio::test]
async fn test_live_s25_ultra_memory_telemetry() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let mem = adb.query_meminfo().await.expect("query_meminfo failed");

    assert!(
        mem.total_bytes > 8_000_000_000,
        "S25 Ultra total RAM must exceed 8 GB (reported: {} bytes)",
        mem.total_bytes
    );
    assert!(
        mem.available_bytes > 0,
        "Available RAM must be positive (reported: {} bytes)",
        mem.available_bytes
    );
    assert!(
        mem.available_bytes <= mem.total_bytes,
        "Available RAM cannot exceed total RAM"
    );
}

#[tokio::test]
async fn test_live_s25_ultra_battery_and_thermals() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let (level, temp, _charging) = adb.query_battery().await.expect("query_battery failed");

    assert!(
        (0..=100).contains(&level),
        "Battery level must be between 0 and 100 (reported: {})",
        level
    );
    assert!(
        temp > 10.0 && temp < 65.0,
        "Operating temperature must be reasonable (reported: {}°C)",
        temp
    );
}

#[tokio::test]
async fn test_live_s25_ultra_storage_telemetry() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let storage_bytes = adb
        .query_storage_available_bytes()
        .await
        .expect("query_storage_available_bytes failed");

    assert!(
        storage_bytes > 1_000_000_000,
        "S25 Ultra storage available on /data must exceed 1 GB (reported: {} bytes)",
        storage_bytes
    );
}

#[tokio::test]
async fn test_live_s25_ultra_adb_forward_guard_lifecycle() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    let guard = AdbForwardGuard::create(&serial, 9876)
        .await
        .expect("Failed to create AdbForwardGuard");
    let forwarded_local_port = guard.local_port;

    // Verify forward rule is active via `adb forward --list`
    let list_out = Command::new("adb")
        .args(["forward", "--list"])
        .output()
        .await
        .expect("adb forward --list failed");
    let forward_table = String::from_utf8_lossy(&list_out.stdout);
    let expected_pattern = format!("tcp:{}", forwarded_local_port);

    assert!(
        forward_table.contains(&expected_pattern),
        "Forward rule for port {} must be present in adb forward table:\n{}",
        forwarded_local_port,
        forward_table
    );

    // Drop the guard to trigger automatic cleanup
    drop(guard);

    // Verify forward rule was cleanly removed
    let list_after = Command::new("adb")
        .args(["forward", "--list"])
        .output()
        .await
        .expect("adb forward --list after drop failed");
    let forward_table_after = String::from_utf8_lossy(&list_after.stdout);

    assert!(
        !forward_table_after.contains(&expected_pattern),
        "Forward rule for port {} must be removed after guard drop:\n{}",
        forwarded_local_port,
        forward_table_after
    );
}

#[tokio::test]
async fn test_live_s25_ultra_on_device_artifacts() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    common::ensure_adb_on_path();

    // Verify ggml-rpc-server binary is present and executable
    let check_binary = Command::new("adb")
        .args([
            "-s",
            &serial,
            "shell",
            "test -x /data/local/tmp/pocketbridge/ggml-rpc-server && echo 'EXECUTABLE'",
        ])
        .output()
        .await
        .expect("adb shell check binary failed");
    let bin_out = String::from_utf8_lossy(&check_binary.stdout);
    assert!(
        bin_out.contains("EXECUTABLE"),
        "On-device ggml-rpc-server must be executable"
    );

    // Verify shared libraries exist
    let check_libs = Command::new("adb")
        .args([
            "-s",
            &serial,
            "shell",
            "ls /data/local/tmp/pocketbridge/libggml.so /data/local/tmp/pocketbridge/libomp.so",
        ])
        .output()
        .await
        .expect("adb shell check libs failed");
    assert!(
        check_libs.status.success(),
        "Shared libraries libggml.so and libomp.so must exist on device"
    );
}

#[tokio::test]
async fn test_multi_device_fleet_clean_skip_on_single_phone() {
    // When only 1 phone (S25 Ultra) is attached, require_device_fleet(2) must return None and skip cleanly
    let fleet = require_device_fleet(2).await;
    // With our single physical phone attached, fleet must be None
    assert!(
        fleet.is_none(),
        "With exactly 1 phone attached, require_device_fleet(2) must return None"
    );
}
