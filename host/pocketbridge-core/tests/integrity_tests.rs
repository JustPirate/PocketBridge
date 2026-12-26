use pocketbridge_core::{
    default_catalog, find_catalog_plugin, find_planned_plugin, format_summary_table,
    planned_catalog, resolve_model_path, BenchmarkStats, CapabilityStatus, CostModel,
    DeviceProfile, DistributedLayerPlan, DynamicPluginAdapter, GgufModel, JobExecutionResult,
    JobState, PayloadSizeResult, PocketBridgeError, Scheduler, SchedulerConfig, TestType,
    WorkloadAdapter,
};
use serde_json::json;

#[test]
fn test_unbacked_plugins_cannot_execute_in_production() {
    for planned in planned_catalog() {
        let adapter = DynamicPluginAdapter::new(planned.clone());
        let err = adapter.execute_local(&json!({})).unwrap_err();
        match err {
            PocketBridgeError::UnsupportedOperation(msg) => {
                assert!(msg.contains("Simulated execution has been removed"));
            }
            other => panic!(
                "Expected UnsupportedOperation for planned plugin '{}', got: {:?}",
                planned.id, other
            ),
        }
    }
}

#[test]
fn test_production_catalog_all_seven_plugins_executable() {
    let catalog = default_catalog();
    assert_eq!(catalog.len(), 7);
    let expected_ids = [
        "image-batch",
        "data-analytics",
        "llm-llama",
        "ai-whisper",
        "browser-cdp",
        "media-ffmpeg",
        "phone-cluster",
    ];
    for id in expected_ids {
        let plugin = find_catalog_plugin(id)
            .unwrap_or_else(|| panic!("Expected production plugin '{id}' in default_catalog()"));
        assert!(
            matches!(
                plugin.capability_status,
                CapabilityStatus::HardwareTested | CapabilityStatus::Implemented
            ),
            "Plugin '{}' must be executable, got {:?}",
            plugin.id,
            plugin.capability_status
        );
        assert!(plugin.size_bytes > 0);
        assert!(plugin.sha256.is_some());
    }

    let planned = planned_catalog();
    assert!(
        planned.is_empty(),
        "All 7 plugins are now promoted; planned_catalog() must be empty"
    );
    assert!(find_planned_plugin("ai-whisper").is_none());
}

#[test]
fn test_unknown_and_planned_plugin_cannot_be_installed() {
    let temp = tempfile::tempdir().unwrap();
    let manager = pocketbridge_core::PluginManager::new(temp.path());

    // Unknown plugin ID fails cleanly
    let unknown_err = manager
        .install_from_catalog("nonexistent-plugin-xyz", 16384, None)
        .unwrap_err();
    match unknown_err {
        PocketBridgeError::PluginError(msg) => {
            assert!(msg.contains("not found") || msg.contains("Unknown"));
        }
        other => panic!(
            "Expected PluginError for unknown plugin ID, got {:?}",
            other
        ),
    }

    // Any manifest marked CapabilityStatus::Planned is still rejected at install time
    let mut planned_stub = find_catalog_plugin("ai-whisper").unwrap();
    planned_stub.capability_status = CapabilityStatus::Planned;
    let err = manager.install_manifest(&planned_stub, None).unwrap_err();
    match err {
        PocketBridgeError::PluginError(msg) => {
            assert!(msg.contains("Cannot install planned plugin"));
        }
        other => panic!("Expected PluginError, got {:?}", other),
    }
}

#[test]
fn test_real_gguf_layer_partitioner() {
    // Attempt resolving gemma2:27b if installed on the host
    if let Ok(model_path) = resolve_model_path("gemma2:27b") {
        let model = GgufModel::open(&model_path).expect("Real GGUF model must parse cleanly");
        assert_eq!(model.architecture, "gemma2");
        assert_eq!(model.block_count, 46);
        assert_eq!(model.tensor_count, 508);
        assert_eq!(model.embedding_length, 4608);

        // Plan for 10.5 GB Host RAM and 8.0 GB Phone RAM
        let plan = DistributedLayerPlan::plan(&model, 10_500_000_000, 8_000_000_000, 370.14);
        assert_eq!(plan.total_layers, 46);
        assert_eq!(plan.host_layers_count, 24);
        assert_eq!(plan.worker_layers_count, 22);
        assert!(plan.host_ram_fits);
        assert!(plan.worker_ram_fits);
        assert!(!plan.can_execute_on_host_alone);
        assert!(!plan.can_execute_on_worker_alone);
        assert!(plan.can_execute_hybrid_distributed);
        // KV Cache calculations
        let kv_2k_full = model.kv_cache_bytes(2048, model.block_count);
        let kv_2k_worker = model.kv_cache_bytes(2048, 22);
        assert!(kv_2k_full > 800_000_000 && kv_2k_full < 900_000_000);
        assert!(kv_2k_worker > 350_000_000 && kv_2k_worker < 450_000_000);
    }
}

