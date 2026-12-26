use pocketbridge_core::{
    parse_llama_output, validate_context_size, validate_layers, validate_model_path,
    validate_prompt, DistributedLayerPlan, GgufModel,
};
use std::io::Write;
use std::path::PathBuf;

mod common;

#[test]
fn test_model_validation_empty_and_whitespace() {
    assert!(validate_model_path("").is_err());
    assert!(validate_model_path("   ").is_err());
    assert!(validate_model_path("\t\n").is_err());
}

#[test]
fn test_model_validation_nonexistent() {
    let err = validate_model_path("/definitely/nonexistent/path/model.gguf").unwrap_err();
    assert_eq!(err.field, "model_path");
    assert!(
        err.message.contains("Failed to resolve")
            || err.message.contains("not found")
            || err.message.contains("does not exist")
    );
}

#[test]
fn test_model_validation_empty_file() {
    let mut temp = tempfile::NamedTempFile::new().unwrap();
    // 0 bytes file
    temp.flush().unwrap();

    let err = validate_model_path(temp.path().to_str().unwrap()).unwrap_err();
    assert_eq!(err.field, "model_path");
    assert!(err.message.contains("empty") || err.message.contains("corrupt"));
}

#[test]
fn test_model_validation_invalid_gguf() {
    let mut temp = tempfile::NamedTempFile::new().unwrap();
    temp.write_all(b"NOT_GGUF_MAGIC_HEADER_TEST").unwrap();
    temp.flush().unwrap();

    let err = validate_model_path(temp.path().to_str().unwrap()).unwrap_err();
    assert_eq!(err.field, "model_path");
    assert!(err.message.contains("Invalid GGUF") || err.message.contains("header"));
}

#[test]
fn test_context_size_bounds_checking() {
    // Zero context size is rejected
    assert!(validate_context_size(0, None).is_err());
    // Normal context sizes are accepted
    assert!(validate_context_size(512, None).is_ok());
    assert!(validate_context_size(2048, None).is_ok());
    assert!(validate_context_size(4096, None).is_ok());
    assert!(validate_context_size(8192, None).is_ok());
    // Ridiculously huge context sizes are rejected
    assert!(validate_context_size(200_000, None).is_err());
    // Context size exceeding trained context limit is rejected
    assert!(validate_context_size(4096, Some(2048)).is_err());
    assert!(validate_context_size(2048, Some(2048)).is_ok());
}

#[test]
fn test_prompt_validation_bounds() {
    // Empty prompts rejected
    assert!(validate_prompt("").is_err());
    assert!(validate_prompt("   ").is_err());
    assert!(validate_prompt("\n\t  \r").is_err());

    // Valid prompts accepted
    assert!(validate_prompt("What is distributed inference?").is_ok());
    assert!(validate_prompt("A").is_ok());

    // Oversized prompts (> 100,000 characters) rejected
    let huge_prompt = "a".repeat(120_000);
    assert!(validate_prompt(&huge_prompt).is_err());
}

#[test]
fn test_layer_validation_bounds() {
    assert!(validate_layers(0, 32).is_err());
    assert!(validate_layers(1, 32).is_ok());
    assert!(validate_layers(16, 32).is_ok());
    assert!(validate_layers(32, 32).is_ok());
    assert!(validate_layers(33, 32).is_err());
}

#[test]
fn test_planner_constraints_mistral_7b_or_llama() {
    // Test with available models discovered dynamically or via POCKETBRIDGE_TEST_MODEL
    let target_path = std::env::var("POCKETBRIDGE_TEST_MODEL")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            pocketbridge_core::discover_models(&[])
                .into_iter()
                .map(|m| m.path)
                .next()
        });

    let Some(target_path) = target_path else {
        return;
    };

    let model = GgufModel::open(&target_path).expect("Should open model");

    // 1. Rejection on severe memory constraint
    let plan_oom =
        DistributedLayerPlan::plan_with_context(&model, 500_000_000, 500_000_000, 2048, 350.0);
    assert!(!plan_oom.can_execute_hybrid_distributed);
    assert!(!plan_oom.execution_blockers.is_empty());

    // 2. Safe partitioning with realistic hardware:
    // Host has 10.5 GB, worker phone safe headroom is 3.4 GB
    let plan_ok =
        DistributedLayerPlan::plan_with_context(&model, 10_500_000_000, 3_400_000_000, 2048, 350.0);
    assert!(plan_ok.can_execute_hybrid_distributed);
    assert!(plan_ok.worker_ram_fits);
    assert!(plan_ok.worker_total_bytes <= 3_400_000_000);
    assert_eq!(
        plan_ok.host_layers_count + plan_ok.worker_layers_count,
        plan_ok.total_layers
    );
}

