//! Adversarial Challenger M1.1: Empirical Stress Tests for Hardware Gating & Disconnected Behavior
//!
//! Empirically challenges:
//! 1. Disconnected behavior simulation: querying unknown device serials across all transport and gating APIs
//! 2. Multi-device fleet gating on attached single phone (requiring 2, 3, 10 devices)
//! 3. Ground truth comparison between live AdbTransport properties and direct adb CLI execution
//! 4. Invariant that no fake/mock devices or loopback workers are fabricated

use pocketbridge_core::transport::AdbTransport;
use tokio::process::Command;

mod common;
use common::{
    connect_phone_worker_or_skip, get_fleet_devices_or_skip, list_authorized_adb_devices,
    require_device_fleet, require_s25_ultra, AdbForwardGuard,
};

#[tokio::test]
async fn test_adversarial_disconnected_serial_gating_cleanly_skips_without_panic() {
    common::ensure_adb_on_path();
    let fake_serial = "NON_EXISTENT_PHONE_SERIAL_ABC123XYZ";

    // 1. connect_phone_worker_or_skip must return None without panicking or hanging
    let conn = connect_phone_worker_or_skip(fake_serial, 9876).await;
    assert!(
        conn.is_none(),
        "connect_phone_worker_or_skip must return None for unknown serial"
    );

    // 2. AdbForwardGuard::create must return an Err without leaking
    let guard_res = AdbForwardGuard::create(fake_serial, 9876).await;
    assert!(
        guard_res.is_err(),
        "AdbForwardGuard::create must return Err for unknown serial"
    );
    let err_str = guard_res.err().unwrap();
    assert!(
        err_str.contains("device") || err_str.contains("not found") || err_str.contains("failed"),
        "Error should indicate adb forward failure: {err_str}"
    );

    // 3. AdbTransport with unknown device serial
    let adb = AdbTransport::with_device(9876, fake_serial);
    assert_eq!(adb.device_serial(), Some(fake_serial));

    // check_device must return AdbError
    let check_res = adb.check_device().await;
    assert!(check_res.is_err());
    assert!(
        check_res.unwrap_err().to_string().contains("disconnected"),
        "Should report disconnected target"
    );

    // query_getprop must return AdbError
    let prop_res = adb.query_getprop().await;
    assert!(prop_res.is_err());

    // query_meminfo must return AdbError
    let mem_res = adb.query_meminfo().await;
    assert!(mem_res.is_err());

    // query_battery must return AdbError
    let batt_res = adb.query_battery().await;
    assert!(batt_res.is_err());

    // query_mem_total_bytes must return None
    assert_eq!(adb.query_mem_total_bytes().await, None);

    // query_storage_available_bytes must return None
    assert_eq!(adb.query_storage_available_bytes().await, None);

    // setup_forwarding must return AdbError
    assert!(adb.setup_forwarding().await.is_err());
}

#[tokio::test]
async fn test_adversarial_empty_serial_with_single_device_fallback() {
    common::ensure_adb_on_path();
    let devices = list_authorized_adb_devices().await;

    let transport_default = AdbTransport::new(9876);
    let resolved = transport_default.resolve_target_device().await;

    if devices.len() == 1 {
        // Unambiguous single device fallback
        assert!(resolved.is_ok());
        assert_eq!(resolved.unwrap(), devices[0]);
    } else if devices.is_empty() {
        assert!(resolved.is_err());
    }
}

#[tokio::test]
async fn test_adversarial_multi_device_fleet_gating_thresholds() {
    common::ensure_adb_on_path();
    let devices = list_authorized_adb_devices().await;
    let actual_count = devices.len();

    // Any threshold > actual_count must return None and cleanly skip
    assert!(
        get_fleet_devices_or_skip(actual_count + 1).await.is_none(),
        "Threshold actual_count + 1 must return None"
    );
    assert!(
        require_device_fleet(actual_count + 1).await.is_none(),
        "require_device_fleet(actual_count + 1) must return None"
    );
    assert!(
        require_device_fleet(actual_count + 5).await.is_none(),
        "require_device_fleet(actual_count + 5) must return None"
    );

    // Threshold <= actual_count must return Some with exact attached devices
    if actual_count > 0 {
        let fleet = require_device_fleet(actual_count).await;
        assert!(fleet.is_some());
        let fleet_devices = fleet.unwrap();
        assert_eq!(fleet_devices.len(), actual_count);
        assert_eq!(fleet_devices, devices);
    }
}

