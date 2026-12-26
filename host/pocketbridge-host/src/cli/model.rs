use anyhow::{Context, Result};
use clap::Subcommand;
use pocketbridge_core::{
    resolve_model_path, DistributedLayerPlan, GgufModel, RuntimeProvisioner, DEFAULT_PORT,
};

#[derive(Subcommand, Debug)]
pub enum ModelCommands {
    /// Inspect binary GGUF weights, tensor architecture, and metadata
    Inspect {
        /// Model query (e.g. "gemma2:27b" or path to .gguf file)
        #[arg(default_value = "gemma2:27b")]
        model: String,
    },
    /// Calculate exact layer partition boundary and memory distribution across Host and Phone
    Plan {
        /// Model query (e.g. "gemma2:27b" or path to .gguf file)
        #[arg(default_value = "gemma2:27b")]
        model: String,
        /// Host available RAM in GB (default: auto-detected from /proc/meminfo)
        #[arg(long)]
        host_ram_gb: Option<f64>,
        /// Worker available RAM in GB (default: auto-detected from connected worker)
        #[arg(long)]
        worker_ram_gb: Option<f64>,
        /// Worker available RAM in MB (explicit safe limit from device)
        #[arg(long)]
        worker_ram_mb: Option<u64>,
        /// Context length in tokens (default: 2048)
        #[arg(short = 'c', long, default_value_t = 2048)]
        ctx_size: u64,
        /// Output plan as JSON
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Worker transport port for memory probing (default: 9876)
        #[arg(short, long, default_value_t = DEFAULT_PORT)]
        port: u16,
    },
    /// Hardware preflight safety gate: checks real device RAM/battery/thermals, local binaries, and model readiness
    Preflight {
        /// Model query (e.g. "gemma2:27b" or path to .gguf file)
        #[arg(default_value = "gemma2:27b")]
        model: String,
        /// Run host-only preflight without querying phone (e.g. when phone is physically unavailable)
        #[arg(long, default_value_t = false)]
        offline: bool,
        /// Worker transport port (default: 9876)
        #[arg(short, long, default_value_t = DEFAULT_PORT)]
        port: u16,
    },
    /// Execute distributed LLM inference across laptop host and connected worker phone
    Run {
        /// Model query (e.g. path to .gguf file or model name)
        model: String,
        /// Number of layers to offload to worker (default: auto)
        #[arg(short = 'l', long, default_value = "auto")]
        layers: String,
        /// Context window length in tokens (default: 2048)
        #[arg(short = 'c', long, default_value_t = 2048)]
        ctx_size: u64,
        /// Inference prompt string
        #[arg(
            short = 'p',
            long,
            default_value = "Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response."
        )]
        prompt: String,
        /// TCP port for GGML RPC communication (default: 50052)
        #[arg(long, default_value_t = 50052)]
        port: u16,
        /// Use legacy deploy_and_run.sh script as fallback
        #[arg(long, default_value_t = false)]
        fallback_script: bool,
    },
}

pub fn inspect(model_query: &str) -> Result<()> {
    println!("PocketBridge GGUF Model Inspector");
    println!("==========================================================================");

    let path = resolve_model_path(model_query)
        .with_context(|| format!("Could not resolve model '{}'", model_query))?;

    println!("Model Path:         {}", path.display());
    let t_start = std::time::Instant::now();
    let model = GgufModel::open(&path)
        .with_context(|| format!("Failed to parse GGUF binary at {:?}", path))?;
    let parse_ms = t_start.elapsed().as_secs_f64() * 1000.0;

    println!(
        "GGUF Format:        Version {} (parsed in {:.2} ms)",
        model.version, parse_ms
    );
    println!("Architecture:       {}", model.architecture);
    println!("Model Name:         {}", model.model_name);
    println!(
        "File Size on Disk:  {:.2} GB ({} bytes)",
        model.file_size_bytes as f64 / 1e9,
        model.file_size_bytes
    );
    println!("Total Tensors:      {}", model.tensor_count);
    println!("Metadata KV Pairs:  {}", model.metadata_kv_count);
    println!("Transformer Layers: {} blocks", model.block_count);
    println!("Context Window:     {} tokens", model.context_length);
    println!("Embedding Length:   {} dimensions", model.embedding_length);
    println!("Feed-Forward Dim:   {}", model.feed_forward_length);
    println!(
        "Attention Heads:    {} query / {} KV",
        model.attention_head_count, model.attention_head_count_kv
    );
    println!("==========================================================================");

    let mut block_tensors = 0;
    let mut global_tensors = 0;
    for t in &model.tensors {
        if t.name.starts_with("blk.") {
            block_tensors += 1;
        } else {
            global_tensors += 1;
        }
    }
    println!(
        "Tensor Distribution: {} layer weights, {} global weights (embedding / norm / lm_head)",
        block_tensors, global_tensors
    );

    Ok(())
}