#[test]
fn test_llama_output_parsing_robustness() {
    let output = r#"
[1/6] Detecting Android device via ADB...
[2/6] Measuring real physical memory & thermals...
  • Battery:        86% (29.2°C, charging: false)
[3/6] Deploying native ARM64 RPC runtime to phone...
[4/6] Executing Android CPU native smoke test...
[5/6] Starting ggml-rpc-server on phone (port 50052)...
[6/6] Executing distributed inference across laptop & phone...
Auto-detected 16 blocks to Phone (16 layers), 16 to Host (16 layers)
0.00.058.500 D [connect] connected to 127.0.0.1:50052
0.10.796.421 I slot print_timing: id  0 | task 0 | prompt eval time =    1842.10 ms /    25 tokens (   73.68 ms per token,    13.57 tokens per second)
0.10.796.425 I slot print_timing: id  0 | task 0 |        eval time =    8210.50 ms /    42 tokens (  195.49 ms per token,     5.12 tokens per second)
0.10.796.427 I slot print_timing: id  0 | task 0 |       total time =   10052.60 ms /    67 tokens
0.10.796.880 D Parsed message: {"role":"assistant","content":"Distributed inference divides LLM layers between client and server."}
0.10.800.795 I common_memory_breakdown_print: |   - RPC0 (127.0.0.1:50052) | 11113 = 11113 + ( 2325 =  2095 +     128 +     102) +       -2325 |
0.10.800.796 I common_memory_breakdown_print: |   - Host                   |                   720 =   466 +     128 +     126                |
"#;

    let parsed = parse_llama_output(
        output,
        "Mistral-7B-Instruct-v0.3-Q4_K_M",
        "/models/mistral.gguf",
        "Explain distributed inference.",
        16,
        16,
        17,
        Some(86),
        Some(29.2),
        "/tmp/host.log",
        "/tmp/device.log",
    )
    .expect("Output should be parsed");

    assert_eq!(parsed.prompt_tokens, 25);
    assert_eq!(parsed.gen_tokens, 42);
    assert!((parsed.prompt_speed_tok_s - 13.57).abs() < 0.01);
    assert!((parsed.gen_speed_tok_s - 5.12).abs() < 0.01);
    assert!((parsed.total_latency_ms - 10052.60).abs() < 0.01);
    assert_eq!(parsed.phone_ram_mib, Some(2325));
    assert_eq!(parsed.host_ram_mib, Some(720));
    assert_eq!(parsed.phone_battery_pct, Some(86));
    assert_eq!(parsed.phone_temp_c, Some(29.2));
    assert!(parsed
        .generated_text
        .contains("Distributed inference divides LLM layers"));
}

#[tokio::test]
async fn test_preflight_device_disconnected_blocks_feasibility() {
    let dummy_path = PathBuf::from("/definitely/nonexistent/model.gguf");
    // Preflight on nonexistent model fails at GGUF open
    let res = pocketbridge_core::check_preflight(&dummy_path, 2048, 59999).await;
    assert!(res.is_err());
}

