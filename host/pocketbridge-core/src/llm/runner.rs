use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::gguf::GgufModel;
use super::partitioner::DistributedLayerPlan;
use super::resolve_model_path;
use crate::error::PocketBridgeError;
use crate::protocol::AgentRole;
use crate::provisioner::RuntimeProvisioner;
use crate::transport::{
    AdbTransport, TransportKind, TransportPreference, UnifiedTransport, DEFAULT_PORT,
};

/// Validation error or guidance for inference settings
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub field: String,
    pub message: String,
    pub guidance: String,
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.field, self.message, self.guidance)
    }
}

/// Validate GGUF model path
pub fn validate_model_path(path_str: &str) -> Result<PathBuf, ValidationError> {
    if path_str.trim().is_empty() {
        return Err(ValidationError {
            field: "model_path".into(),
            message: "Model path is empty.".into(),
            guidance: "Provide an absolute path to a .gguf file (e.g. /path/to/model.gguf or ~/models/model.gguf), or press Tab to cycle detected models.".into(),
        });
    }

    let resolved = resolve_model_path(path_str.trim()).map_err(|e| ValidationError {
        field: "model_path".into(),
        message: format!("Failed to resolve model: {e}"),
        guidance: "Verify external models directory or storage drive is mounted, or enter full .gguf path.".into(),
    })?;

    if !resolved.exists() || !resolved.is_file() {
        return Err(ValidationError {
            field: "model_path".into(),
            message: format!("File does not exist: {}", resolved.display()),
            guidance: "Check filesystem mount status and file path spelling.".into(),
        });
    }

    // Check magic
    match GgufModel::open(&resolved) {
        Ok(_) => Ok(resolved),
        Err(e) => Err(ValidationError {
            field: "model_path".into(),
            message: format!("Invalid or corrupted GGUF binary: {e}"),
            guidance:
                "Ensure file is a valid GGUF v3 model weights file, not a truncated download."
                    .into(),
        }),
    }
}

/// Validate context size
pub fn validate_context_size(ctx: u64, model_max_ctx: Option<u64>) -> Result<(), ValidationError> {
    if ctx == 0 {
        return Err(ValidationError {
            field: "ctx_size".into(),
            message: "Context size must be at least 1 token.".into(),
            guidance: "Set context size to a standard value (default: 2048).".into(),
        });
    }

    if ctx > 131_072 {
        return Err(ValidationError {
            field: "ctx_size".into(),
            message: format!("Context size ({ctx}) exceeds maximum supported 131072 tokens."),
            guidance:
                "Reduce context size to fit within memory budgets (recommended: 2048 or 4096)."
                    .into(),
        });
    }

    if let Some(max_ctx) = model_max_ctx {
        if max_ctx > 0 && ctx > max_ctx {
            return Err(ValidationError {
                field: "ctx_size".into(),
                message: format!(
                    "Context size ({ctx}) exceeds model's trained context window ({max_ctx})."
                ),
                guidance: format!("Set context size <= {max_ctx} tokens to prevent degradation."),
            });
        }
    }

    Ok(())
}

/// Validate prompt text
pub fn validate_prompt(prompt: &str) -> Result<(), ValidationError> {
    if prompt.trim().is_empty() {
        return Err(ValidationError {
            field: "prompt".into(),
            message: "Prompt text cannot be empty.".into(),
            guidance: "Enter an inference prompt string before triggering execution.".into(),
        });
    }

    if prompt.len() > 100_000 {
        return Err(ValidationError {
            field: "prompt".into(),
            message: "Prompt is unusually large (>100KB).".into(),
            guidance: "Shorten prompt or use batch evaluation for massive datasets.".into(),
        });
    }

    Ok(())
}

/// Validate layers count
pub fn validate_layers(layers: usize, total_layers: usize) -> Result<(), ValidationError> {
    if layers == 0 {
        return Err(ValidationError {
            field: "layers".into(),
            message: "Layers offload count cannot be 0 in distributed inference.".into(),
            guidance:
                "Offload at least 1 layer to the worker device, or use automatic partitioning."
                    .into(),
        });
    }

    if layers > total_layers {
        return Err(ValidationError {
            field: "layers".into(),
            message: format!(
                "Offload layers ({layers}) exceeds total model layers ({total_layers})."
            ),
            guidance: format!("Choose a layer count between 1 and {total_layers}."),
        });
    }

    Ok(())
}

/// Preflight readiness assessment
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferencePreflightResult {
    pub model_name: String,
    pub model_path: String,
    pub total_layers: usize,
    pub total_weights_bytes: u64,
    pub context_size: u64,
    pub host_ram_avail_mb: u64,
    pub host_swap_free_mb: u64,
    pub phone_connected: bool,
    pub phone_device_id: Option<String>,
    pub phone_model: Option<String>,
    pub phone_ram_avail_mb: Option<u64>,
    pub phone_safe_headroom_mb: Option<u64>,
    pub phone_battery_pct: Option<u32>,
    pub phone_battery_temp_c: Option<f64>,
    pub phone_is_charging: Option<bool>,
    pub binaries_ready: bool,
    pub host_layers: usize,
    pub worker_layers: usize,
    pub recommended_gpu_layers: usize,
    pub estimated_host_mb: u64,
    pub estimated_worker_mb: u64,
    pub feasible: bool,
    pub blockers: Vec<String>,
    pub guidance: Vec<String>,
}

/// Structured distributed inference outcome
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferenceResult {
    pub model_name: String,
    pub model_path: String,
    pub prompt: String,
    pub generated_text: String,
    pub prompt_tokens: usize,
    pub prompt_eval_ms: f64,
    pub prompt_speed_tok_s: f64,
    pub gen_tokens: usize,
    pub gen_eval_ms: f64,
    pub gen_speed_tok_s: f64,
    pub total_latency_ms: f64,
    pub host_layers: usize,
    pub worker_layers: usize,
    pub recommended_gpu_layers: usize,
    pub phone_ram_mib: Option<u64>,
    pub host_ram_mib: Option<u64>,
    pub phone_battery_pct: Option<u32>,
    pub phone_temp_c: Option<f64>,
    pub host_log_path: String,
    pub device_log_path: String,
    pub completed_at: chrono::DateTime<chrono::Local>,
}

/// Real-time event messages streamed from background inference runner
#[derive(Debug, Clone)]
pub enum InferenceMessage {
    Stage { name: String, progress: f32 },
    LogLine(String),
    TokenStream(String),
    PreflightReady(Result<InferencePreflightResult, String>),
    Completed(Result<InferenceResult, (String, Vec<String>)>),
    Cancelled,
}

/// Read real host physical memory availability from /proc/meminfo (with POSIX sysconf fallback).
/// Returns (available_bytes, swap_free_bytes).
pub fn read_host_meminfo() -> Result<(u64, u64), String> {
    if let Ok(content) = std::fs::read_to_string("/proc/meminfo") {
        let mut avail = None;
        let mut swap = None;
        for line in content.lines() {
            if line.starts_with("MemAvailable:") {
                avail = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|kb| kb.parse::<u64>().ok())
                    .map(|kb| kb * 1024);
            } else if line.starts_with("SwapFree:") {
                swap = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|kb| kb.parse::<u64>().ok())
                    .map(|kb| kb * 1024);
            }
        }
        if let Some(avail_bytes) = avail {
            return Ok((avail_bytes, swap.unwrap_or(0)));
        }
    }

    // POSIX sysconf fallback for containerized or non-standard environments
    #[cfg(unix)]
    {
        let pages = unsafe { libc::sysconf(libc::_SC_AVPHYS_PAGES) };
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if pages > 0 && page_size > 0 {
            return Ok(((pages as u64) * (page_size as u64), 0));
        }
    }

    Err(
        "Failed to read physical host memory: /proc/meminfo and libc sysconf unavailable"
            .to_string(),
    )
}

/// Query physical link bandwidth (Mbps) for an attached device.
/// Returns 0.0 if device is disconnected.
pub fn query_adb_link_bandwidth_mbps(device_id: Option<&str>) -> f64 {
    let serial = match device_id {
        Some(s) if !s.is_empty() => s,
        _ => return 0.0,
    };

    // TCP/IP ADB connection
    if serial.contains(':') {
        return 1000.0;
    }

    // Query physical USB speed from Linux sysfs
    if let Ok(entries) = std::fs::read_dir("/sys/bus/usb/devices") {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(dev_serial) = std::fs::read_to_string(path.join("serial")) {
                if dev_serial.trim() == serial {
                    if let Ok(speed_str) = std::fs::read_to_string(path.join("speed")) {
                        if let Ok(speed) = speed_str.trim().parse::<f64>() {
                            if speed > 0.0 {
                                return speed;
                            }
                        }
                    }
                }
            }
        }
    }

    // Default physical USB 2.0 High Speed baseline when USB device is detected but sysfs speed unexposed
    480.0
}

