use pocketbridge_core::{
    default_catalog, find_catalog_plugin, find_planned_plugin, planned_catalog, AdapterRegistry,
    CapabilityStatus, DeviceProfile, DynamicPluginAdapter, PluginKind, PluginManager,
    PluginManifest, PluginRequirements, VerificationMode,
};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

#[test]
fn test_plugin_catalog_discovery() {
    let catalog = default_catalog();
    assert_eq!(catalog.len(), 7);

    let expected_plugins = [
        (
            "image-batch",
            "image_batch.v1",
            CapabilityStatus::HardwareTested,
        ),
        (
            "data-analytics",
            "data_analytics.v1",
            CapabilityStatus::HardwareTested,
        ),
        (
            "llm-llama",
            "llm_pipeline.v1",
            CapabilityStatus::Implemented,
        ),
        ("ai-whisper", "ai_whisper.v1", CapabilityStatus::Implemented),
        (
            "browser-cdp",
            "browser_cdp.v1",
            CapabilityStatus::Implemented,
        ),
        (
            "media-ffmpeg",
            "media_ffmpeg.v1",
            CapabilityStatus::Implemented,
        ),
        (
            "phone-cluster",
            "phone_cluster.v1",
            CapabilityStatus::Implemented,
        ),
    ];

    for (id, adapter_id, expected_status) in expected_plugins {
        let plugin = find_catalog_plugin(id).unwrap_or_else(|| panic!("Missing plugin {id}"));
        assert_eq!(plugin.adapter_id, adapter_id);
        assert_eq!(plugin.capability_status, expected_status);
        assert!(
            plugin.size_bytes > 0,
            "Plugin {id} must have size_bytes > 0"
        );
        let sha = plugin
            .sha256
            .as_ref()
            .unwrap_or_else(|| panic!("Plugin {id} missing sha256"));
        assert_eq!(sha.len(), 64, "Plugin {id} sha256 must be 64-char hex");

        let dyn_adapter = DynamicPluginAdapter::new(plugin);
        assert!(
            dyn_adapter.is_executable(),
            "Catalog plugin {id} must be executable"
        );
    }

    assert!(planned_catalog().is_empty());
    assert!(find_planned_plugin("ai-whisper").is_none());
    assert!(find_planned_plugin("llm-llama").is_none());
}

#[test]
fn test_catalog_install_writes_and_verifies_real_payloads() {
    let temp = tempdir().unwrap();
    let manager = PluginManager::new(temp.path());

    for manifest in default_catalog() {
        let installed = manager
            .install_from_catalog(&manifest.id, 16384, None)
            .unwrap_or_else(|e| panic!("install_from_catalog failed for {}: {e}", manifest.id));
        assert_eq!(installed.id, manifest.id);

        let plugin_dir = manager.plugin_dir_for(&manifest.id).unwrap();
        let payload_path = plugin_dir.join("payload.bin");
        assert!(
            payload_path.is_file(),
            "payload.bin must be installed for {}",
            manifest.id
        );
        let payload_bytes = std::fs::read(&payload_path).unwrap();
        assert!(!payload_bytes.is_empty());
        assert_eq!(payload_bytes.len() as u64, manifest.size_bytes);

        let mut hasher = Sha256::new();
        hasher.update(&payload_bytes);
        let actual_sha = format!("{:x}", hasher.finalize());
        assert_eq!(actual_sha, manifest.sha256.unwrap());
    }
}