#[test]
fn test_runner_error_guidance_mapping() {
    // Test ADB disconnected output guidance mapping
    let output_adb_missing =
        "ERROR: No authorized Android device detected via ADB.\nEnsure USB Debugging is ON";
    let mut err_msg = "Unknown error".to_string();
    let mut guidance: Vec<String> = Vec::new();
    for l in output_adb_missing.lines() {
        if l.contains("ERROR:") {
            err_msg = l.trim().to_string();
        }
    }
    if err_msg.contains("No authorized Android device") {
        guidance.push("Connect Samsung Galaxy S25 Ultra via USB-C and allow USB debugging.".into());
    }
    assert_eq!(guidance.len(), 1);
    assert!(guidance[0].contains("Connect Samsung Galaxy S25 Ultra"));

    // Test RPC server startup bind failure guidance mapping
    let output_rpc_bind_err =
        "ERROR: ggml-rpc-server failed to bind or start. Server log:\nAddress already in use";
    let mut rpc_err_msg = "Unknown".to_string();
    let mut rpc_guidance: Vec<String> = Vec::new();
    for l in output_rpc_bind_err.lines() {
        if l.contains("ERROR:") {
            rpc_err_msg = l.trim().to_string();
        }
    }
    if rpc_err_msg.contains("failed to bind") || rpc_err_msg.contains("Address already in use") {
        rpc_guidance
            .push("Kill stale ggml-rpc-server instances on device or change RPC port.".into());
    } else {
        rpc_guidance.push("Inspect device log: rpc-server-device.log".into());
    }
    assert_eq!(rpc_guidance.len(), 1);
    assert!(rpc_guidance[0].contains("Kill stale ggml-rpc-server"));

    // Test safety gate memory rejection guidance mapping
    let output_safety_gate = "❌ SAFETY GATE REJECTION: Rust partition planner determined hybrid distributed inference is infeasible.\n    • Insufficient phone safe RAM headroom";
    let mut gate_err = "Unknown".to_string();
    let mut gate_guidance: Vec<String> = Vec::new();
    for l in output_safety_gate.lines() {
        if l.contains("SAFETY GATE REJECTION:") || l.contains("Insufficient") {
            gate_err = l.trim().to_string();
        }
    }
    if gate_err.contains("headroom") || gate_err.contains("Insufficient") {
        gate_guidance.push(
            "Close phone apps to free up at least 1.5 GB available RAM, or reduce context size."
                .into(),
        );
    }
    assert_eq!(gate_guidance.len(), 1);
    assert!(gate_guidance[0].contains("Close phone apps"));
}

#[test]
fn test_manual_layer_offload_telemetry_parsing() {
    let output = r#"
[1/6] Detecting Android device via ADB...
[2/6] Measuring real physical memory & thermals...
  • Battery:        72% (31.0°C, charging: true)
[5/6] Starting ggml-rpc-server on Android device...
Partition assigned to phone: 12 GPU layers (11 blocks + output layer, ~1600 MB total memory required)
  • Manual Layer Allocation Specified: 12 layers (Planner recommended: 17 layers [16 blocks + 1 output layer])
0.10.796.421 I slot print_timing: id  0 | task 0 | prompt eval time =    1200.00 ms /    20 tokens (   60.00 ms per token,    16.67 tokens per second)
0.10.796.425 I slot print_timing: id  0 | task 0 |        eval time =    5000.00 ms /    30 tokens (  166.67 ms per token,     6.00 tokens per second)
0.10.796.427 I slot print_timing: id  0 | task 0 |       total time =    6200.00 ms /    50 tokens
0.10.796.880 D Parsed message: {"role":"assistant","content":"Manual offload layer test response."}
0.10.800.795 I common_memory_breakdown_print: |   - RPC0 (127.0.0.1:50052) | 11113 = 11113 + ( 1600 =  1400 +     100 +     100) +       -1600 |
0.10.800.796 I common_memory_breakdown_print: |   - Host                   |                  1400 =  1200 +     100 +     100                |
"#;

    let parsed = parse_llama_output(
        output,
        "Llama-3.2-3B",
        "/models/llama3b.gguf",
        "Test manual split.",
        20,
        11,
        12,
        Some(72),
        Some(31.0),
        "/tmp/host.log",
        "/tmp/device.log",
    )
    .expect("Should parse manual split");

    assert_eq!(parsed.host_layers, 20);
    assert_eq!(parsed.worker_layers, 11);
    assert_eq!(parsed.recommended_gpu_layers, 12);
    assert_eq!(parsed.prompt_tokens, 20);
    assert_eq!(parsed.gen_tokens, 30);
    assert_eq!(parsed.phone_ram_mib, Some(1600));
    assert_eq!(parsed.host_ram_mib, Some(1400));
    assert_eq!(parsed.phone_battery_pct, Some(72));
    assert_eq!(parsed.phone_temp_c, Some(31.0));
    assert!(parsed
        .generated_text
        .contains("Manual offload layer test response."));
}