/// Resolve the host llama-cli binary via RuntimeProvisioner (`~/.pocketbridge/bin/`, `PATH`,
/// `third_party/llama.cpp/build-host/bin/`, `/usr/bin`, `/usr/local/bin`).
pub fn resolve_llama_cli_binary() -> Option<PathBuf> {
    RuntimeProvisioner::new().resolve_llama_cli()
}

/// Run full hardware and model preflight check (zero-ADB AOA/LAN first, optional explicit ADB fallback).
pub async fn check_preflight(
    model_path: &Path,
    ctx_size: u64,
    rpc_port: u16,
) -> Result<InferencePreflightResult, String> {
    let mut blockers = Vec::new();
    let mut guidance = Vec::new();

    // 1. Host Memory
    let (host_avail_bytes, host_swap_free) = match read_host_meminfo() {
        Ok((avail, swap)) => (avail, swap),
        Err(e) => {
            blockers.push(format!("Host memory telemetry unavailable: {e}"));
            guidance
                .push("Ensure /proc/meminfo is accessible or run on standard Linux host.".into());
            (0, 0)
        }
    };
    let host_ram_avail_mb = host_avail_bytes / 1048576;
    let host_swap_free_mb = host_swap_free / 1048576;

    // 2. GGUF Model parsing
    let model = GgufModel::open(model_path).map_err(|e| format!("Failed to parse GGUF: {e}"))?;

    // 3. Host binary check (worker RPC server is bundled in APK for AOA/LAN)
    let host_llama_ready = resolve_llama_cli_binary().is_some();
    let mut binaries_ready = host_llama_ready;

    let mut phone_connected = false;
    let mut phone_device_id = None;
    let mut phone_model = None;
    let mut phone_ram_avail_mb = None;
    let mut phone_safe_headroom_mb = None;
    let mut phone_battery_pct = None;
    let mut phone_battery_temp_c = None;
    let mut phone_is_charging = None;
    let mut link_bandwidth_mbps = 0.0;

    if !host_llama_ready {
        blockers.push("Host llama-cli binary missing.".into());
        guidance.push("Run `pocketbridge setup` to provision RPC-enabled llama-cli into ~/.pocketbridge/bin/.".into());
    }

    // 4. Zero-ADB transport preflight (AOA USB or LAN)
    let unified =
        UnifiedTransport::new(DEFAULT_PORT).with_preference(TransportPreference::AoaOrLan);
    match unified
        .connect_multiplexed(
            "pocketbridge-preflight",
            env!("CARGO_PKG_VERSION"),
            AgentRole::Host,
        )
        .await
    {
        Ok((mux, auth_info, kind)) => {
            phone_connected = true;
            phone_device_id = Some(auth_info.worker_id.clone());
            phone_model = Some(auth_info.worker_hello.agent_name.clone());
            link_bandwidth_mbps = match kind {
                TransportKind::Aoa => 480.0,
                TransportKind::Lan | TransportKind::Adb => 1000.0,
            };

            if let Ok(hb) = mux.request_heartbeat(0, Duration::from_secs(3)).await {
                if let (Some(total), Some(used)) = (hb.memory_total_bytes, hb.memory_used_bytes) {
                    let avail_mb = total.saturating_sub(used) / 1048576;
                    phone_ram_avail_mb = Some(avail_mb);
                    let safe_headroom = avail_mb.saturating_sub(1200);
                    phone_safe_headroom_mb = Some(safe_headroom);
                    if safe_headroom < 300 {
                        blockers.push(format!(
                            "Insufficient phone available RAM ({} MB). Safe headroom is only {} MB.",
                            avail_mb, safe_headroom
                        ));
                        guidance.push("Close background apps on phone to free up at least 1.5 GB available RAM.".into());
                    }
                }
                if let Some(batt) = hb.battery_percent {
                    let charging = hb.battery_charging.unwrap_or(false);
                    phone_battery_pct = Some(batt as u32);
                    phone_is_charging = Some(charging);
                    if batt < 15 && !charging {
                        blockers.push(format!("Phone battery is critically low ({batt}%)."));
                        guidance.push(
                            "Connect USB charger or use powered USB hub before running inference."
                                .into(),
                        );
                    }
                }
                if let Some(temp) = hb.temperature_celsius {
                    phone_battery_temp_c = Some(temp);
                    if temp > 42.0 {
                        blockers.push(format!("Phone battery temperature is high ({temp:.1}°C)."));
                        guidance.push(
                            "Allow phone to cool down below 40°C to prevent thermal throttling."
                                .into(),
                        );
                    }
                }
            }

            if phone_ram_avail_mb.is_none() {
                if let Ok(rpc_status) = mux
                    .rpc_control("status", 0, rpc_port, Duration::from_secs(3))
                    .await
                {
                    if rpc_status.available_mem_bytes > 0 {
                        let avail_mb = rpc_status.available_mem_bytes / 1048576;
                        phone_ram_avail_mb = Some(avail_mb);
                        phone_safe_headroom_mb = Some(avail_mb.saturating_sub(1200));
                    }
                }
            }

            mux.shutdown();
        }
        Err(PocketBridgeError::AuthRequired(msg))
        | Err(PocketBridgeError::AuthenticationFailed(msg)) => {
            blockers.push(format!("Worker authentication required/failed: {msg}"));
            guidance.push("Pair the phone using `pocketbridge connect --pair-code <6-digit>` or enter the code in the TUI.".into());
        }
        Err(_) => {
            // Optional legacy ADB fallback only when explicitly enabled
            let adb_enabled =
                std::env::var("POCKETBRIDGE_ENABLE_ADB_FALLBACK").as_deref() == Ok("1");
            if adb_enabled {
                let find_binary = |rel_path: &str| -> bool {
                    let candidates = [
                        PathBuf::from(rel_path),
                        PathBuf::from("../").join(rel_path),
                        PathBuf::from("../../").join(rel_path),
                    ];
                    candidates.iter().any(|p| p.exists())
                };
                binaries_ready = host_llama_ready
                    && find_binary("third_party/llama.cpp/build-android/bin/ggml-rpc-server");
                if !binaries_ready {
                    blockers.push("Native llama.cpp binaries missing for host or Android.".into());
                    guidance.push("Compile native host llama-cli and cross-compile Android ggml-rpc-server via NDK.".into());
                }

                let adb_base = AdbTransport::new(rpc_port);
                let _attached = adb_base.list_devices().await.unwrap_or_default();
                let adb_dev_id = adb_base.resolve_target_device().await.ok();
                phone_connected = adb_dev_id.is_some();
                if let Some(ref dev_id) = adb_dev_id {
                    phone_device_id = Some(dev_id.clone());
                    let adb = AdbTransport::with_device(rpc_port, dev_id);
                    if let Ok(props) = adb.query_getprop().await {
                        phone_model = props.get("ro.product.model").cloned();
                    }
                    if let Ok(mem) = adb.query_meminfo().await {
                        let avail_mb = mem.available_bytes / 1048576;
                        phone_ram_avail_mb = Some(avail_mb);
                        let safe_headroom = avail_mb.saturating_sub(1200);
                        phone_safe_headroom_mb = Some(safe_headroom);
                        if safe_headroom < 300 {
                            blockers.push(format!("Insufficient phone available RAM ({} MB). Safe headroom is only {} MB.", avail_mb, safe_headroom));
                            guidance.push("Close background apps on phone to free up at least 1.5 GB available RAM.".into());
                        }
                    }
                    if let Ok((batt, temp, charging)) = adb.query_battery().await {
                        phone_battery_pct = Some(batt);
                        phone_battery_temp_c = Some(temp as f64);
                        phone_is_charging = Some(charging);
                        if batt < 15 && !charging {
                            blockers.push(format!("Phone battery is critically low ({batt}%)."));
                            guidance.push("Connect USB charger or use powered USB hub before running inference.".into());
                        }
                        if temp > 42.0 {
                            blockers
                                .push(format!("Phone battery temperature is high ({temp:.1}°C)."));
                            guidance.push("Allow phone to cool down below 40°C to prevent thermal throttling.".into());
                        }
                    }
                    link_bandwidth_mbps = query_adb_link_bandwidth_mbps(Some(dev_id));
                }
            }

            if !phone_connected {
                blockers.push("No Android worker detected via USB AOA or LAN.".into());
                guidance.push("Connect your Android phone via USB-C (AOA) or enable Local Network mode in the PocketBridge app and run `pocketbridge connect`.".into());
            }
        }
    }

    // 5. Rust Partition Planner Calculation
    let worker_avail_bytes = phone_safe_headroom_mb.map(|mb| mb * 1048576).unwrap_or(0);
    let plan = DistributedLayerPlan::plan_with_context(
        &model,
        host_avail_bytes,
        worker_avail_bytes,
        ctx_size,
        link_bandwidth_mbps,
    );

    let host_layers = plan.host_layers_count;
    let worker_layers = plan.worker_layers_count;
    let recommended_gpu_layers = plan.recommended_gpu_layers;
    let estimated_host_mb = plan.host_total_bytes / 1048576;
    let estimated_worker_mb = plan.worker_total_bytes / 1048576;

    if !plan.can_execute_hybrid_distributed || !plan.worker_ram_fits || !plan.host_ram_fits {
        for b in &plan.execution_blockers {
            blockers.push(b.clone());
        }
        guidance.push("Reduce context size (e.g. 1024 or 512) or switch to a more compact quantization / model.".into());
    }

    let feasible = blockers.is_empty();

    Ok(InferencePreflightResult {
        model_name: model.model_name.clone(),
        model_path: model_path.display().to_string(),
        total_layers: model.block_count,
        total_weights_bytes: model.file_size_bytes,
        context_size: ctx_size,
        host_ram_avail_mb,
        host_swap_free_mb,
        phone_connected,
        phone_device_id,
        phone_model,
        phone_ram_avail_mb,
        phone_safe_headroom_mb,
        phone_battery_pct,
        phone_battery_temp_c,
        phone_is_charging,
        binaries_ready,
        host_layers,
        worker_layers,
        recommended_gpu_layers,
        estimated_host_mb,
        estimated_worker_mb,
        feasible,
        blockers,
        guidance,
    })
}