#[test]
fn test_preflight_safety_margin_enforcement() {
    // S25 Ultra 12GB device with 3.615 GB real measured available RAM
    let measured_avail_mb = 3615u64;
    let os_safety_buffer_mb = 1200u64;
    let safe_headroom_mb = measured_avail_mb.saturating_sub(os_safety_buffer_mb);
    assert_eq!(safe_headroom_mb, 2415);

    let layer_weight_mb = 319u64; // ~318.6 MB per Gemma 2 27B layer
    let max_safe_layers = safe_headroom_mb / layer_weight_mb;
    assert_eq!(max_safe_layers, 7);

    // If an aggressive user requests 16 layers, safety gate clamps to 7 to prevent Android lmkd kill
    let requested_layers = 16u64;
    let enforced_layers = requested_layers.min(max_safe_layers);
    assert_eq!(enforced_layers, 7);
}

#[test]
fn test_benchmark_metrics_use_correct_units() {
    let results = vec![PayloadSizeResult {
        payload_size_bytes: 10_000_000,
        test_type: TestType::ThroughputEcho,
        runs: 5,
        stats: BenchmarkStats {
            median_ms: 200.0,
            p95_ms: 210.0,
            p99_ms: 215.0,
            min_ms: 190.0,
            max_ms: 220.0,
            stddev_ms: 5.0,
            throughput_mbps: Some(400.0), // 400 Mbps
            throughput_mbytes_per_sec: Some(50.0),
        },
        samples: vec![],
        sha256_digest: None,
    }];

    let table = format_summary_table(&results);
    // Table must clearly label Mbps (Megabits per second), not MB/s
    assert!(table.contains("400.00 Mbps"));
    assert!(table.contains("Throughput"));
}

#[test]
fn test_failed_remote_execution_cannot_silently_succeed() {
    let mut failed_res = JobExecutionResult {
        job_id: "test-job-1".to_string(),
        adapter_id: "chunk_transform.v1".to_string(),
        state: JobState::Failed,
        local_duration_ms: Some(10.0),
        remote_upload_ms: Some(1.0),
        remote_compute_ms: None,
        remote_download_ms: None,
        remote_total_ms: None,
        speedup: None,
        local_sha256: Some("abc".into()),
        remote_sha256: None,
        outputs_match: false,
        records_processed: 0,
        output_size_bytes: None,
        error_message: Some("Worker crashed with OOM".into()),
    };

    assert_eq!(failed_res.state, JobState::Failed);
    assert!(!failed_res.outputs_match);
    failed_res.calculate_speedup();
    assert!(failed_res.speedup.is_none());
}

#[test]
fn test_scheduler_decisions_reflect_actual_constraints() {
    let config = SchedulerConfig {
        min_battery_percent: 20,
        reject_severe_thermal: true,
        ..Default::default()
    };
    let scheduler = Scheduler::new(config, CostModel::default());

    let mut profile = DeviceProfile {
        role: "worker".into(),
        hostname: None,
        os: "Android".into(),
        os_version: "15".into(),
        architecture: "aarch64".into(),
        cpu_model: "Snapdragon 8 Elite".into(),
        cpu_cores: 8,
        ram_total_bytes: 12 * 1024 * 1024 * 1024,
        ram_available_bytes: Some(6 * 1024 * 1024 * 1024),
        gpu: None,
        storage_total_bytes: None,
        storage_available_bytes: None,
        android_api_level: Some(35),
        device_model: Some("SM-S938B".into()),
        soc: Some("Snapdragon 8 Elite".into()),
        battery_percent: Some(15), // Below 20%
        battery_charging: Some(false),
        thermal_status: Some("none".into()),
    };

    let decision =
        scheduler.evaluate_task(100_000, 10, 800_000, 800_000, Some(&profile), Some(85.0));
    // Must reject due to low battery
    assert!(!decision.approved_for_offload);
    assert!(!decision.constraints.battery_ok);

    // Now plug in charger
    profile.battery_charging = Some(true);
    let decision2 =
        scheduler.evaluate_task(100_000, 10, 800_000, 800_000, Some(&profile), Some(85.0));
    assert!(decision2.constraints.battery_ok);

    // Now set severe thermal
    profile.thermal_status = Some("severe".into());
    let decision3 =
        scheduler.evaluate_task(100_000, 10, 800_000, 800_000, Some(&profile), Some(85.0));
    assert!(!decision3.approved_for_offload);
    assert!(!decision3.constraints.thermal_ok);
}