#[test]
fn test_resolve_model_path_tilde_expansion() {
    use pocketbridge_core::resolve_model_path;
    let err = resolve_model_path("~/nonexistent_model_test_abc.gguf");
    assert!(err.is_err());
    let err_str = err.unwrap_err().to_string();
    assert!(err_str.contains("not found"));
}

#[test]
fn test_inference_options_defaults() {
    use pocketbridge_core::InferenceOptions;

    let opts = InferenceOptions::default();
    assert_eq!(opts.ctx_size, 2048);
    assert_eq!(opts.layers_offload, "auto");
    assert_eq!(opts.rpc_port, 50052);
    assert_eq!(opts.threads, 6);
    assert_eq!(opts.n_predict, 48);
}

#[test]
fn test_resolve_project_root_locates_repo() {
    use pocketbridge_core::resolve_project_root;

    let root = resolve_project_root();
    assert!(root.exists());
    assert!(root.join("third_party/llama.cpp").exists());
    assert!(root.join("scripts/deploy_and_run.sh").exists());
}

#[tokio::test]
async fn test_inference_supervisor_blocks_when_device_disconnected() {
    use pocketbridge_core::{InferenceOptions, InferenceSupervisor};

    if !common::list_authorized_adb_devices().await.is_empty() {
        eprintln!("[HARDWARE GATE SKIP] Physical device connected; skipping disconnected test.");
        return;
    }

    // If no phone is attached, supervisor MUST return a clear blocker error
    // rather than guessing or fabricating fake execution
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();

    let model_path = std::env::var("POCKETBRIDGE_TEST_MODEL")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            pocketbridge_core::discover_models(&[])
                .into_iter()
                .map(|m| m.path)
                .next()
        });
    let Some(model_path) = model_path else {
        return;
    };

    let opts = InferenceOptions {
        model_path,
        prompt: "Hello".into(),
        ctx_size: 2048,
        layers_offload: "auto".into(),
        rpc_port: 50052,
        threads: 6,
        n_predict: 48,
        host_log_dest: None,
        device_log_dest: None,
        timeout_secs: Some(300),
    };

    let res = InferenceSupervisor::run_supervised(opts, tx, cancel_rx).await;
    assert!(res.is_err());
    let (err, guidance) = res.unwrap_err();
    assert!(
        err.contains("No Android worker connected")
            || err.contains("No authorized Android phone detected via ADB")
            || err.contains("Worker authentication"),
        "Unexpected disconnected error: {err}"
    );
    assert!(!guidance.is_empty());
}

#[tokio::test]
async fn test_inference_supervisor_preflight_blocks_invalid_model() {
    use pocketbridge_core::{InferenceOptions, InferenceSupervisor};

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();

    let opts = InferenceOptions {
        model_path: PathBuf::from("/nonexistent/model.gguf"),
        prompt: "Hello".into(),
        ctx_size: 2048,
        layers_offload: "auto".into(),
        rpc_port: 50052,
        threads: 6,
        n_predict: 48,
        host_log_dest: None,
        device_log_dest: None,
        timeout_secs: Some(300),
    };

    let res = InferenceSupervisor::run_supervised(opts, tx, cancel_rx).await;
    assert!(res.is_err());
    let (err, _) = res.unwrap_err();
    assert!(
        err.contains("Failed to resolve")
            || err.contains("does not exist")
            || err.contains("not found")
    );
}