/// Parse llama-cli and deploy_and_run.sh execution log into structured InferenceResult
#[allow(clippy::too_many_arguments)]
pub fn parse_llama_output(
    log_content: &str,
    model_name: &str,
    model_path: &str,
    prompt: &str,
    host_layers: usize,
    worker_layers: usize,
    recommended_gpu_layers: usize,
    phone_battery: Option<u32>,
    phone_temp: Option<f64>,
    host_log_path: &str,
    device_log_path: &str,
) -> Option<InferenceResult> {
    let mut prompt_tokens = 0usize;
    let mut prompt_eval_ms = 0.0f64;
    let mut prompt_speed_tok_s = 0.0f64;

    let mut gen_tokens = 0usize;
    let mut gen_eval_ms = 0.0f64;
    let mut gen_speed_tok_s = 0.0f64;

    let mut total_latency_ms = 0.0f64;
    let mut generated_text = String::new();
    let mut streamed_text = String::new();

    let mut phone_ram_mib: Option<u64> = None;
    let mut host_ram_mib: Option<u64> = None;

    for line in log_content.lines() {
        // Prompt timings
        // Example: "prompt eval time = 2298.32 ms / 30 tokens ( 76.61 ms per token, 13.05 tokens per second)"
        if line.contains("prompt eval time =") {
            if let Some(pos) = line.find("prompt eval time =") {
                let rest = &line[pos + "prompt eval time =".len()..];
                let tokens_parts: Vec<&str> = rest.split_whitespace().collect();
                if let Some(ms_str) = tokens_parts.first() {
                    prompt_eval_ms = ms_str.parse::<f64>().unwrap_or(prompt_eval_ms);
                }
                if let Some(tok_idx) = tokens_parts.iter().position(|&x| x == "tokens") {
                    if tok_idx > 0 {
                        prompt_tokens = tokens_parts[tok_idx - 1]
                            .parse::<usize>()
                            .unwrap_or(prompt_tokens);
                    }
                }
                if let Some(sec_idx) = tokens_parts.iter().position(|&x| x == "second)") {
                    if sec_idx >= 3 {
                        prompt_speed_tok_s = tokens_parts[sec_idx - 3]
                            .parse::<f64>()
                            .unwrap_or(prompt_speed_tok_s);
                    }
                }
            }
        }

        // Eval timings (token generation)
        // Example: "eval time = 9147.68 ms / 48 tokens ( 194.63 ms per token, 5.14 tokens per second)"
        if line.contains("eval time =") && !line.contains("prompt eval time =") {
            if let Some(pos) = line.find("eval time =") {
                let rest = &line[pos + "eval time =".len()..];
                let tokens_parts: Vec<&str> = rest.split_whitespace().collect();
                if let Some(ms_str) = tokens_parts.first() {
                    gen_eval_ms = ms_str.parse::<f64>().unwrap_or(gen_eval_ms);
                }
                if let Some(tok_idx) = tokens_parts.iter().position(|&x| x == "tokens") {
                    if tok_idx > 0 {
                        gen_tokens = tokens_parts[tok_idx - 1]
                            .parse::<usize>()
                            .unwrap_or(gen_tokens);
                    }
                }
                if let Some(sec_idx) = tokens_parts.iter().position(|&x| x == "second)") {
                    if sec_idx >= 3 {
                        gen_speed_tok_s = tokens_parts[sec_idx - 3]
                            .parse::<f64>()
                            .unwrap_or(gen_speed_tok_s);
                    }
                }
            }
        }

        // Total latency
        // Example: "total time = 11446.00 ms / 78 tokens"
        if line.contains("total time =") {
            if let Some(pos) = line.find("total time =") {
                let rest = &line[pos + "total time =".len()..];
                let tokens_parts: Vec<&str> = rest.split_whitespace().collect();
                if let Some(ms_str) = tokens_parts.first() {
                    total_latency_ms = ms_str.parse::<f64>().unwrap_or(total_latency_ms);
                }
            }
        }

        // Parsed assistant message
        // Example: Parsed message: {"role":"assistant","content":" Distributed computing..."}
        if line.contains("Parsed message:") {
            if let Some(pos) = line.find("Parsed message:") {
                let json_slice = line[pos + "Parsed message:".len()..].trim();
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_slice) {
                    if let Some(content) = v.get("content").and_then(|c| c.as_str()) {
                        generated_text = content.trim().to_string();
                    }
                }
            }
        }

        // Streamed chunk token
        // Example: "streamed chunk: data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":"..."}}]}"
        if line.contains("streamed chunk: data:") {
            if let Some(pos) = line.find("streamed chunk: data:") {
                let json_slice = line[pos + "streamed chunk: data:".len()..].trim();
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_slice) {
                    if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
                        if let Some(first) = choices.first() {
                            if let Some(delta) = first.get("delta") {
                                if let Some(content) = delta.get("content").and_then(|c| c.as_str())
                                {
                                    streamed_text.push_str(content);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Memory breakdown lines:
        // "| - RPC0 (127.0.0.1:50052) | 11113 = 11113 + ( 2331 = 2101 + 128 + 102)"
        if line.contains("RPC") && line.contains('|') && line.contains('+') {
            let parts: Vec<&str> = line.split('(').collect();
            if parts.len() >= 3 {
                // parts[2] starts with e.g. " 2331 = ..."
                let sub: Vec<&str> = parts[2].split('=').collect();
                if let Some(mb_str) = sub.first() {
                    if let Ok(val) = mb_str.trim().parse::<u64>() {
                        phone_ram_mib = Some(val);
                    }
                }
            }
        }

        // "| - Host | 720 = 466 + 128 + 126"
        if line.contains("Host") && line.contains('|') && line.contains('+') {
            let segs: Vec<&str> = line.split('|').collect();
            for seg in segs {
                if seg.contains('=') {
                    let parts: Vec<&str> = seg.split('=').collect();
                    if let Some(mb_str) = parts.first() {
                        if let Ok(val) = mb_str.trim().parse::<u64>() {
                            host_ram_mib = Some(val);
                            break;
                        }
                    }
                }
            }
        }
    }

    if generated_text.is_empty() && !streamed_text.is_empty() {
        generated_text = streamed_text.trim().to_string();
    }

    if gen_tokens == 0 && prompt_tokens == 0 && generated_text.is_empty() {
        return None;
    }

    if prompt_speed_tok_s == 0.0 && prompt_eval_ms > 0.0 && prompt_tokens > 0 {
        prompt_speed_tok_s = (prompt_tokens as f64) / (prompt_eval_ms / 1000.0);
    }

    if gen_speed_tok_s == 0.0 && gen_eval_ms > 0.0 && gen_tokens > 0 {
        gen_speed_tok_s = (gen_tokens as f64) / (gen_eval_ms / 1000.0);
    }

    if total_latency_ms == 0.0 {
        total_latency_ms = prompt_eval_ms + gen_eval_ms;
    }

    Some(InferenceResult {
        model_name: model_name.to_string(),
        model_path: model_path.to_string(),
        prompt: prompt.to_string(),
        generated_text,
        prompt_tokens,
        prompt_eval_ms,
        prompt_speed_tok_s,
        gen_tokens,
        gen_eval_ms,
        gen_speed_tok_s,
        total_latency_ms,
        host_layers,
        worker_layers,
        recommended_gpu_layers,
        phone_ram_mib,
        host_ram_mib,
        phone_battery_pct: phone_battery,
        phone_temp_c: phone_temp,
        host_log_path: host_log_path.to_string(),
        device_log_path: device_log_path.to_string(),
        completed_at: chrono::Local::now(),
    })
}

/// Configuration options for distributed inference execution
#[derive(Debug, Clone)]
pub struct InferenceOptions {
    pub model_path: PathBuf,
    pub prompt: String,
    pub ctx_size: u64,
    pub layers_offload: String,
    pub rpc_port: u16,
    pub threads: usize,
    pub n_predict: usize,
    pub host_log_dest: Option<PathBuf>,
    pub device_log_dest: Option<PathBuf>,
    pub timeout_secs: Option<u64>,
}

impl Default for InferenceOptions {
    fn default() -> Self {
        Self {
            model_path: PathBuf::new(),
            prompt: "Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response.".to_string(),
            ctx_size: 2048,
            layers_offload: "auto".to_string(),
            rpc_port: 50052,
            threads: 6,
            n_predict: 48,
            host_log_dest: None,
            device_log_dest: None,
            timeout_secs: Some(300),
        }
    }
}

/// Resolve root directory of the PocketBridge repository
pub fn resolve_project_root() -> PathBuf {
    let mut curr = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..6 {
        if curr.join("scripts/deploy_and_run.sh").exists()
            && (curr.join("host/Cargo.toml").exists()
                || curr.join("third_party/llama.cpp").exists())
        {
            return curr;
        }
        if let Some(parent) = curr.parent() {
            curr = parent.to_path_buf();
        } else {
            break;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Rust supervisor for distributed LLM inference lifecycle
pub struct InferenceSupervisor;

impl InferenceSupervisor {
    /// Safe targeted cleanup on remote Android worker
    pub async fn cleanup_remote(device_id: &str, server_pid: Option<u32>, rpc_port: u16) {
        if let Some(pid) = server_pid {
            let _ = tokio::process::Command::new("adb")
                .args([
                    "-s",
                    device_id,
                    "shell",
                    &format!("kill -9 {pid} 2>/dev/null || kill {pid} 2>/dev/null || true"),
                ])
                .output()
                .await;
        }
        let _ = tokio::process::Command::new("adb")
            .args(["-s", device_id, "shell", "pkill -9 -f ggml-rpc-server 2>/dev/null || pkill -f ggml-rpc-server 2>/dev/null || true"])
            .output()
            .await;

        let _ = tokio::process::Command::new("adb")
            .args([
                "-s",
                device_id,
                "forward",
                "--remove",
                &format!("tcp:{rpc_port}"),
            ])
            .output()
            .await;
    }

    /// Supervise distributed inference natively in Rust using `UnifiedTransport` (AOA USB / LAN)
    /// with optional explicit legacy ADB fallback (`POCKETBRIDGE_ENABLE_ADB_FALLBACK=1`).
    pub async fn run_supervised(
        options: InferenceOptions,
        tx: tokio::sync::mpsc::UnboundedSender<InferenceMessage>,
        cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<InferenceResult, (String, Vec<String>)> {
        let mut transport = UnifiedTransport::new(DEFAULT_PORT);
        if std::env::var("POCKETBRIDGE_ENABLE_ADB_FALLBACK").as_deref() == Ok("1") {
            transport = transport.with_adb_fallback(true);
        }
        Self::run_supervised_with_transport(options, transport, tx, cancel_rx).await
    }

    /// Supervise distributed inference with an explicit `UnifiedTransport` configuration.
    pub async fn run_supervised_with_transport(
        options: InferenceOptions,
        transport: UnifiedTransport,
        tx: tokio::sync::mpsc::UnboundedSender<InferenceMessage>,
        mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<InferenceResult, (String, Vec<String>)> {
        let _ = tx.send(InferenceMessage::Stage {
            name: "Validating model and environment...".to_string(),
            progress: 0.05,
        });

        // Early cancellation check
        if cancel_rx.try_recv().is_ok() {
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        // 1. Validation
        let resolved_model = validate_model_path(&options.model_path.to_string_lossy())
            .map_err(|e| (e.message, vec![e.guidance]))?;
        validate_context_size(options.ctx_size, None).map_err(|e| (e.message, vec![e.guidance]))?;
        validate_prompt(&options.prompt).map_err(|e| (e.message, vec![e.guidance]))?;

        let project_root = resolve_project_root();
        let host_llama_cli = match resolve_llama_cli_binary() {
            Some(path) => path,
            None => {
                return Err((
                    "Host llama-cli binary missing. Checked ~/.pocketbridge/bin/llama-cli, PATH, third_party/llama.cpp/build-host/bin/llama-cli, /usr/bin/llama-cli, /usr/local/bin/llama-cli.".into(),
                    vec!["Run `pocketbridge setup` or compile host llama.cpp.".into()],
                ));
            }
        };

        if cancel_rx.try_recv().is_ok() {
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        // 2. Zero-ADB Connection & Mutual Authentication (AOA USB or LAN)
        let zero_adb_transport = if transport.preference() == TransportPreference::AdbOnly {
            None
        } else {
            let mut t = transport.clone();
            if t.preference() == TransportPreference::Auto {
                t = t.with_preference(TransportPreference::AoaOrLan);
            }
            Some(t)
        };

        if let Some(t) = zero_adb_transport {
            match t
                .connect_multiplexed(
                    "pocketbridge-llm",
                    env!("CARGO_PKG_VERSION"),
                    AgentRole::Host,
                )
                .await
            {
                Ok((mux, _auth_info, kind)) => {
                    return Self::run_over_mux(
                        options,
                        resolved_model,
                        host_llama_cli,
                        project_root,
                        mux,
                        kind,
                        tx,
                        cancel_rx,
                    )
                    .await;
                }
                Err(PocketBridgeError::AuthRequired(msg))
                | Err(PocketBridgeError::AuthenticationFailed(msg)) => {
                    return Err((
                        format!("Worker authentication failed or required: {msg}"),
                        vec![
                            "Pair the worker using `pocketbridge connect --pair-code <6-digit>` or the TUI pairing modal.".into(),
                        ],
                    ));
                }
                Err(e) => {
                    if !transport.adb_fallback_enabled() {
                        return Err((
                            format!("No Android worker connected via USB AOA or LAN ({e})."),
                            vec![
                                "Connect an Android phone via USB-C (AOA) or enable Local Network mode in PocketBridge Worker.".into(),
                                "If using developer ADB mode, pass POCKETBRIDGE_ENABLE_ADB_FALLBACK=1.".into(),
                            ],
                        ));
                    }
                }
            }
        }

        // 3. Explicit Legacy ADB Fallback (only when enabled)
        Self::run_supervised_adb(
            options,
            resolved_model,
            host_llama_cli,
            project_root,
            tx,
            cancel_rx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_over_mux(
        options: InferenceOptions,
        resolved_model: PathBuf,
        host_llama_cli: PathBuf,
        project_root: PathBuf,
        mux: std::sync::Arc<crate::transport::StreamMux>,
        kind: TransportKind,
        tx: tokio::sync::mpsc::UnboundedSender<InferenceMessage>,
        mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<InferenceResult, (String, Vec<String>)> {
        let _ = tx.send(InferenceMessage::Stage {
            name: format!("Measuring worker memory & thermals over {kind}..."),
            progress: 0.20,
        });

        let hb = mux.request_heartbeat(0, Duration::from_secs(3)).await.ok();
        let mut avail_mem_bytes =
            hb.as_ref()
                .and_then(|h| match (h.memory_total_bytes, h.memory_used_bytes) {
                    (Some(total), Some(used)) => Some(total.saturating_sub(used)),
                    _ => None,
                });
        let batt_pct = hb
            .as_ref()
            .and_then(|h| h.battery_percent.map(|b| b as u32));
        let batt_temp = hb.as_ref().and_then(|h| h.temperature_celsius);

        // Start remote RPC server via RPC_CONTROL before planning if memory wasn't in heartbeat
        let _ = tx.send(InferenceMessage::Stage {
            name: "Starting on-device GGML RPC server via RPC_CONTROL...".into(),
            progress: 0.40,
        });
        let rpc_ctrl = mux
            .rpc_control(
                "start",
                options.threads as u32,
                options.rpc_port,
                Duration::from_secs(10),
            )
            .await
            .map_err(|e| {
                mux.shutdown();
                (
                    format!("Worker RPC_CONTROL start failed: {e}"),
                    vec!["Verify PocketBridge Worker is running and unpaused on the phone.".into()],
                )
            })?;
        if rpc_ctrl.status != "running" {
            let err_detail = rpc_ctrl.error.unwrap_or_else(|| "unknown error".into());
            mux.shutdown();
            return Err((
                format!("On-device ggml-rpc-server failed to start: {err_detail}"),
                vec!["Ensure sufficient free RAM on the phone and retry.".into()],
            ));
        }
        if avail_mem_bytes.is_none() && rpc_ctrl.available_mem_bytes > 0 {
            avail_mem_bytes = Some(rpc_ctrl.available_mem_bytes);
        }

        let phone_avail_bytes = avail_mem_bytes.unwrap_or(0);
        let safe_headroom_bytes = phone_avail_bytes.saturating_sub(1200 * 1024 * 1024);
        if safe_headroom_bytes < 300 * 1024 * 1024 {
            let _ = mux
                .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
                .await;
            mux.shutdown();
            return Err((
                format!(
                    "Insufficient phone available RAM ({} MB). Safe headroom is only {} MB.",
                    phone_avail_bytes / 1048576,
                    safe_headroom_bytes / 1048576
                ),
                vec![
                    "Close background apps on phone to free up at least 1.5 GB available RAM."
                        .into(),
                ],
            ));
        }

        let host_avail_bytes = match read_host_meminfo() {
            Ok((avail, _)) => avail,
            Err(e) => {
                let _ = mux
                    .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
                    .await;
                mux.shutdown();
                return Err((
                    format!("Failed to query host physical memory: {e}"),
                    vec!["Ensure /proc/meminfo is accessible.".into()],
                ));
            }
        };

        let model = GgufModel::open(&resolved_model).map_err(|e| {
            mux.shutdown();
            (
                format!("Failed to parse GGUF model: {e}"),
                vec!["Check model file integrity".into()],
            )
        })?;

        let link_bandwidth_mbps = match kind {
            TransportKind::Aoa => 480.0,
            TransportKind::Lan | TransportKind::Adb => 1000.0,
        };
        let plan = DistributedLayerPlan::plan_with_context(
            &model,
            host_avail_bytes,
            safe_headroom_bytes,
            options.ctx_size,
            link_bandwidth_mbps,
        );
        if !plan.can_execute_hybrid_distributed || !plan.worker_ram_fits || !plan.host_ram_fits {
            let _ = mux
                .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
                .await;
            mux.shutdown();
            return Err((
                "Partition planner determined hybrid distributed inference is infeasible.".into(),
                plan.execution_blockers,
            ));
        }

        let layers_to_offload = if options.layers_offload.eq_ignore_ascii_case("auto") {
            plan.recommended_gpu_layers
        } else {
            match options.layers_offload.parse::<usize>() {
                Ok(n) => {
                    if let Err(e) = validate_layers(n, model.block_count) {
                        let _ = mux
                            .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
                            .await;
                        mux.shutdown();
                        return Err((e.message, vec![e.guidance]));
                    }
                    n
                }
                Err(_) => plan.recommended_gpu_layers,
            }
        };

        let tunnel = mux.open_rpc_tunnel(rpc_ctrl.port).await.map_err(|e| {
            mux.shutdown();
            (
                format!("Failed to open LocalRpcTunnel: {e}"),
                vec!["Verify worker connection.".into()],
            )
        })?;
        let local_rpc_addr = tunnel.local_addr();

        let _ = tx.send(InferenceMessage::Stage {
            name: format!("Executing distributed inference over {kind} ({local_rpc_addr})..."),
            progress: 0.65,
        });

        let host_bin_dir = host_llama_cli.parent().unwrap_or(&project_root);
        let ld_library_path = match std::env::var("LD_LIBRARY_PATH") {
            Ok(existing) if !existing.is_empty() => {
                format!("{}:/usr/lib:{}", host_bin_dir.display(), existing)
            }
            _ => format!("{}:/usr/lib", host_bin_dir.display()),
        };

        let mut llama_cmd = tokio::process::Command::new(&host_llama_cli);
        llama_cmd
            .arg("--model")
            .arg(&resolved_model)
            .arg("--rpc")
            .arg(&local_rpc_addr)
            .arg("--gpu-layers")
            .arg(layers_to_offload.to_string())
            .arg("--ctx-size")
            .arg(options.ctx_size.to_string())
            .arg("--split-mode")
            .arg("layer")
            .arg("--threads")
            .arg(options.threads.to_string())
            .arg("--prompt")
            .arg(&options.prompt)
            .arg("--n-predict")
            .arg(options.n_predict.to_string())
            .arg("--single-turn")
            .arg("--verbose-prompt")
            .arg("-v")
            .arg("--simple-io")
            .arg("--no-show-timings")
            .env("GGML_RPC_DEBUG", "2")
            .env("LD_LIBRARY_PATH", &ld_library_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        let mut child = match llama_cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                drop(tunnel);
                let _ = mux
                    .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
                    .await;
                mux.shutdown();
                return Err((
                    format!("Failed to spawn llama-cli: {e}"),
                    vec!["Check binary execution permissions".into()],
                ));
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        if let Some(out) = stdout {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(out).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        if let Some(err) = stderr {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(err).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        drop(line_tx);

        let mut full_log = String::new();
        let mut token_stage_sent = false;
        let mut streamed_tokens_count = 0usize;
        let timeout_duration = options.timeout_secs.map(Duration::from_secs);
        let timeout_sleep = async {
            if let Some(dur) = timeout_duration {
                tokio::time::sleep(dur).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::pin!(timeout_sleep);

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    drop(tunnel);
                    let _ = mux.rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3)).await;
                    mux.shutdown();
                    let _ = tx.send(InferenceMessage::Cancelled);
                    return Err(("Inference cancelled by operator.".into(), vec![]));
                }
                _ = &mut timeout_sleep => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    drop(tunnel);
                    let _ = mux.rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3)).await;
                    mux.shutdown();
                    let err_msg = format!("Inference timed out after {} seconds.", options.timeout_secs.unwrap_or(300));
                    let _ = tx.send(InferenceMessage::Completed(Err((err_msg.clone(), vec!["Check worker connection or reduce context length/layers.".into()]))));
                    return Err((err_msg, vec!["Check worker connection or reduce context size.".into()]));
                }
                maybe_line = line_rx.recv() => {
                    match maybe_line {
                        Some(line) => {
                            full_log.push_str(&line);
                            full_log.push('\n');
                            let _ = tx.send(InferenceMessage::LogLine(line.clone()));
                            if !token_stage_sent && (line.contains("eval time =") || line.contains("tokens per second") || line.contains("streamed chunk: data:") || line.contains("Parsed message:")) {
                                token_stage_sent = true;
                                let _ = tx.send(InferenceMessage::Stage {
                                    name: "Streaming generated tokens...".into(),
                                    progress: 0.85,
                                });
                            }
                            if line.contains("streamed chunk: data:") {
                                if let Some(pos) = line.find("streamed chunk: data:") {
                                    let json_slice = line[pos + "streamed chunk: data:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_slice) {
                                        if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
                                            if let Some(first) = choices.first() {
                                                if let Some(delta) = first.get("delta") {
                                                    if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                                        if !content.is_empty() {
                                                            streamed_tokens_count += 1;
                                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if line.contains("Parsed message:") && streamed_tokens_count == 0 {
                                if let Some(pos) = line.find("Parsed message:") {
                                    let slice = line[pos + "Parsed message:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(slice) {
                                        if let Some(content) = v.get("content").and_then(|c| c.as_str()) {
                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                        None => break,
                    }
                }
            }
        }

        let status = child.wait().await;
        drop(tunnel);
        let _ = mux
            .rpc_control("stop", 0, rpc_ctrl.port, Duration::from_secs(3))
            .await;
        mux.shutdown();

        let host_log_path = options
            .host_log_dest
            .unwrap_or_else(|| PathBuf::from("llama-cli-host.log"));
        if crate::storage::StorageGuard::validate_write_destination(
            &host_log_path,
            full_log.len() as u64,
            50,
        )
        .is_ok()
        {
            let _ = std::fs::write(&host_log_path, &full_log);
        }
        let device_log_path = options
            .device_log_dest
            .unwrap_or_else(|| PathBuf::from("rpc-server-device.log"));

        let model_name = resolved_model
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Model");
        let parsed = parse_llama_output(
            &full_log,
            model_name,
            &resolved_model.to_string_lossy(),
            &options.prompt,
            plan.host_layers_count,
            plan.worker_layers_count,
            layers_to_offload,
            batt_pct,
            batt_temp,
            &host_log_path.to_string_lossy(),
            &device_log_path.to_string_lossy(),
        );

        match parsed {
            Some(res) => {
                let _ = tx.send(InferenceMessage::Completed(Ok(res.clone())));
                Ok(res)
            }
            None => {
                let err_msg = format!("llama-cli exited with code {:?}, but output could not be parsed into performance metrics.", status.map(|s| s.code()));
                let _ = tx.send(InferenceMessage::Completed(Err((
                    err_msg.clone(),
                    vec!["Check llama-cli-host.log for details.".into()],
                ))));
                Err((
                    err_msg,
                    vec!["Check llama-cli-host.log for full output.".into()],
                ))
            }
        }
    }

    async fn run_supervised_adb(
        options: InferenceOptions,
        resolved_model: PathBuf,
        host_llama_cli: PathBuf,
        project_root: PathBuf,
        tx: tokio::sync::mpsc::UnboundedSender<InferenceMessage>,
        mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<InferenceResult, (String, Vec<String>)> {
        let android_bin_dir = project_root.join("third_party/llama.cpp/build-android/bin");

        if !android_bin_dir.join("ggml-rpc-server").exists() {
            return Err((
                format!(
                    "Android ARM64 binary missing: {}",
                    android_bin_dir.join("ggml-rpc-server").display()
                ),
                vec![
                    "Cross-compile Android llama.cpp binaries using Android NDK toolchain.".into(),
                ],
            ));
        }

        // Early cancellation check
        if cancel_rx.try_recv().is_ok() {
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        // 2. Device Check
        let adb_base = AdbTransport::new(options.rpc_port);
        let attached = adb_base.list_devices().await.unwrap_or_default();
        if attached.is_empty() {
            return Err((
                "No authorized Android phone detected via ADB.".into(),
                vec![
                    "Connect an Android phone via USB-C cable.".into(),
                    "Enable Developer Options -> USB Debugging on the phone.".into(),
                    "Accept the 'Allow USB debugging?' authorization prompt on the phone screen."
                        .into(),
                ],
            ));
        }
        let device_id = match adb_base.resolve_target_device().await {
            Ok(d) => d,
            Err(e) => {
                return Err((
                    format!("ADB target device error: {e}"),
                    vec![
                        "If multiple phones are attached, specify target via ANDROID_SERIAL=<serial>.".into(),
                    ],
                ));
            }
        };
        let adb = AdbTransport::with_device(options.rpc_port, &device_id);

        // 3. Telemetry & Partition Planning
        let _ = tx.send(InferenceMessage::Stage {
            name: "Measuring real physical memory & thermals...".into(),
            progress: 0.20,
        });

        if cancel_rx.try_recv().is_ok() {
            Self::cleanup_remote(&device_id, None, options.rpc_port).await;
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        let phone_mem = adb.query_meminfo().await.map_err(|e| {
            (
                format!("Failed to query device /proc/meminfo: {e}"),
                vec!["Verify ADB permissions".into()],
            )
        })?;
        let phone_battery = adb.query_battery().await.ok();
        let (batt_pct, batt_temp) = match phone_battery {
            Some((b, t, _)) => (Some(b), Some(t as f64)),
            None => (None, None),
        };

        let host_avail_bytes = match read_host_meminfo() {
            Ok((avail, _)) => avail,
            Err(e) => {
                Self::cleanup_remote(&device_id, None, options.rpc_port).await;
                return Err((
                    format!("Failed to query host physical memory: {e}"),
                    vec!["Ensure /proc/meminfo is accessible.".into()],
                ));
            }
        };

        let model = GgufModel::open(&resolved_model).map_err(|e| {
            (
                format!("Failed to parse GGUF model: {e}"),
                vec!["Check model file integrity".into()],
            )
        })?;

        let safe_headroom_bytes = phone_mem.available_bytes.saturating_sub(1200 * 1024 * 1024);
        if safe_headroom_bytes < 300 * 1024 * 1024 {
            Self::cleanup_remote(&device_id, None, options.rpc_port).await;
            return Err((
                format!(
                    "Insufficient phone available RAM ({} MB). Safe headroom is only {} MB.",
                    phone_mem.available_bytes / 1048576,
                    safe_headroom_bytes / 1048576
                ),
                vec![
                    "Close background apps on phone to free up at least 1.5 GB available RAM."
                        .into(),
                ],
            ));
        }

        let link_bandwidth_mbps = query_adb_link_bandwidth_mbps(Some(&device_id));

        let plan = DistributedLayerPlan::plan_with_context(
            &model,
            host_avail_bytes,
            safe_headroom_bytes,
            options.ctx_size,
            link_bandwidth_mbps,
        );

        if !plan.can_execute_hybrid_distributed || !plan.worker_ram_fits || !plan.host_ram_fits {
            return Err((
                "Partition planner determined hybrid distributed inference is infeasible.".into(),
                plan.execution_blockers,
            ));
        }

        let layers_to_offload = if options.layers_offload.eq_ignore_ascii_case("auto") {
            plan.recommended_gpu_layers
        } else {
            match options.layers_offload.parse::<usize>() {
                Ok(n) => {
                    if let Err(e) = validate_layers(n, model.block_count) {
                        return Err((e.message, vec![e.guidance]));
                    }
                    n
                }
                Err(_) => plan.recommended_gpu_layers,
            }
        };

        // 4. Deploy Android Runtime
        let _ = tx.send(InferenceMessage::Stage {
            name: "Deploying native ARM64 RPC runtime...".into(),
            progress: 0.35,
        });

        if cancel_rx.try_recv().is_ok() {
            Self::cleanup_remote(&device_id, None, options.rpc_port).await;
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        let android_dir = "/data/local/tmp/pocketbridge";
        let _ = tokio::process::Command::new("adb")
            .args(["-s", &device_id, "shell", "mkdir", "-p", android_dir])
            .output()
            .await;

        let mut android_bins = vec!["ggml-rpc-server".to_string()];
        if let Ok(entries) = std::fs::read_dir(&android_bin_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".so") && !android_bins.contains(&name) {
                    android_bins.push(name);
                }
            }
        }

        for bin in &android_bins {
            if cancel_rx.try_recv().is_ok() {
                Self::cleanup_remote(&device_id, None, options.rpc_port).await;
                let _ = tx.send(InferenceMessage::Cancelled);
                return Err(("Inference cancelled by operator.".into(), vec![]));
            }
            let local_file = android_bin_dir.join(bin);
            if local_file.exists() {
                let push_res = tokio::process::Command::new("adb")
                    .args([
                        "-s",
                        &device_id,
                        "push",
                        &local_file.to_string_lossy(),
                        &format!("{android_dir}/"),
                    ])
                    .output()
                    .await;
                if let Err(e) = push_res {
                    return Err((
                        format!("Failed to push {bin} to Android: {e}"),
                        vec!["Check USB connection".into()],
                    ));
                }
            }
        }

        let _ = tokio::process::Command::new("adb")
            .args([
                "-s",
                &device_id,
                "shell",
                "chmod",
                "+x",
                &format!("{android_dir}/ggml-rpc-server"),
            ])
            .output()
            .await;

        // 5. Start Remote RPC Server
        let _ = tx.send(InferenceMessage::Stage {
            name: "Starting on-device GGML RPC server...".into(),
            progress: 0.50,
        });

        if cancel_rx.try_recv().is_ok() {
            Self::cleanup_remote(&device_id, None, options.rpc_port).await;
            let _ = tx.send(InferenceMessage::Cancelled);
            return Err(("Inference cancelled by operator.".into(), vec![]));
        }

        Self::cleanup_remote(&device_id, None, options.rpc_port).await;
        let _ = tokio::process::Command::new("adb")
            .args([
                "-s",
                &device_id,
                "shell",
                "rm",
                "-f",
                &format!("{android_dir}/rpc-server.log"),
            ])
            .output()
            .await;

        tokio::select! {
            _ = &mut cancel_rx => {
                Self::cleanup_remote(&device_id, None, options.rpc_port).await;
                let _ = tx.send(InferenceMessage::Cancelled);
                return Err(("Inference cancelled by operator.".into(), vec![]));
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }

        let fwd_status = tokio::process::Command::new("adb")
            .args([
                "-s",
                &device_id,
                "forward",
                &format!("tcp:{}", options.rpc_port),
                &format!("tcp:{}", options.rpc_port),
            ])
            .status()
            .await;
        if !fwd_status.map(|s| s.success()).unwrap_or(false) {
            return Err((
                format!(
                    "Failed to set up ADB port forward for port {}",
                    options.rpc_port
                ),
                vec!["Check if port is already in use".into()],
            ));
        }

        let start_cmd = format!(
            "nohup sh -c 'GGML_RPC_DEBUG=2 LD_LIBRARY_PATH={android_dir} {android_dir}/ggml-rpc-server -H 127.0.0.1 -p {} -t {} > {android_dir}/rpc-server.log 2>&1' </dev/null >/dev/null 2>&1 &",
            options.rpc_port, options.threads
        );
        let _ = tokio::process::Command::new("adb")
            .args(["-s", &device_id, "shell", &start_cmd])
            .output()
            .await;

        tokio::select! {
            _ = &mut cancel_rx => {
                Self::cleanup_remote(&device_id, None, options.rpc_port).await;
                let _ = tx.send(InferenceMessage::Cancelled);
                return Err(("Inference cancelled by operator.".into(), vec![]));
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(1500)) => {}
        }

        let pgrep_out = tokio::process::Command::new("adb")
            .args(["-s", &device_id, "shell", "pgrep", "-f", "ggml-rpc-server"])
            .output()
            .await;
        let mut server_pid: Option<u32> = match pgrep_out {
            Ok(out) => {
                let pid_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
                pid_str
                    .lines()
                    .next()
                    .and_then(|l| l.trim().parse::<u32>().ok())
            }
            Err(_) => None,
        };

        if server_pid.is_none() {
            let pidof_out = tokio::process::Command::new("adb")
                .args(["-s", &device_id, "shell", "pidof", "ggml-rpc-server"])
                .output()
                .await;
            if let Ok(out) = pidof_out {
                let pid_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
                server_pid = pid_str
                    .split_whitespace()
                    .next()
                    .and_then(|p| p.parse::<u32>().ok());
            }
        }

        if server_pid.is_none() {
            let diag_log = tokio::process::Command::new("adb")
                .args([
                    "-s",
                    &device_id,
                    "shell",
                    "cat",
                    &format!("{android_dir}/rpc-server.log"),
                ])
                .output()
                .await
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            Self::cleanup_remote(&device_id, None, options.rpc_port).await;
            return Err((
                format!(
                    "ggml-rpc-server failed to bind on Android device. Remote log:\n{diag_log}"
                ),
                vec!["Verify port is free and phone has sufficient memory.".into()],
            ));
        }

        // 6. Spawn host llama-cli engine
        let _ = tx.send(InferenceMessage::Stage {
            name: "Executing distributed inference...".into(),
            progress: 0.65,
        });

        let host_bin_dir = host_llama_cli.parent().unwrap_or(&project_root);
        let ld_library_path = match std::env::var("LD_LIBRARY_PATH") {
            Ok(existing) if !existing.is_empty() => {
                format!("{}:/usr/lib:{}", host_bin_dir.display(), existing)
            }
            _ => format!("{}:/usr/lib", host_bin_dir.display()),
        };

        let mut llama_cmd = tokio::process::Command::new(&host_llama_cli);
        llama_cmd
            .arg("--model")
            .arg(&resolved_model)
            .arg("--rpc")
            .arg(format!("127.0.0.1:{}", options.rpc_port))
            .arg("--gpu-layers")
            .arg(layers_to_offload.to_string())
            .arg("--ctx-size")
            .arg(options.ctx_size.to_string())
            .arg("--split-mode")
            .arg("layer")
            .arg("--threads")
            .arg(options.threads.to_string())
            .arg("--prompt")
            .arg(&options.prompt)
            .arg("--n-predict")
            .arg(options.n_predict.to_string())
            .arg("--single-turn")
            .arg("--verbose-prompt")
            .arg("-v")
            .arg("--simple-io")
            .arg("--no-show-timings")
            .env("GGML_RPC_DEBUG", "2")
            .env("LD_LIBRARY_PATH", &ld_library_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        let mut child = match llama_cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                Self::cleanup_remote(&device_id, server_pid, options.rpc_port).await;
                return Err((
                    format!("Failed to spawn llama-cli: {e}"),
                    vec!["Check binary execution permissions".into()],
                ));
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        if let Some(out) = stdout {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(out).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        if let Some(err) = stderr {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(err).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        drop(line_tx);

        let mut full_log = String::new();
        let mut token_stage_sent = false;
        let mut streamed_tokens_count = 0usize;

        let timeout_duration = options.timeout_secs.map(std::time::Duration::from_secs);
        let timeout_sleep = async {
            if let Some(dur) = timeout_duration {
                tokio::time::sleep(dur).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::pin!(timeout_sleep);

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    Self::cleanup_remote(&device_id, server_pid, options.rpc_port).await;
                    let _ = tx.send(InferenceMessage::Cancelled);
                    return Err(("Inference cancelled by operator.".into(), vec![]));
                }
                _ = &mut timeout_sleep => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    Self::cleanup_remote(&device_id, server_pid, options.rpc_port).await;
                    let err_msg = format!("Inference timed out after {} seconds.", options.timeout_secs.unwrap_or(300));
                    let _ = tx.send(InferenceMessage::Completed(Err((err_msg.clone(), vec!["Check USB cable connection or reduce context length/layers.".into()]))));
                    return Err((err_msg, vec!["Check USB connection or reduce context size.".into()]));
                }
                maybe_line = line_rx.recv() => {
                    match maybe_line {
                        Some(line) => {
                            full_log.push_str(&line);
                            full_log.push('\n');
                            let _ = tx.send(InferenceMessage::LogLine(line.clone()));

                            if !token_stage_sent && (line.contains("eval time =") || line.contains("tokens per second") || line.contains("streamed chunk: data:") || line.contains("Parsed message:")) {
                                token_stage_sent = true;
                                let _ = tx.send(InferenceMessage::Stage {
                                    name: "Streaming generated tokens...".into(),
                                    progress: 0.85,
                                });
                            }

                            // 1. Real-time token streaming from llama-cli SSE chunks
                            if line.contains("streamed chunk: data:") {
                                if let Some(pos) = line.find("streamed chunk: data:") {
                                    let json_slice = line[pos + "streamed chunk: data:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_slice) {
                                        if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
                                            if let Some(first) = choices.first() {
                                                if let Some(delta) = first.get("delta") {
                                                    if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                                        if !content.is_empty() {
                                                            streamed_tokens_count += 1;
                                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // 2. Fallback to Parsed message if no streaming tokens were emitted
                            if line.contains("Parsed message:") && streamed_tokens_count == 0 {
                                if let Some(pos) = line.find("Parsed message:") {
                                    let slice = line[pos + "Parsed message:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(slice) {
                                        if let Some(content) = v.get("content").and_then(|c| c.as_str()) {
                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                        None => {
                            break;
                        }
                    }
                }
            }
        }

        let status = child.wait().await;
        Self::cleanup_remote(&device_id, server_pid, options.rpc_port).await;

        // Save logs if destinations configured and storage guard allows
        let host_log_path = options
            .host_log_dest
            .unwrap_or_else(|| PathBuf::from("llama-cli-host.log"));
        if crate::storage::StorageGuard::validate_write_destination(
            &host_log_path,
            full_log.len() as u64,
            50,
        )
        .is_ok()
        {
            let _ = std::fs::write(&host_log_path, &full_log);
        }

        let device_log_path = options
            .device_log_dest
            .unwrap_or_else(|| PathBuf::from("rpc-server-device.log"));
        if crate::storage::StorageGuard::validate_write_destination(
            &device_log_path,
            1024 * 1024,
            50,
        )
        .is_ok()
        {
            let _ = tokio::process::Command::new("adb")
                .args([
                    "-s",
                    &device_id,
                    "pull",
                    &format!("{android_dir}/rpc-server.log"),
                    &device_log_path.to_string_lossy(),
                ])
                .output()
                .await;
        }

        let model_name = resolved_model
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Model");
        let parsed = parse_llama_output(
            &full_log,
            model_name,
            &resolved_model.to_string_lossy(),
            &options.prompt,
            plan.host_layers_count,
            plan.worker_layers_count,
            layers_to_offload,
            batt_pct,
            batt_temp,
            &host_log_path.to_string_lossy(),
            &device_log_path.to_string_lossy(),
        );

        match parsed {
            Some(res) => {
                let _ = tx.send(InferenceMessage::Completed(Ok(res.clone())));
                Ok(res)
            }
            None => {
                let err_msg = format!("llama-cli exited with code {:?}, but output could not be parsed into performance metrics.", status.map(|s| s.code()));
                let _ = tx.send(InferenceMessage::Completed(Err((
                    err_msg.clone(),
                    vec!["Check llama-cli-host.log for details.".into()],
                ))));
                Err((
                    err_msg,
                    vec!["Check llama-cli-host.log for full output.".into()],
                ))
            }
        }
    }

    /// Preserved fallback to deploy_and_run.sh script
    pub async fn run_fallback_script(
        options: InferenceOptions,
        tx: tokio::sync::mpsc::UnboundedSender<InferenceMessage>,
        mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<InferenceResult, (String, Vec<String>)> {
        let project_root = resolve_project_root();
        let script_path = project_root.join("scripts/deploy_and_run.sh");
        let target_device = AdbTransport::new(options.rpc_port)
            .resolve_target_device()
            .await
            .ok();

        if !script_path.exists() {
            return Err((
                format!("Fallback script not found at {}", script_path.display()),
                vec!["Ensure scripts/deploy_and_run.sh exists in repository.".into()],
            ));
        }

        let host_log_dest = options
            .host_log_dest
            .unwrap_or_else(|| PathBuf::from("llama-cli-host.log"));
        let device_log_dest = options
            .device_log_dest
            .unwrap_or_else(|| PathBuf::from("rpc-server-device.log"));

        let mut cmd = tokio::process::Command::new(&script_path);
        cmd.current_dir(&project_root)
            .arg("--model-path")
            .arg(&options.model_path)
            .arg("--ctx-size")
            .arg(options.ctx_size.to_string())
            .arg("--layers")
            .arg(&options.layers_offload)
            .arg("--prompt")
            .arg(&options.prompt)
            .arg("--port")
            .arg(options.rpc_port.to_string())
            .arg("--host-log-dest")
            .arg(&host_log_dest)
            .arg("--log-dest")
            .arg(&device_log_dest)
            .arg("--run")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return Err((
                    format!("Failed to spawn deploy_and_run.sh: {e}"),
                    vec!["Check execution permissions (+x).".into()],
                ));
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        if let Some(out) = stdout {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(out).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        if let Some(err) = stderr {
            let ltx = line_tx.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut reader = tokio::io::BufReader::new(err).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = ltx.send(line);
                }
            });
        }
        drop(line_tx);

        let mut full_log = String::new();

        let mut streamed_tokens_count = 0usize;

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    if let Some(ref dev_id) = target_device {
                        Self::cleanup_remote(dev_id, None, options.rpc_port).await;
                    }
                    let _ = tx.send(InferenceMessage::Cancelled);
                    return Err(("Inference cancelled by operator.".into(), vec![]));
                }
                maybe_line = line_rx.recv() => {
                    match maybe_line {
                        Some(line) => {
                            full_log.push_str(&line);
                            full_log.push('\n');
                            let _ = tx.send(InferenceMessage::LogLine(line.clone()));

                            if line.contains("[1/6]") {
                                let _ = tx.send(InferenceMessage::Stage { name: "Detecting Android device via ADB...".into(), progress: 0.20 });
                            } else if line.contains("[2/6]") {
                                let _ = tx.send(InferenceMessage::Stage { name: "Measuring real physical memory & thermals...".into(), progress: 0.35 });
                            } else if line.contains("[3/6]") {
                                let _ = tx.send(InferenceMessage::Stage { name: "Deploying native ARM64 RPC runtime...".into(), progress: 0.50 });
                            } else if line.contains("[5/6]") {
                                let _ = tx.send(InferenceMessage::Stage { name: "Starting on-device GGML RPC server...".into(), progress: 0.65 });
                            } else if line.contains("[6/6]") {
                                let _ = tx.send(InferenceMessage::Stage { name: "Executing distributed inference...".into(), progress: 0.80 });
                            }

                            if line.contains("streamed chunk: data:") {
                                if let Some(pos) = line.find("streamed chunk: data:") {
                                    let json_slice = line[pos + "streamed chunk: data:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_slice) {
                                        if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
                                            if let Some(first) = choices.first() {
                                                if let Some(delta) = first.get("delta") {
                                                    if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                                        if !content.is_empty() {
                                                            streamed_tokens_count += 1;
                                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            if line.contains("Parsed message:") && streamed_tokens_count == 0 {
                                if let Some(pos) = line.find("Parsed message:") {
                                    let slice = line[pos + "Parsed message:".len()..].trim();
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(slice) {
                                        if let Some(content) = v.get("content").and_then(|c| c.as_str()) {
                                            let _ = tx.send(InferenceMessage::TokenStream(content.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                        None => break,
                    }
                }
            }
        }

        let status = child.wait().await;
        let model_name = options
            .model_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Model");

        let parsed = parse_llama_output(
            &full_log,
            model_name,
            &options.model_path.to_string_lossy(),
            &options.prompt,
            16,
            16,
            17,
            None,
            None,
            &host_log_dest.to_string_lossy(),
            &device_log_dest.to_string_lossy(),
        );

        match parsed {
            Some(res) => {
                let _ = tx.send(InferenceMessage::Completed(Ok(res.clone())));
                Ok(res)
            }
            None => {
                let err_msg = format!(
                    "deploy_and_run.sh exited with code {:?}.",
                    status.map(|s| s.code())
                );
                let _ = tx.send(InferenceMessage::Completed(Err((
                    err_msg.clone(),
                    vec!["Check logs for output.".into()],
                ))));
                Err((err_msg, vec!["Review host and device logs.".into()]))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_model_path_empty() {
        assert!(validate_model_path("").is_err());
        assert!(validate_model_path("   ").is_err());
    }

    #[test]
    fn test_validate_model_path_missing() {
        let res = validate_model_path("/nonexistent/path/to/missing.gguf");
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert_eq!(err.field, "model_path");
    }

    #[test]
    fn test_validate_context_size() {
        assert!(validate_context_size(0, None).is_err());
        assert!(validate_context_size(2048, None).is_ok());
        assert!(validate_context_size(200_000, None).is_err());
        assert!(validate_context_size(4096, Some(2048)).is_err());
        assert!(validate_context_size(2048, Some(4096)).is_ok());
    }

    #[test]
    fn test_validate_prompt() {
        assert!(validate_prompt("").is_err());
        assert!(validate_prompt("   \n\t").is_err());
        assert!(validate_prompt("What is distributed inference?").is_ok());
    }

    #[test]
    fn test_validate_layers() {
        assert!(validate_layers(0, 32).is_err());
        assert!(validate_layers(16, 32).is_ok());
        assert!(validate_layers(33, 32).is_err());
    }

    #[test]
    fn test_parse_real_llama_output() {
        let sample_log = r#"
0.00.058.500 D [connect] connected to 127.0.0.1:50052
0.10.796.421 I slot print_timing: id  0 | task 0 | prompt eval time =    2298.32 ms /    30 tokens (   76.61 ms per token,    13.05 tokens per second)
0.10.796.425 I slot print_timing: id  0 | task 0 |        eval time =    9147.68 ms /    48 tokens (  194.63 ms per token,     5.14 tokens per second)
0.10.796.427 I slot print_timing: id  0 | task 0 |       total time =   11446.00 ms /    78 tokens
0.10.796.880 D Parsed message: {"role":"assistant","content":" Distributed computing between a laptop and mobile phone is challenging due to differences in resources."}
0.10.800.795 I common_memory_breakdown_print: |   - RPC0 (127.0.0.1:50052) | 11113 = 11113 + ( 2331 =  2101 +     128 +     102) +       -2331 |
0.10.800.796 I common_memory_breakdown_print: |   - Host                   |                   720 =   466 +     128 +     126                |
"#;
        let res = parse_llama_output(
            sample_log,
            "Mistral-7B-Instruct-v0.3-Q4_K_M",
            "/path/to/model.gguf",
            "Explain latency.",
            16,
            16,
            17,
            Some(45),
            Some(37.5),
            "llama-cli-host.log",
            "rpc-server-device.log",
        )
        .expect("Must parse valid log");

        assert_eq!(res.prompt_tokens, 30);
        assert!((res.prompt_eval_ms - 2298.32).abs() < 0.01);
        assert!((res.prompt_speed_tok_s - 13.05).abs() < 0.01);
        assert_eq!(res.gen_tokens, 48);
        assert!((res.gen_eval_ms - 9147.68).abs() < 0.01);
        assert!((res.gen_speed_tok_s - 5.14).abs() < 0.01);
        assert!((res.total_latency_ms - 11446.00).abs() < 0.01);
        assert!(res
            .generated_text
            .contains("Distributed computing between a laptop and mobile phone is challenging"));
        assert_eq!(res.phone_ram_mib, Some(2331));
        assert_eq!(res.host_ram_mib, Some(720));
        assert_eq!(res.phone_battery_pct, Some(45));
        assert_eq!(res.phone_temp_c, Some(37.5));
    }

    #[test]
    fn test_read_host_meminfo_live() {
        let res = read_host_meminfo();
        assert!(
            res.is_ok(),
            "Host meminfo should be read successfully from /proc/meminfo or libc sysconf"
        );
        let (avail, _swap) = res.unwrap();
        assert!(avail > 0, "Available host memory must be positive");
    }

    #[test]
    fn test_query_adb_link_bandwidth_disconnected() {
        let bw_none = query_adb_link_bandwidth_mbps(None);
        assert_eq!(bw_none, 0.0);
        let bw_empty = query_adb_link_bandwidth_mbps(Some(""));
        assert_eq!(bw_empty, 0.0);
    }

    #[test]
    fn test_query_adb_link_bandwidth_tcp() {
        let bw_tcp = query_adb_link_bandwidth_mbps(Some("192.168.1.50:5555"));
        assert_eq!(bw_tcp, 1000.0);
    }

    #[test]
    fn test_resolve_llama_cli_binary() {
        let binary = resolve_llama_cli_binary();
        if let Some(ref path) = binary {
            assert!(path.exists());
        }
    }
}