fn read_host_available_memory() -> Result<u64> {
    let content = std::fs::read_to_string("/proc/meminfo")
        .context("Failed to read /proc/meminfo to determine host available memory")?;
    content
        .lines()
        .find(|l| l.starts_with("MemAvailable:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|kb| kb.parse::<u64>().ok())
        .map(|kb| kb * 1024)
        .context("MemAvailable entry not found or malformed in /proc/meminfo")
}

pub async fn plan(
    model_query: &str,
    host_ram_gb: Option<f64>,
    worker_ram_gb: Option<f64>,
    worker_ram_mb: Option<u64>,
    ctx_size: u64,
    json: bool,
    port: u16,
) -> Result<()> {
    let path = resolve_model_path(model_query)
        .with_context(|| format!("Could not resolve model '{}'", model_query))?;

    let model = GgufModel::open(&path)
        .with_context(|| format!("Failed to parse GGUF binary at {:?}", path))?;

    let host_avail_bytes = if let Some(gb) = host_ram_gb {
        (gb * 1e9) as u64
    } else {
        read_host_available_memory().with_context(|| {
            "Could not determine host available RAM from /proc/meminfo. Please specify '--host-ram-gb <GB>' explicitly."
        })?
    };

    // Determine worker available RAM from CLI flags or authenticated zero-ADB UnifiedTransport
    let worker_avail_bytes = if let Some(mb) = worker_ram_mb {
        mb * 1024 * 1024
    } else if let Some(gb) = worker_ram_gb {
        (gb * 1e9) as u64
    } else {
        let probe_port = if port == 50052 { DEFAULT_PORT } else { port };
        let (_, auth_info, _, profile, _) = crate::cli::connect::probe_worker_session(probe_port)
            .await
            .map_err(|e| {
                anyhow::anyhow!(
                    "Worker RAM was not specified (--worker-ram-gb or --worker-ram-mb) and no authenticated worker is reachable via AOA/LAN ({e}).\n\
                     Please either connect and pair your Android worker via 'pocketbridge connect',\n\
                     or explicitly specify worker memory: '--worker-ram-gb <GB>' or '--worker-ram-mb <MB>'."
                )
            })?;
        let avail = profile
            .ram_available_bytes
            .unwrap_or(profile.ram_total_bytes);
        if avail == 0 {
            anyhow::bail!(
                "Connected worker '{}' did not report available memory; specify '--worker-ram-gb <GB>' or '--worker-ram-mb <MB>'.",
                auth_info.worker_id
            );
        }
        let safe_headroom = avail.saturating_sub(1200 * 1024 * 1024);
        if safe_headroom < 300 * 1024 * 1024 {
            anyhow::bail!(
                "Connected worker '{}' has insufficient available RAM ({:.2} GB, safe headroom: {:.0} MB < 300 MB).\n\
                 Free up phone memory or override with '--worker-ram-gb <GB>'.",
                auth_info.worker_id,
                avail as f64 / 1e9,
                safe_headroom as f64 / 1048576.0
            );
        }
        safe_headroom
    };

    let baseline_link_mbps = 350.0;
    let plan = DistributedLayerPlan::plan_with_context(
        &model,
        host_avail_bytes,
        worker_avail_bytes,
        ctx_size,
        baseline_link_mbps,
    );

    if json {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }

    println!("PocketBridge Distributed LLM Layer Partition Planner");
    println!("==========================================================================");
    println!("Inspecting GGUF:    {}", path.display());
    println!(
        "Model:              {} (Architecture: {})",
        plan.model_name, plan.architecture
    );
    println!(
        "Total Weights:      {:.2} GB across {} transformer layers",
        plan.total_model_weights_bytes as f64 / 1e9,
        plan.total_layers
    );
    println!(
        "Context Window:     {} tokens (planning ctx: {})",
        model.context_length, ctx_size
    );
    println!(
        "Host Available RAM: {:.2} GB",
        host_avail_bytes as f64 / 1e9
    );
    println!(
        "Worker Safe RAM:    {:.2} GB ({:.0} MB)",
        worker_avail_bytes as f64 / 1e9,
        worker_avail_bytes as f64 / 1048576.0
    );
    println!("--------------------------------------------------------------------------");
    println!("DISTRIBUTED PARTITION ALLOCATION:");
    println!(
        "• Host Slice:   Layers {} → {} ({} layers, {:.2} GB weights + Embedding {:.2} GB) [Fits in RAM: {}]",
        plan.host_start_layer, plan.host_end_layer, plan.host_layers_count,
        (plan.host_weights_bytes.saturating_sub(plan.embedding_bytes)) as f64 / 1e9,
        plan.embedding_bytes as f64 / 1e9,
        if plan.host_ram_fits { "YES ✅" } else { "NO (OOM) ❌" }
    );
    println!(
        "  Host Memory:  {:.2} GB total (Weights: {:.2} GB, KV Cache: {:.2} GB, Compute: {:.2} GB)",
        plan.host_total_bytes as f64 / 1e9,
        plan.host_weights_bytes as f64 / 1e9,
        plan.host_kv_bytes as f64 / 1e9,
        plan.host_compute_bytes as f64 / 1e9,
    );
    println!(
        "• Worker Slice: Layers {} → {} ({} transformer blocks + Output Norm/Head {:.2} GB, llama-cli --gpu-layers {}) [Fits in RAM: {}]",
        plan.worker_start_layer, plan.worker_end_layer, plan.worker_layers_count,
        (plan.output_norm_bytes + plan.lm_head_bytes) as f64 / 1e9,
        plan.recommended_gpu_layers,
        if plan.worker_ram_fits { "YES ✅" } else { "NO (OOM) ❌" }
    );
    println!(
        "  Worker Memory: {:.2} GB total (Weights: {:.2} GB, KV Cache: {:.2} GB, Compute: {:.2} GB)",
        plan.worker_total_bytes as f64 / 1e9,
        plan.worker_weights_bytes as f64 / 1e9,
        plan.worker_kv_bytes as f64 / 1e9,
        plan.worker_compute_bytes as f64 / 1e9,
    );
    println!("--------------------------------------------------------------------------");
    println!("WIRE ACTIVATION PIPELINE TRANSFER:");
    println!(
        "• Inter-Device Activation:   {} bytes per token (FP16 hidden state [1, {}])",
        plan.activation_tensor_bytes_per_token, model.embedding_length
    );
    println!(
        "• Transfer Latency over Link:{:.3} ms / token (at baseline {:.1} Mbps link estimate)",
        plan.activation_transfer_ms_est, plan.adb_link_bandwidth_mbps
    );
    println!("--------------------------------------------------------------------------");
    println!("FEASIBILITY & STATUS CHECK:");
    println!(
        "• Standalone Laptop Run:     {}",
        if plan.can_execute_on_host_alone {
            "Feasible"
        } else {
            "FAILS (triggers Linux kernel OOM-killer) ❌"
        }
    );
    println!(
        "• Standalone Phone Run:      {}",
        if plan.can_execute_on_worker_alone {
            "Feasible"
        } else {
            "FAILS (insufficient phone RAM) ❌"
        }
    );
    println!(
        "• Hybrid Distributed Run:    {}",
        if plan.can_execute_hybrid_distributed {
            "FEASIBLE (layers fit within dual-device memory) ✅"
        } else {
            "INFEASIBLE"
        }
    );

    println!("\nTECHNICAL BLOCKERS FOR LIVE INFERENCE:");
    for (i, blocker) in plan.execution_blockers.iter().enumerate() {
        println!("  {}. {}", i + 1, blocker);
    }
    println!("==========================================================================");

    Ok(())
}

pub async fn preflight(model_query: &str, offline: bool, port: u16) -> Result<()> {
    println!("PocketBridge Real Hardware Preflight Safety Gate");
    println!("==========================================================================");

    // 1. Host Memory Check
    println!("[1/4] Auditing Host Linux System & Memory Headroom...");
    let mut host_total_bytes = 0u64;
    let mut host_avail_bytes = 0u64;
    let mut host_swap_total = 0u64;
    let mut host_swap_free = 0u64;

    if let Ok(content) = std::fs::read_to_string("/proc/meminfo") {
        for line in content.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[0] == "MemTotal:" {
                    host_total_bytes = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "MemAvailable:" {
                    host_avail_bytes = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "SwapTotal:" {
                    host_swap_total = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "SwapFree:" {
                    host_swap_free = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                }
            }
        }
    }
    println!(
        "  • Host Total RAM:     {:.2} GB",
        host_total_bytes as f64 / 1e9
    );
    println!(
        "  • Host Available RAM: {:.2} GB",
        host_avail_bytes as f64 / 1e9
    );
    println!(
        "  • Host Swap Free:     {:.2} GB / {:.2} GB",
        host_swap_free as f64 / 1e9,
        host_swap_total as f64 / 1e9
    );

    // 2. Model Inspection & Weight Budget
    println!("\n[2/4] Auditing GGUF Model Architecture & Memory Footprint...");
    let model_path = resolve_model_path(model_query)
        .with_context(|| format!("Could not resolve model '{}'", model_query))?;
    let model = GgufModel::open(&model_path)
        .with_context(|| format!("Failed to parse GGUF binary at {:?}", model_path))?;

    let total_weights_gb =
        model.tensors.iter().map(|t| t.estimated_bytes).sum::<u64>() as f64 / 1e9;
    let kv_cache_2k = model.kv_cache_bytes(2048, model.block_count) as f64 / 1e9;
    let kv_cache_8k = model.kv_cache_bytes(8192, model.block_count) as f64 / 1e9;

    println!(
        "  • Model Name:         {} ({})",
        model.model_name, model.architecture
    );
    println!(
        "  • File Size on Disk:  {:.2} GB",
        model.file_size_bytes as f64 / 1e9
    );
    println!(
        "  • Weights Footprint:  {:.2} GB across {} transformer blocks",
        total_weights_gb, model.block_count
    );
    println!("  • Total Tensors:      {} tensors", model.tensor_count);
    println!("  • KV Cache (2K ctx):  {:.2} GB (full model)", kv_cache_2k);
    println!("  • KV Cache (8K ctx):  {:.2} GB (full model)", kv_cache_8k);

    if (total_weights_gb * 1e9) as u64 > host_avail_bytes {
        println!("  ⚠️  HOST OOM NOTICE: Total model ({:.2} GB) exceeds available laptop RAM ({:.2} GB).", total_weights_gb, host_avail_bytes as f64 / 1e9);
        println!("      Standalone host execution will trigger kernel OOM killer. Co-processing offload is required.");
    }

    // 3. Provisioned Native Binaries Check via RuntimeProvisioner
    println!("\n[3/4] Checking Provisioned Native Inference Binaries...");
    let provisioner = RuntimeProvisioner::new();
    let host_cli = provisioner.resolve_llama_cli();
    let host_rpc = provisioner.resolve_ggml_rpc_server();
    let ffmpeg_bin = provisioner.resolve_ffmpeg();

    println!(
        "  • Host llama-cli:        {}",
        host_cli
            .as_ref()
            .map(|p| format!("Ready ({}) ✅", p.display()))
            .unwrap_or_else(|| "MISSING ❌ (run `pocketbridge setup`)".into())
    );
    println!(
        "  • Host ggml-rpc-server:  {}",
        host_rpc
            .as_ref()
            .map(|p| format!("Ready ({}) ✅", p.display()))
            .unwrap_or_else(|| "Optional (worker bundles libggml_rpc_server.so) ⚠️".into())
    );
    println!(
        "  • Host ffmpeg:           {}",
        ffmpeg_bin
            .as_ref()
            .map(|p| format!("Ready ({}) ✅", p.display()))
            .unwrap_or_else(|| "MISSING ⚠️ (run `pocketbridge setup`)".into())
    );

    // 4. Physical Android Phone Telemetry Gate over Authenticated UnifiedTransport
    println!("\n[4/4] Evaluating Physical Device Connectivity & Real-Time Telemetry Gate...");
    if offline {
        println!("  STATUS: ⏸️  HOST-ONLY AUDIT (Offline mode active; phone query skipped)");
        println!("  ----------------------------------------------------------------------");
        println!("  PREREQUISITES FOR WHEN PHONE IS AVAILABLE:");
        println!("  1. Install and open the PocketBridge Worker app on Android.");
        println!("  2. Connect via USB-C (AOA 2.0) or enable Local Network mode on phone.");
        println!("  3. Pair host and phone: `pocketbridge connect --pair-code <6-digit>`");
        println!("  4. Run inference:       `pocketbridge model run <model>`");
        println!("==========================================================================");
        return Ok(());
    }

    let probe_port = if port == 50052 { DEFAULT_PORT } else { port };
    match crate::cli::connect::probe_worker_session(probe_port).await {
        Ok((_, auth_info, kind, worker, rtt_ms)) => {
            let total_bytes = worker.ram_total_bytes;
            let avail_bytes = worker.ram_available_bytes.unwrap_or(total_bytes);
            let avail_mb = avail_bytes / (1024 * 1024);
            let total_mb = total_bytes / (1024 * 1024);

            println!(
                "  Authenticated Worker: {} via {} (RTT: {:.2} ms)",
                auth_info.worker_id, kind, rtt_ms
            );
            println!(
                "  • Real Phone Total RAM:     {} MB ({:.2} GB)",
                total_mb,
                total_bytes as f64 / 1e9
            );
            println!(
                "  • Real Phone Available RAM: {} MB ({:.2} GB)",
                avail_mb,
                avail_bytes as f64 / 1e9
            );

            let safe_headroom_mb = avail_mb.saturating_sub(1200);
            let avg_layer_mb = if model.block_count > 0 {
                ((total_weights_gb * 1000.0) / model.block_count as f64).round() as u64
            } else {
                anyhow::bail!(
                    "GGUF model '{}' has zero transformer blocks",
                    model.model_name
                );
            };
            let max_safe_layers = safe_headroom_mb
                .checked_div(avg_layer_mb)
                .map(|val| val.min(model.block_count as u64))
                .unwrap_or(0);
            println!(
                "  • Model Layer Sizing:       ~{} MB/layer ({} blocks total)",
                avg_layer_mb, model.block_count
            );
            println!(
                "  • Safe Layer Headroom:      {} layers (leaves 1.2 GB Android system buffer)",
                max_safe_layers
            );

            if let Some(batt) = worker.battery_percent {
                println!(
                    "  • Real Battery Telemetry:   {}% (charging: {:?}, thermal: {:?})",
                    batt, worker.battery_charging, worker.thermal_status
                );
                if batt < 20 && worker.battery_charging != Some(true) {
                    println!("  ⚠️  SAFETY WARNING: Battery below 20% and not charging. Plug in charger.");
                }
            }

            let host_layers = (model.block_count as u64).saturating_sub(max_safe_layers);
            let host_needed_mb = (host_layers * avg_layer_mb) + (kv_cache_2k * 1000.0) as u64;
            let host_avail_mb = host_avail_bytes / (1024 * 1024);

            if host_needed_mb > host_avail_mb {
                println!("\n  ❌ PREFLIGHT GATE FAILED: Combined safe memory is insufficient for this model.");
            } else {
                println!(
                    "\n  PREFLIGHT GATE PASSED: Physical device verified and ready for distributed inference."
                );
                println!(
                    "  Recommended command: pocketbridge model run {} --layers {}",
                    model_query,
                    max_safe_layers.min(model.block_count as u64).max(1)
                );
            }
        }
        Err(e) => {
            println!("  STATUS: ⏸️  AWAITING AUTHENTICATED WORKER ({e})");
            println!("  ----------------------------------------------------------------------");
            println!("  PREREQUISITES FOR WHEN PHONE IS AVAILABLE:");
            println!("  1. Install and open the PocketBridge Worker app on Android.");
            println!("  2. Connect via USB-C (AOA 2.0) or enable Local Network mode on phone.");
            println!("  3. Pair host and phone: `pocketbridge connect --pair-code <6-digit>`");
            println!("  4. Re-run preflight:    `pocketbridge model preflight {model_query}`");
        }
    }

    println!("==========================================================================");
    Ok(())
}

fn default_logs_dir() -> std::path::PathBuf {
    let base = std::env::var("POCKETBRIDGE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .unwrap_or_else(|_| "/tmp".to_string());
            std::path::PathBuf::from(home).join(".pocketbridge")
        });
    base.join("logs")
}

pub async fn run_inference(
    model_query: &str,
    layers_arg: &str,
    ctx_size: u64,
    prompt: &str,
    port: u16,
    use_fallback: bool,
) -> Result<()> {
    let resolved_path = resolve_model_path(model_query)
        .with_context(|| format!("Could not resolve model '{model_query}'"))?;

    println!("PocketBridge Distributed LLM Inference Session");
    println!("==========================================================================");
    println!("Model Path:       {}", resolved_path.display());
    println!("Context Window:   {} tokens", ctx_size);
    println!("Layers Offload:   {}", layers_arg);
    println!("RPC Port:         {}", port);
    println!(
        "Execution Engine: {}",
        if use_fallback {
            "Fallback Shell Script (scripts/deploy_and_run.sh)"
        } else {
            "Native Rust Supervisor (pocketbridge-core zero-ADB)"
        }
    );
    println!("Prompt:           \"{}\"", prompt);
    println!("--------------------------------------------------------------------------");

    let logs_dir = default_logs_dir();
    if let Err(e) = std::fs::create_dir_all(&logs_dir) {
        tracing::warn!(
            "Could not create logs directory {}: {e}",
            logs_dir.display()
        );
    }

    let options = pocketbridge_core::InferenceOptions {
        model_path: resolved_path,
        prompt: prompt.to_string(),
        ctx_size,
        layers_offload: layers_arg.to_string(),
        rpc_port: port,
        threads: 6,
        n_predict: 48,
        host_log_dest: Some(logs_dir.join("llama-cli-host.log")),
        device_log_dest: Some(logs_dir.join("rpc-server-device.log")),
        timeout_secs: Some(300),
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();

    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("\n[!] Ctrl+C intercepted. Initiating targeted cleanup...");
            let _ = cancel_tx.send(());
        }
    });

    let supervisor_task = tokio::spawn(async move {
        if use_fallback {
            pocketbridge_core::InferenceSupervisor::run_fallback_script(options, tx, cancel_rx)
                .await
        } else {
            pocketbridge_core::InferenceSupervisor::run_supervised(options, tx, cancel_rx).await
        }
    });

    let mut generated_text = String::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            pocketbridge_core::InferenceMessage::Stage { name, progress } => {
                println!("[Stage {:>3.0}%] {}", progress * 100.0, name);
            }
            pocketbridge_core::InferenceMessage::LogLine(line) => {
                if line.contains("slot print_timing:")
                    || line.contains("common_memory_breakdown_print:")
                {
                    println!("  {}", line);
                }
            }
            pocketbridge_core::InferenceMessage::TokenStream(token) => {
                print!("{}", token);
                use std::io::Write;
                let _ = std::io::stdout().flush();
                generated_text.push_str(&token);
            }
            pocketbridge_core::InferenceMessage::Cancelled => {
                println!("\n[!] Distributed inference session cancelled cleanly.");
            }
            pocketbridge_core::InferenceMessage::Completed(ref res) => match res {
                Ok(result) => {
                    println!("\n\n==========================================================================");
                    println!("Distributed Inference Completed Successfully ✅");
                    println!("==========================================================================");
                    println!("Model:                {}", result.model_name);
                    println!("Generated Text:       {}", result.generated_text);
                    println!(
                        "Prompt Evaluation:    {:.2} ms ({} tokens, {:.2} tok/s)",
                        result.prompt_eval_ms, result.prompt_tokens, result.prompt_speed_tok_s
                    );
                    println!(
                        "Token Generation:     {:.2} ms ({} tokens, {:.2} tok/s)",
                        result.gen_eval_ms, result.gen_tokens, result.gen_speed_tok_s
                    );
                    println!("Total Latency:        {:.2} ms", result.total_latency_ms);
                    println!(
                        "Partition:            {} layers Host / {} layers Phone (Offload: {} GPU layers)",
                        result.host_layers, result.worker_layers, result.recommended_gpu_layers
                    );
                    if let Some(ram) = result.phone_ram_mib {
                        println!("Phone Process Memory: {} MiB", ram);
                    }
                    if let Some(batt) = result.phone_battery_pct {
                        println!(
                            "Phone Battery:        {}% (temp: {:.1}°C)",
                            batt,
                            result.phone_temp_c.unwrap_or(0.0)
                        );
                    }
                    println!("Host Log Preserved:   {}", result.host_log_path);
                    println!("Device Log Preserved: {}", result.device_log_path);
                    println!("==========================================================================");
                }
                Err((err, guidance)) => {
                    eprintln!("\n❌ Inference Execution Blocked: {}", err);
                    for g in guidance {
                        eprintln!("   • {}", g);
                    }
                }
            },
            _ => {}
        }
    }

    let result = supervisor_task.await?;
    match result {
        Ok(_) => Ok(()),
        Err((err, _)) => anyhow::bail!("Inference execution error: {err}"),
    }
}