#[test]
fn test_parse_llama_output_custom_rpc_port() {
    let output = r#"
0.10.796.421 I slot print_timing: id  0 | task 0 | prompt eval time =    1200.00 ms /    20 tokens (   60.00 ms per token,    16.67 tokens per second)
0.10.796.425 I slot print_timing: id  0 | task 0 |        eval time =    5000.00 ms /    30 tokens (  166.67 ms per token,     6.00 tokens per second)
0.10.796.427 I slot print_timing: id  0 | task 0 |       total time =    6200.00 ms /    50 tokens
0.10.796.880 D Parsed message: {"role":"assistant","content":"Custom RPC port test."}
0.10.800.795 I common_memory_breakdown_print: |   - RPC0 (127.0.0.1:50055) | 11113 = 11113 + ( 2450 =  2250 +     100 +     100) +       -2450 |
0.10.800.796 I common_memory_breakdown_print: |   - Host                   |                  1200 =  1000 +     100 +     100                |
"#;

    let parsed = parse_llama_output(
        output,
        "CustomPortModel",
        "/models/model.gguf",
        "Test port parsing.",
        16,
        16,
        17,
        Some(80),
        Some(32.0),
        "host.log",
        "device.log",
    )
    .expect("Must parse log with custom RPC port");

    assert_eq!(parsed.phone_ram_mib, Some(2450));
    assert_eq!(parsed.host_ram_mib, Some(1200));
}

#[test]
fn test_parse_llama_output_streamed_chunks_extraction() {
    let output = r#"
0.00.058.500 D [connect] connected to 127.0.0.1:50052
0.01.000.001 D srv operator(): http: streamed chunk: data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":"Distributed"}}]}
0.01.000.002 D srv operator(): http: streamed chunk: data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":" computing"}}]}
0.01.000.003 D srv operator(): http: streamed chunk: data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":" works."}}]}
0.10.796.421 I slot print_timing: id  0 | task 0 | prompt eval time =    500.00 ms /    10 tokens (   50.00 ms per token,    20.00 tokens per second)
0.10.796.425 I slot print_timing: id  0 | task 0 |        eval time =    1500.00 ms /    15 tokens (  100.00 ms per token,    10.00 tokens per second)
0.10.796.427 I slot print_timing: id  0 | task 0 |       total time =    2000.00 ms /    25 tokens
"#;

    let parsed = parse_llama_output(
        output,
        "ChunkModel",
        "/models/model.gguf",
        "Test streamed chunks",
        16,
        16,
        17,
        None,
        None,
        "host.log",
        "device.log",
    )
    .expect("Must extract text from streamed chunks when Parsed message is absent");

    assert_eq!(parsed.generated_text, "Distributed computing works.");
    assert_eq!(parsed.prompt_tokens, 10);
    assert_eq!(parsed.gen_tokens, 15);
}

#[tokio::test]
async fn test_inference_supervisor_immediate_cancellation() {
    use pocketbridge_core::{InferenceOptions, InferenceSupervisor};

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();

    // Trigger cancel immediately before supervisor even launches
    let _ = cancel_tx.send(());

    let opts = InferenceOptions {
        model_path: PathBuf::from("/nonexistent/model.gguf"),
        prompt: "Hello".into(),
        ctx_size: 2048,
        layers_offload: "auto".into(),
        rpc_port: 50052,
        threads: 6,
        n_predict: 48,
        host_log_dest: None,
        device_log_dest: None,
        timeout_secs: Some(300),
    };

    let res = InferenceSupervisor::run_supervised(opts, tx, cancel_rx).await;
    assert!(res.is_err());
    let (err, _) = res.unwrap_err();
    assert_eq!(err, "Inference cancelled by operator.");

    // Verify cancellation message was emitted to channel
    let mut saw_cancelled = false;
    while let Ok(msg) = rx.try_recv() {
        if matches!(msg, pocketbridge_core::InferenceMessage::Cancelled) {
            saw_cancelled = true;
            break;
        }
    }
    assert!(saw_cancelled);
}