#[test]
fn test_plugin_preflight_ram_and_storage_gates() {
    let temp = tempdir().unwrap();
    let manager = PluginManager::new(temp.path());

    let manifest = PluginManifest {
        id: "heavy-ai-model".to_string(),
        name: "Heavy AI Model".to_string(),
        version: "1.0.0".to_string(),
        description: "Requires 16GB RAM".to_string(),
        author: "AI Lab".to_string(),
        license: "Apache-2.0".to_string(),
        kind: PluginKind::AiModel,
        adapter_id: "heavy_ai.v1".to_string(),
        capability_status: CapabilityStatus::Experimental,
        requirements: PluginRequirements {
            min_host_ram_mb: 8192,
            min_worker_ram_mb: 4096,
            min_worker_storage_mb: 500,
        },
        sha256: None,
        size_bytes: 2_000_000_000,
        host_entrypoint: None,
        worker_entrypoint: None,
        download_url: None,
    };

    let mut low_worker = DeviceProfile {
        role: "worker".to_string(),
        hostname: None,
        os: "Android".to_string(),
        os_version: "15".to_string(),
        architecture: "aarch64".to_string(),
        cpu_model: "Snapdragon 8 Elite".to_string(),
        cpu_cores: 8,
        ram_total_bytes: 2 * 1024 * 1024 * 1024, // 2 GB
        ram_available_bytes: Some(1024 * 1024 * 1024),
        gpu: None,
        storage_total_bytes: None,
        storage_available_bytes: Some(100 * 1024 * 1024), // 100 MB
        android_api_level: Some(35),
        device_model: Some("SM-S938B".to_string()),
        soc: Some("SM8750".to_string()),
        battery_percent: Some(95),
        battery_charging: Some(true),
        thermal_status: Some("None".to_string()),
    };

    // 1. Host has too little RAM
    let res_host = manager.check_preflight(&manifest, 4096, Some(&low_worker));
    assert!(res_host.is_err());
    assert!(res_host
        .unwrap_err()
        .to_string()
        .contains("Host has 4096 MB RAM"));

    // 2. Worker has too little RAM
    let res_worker_ram = manager.check_preflight(&manifest, 16384, Some(&low_worker));
    assert!(res_worker_ram.is_err());
    assert!(res_worker_ram
        .unwrap_err()
        .to_string()
        .contains("Worker phone has 2048 MB RAM"));

    // 3. Worker has enough RAM but too little storage
    low_worker.ram_total_bytes = 12 * 1024 * 1024 * 1024; // 12 GB
    let res_worker_storage = manager.check_preflight(&manifest, 16384, Some(&low_worker));
    assert!(res_worker_storage.is_err());
    assert!(res_worker_storage
        .unwrap_err()
        .to_string()
        .contains("free storage"));

    // 4. Sufficient resources passes
    low_worker.storage_available_bytes = Some(10 * 1024 * 1024 * 1024); // 10 GB
    let res_pass = manager.check_preflight(&manifest, 16384, Some(&low_worker));
    assert!(res_pass.is_ok());
}

#[test]
fn test_plugin_install_lifecycle_and_dynamic_registry_execution() {
    let temp = tempdir().unwrap();
    let manager = PluginManager::new(temp.path());

    // Initially nothing installed
    assert!(manager.list_installed().is_empty());
    assert!(!manager.is_installed("image-batch"));

    // Install image-batch and ai-whisper from catalog into our test directory
    let installed = manager
        .install_from_catalog("image-batch", 16384, None)
        .unwrap();
    assert_eq!(installed.id, "image-batch");
    assert!(manager.is_installed("image-batch"));
    assert!(manager.is_installed("image_batch.v1"));

    let whisper = manager
        .install_from_catalog("ai-whisper", 16384, None)
        .unwrap();
    assert_eq!(whisper.id, "ai-whisper");

    // Verify AdapterRegistry with manager can execute both dynamically
    let mut registry = AdapterRegistry::default(); // has chunk_transform.v1 built-in
    assert!(registry.get("chunk_transform.v1").is_some());

    registry.load_from_manager(&manager);
    assert!(registry.get("image_batch.v1").is_some());
    assert!(registry.get("ai_whisper.v1").is_some());
    assert_eq!(
        registry.get("image_batch.v1").unwrap().verification_mode(),
        VerificationMode::BitExact
    );
    assert_eq!(
        registry.get("ai_whisper.v1").unwrap().verification_mode(),
        VerificationMode::SemanticStructural
    );

    // Execute dynamic image_batch workload
    let params = serde_json::json!({
        "image_count": 2,
        "width": 32,
        "height": 32,
        "seed": 12345,
        "operation": "grayscale_invert"
    });
    let res = registry.execute_local("image_batch.v1", &params).unwrap();
    assert_eq!(res.status, "succeeded");
    assert_eq!(res.output_sha256.len(), 64);

    // Remove the plugin
    let removed = manager.remove("image-batch").unwrap();
    assert!(removed);
    assert!(!manager.is_installed("image-batch"));
}