#[tokio::test]
async fn test_adversarial_live_hardware_telemetry_ground_truth_parity() {
    let Some(serial) = require_s25_ultra().await else {
        return;
    };

    common::ensure_adb_on_path();
    let adb = AdbTransport::with_device(9876, &serial);

    // 1. Direct ADB CLI ground truth for model
    let cli_model_out = Command::new("adb")
        .args(["-s", &serial, "shell", "getprop", "ro.product.model"])
        .output()
        .await
        .expect("Direct adb command failed");
    let cli_model = String::from_utf8_lossy(&cli_model_out.stdout)
        .trim()
        .to_string();

    let props = adb.query_getprop().await.expect("query_getprop failed");
    let lib_model = props.get("ro.product.model").cloned().unwrap_or_default();
    assert_eq!(
        lib_model, cli_model,
        "AdbTransport model must match direct adb CLI ground truth"
    );

    // 2. Direct ADB CLI ground truth for manufacturer
    let cli_mfg_out = Command::new("adb")
        .args(["-s", &serial, "shell", "getprop", "ro.product.manufacturer"])
        .output()
        .await
        .expect("Direct adb command failed");
    let cli_mfg = String::from_utf8_lossy(&cli_mfg_out.stdout)
        .trim()
        .to_string();

    let lib_mfg = props
        .get("ro.product.manufacturer")
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        lib_mfg, cli_mfg,
        "AdbTransport manufacturer must match direct adb CLI ground truth"
    );

    // 3. Direct ADB CLI ground truth for SoC
    let cli_soc_out = Command::new("adb")
        .args(["-s", &serial, "shell", "getprop", "ro.soc.model"])
        .output()
        .await
        .expect("Direct adb command failed");
    let cli_soc = String::from_utf8_lossy(&cli_soc_out.stdout)
        .trim()
        .to_string();

    let lib_soc = props.get("ro.soc.model").cloned().unwrap_or_default();
    assert_eq!(
        lib_soc, cli_soc,
        "AdbTransport SoC must match direct adb CLI ground truth"
    );

    // 4. Memory telemetry matches /proc/meminfo within 50 MB
    let mem = adb.query_meminfo().await.expect("query_meminfo failed");
    let cli_mem_out = Command::new("adb")
        .args(["-s", &serial, "shell", "cat", "/proc/meminfo"])
        .output()
        .await
        .expect("Direct meminfo query failed");
    let cli_mem_str = String::from_utf8_lossy(&cli_mem_out.stdout);
    let mut cli_total_kb = 0u64;
    for line in cli_mem_str.lines() {
        if line.starts_with("MemTotal:") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                cli_total_kb = parts[1].parse().unwrap_or(0);
            }
        }
    }
    let cli_total_bytes = cli_total_kb * 1024;
    assert_eq!(
        mem.total_bytes, cli_total_bytes,
        "AdbTransport total RAM must exactly match /proc/meminfo MemTotal"
    );
}

#[tokio::test]
async fn test_adversarial_no_synthetic_devices_fabricated() {
    common::ensure_adb_on_path();
    let discovered = list_authorized_adb_devices().await;

    // Verify each discovered device is a real ADB device reported by `adb devices -l`
    let adb_out = Command::new("adb")
        .args(["devices", "-l"])
        .output()
        .await
        .expect("adb devices -l failed");
    let adb_stdout = String::from_utf8_lossy(&adb_out.stdout);

    for dev in &discovered {
        assert!(
            adb_stdout.contains(dev),
            "Discovered device '{}' was NOT found in real adb devices -l output!",
            dev
        );
        // Ensure no mock names like mock, fake, sim, loopback
        assert!(
            !dev.to_lowercase().contains("mock")
                && !dev.to_lowercase().contains("fake")
                && !dev.to_lowercase().contains("sim"),
            "Device serial '{}' indicates a synthetic mock!",
            dev
        );
    }
}