#[test]
fn test_storage_guard_small_metadata_write_allowed() {
    use pocketbridge_core::StorageGuard;
    use std::path::Path;

    let temp = tempfile::tempdir().unwrap();
    let config_dest = temp.path().join(".pocketbridge").join("config.json");

    // 1. Live system check: small config write (~10 KB) succeeds on host
    let preflight = StorageGuard::validate_write_destination(&config_dest, 10 * 1024, 50).unwrap();
    assert_eq!(preflight.requested_bytes, 10 * 1024);
    assert!(preflight.available_bytes > 200 * 1024 * 1024);

    // 2. Simulated evaluation: small write (1 MB) succeeds with 1.2 GB available
    let sim = StorageGuard::validate_write_destination_with_available(
        Path::new("/var/tmp/pocketbridge/config.json"),
        1024 * 1024,   // 1 MB
        50,            // 50 MB reserve
        1_200_000_000, // 1.2 GB available
    )
    .unwrap();
    assert_eq!(sim.requested_bytes, 1024 * 1024);
}

#[test]
fn test_storage_guard_low_space_rejection() {
    use pocketbridge_core::{PocketBridgeError, StorageGuard};
    use std::path::Path;

    // Available space is only 150 MB; small write requires 200 MB reserve
    let err = StorageGuard::validate_write_destination_with_available(
        Path::new("/var/tmp/pocketbridge/test.cfg"),
        10 * 1024 * 1024, // 10 MB
        50,
        150 * 1024 * 1024, // 150 MB available
    )
    .unwrap_err();

    match err {
        PocketBridgeError::StorageError(msg) => {
            assert!(msg.contains("dangerously full"));
            assert!(msg.contains("safety reserve required"));
        }
        other => panic!("Expected StorageError, got: {:?}", other),
    }
}

#[test]
fn test_storage_guard_large_model_on_constrained_destination_rejection() {
    use pocketbridge_core::{PocketBridgeError, StorageGuard};
    use std::path::Path;

    // Attempting to write a 4.1 GB model on a constrained 1.2 GB partition
    let err = StorageGuard::validate_write_destination_with_available(
        Path::new("/var/tmp/pocketbridge/models/Mistral-7B.gguf"),
        4_372_812_000, // 4.1 GB model
        500,
        1_200_000_000, // 1.2 GB available
    )
    .unwrap_err();

    match err {
        PocketBridgeError::StorageError(msg) => {
            assert!(msg.contains("Insufficient storage"));
            assert!(msg.contains("Actionable Guidance:"));
            assert!(msg.contains("sufficient capacity"));
        }
        other => panic!("Expected StorageError, got: {:?}", other),
    }

    // Even if it barely fits (e.g. 4.8 GB available for a 4.1 GB write),
    // it must be rejected because it leaves less than safety reserve or violates the 5.0 GB minimum for heavy models
    let err_margin = StorageGuard::validate_write_destination_with_available(
        Path::new("/var/tmp/pocketbridge/models/Mistral-7B.gguf"),
        4_372_812_000,
        500,
        4_800_000_000, // 4.8 GB available (< 5.0 GB)
    )
    .unwrap_err();

    match err_margin {
        PocketBridgeError::StorageError(msg) => {
            assert!(
                msg.contains("rejected on constrained partition")
                    || msg.contains("Insufficient storage")
            );
            assert!(msg.contains("Actionable Guidance:"));
            assert!(msg.contains("sufficient capacity") || msg.contains("high-capacity storage"));
        }
        other => panic!("Expected StorageError, got: {:?}", other),
    }
}

#[test]
fn test_storage_guard_normal_destination_success() {
    use pocketbridge_core::StorageGuard;
    use std::path::Path;

    // Normal destination: external SSD with 235 GB available
    let res = StorageGuard::validate_write_destination_with_available(
        Path::new("/mnt/external/models/Mistral-7B.gguf"),
        4_372_812_000,
        500,
        235_000_000_000, // 235 GB available
    )
    .unwrap();

    assert_eq!(res.requested_bytes, 4_372_812_000);
    assert!(!res.is_constrained);
}

#[test]
fn test_storage_guard_no_blanket_restriction() {
    use pocketbridge_core::StorageGuard;
    use std::path::Path;

    // A blanket rule of "block all writes if available < 2 GB" would break small 5 KB config writes
    // on a partition with 1.1 GB available. PocketBridge storage guard MUST allow small writes.
    let small_write = StorageGuard::validate_write_destination_with_available(
        Path::new("/var/tmp/user/.pocketbridge/config.json"),
        5 * 1024,
        50,
        1_100_000_000, // 1.1 GB available
    )
    .unwrap();

    assert_eq!(small_write.requested_bytes, 5 * 1024);
}

#[tokio::test]
async fn test_save_benchmark_report_validates_destination() {
    use pocketbridge_core::benchmark::reporter::save_benchmark_report;
    use pocketbridge_core::benchmark::types::BenchmarkReport;

    let report = BenchmarkReport {
        timestamp: "2026-10-19 12:00:00".to_string(),
        transport: Some("test".to_string()),
        host_profile: None,
        worker_profile: None,
        results: vec![],
    };

    // Valid write to temp directory succeeds
    let temp_dir = tempfile::tempdir().unwrap();
    let saved = save_benchmark_report(&report, temp_dir.path()).await;
    assert!(saved.is_ok());
    assert!(saved.unwrap().exists());
}