#[test]
fn test_plugin_checksum_verification() {
    let temp = tempdir().unwrap();
    let manager = PluginManager::new(temp.path());

    let payload = b"Hello PocketBridge Plugin Payload";
    let mut hasher = Sha256::new();
    hasher.update(payload);
    let valid_sha = format!("{:x}", hasher.finalize());

    let mut manifest = PluginManifest::new(
        "custom-test-plugin",
        "Test Plugin",
        "0.1.0",
        "Custom test plugin",
        PluginKind::Script,
        "custom_test.v1",
    );
    manifest.sha256 = Some(valid_sha);

    // 1. Valid payload succeeds
    let path = manager.install_manifest(&manifest, Some(payload)).unwrap();
    assert!(path.exists());
    assert!(path.join("manifest.json").exists());
    assert!(path.join("payload.bin").exists());

    // 2. Corrupted payload is rejected and directory cleaned up
    manifest.id = "corrupted-test-plugin".to_string();
    let corrupted_payload = b"Corrupted bytes!";
    let err = manager.install_manifest(&manifest, Some(corrupted_payload));
    assert!(err.is_err());
    assert!(err
        .unwrap_err()
        .to_string()
        .contains("SHA-256 verification failed"));
    assert!(!temp.path().join("corrupted-test-plugin").exists());
}

#[test]
fn test_plugin_path_traversal_and_injection_rejection() {
    let temp = tempdir().unwrap();
    let manager = PluginManager::new(temp.path());

    let malicious_ids = vec![
        "../traversal",
        "../../etc/passwd",
        "/absolute/path",
        "..",
        ".",
        "plugin/nested",
        "plugin\\windows",
        "plugin;rm -rf /",
        "plugin`id`",
        "plugin$(whoami)",
        "plugin'quote",
        "plugin\"quote",
        "plugin with spaces",
        "plugin\0nullbyte",
        " leading-space",
    ];

    for bad_id in malicious_ids {
        assert!(
            PluginManifest::validate_id(bad_id).is_err(),
            "Expected ID '{}' to be rejected by validate_id",
            bad_id
        );
        assert!(
            manager.plugin_dir_for(bad_id).is_err(),
            "Expected ID '{}' to be rejected by plugin_dir_for",
            bad_id
        );

        let bad_manifest = PluginManifest::new(
            bad_id,
            "Malicious Plugin",
            "1.0.0",
            "Malicious plugin testing path traversal",
            PluginKind::Native,
            "malicious.v1",
        );
        assert!(
            manager.install_manifest(&bad_manifest, None).is_err(),
            "Expected install_manifest to reject bad ID '{}'",
            bad_id
        );
        assert!(
            manager.install_from_catalog(bad_id, 16384, None).is_err(),
            "Expected install_from_catalog to reject bad ID '{}'",
            bad_id
        );
    }

    let bad_adapters = vec![
        "../adapter",
        "adapter;rm",
        "adapter/slashed",
        "adapter with space",
    ];
    for bad_ad in bad_adapters {
        let bad_manifest = PluginManifest::new(
            "safe-plugin-id",
            "Safe Name",
            "1.0.0",
            "Safe description",
            PluginKind::Native,
            bad_ad,
        );
        assert!(
            manager.install_manifest(&bad_manifest, None).is_err(),
            "Expected install_manifest to reject bad adapter ID '{}'",
            bad_ad
        );
    }
}

#[test]
fn test_plugin_manifest_boundary_validation() {
    let empty_id = PluginManifest::new(
        "",
        "Name",
        "1.0.0",
        "Desc",
        PluginKind::Native,
        "adapter.v1",
    );
    assert!(empty_id.validate().is_err());

    let empty_name = PluginManifest::new(
        "valid-id",
        "",
        "1.0.0",
        "Desc",
        PluginKind::Native,
        "adapter.v1",
    );
    assert!(empty_name.validate().is_err());

    let empty_version = PluginManifest::new(
        "valid-id",
        "Name",
        "",
        "Desc",
        PluginKind::Native,
        "adapter.v1",
    );
    assert!(empty_version.validate().is_err());

    let long_id = "a".repeat(65);
    let long_manifest = PluginManifest::new(
        &long_id,
        "Name",
        "1.0.0",
        "Desc",
        PluginKind::Native,
        "adapter.v1",
    );
    assert!(long_manifest.validate().is_err());

    let valid_manifest = PluginManifest::new(
        "my-plugin_123",
        "Valid Plugin",
        "1.0.0",
        "Desc",
        PluginKind::Native,
        "my_adapter.v1",
    );
    assert!(valid_manifest.validate().is_ok());
}

#[test]
fn test_plugin_manager_has_no_adb_run_as_dependency() {
    let manager_src = include_str!("../src/plugin/manager.rs");
    let code_only: String = manager_src
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code_only.contains("run-as"),
        "PluginManager must not depend on `adb shell run-as`"
    );
    assert!(
        !code_only.contains("Command::new(\"adb\")"),
        "PluginManager must not shell out to `adb`"
    );
}
