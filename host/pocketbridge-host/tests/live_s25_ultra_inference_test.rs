//! Live Hardware Integration Test: Distributed LLM Inference & Layer Partition
//! Target: Samsung Galaxy S25 Ultra (RZCY10KPY2L, SM-S938B, Snapdragon 8 Elite SM8750)
//! Local Model: Discovered dynamically via `POCKETBRIDGE_TEST_MODEL` or `discover_models`

use pocketbridge_core::{
    AdbTransport, DistributedLayerPlan, GgufModel, InferenceMessage, InferenceOptions,
    InferenceSupervisor,
};
use pocketbridge_host::tui::app::{App, TaskStatus, WorkloadClassification};
use pocketbridge_host::tui::handle_run_model_plan_benchmark;
use pocketbridge_host::tui::theme;

mod common;
use common::{find_test_model_path, require_s25_ultra};

#[tokio::test]
async fn test_live_s25_ultra_device_and_layer_planning() {
    let Some(serial) = require_s25_ultra().await else {
        eprintln!("[SKIP] No physical Samsung Galaxy S25 Ultra connected. Skipping cleanly.");
        return;
    };

    let adb = AdbTransport::with_device(9876, &serial);
    let resolved = adb.check_device().await.expect("ADB check_device failed");
    assert_eq!(resolved, serial);

    let meminfo = adb.query_meminfo().await.expect("query_meminfo failed");
    assert!(
        meminfo.total_bytes > 8_000_000_000,
        "Device RAM must exceed 8GB"
    );
    assert!(
        meminfo.available_bytes > 0,
        "Available RAM must be positive"
    );

    let Some(model_path) = find_test_model_path() else {
        eprintln!("[SKIP] No local GGUF test model found. Skipping cleanly.");
        return;
    };

    let model = GgufModel::open(&model_path).expect("Failed to open GGUF model");
    assert_eq!(
        model.block_count, 16,
        "Llama-3.2-1B must have 16 transformer blocks"
    );

    // Dynamic partition plan
    let host_avail = 8 * 1024 * 1024 * 1024;
    let plan = DistributedLayerPlan::plan_with_context(
        &model,
        host_avail,
        meminfo.available_bytes,
        2048,
        350.0,
    );

    assert!(
        plan.can_execute_hybrid_distributed,
        "S25 Ultra with ~2.9GB avail RAM must be feasible for Llama-3.2-1B"
    );
    assert_eq!(plan.total_layers, 16);
    assert_eq!(plan.host_layers_count, 8, "Expected 8 layers on host");
    assert_eq!(
        plan.worker_layers_count, 8,
        "Expected 8 layers on S25 Ultra"
    );
    assert_eq!(
        plan.recommended_gpu_layers, 9,
        "Expected 9 GPU offload layers (8 + 1 output)"
    );
}

#[tokio::test]
async fn test_live_s25_ultra_model_plan_tui_handler() {
    let Some(_serial) = require_s25_ultra().await else {
        eprintln!("[SKIP] No physical Samsung Galaxy S25 Ultra connected. Skipping cleanly.");
        return;
    };

    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    app.port = 50052;

    // Run TUI model plan handler
    handle_run_model_plan_benchmark(&mut app).await;

    // Verify benchmark state
    assert!(app.benchmark_parity_verified, "Parity must be verified");
    assert!(!app.benchmark_running, "Running flag must be cleared");
    assert!(
        !app.benchmark_results.is_empty(),
        "app.benchmark_results must be populated with PayloadSizeResult"
    );

    // Verify task recording
    let task = app
        .tasks
        .iter()
        .find(|t| t.adapter_id == "model_plan.v1")
        .expect("TaskRecord for model_plan.v1 must exist");
    assert_eq!(task.status, TaskStatus::Succeeded);
    assert_eq!(task.classification, WorkloadClassification::Benchmark);
    assert!(task.parameters_summary.contains("Host: 8 layers"));
    assert!(task.parameters_summary.contains("Phone: 8 layers"));

    // Verify activity feed
    let offload_logged = app
        .activity_feed
        .iter()
        .any(|item| item.component.to_uppercase() == "OFFLOAD" && item.event_type == "MODEL_PLAN");
    assert!(
        offload_logged,
        "Activity feed must record [OFFLOAD] MODEL_PLAN"
    );
}

#[tokio::test]
async fn test_live_s25_ultra_distributed_llm_inference() {
    let Some(serial) = require_s25_ultra().await else {
        eprintln!("[SKIP] No physical Samsung Galaxy S25 Ultra connected. Skipping cleanly.");
        return;
    };

    let Some(model_path) = find_test_model_path() else {
        eprintln!("[SKIP] No local GGUF test model found. Skipping cleanly.");
        return;
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<InferenceMessage>();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();

    let options = InferenceOptions {
        model_path,
        prompt: "Say 'Hello from distributed inference on Galaxy S25 Ultra!' in 5 words."
            .to_string(),
        ctx_size: 2048,
        layers_offload: "auto".to_string(),
        rpc_port: 50052,
        threads: 4,
        n_predict: 12,
        host_log_dest: None,
        device_log_dest: None,
        timeout_secs: Some(180),
    };

    let supervisor_handle =
        tokio::spawn(
            async move { InferenceSupervisor::run_supervised(options, tx, cancel_rx).await },
        );

    let mut stages = Vec::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            InferenceMessage::Stage { name, .. } => {
                stages.push(name);
            }
            InferenceMessage::Completed(_) | InferenceMessage::Cancelled => {
                break;
            }
            _ => {}
        }
    }

    let result = supervisor_handle
        .await
        .expect("Supervisor thread panicked")
        .expect("Inference execution failed on live device");

    assert!(result.gen_tokens > 0, "Must generate tokens");
    assert!(
        !result.generated_text.is_empty(),
        "Generated text must not be empty"
    );
    assert_eq!(
        result.worker_layers, 8,
        "Expected 8 offloaded layers on S25 Ultra"
    );
    assert_eq!(result.host_layers, 8, "Expected 8 layers on host");

    // Clean up
    InferenceSupervisor::cleanup_remote(&serial, None, 50052).await;
}
